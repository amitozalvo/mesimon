//! Proof that a repository has no environment a column waits for (T-2052).
//!
//! A ticket's merge requests can span repositories that do not all deploy
//! to the same places: an app released through a store has no `staging`,
//! and its merge never reaches one. Such a repository is not waited for
//! (`arrived_envs`), but only where four things hold at once. Any doubt
//! proves nothing, and the ticket waits as it did before:
//!
//! 1. the forge answered the empty list for the environment's deployments
//!    (`EnvRead::empty`), and no merged PR of the repository ever read
//!    deployed there;
//! 2. the repository's own list of environments, read whole, has no such
//!    name (`absent`);
//! 3. nor one near it (`forge::near_env`: `Staging`, `staging/eu`);
//! 4. its newest merge has settled (`merge_settled`): what that merge's
//!    pipeline was going to create, it has created.

use std::collections::HashMap;
use std::time::Duration;

use mesimon_core::forge::{self, EnvRead, Forge, Pipeline, Pr, PrState};

/// How long after a merge its pipeline may still be about to start.
const SETTLE_MS: u64 = 10 * 60 * 1000;
/// How often one repository's environments are listed.
const LOOK_EVERY: Duration = Duration::from_secs(300);
const PAGE: usize = 100;
/// A longer list is not read whole, and proves nothing.
const PAGES: usize = 5;
/// The shortest `search` GitLab's environments answer.
const SEARCH_MIN: usize = 3;

/// `MESIMON_FORGE_ENVS_MS`: how often a repository's environments are
/// listed, a test seam.
fn look_every_ms() -> u64 {
    super::seam_ms("MESIMON_FORGE_ENVS_MS", LOOK_EVERY).as_millis() as u64
}

/// A repository path and an environment.
pub type LookKey = (String, String);

/// The last look for one environment in a repository's own list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnvLook {
    pub at_ms: u64,
    /// The settled merge commits looked for so far: one not among them asks
    /// for a new look at once, since its pipeline may have made the
    /// environment after the last.
    pub merges: Vec<String>,
    /// Whether the list has no such name, `None` where that look could not
    /// say.
    pub absent: Option<bool>,
}

/// Puts on each merged PR of `set` the environments its repository lacks
/// (`Pr::lacks`). What `held`, the ticket's last reading, had proven for the
/// same merge commit stands until a read says otherwise: a call that failed
/// says nothing. `reads` is what this pass read of a repository's
/// deployments, `absent` lists its environments, asked only once everything
/// else holds and a look is due.
pub(super) fn prove<'a>(
    set: &mut [Pr],
    held: &[Pr],
    envs: &[String],
    now_ms: u64,
    looks: &mut HashMap<LookKey, EnvLook>,
    reads: impl Fn(&str) -> &'a [EnvRead],
    mut absent: impl FnMut(&str, &str) -> Option<bool>,
) {
    let mut repos: Vec<String> = Vec::new();
    for p in set.iter_mut() {
        p.lacks.clear();
        if p.state != PrState::Merged || p.merge_oid.is_empty() {
            continue;
        }
        if let Some(h) = held.iter().find(|h| h.repo == p.repo && h.merge_oid == p.merge_oid) {
            p.lacks = h.lacks.clone();
        }
        if !repos.contains(&p.repo) {
            repos.push(p.repo.clone());
        }
    }
    for repo in &repos {
        for env in envs {
            let merged: Vec<&Pr> =
                set.iter().filter(|p| p.state == PrState::Merged && p.repo == *repo).collect();
            let Some(read) = reads(repo).iter().find(|r| r.env == *env) else { continue };
            let lacks = if !read.empty || merged.iter().any(|p| p.deployed.contains(env)) {
                Some(false)
            } else {
                merge_settled(&merged, now_ms).and_then(|newest| {
                    let look = looks.entry((repo.clone(), env.clone())).or_default();
                    let seen = look.merges.contains(&newest.merge_oid);
                    if !seen || now_ms.saturating_sub(look.at_ms) >= look_every_ms() {
                        look.absent = absent(repo, env);
                        look.at_ms = now_ms;
                        if !seen {
                            look.merges.push(newest.merge_oid.clone());
                        }
                    }
                    look.absent
                })
            };
            let Some(lacks) = lacks else { continue };
            for p in set.iter_mut().filter(|p| {
                p.state == PrState::Merged && p.repo == *repo && !p.merge_oid.is_empty()
            }) {
                p.lacks.retain(|e| e != env);
                if lacks {
                    p.lacks.push(env.clone());
                }
            }
        }
    }
}

/// The newest of one repository's merged PRs, where its merge has settled:
/// every one of them with the forge's own merge time (never `updated_ms`,
/// which a comment moves) and its commit, the newest `SETTLE_MS` old and its
/// pipeline final. A manual job's wait is final here: the forge makes the
/// job's environment with the pipeline, so the list would name it.
fn merge_settled<'a>(merged: &[&'a Pr], now_ms: u64) -> Option<&'a Pr> {
    if merged.iter().any(|p| p.merged_ms == 0 || p.merge_oid.is_empty()) {
        return None;
    }
    let newest = merged.iter().max_by_key(|p| (p.merged_ms, p.number))?;
    let finished = match newest.pipeline {
        Pipeline::Passed
        | Pipeline::Failed(_)
        | Pipeline::Cancelled(_)
        | Pipeline::None
        | Pipeline::Waiting(_) => true,
        Pipeline::Running(_) | Pipeline::Unknown => false,
    };
    (finished && now_ms.saturating_sub(newest.merged_ms) >= SETTLE_MS).then_some(newest)
}

/// Whether the repository's own list of environments, read whole through
/// `api`, has neither `env` nor a name near it. `None` where a call failed,
/// answered another shape, or left the list cut.
///
/// GitLab's `search` keeps a project's review apps from filling the pages,
/// but matches only the start of a name or of what follows its first folder
/// (an older GitLab the first alone), so it would pass over `eu/staging`.
/// It is asked only where the plain list does not end on its first page.
pub(super) fn absent(
    forge: Forge,
    path: &str,
    env: &str,
    mut api: impl FnMut(&str) -> Result<String, String>,
) -> Option<bool> {
    let near = |names: &[String]| names.iter().any(|n| forge::near_env(n, env));
    match forge {
        Forge::GitHub => {
            let mut names: Vec<String> = Vec::new();
            for page in 1..=PAGES {
                let url = format!("repos/{path}/environments?per_page={PAGE}&page={page}");
                let (total, read) = forge::parse_gh_environments(&api(&url).ok()?)?;
                if near(&read) {
                    return Some(false);
                }
                let last = read.len() < PAGE;
                // A name read twice, the list moving between two pages,
                // stands for one not read.
                for name in read {
                    if !names.contains(&name) {
                        names.push(name);
                    }
                }
                if names.len() as u64 == total {
                    return Some(true);
                }
                if last || total > (PAGE * PAGES) as u64 {
                    return None;
                }
            }
            None
        }
        Forge::GitLab => {
            let project = super::query_word(path);
            let list = |search: &str, page: usize| {
                format!("projects/{project}/environments?per_page={PAGE}&page={page}{search}")
            };
            let mut read = |url: String| forge::parse_gitlab_environments(&api(&url).ok()?);
            let first = read(list("", 1))?;
            if near(&first) {
                return Some(false);
            }
            if first.len() < PAGE {
                return Some(true);
            }
            let (search, from) = if env.chars().count() >= SEARCH_MIN {
                (format!("&search={}", super::query_word(env)), 1)
            } else {
                (String::new(), 2)
            };
            for page in from..=PAGES {
                let names = read(list(&search, page))?;
                if near(&names) {
                    return Some(false);
                }
                if names.len() < PAGE {
                    return Some(true);
                }
            }
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        arrived_envs, edge, gh_environment, lacking, Cli, ForgeFile, RepoQuery, State, FORGE_SCHEMA,
    };
    use super::*;

    const NOW: u64 = 1_800_000_000_000;
    const MIN: u64 = 60_000;

    fn mr(repo: &str, number: u64, deployed: &[&str]) -> Pr {
        let json = format!(
            r#"[{{"iid":{number},"state":"merged","sha":"h{number}","merge_commit_sha":"m{number}",
                "web_url":"https://gitlab.example.com/{repo}/-/merge_requests/{number}"}}]"#
        );
        let mut p = forge::parse_glab(repo, &json).remove(0);
        p.pipeline = Pipeline::Passed;
        p.merged_ms = NOW - 60 * MIN + number;
        p.deployed = deployed.iter().map(|e| e.to_string()).collect();
        p
    }

    fn envs(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    fn empty(env: &str) -> EnvRead {
        forge::parse_gitlab_env(env, "[]").unwrap()
    }

    /// One pass for `staging` over a set whose repositories all read `read`,
    /// the environment list answering `absent`: the set, and how often the
    /// list was asked.
    fn pass(
        set: &[Pr],
        held: &[Pr],
        now: u64,
        looks: &mut HashMap<LookKey, EnvLook>,
        read: &[EnvRead],
        absent: Option<bool>,
    ) -> (Vec<Pr>, usize) {
        let mut set = set.to_vec();
        let mut asked = 0;
        prove(
            &mut set,
            held,
            &envs(&["staging"]),
            now,
            looks,
            |_| read,
            |_, _| {
                asked += 1;
                absent
            },
        );
        (set, asked)
    }

    fn proves(set: &[Pr], now: u64, read: &[EnvRead]) -> bool {
        let (set, _) = pass(set, &[], now, &mut HashMap::new(), read, Some(true));
        set.iter().all(|p| p.lacks == ["staging"])
    }

    /// Seven merge requests over a service, a site and an app shipped
    /// through a store: the app has neither environment. The ticket arrives
    /// in each as the two that deploy get there, naming the app; a ticket
    /// whose repositories all lack one arrives nowhere, and an open request
    /// named under `Summary` alone holds it all.
    #[test]
    fn a_repository_that_lacks_the_environment_holds_no_arrival() {
        let all = envs(&["staging", "production"]);
        let build = |service: &[&str], site: &[&str]| {
            let mut set = vec![
                mr("acme/service", 1, service),
                mr("acme/service", 2, service),
                mr("acme/service", 3, service),
                mr("acme/site", 4, site),
                mr("acme/site", 5, site),
                mr("acme/app", 6, &[]),
                mr("acme/app", 7, &[]),
            ];
            let mut looks = HashMap::new();
            let none = [empty("staging"), empty("production")];
            prove(
                &mut set,
                &[],
                &all,
                NOW,
                &mut looks,
                |repo| if repo == "acme/app" { &none[..] } else { &[] },
                |_, _| Some(true),
            );
            set
        };
        let merged = build(&[], &[]);
        assert_eq!(merged[5].lacks, all);
        assert!(merged[..5].iter().all(|p| p.lacks.is_empty()));
        assert!(arrived_envs(&merged).is_empty(), "nothing is deployed anywhere");
        assert!(arrived_envs(&build(&["staging"], &[])).is_empty(), "the site is waited for");

        let staging = build(&["staging"], &["staging"]);
        let e = edge(&merged, &staging, &[], true);
        assert_eq!(e.deployed, ["staging"]);
        assert_eq!(e.lacking, [("acme/app".to_string(), "staging".to_string())], "said once");
        let news = e.news(&staging);
        assert_eq!(news.last().unwrap(), "acme/app has no staging", "{news:?}");
        assert_eq!(news.iter().filter(|w| w.contains("has no")).count(), 1);
        let production = build(&["staging", "production"], &["staging", "production"]);
        let e = edge(&staging, &production, &[], true);
        assert_eq!(e.deployed, ["production"]);
        assert_eq!(e.news(&production).last().unwrap(), "acme/app has no production");
        assert!(!edge(&production, &production, &[], true).any(), "and never again");

        let mut lacks_all = merged.clone();
        for p in &mut lacks_all {
            p.lacks = all.clone();
        }
        assert!(arrived_envs(&lacks_all).is_empty(), "nowhere to arrive");

        let mut named = staging.clone();
        let mut open = mr("acme/other", 8, &[]);
        open.state = PrState::Open;
        open.reviewed = true;
        named.push(open);
        assert!(arrived_envs(&named).is_empty(), "the whole set still counts (T-859)");
    }

    /// The proof landing after every deployment: no deployment is news on
    /// that read, and the arrival says why it came.
    #[test]
    fn a_proof_that_comes_last_is_the_arrival_and_its_news() {
        let before = [mr("acme/site", 1, &["staging"]), mr("acme/app", 2, &[])];
        let mut after = before.clone();
        after[1].lacks = envs(&["staging"]);
        let e = edge(&before, &after, &[], true);
        assert!(e.reached.is_empty());
        assert_eq!(e.deployed, ["staging"]);
        assert_eq!(e.news(&after), ["acme/app has no staging"]);
        assert!(lacking(&after, &envs(&["production"])).is_empty());
    }

    /// Only the empty list says no deployment.
    #[test]
    fn only_an_empty_deployments_list_proves_anything() {
        let set = [mr("acme/app", 1, &[])];
        assert!(proves(&set, NOW, &[empty("staging")]));
        assert!(!proves(&set, NOW, &[]), "a failed call, or a repository with no reader");
        assert!(!proves(&set, NOW, &[empty("production")]), "another environment's read");
        for (why, body) in [
            ("no success", r#"[{"id":1,"status":"failed","sha":"a"}]"#),
            ("no commit", r#"[{"id":1,"status":"success"}]"#),
        ] {
            let read = forge::parse_gitlab_env("staging", body).unwrap();
            assert!(read.latest.is_empty() && !read.empty, "{why}");
            assert!(!proves(&set, NOW, &[read]), "{why}");
        }
        assert_eq!(forge::parse_gitlab_env("staging", r#"{"message":"404"}"#), None);
        // Once deployed there, an emptied history is no proof.
        assert!(!proves(&[mr("acme/app", 1, &["staging"])], NOW, &[empty("staging")]));
    }

    /// GitHub's road, through a stand-in `gh`: which bodies read as an
    /// environment never deployed to.
    #[cfg(unix)]
    #[test]
    fn a_github_deployments_answer_is_empty_only_as_an_empty_array() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("gh");
        let q = RepoQuery {
            remote: forge::Remote { host: "github.com".into(), path: "acme/app".into() },
            cli: Cli { forge: Forge::GitHub, bin: bin.clone() },
            viewer: None,
            dir: dir.path().to_path_buf(),
        };
        let read = |list: &str| {
            let script = format!(
                "#!/bin/sh\ncase \"$4\" in\n  *statuses*) echo '[{{\"state\":\"failure\"}}]' ;;\n  *) {list} ;;\nesac\n"
            );
            std::fs::write(&bin, script).unwrap();
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
            gh_environment(&q, "staging").map(|r| r.empty)
        };
        assert_eq!(read("echo '[]'"), Some(true));
        assert_eq!(read(r#"echo '{"message":"Not Found"}'"#), None, "not a list");
        assert_eq!(read("exit 1"), None, "a failed call");
        for (why, row) in [
            ("no success", r#"{"id":1,"environment":"staging","sha":"a"}"#),
            ("no commit", r#"{"id":1,"environment":"staging"}"#),
            ("another name", r#"{"id":1,"environment":"Staging","sha":"a"}"#),
            ("no id", r#"{"environment":"staging","sha":"a"}"#),
        ] {
            assert_eq!(read(&format!("echo '[{row}]'")), Some(false), "{why}");
        }
    }

    /// The environment list, page by page, as `pages` answers it.
    fn listed(forge: Forge, env: &str, pages: &[String]) -> (Option<bool>, Vec<String>) {
        let mut asked: Vec<String> = Vec::new();
        let got = absent(forge, "acme/app", env, |url| {
            asked.push(url.to_string());
            pages.get(asked.len() - 1).cloned().ok_or_else(|| "HTTP 502".to_string())
        });
        (got, asked)
    }

    fn names(range: std::ops::Range<usize>) -> Vec<String> {
        range.map(|n| format!("review/{n}")).collect()
    }

    fn gitlab(names: &[String]) -> String {
        let rows: Vec<_> = names.iter().map(|n| serde_json::json!({ "name": n })).collect();
        serde_json::Value::Array(rows).to_string()
    }

    fn github(total: usize, names: &[String]) -> String {
        let rows: serde_json::Value = serde_json::from_str(&gitlab(names)).unwrap();
        serde_json::json!({ "total_count": total, "environments": rows }).to_string()
    }

    #[test]
    fn a_github_list_proves_an_absence_only_read_whole() {
        let gh = |pages: &[String]| listed(Forge::GitHub, "staging", pages).0;
        assert_eq!(gh(&[github(0, &[])]), Some(true));
        assert_eq!(gh(&[github(150, &names(0..100)), github(150, &names(100..150))]), Some(true));
        assert_eq!(gh(&[github(3, &names(0..2))]), None, "short of its own count");
        assert_eq!(gh(&[github(150, &names(0..100))]), None, "the second page failed");
        assert_eq!(
            gh(&[github(150, &names(0..100)), github(150, &names(99..149))]),
            None,
            "a name read twice hides one"
        );
        let (got, asked) = listed(Forge::GitHub, "staging", &[github(501, &names(0..100))]);
        assert_eq!((got, asked.len()), (None, 1), "past the cap, no more is asked");
        assert_eq!(gh(&[r#"{"message":"Not Found"}"#.into()]), None);
        assert_eq!(gh(&[r#"{"total_count":1,"environments":[{"id":1}]}"#.into()]), None);
        for near in ["staging", "Staging", "staging/eu", "eu/staging"] {
            let mut second = names(100..149);
            second.push(near.into());
            let pages = [github(150, &names(0..100)), github(150, &second)];
            assert_eq!(gh(&pages), Some(false), "{near} on page 2");
        }
        assert!(!forge::near_env("staging-old", "staging"), "a word of its own");
    }

    #[test]
    fn a_gitlab_list_is_searched_only_past_its_first_page() {
        let (got, asked) = listed(Forge::GitLab, "staging", &[gitlab(&names(0..99))]);
        assert_eq!((got, asked.len()), (Some(true), 1));
        assert!(!asked[0].contains("search"), "{asked:?}");
        let near = [gitlab(&envs(&["eu/staging"]))];
        assert_eq!(listed(Forge::GitLab, "staging", &near).0, Some(false), "no search finds it");

        let full = gitlab(&names(0..100));
        let (got, asked) = listed(Forge::GitLab, "staging", &[full.clone(), gitlab(&[])]);
        assert_eq!(got, Some(true));
        assert!(asked[1].contains("page=1&search=staging"), "{asked:?}");
        let pages = [full.clone(), full.clone(), gitlab(&envs(&["Staging"]))];
        assert_eq!(listed(Forge::GitLab, "staging", &pages).0, Some(false));

        // Two letters are no search: the pages themselves, up to the cap.
        let (got, asked) = listed(Forge::GitLab, "qa", &vec![full.clone(); 9]);
        assert_eq!((got, asked.len()), (None, PAGES), "past the cap");
        assert!(asked.iter().all(|u| !u.contains("search")), "{asked:?}");
        assert_eq!(listed(Forge::GitLab, "staging", &vec![full.clone(); 9]).0, None);
        assert_eq!(listed(Forge::GitLab, "staging", &[full]).0, None, "the search failed");
        assert_eq!(listed(Forge::GitLab, "staging", &[r#"{"message":"403"}"#.into()]).0, None);
    }

    #[test]
    fn a_merge_that_has_not_settled_proves_nothing() {
        let job = || "deploy".to_string();
        for (pipeline, holds) in [
            (Pipeline::Passed, false),
            (Pipeline::Failed(job()), false),
            (Pipeline::Cancelled(job()), false),
            (Pipeline::None, false),
            (Pipeline::Waiting(job()), false),
            (Pipeline::Running(job()), true),
            (Pipeline::Unknown, true),
        ] {
            let mut p = mr("acme/app", 1, &[]);
            p.pipeline = pipeline.clone();
            assert_eq!(proves(&[p], NOW, &[empty("staging")]), !holds, "{pipeline:?}");
        }
        let at = |ms: u64| {
            let mut p = mr("acme/app", 2, &[]);
            p.merged_ms = ms;
            p.updated_ms = NOW - 60 * MIN;
            p
        };
        let read = [empty("staging")];
        assert!(!proves(&[at(NOW - 9 * MIN)], NOW, &read));
        assert!(proves(&[at(NOW - 10 * MIN)], NOW, &read));
        assert!(!proves(&[at(NOW + MIN)], NOW, &read), "a forge's clock ahead of this one");
        // The forge gave no merge time, on this one or on an older one.
        assert!(!proves(&[at(0)], NOW, &read));
        let mut older = mr("acme/app", 1, &[]);
        older.merged_ms = 0;
        assert!(!proves(&[at(NOW - 60 * MIN), older], NOW, &read));
        // The newest merge is the one that must settle.
        assert!(!proves(&[at(NOW - MIN), mr("acme/app", 1, &[])], NOW, &read));
    }

    /// What was proven stands through a read that says nothing, for the same
    /// merge commit alone, and goes with the first deployment or a name in
    /// the list.
    #[test]
    fn a_proven_absence_stands_until_a_read_says_otherwise() {
        let set = [mr("acme/app", 1, &[])];
        let read = [empty("staging")];
        let mut looks = HashMap::new();
        let (held, _) = pass(&set, &[], NOW, &mut looks, &read, Some(true));
        assert_eq!(held[0].lacks, ["staging"]);
        let later = NOW + 10 * MIN;
        let kept = |read: &[EnvRead], absent: Option<bool>, held: &[Pr]| {
            pass(&set, held, later, &mut looks.clone(), read, absent).0[0].lacks.len()
        };
        assert_eq!(kept(&[], Some(true), &held), 1, "the deployments read failed");
        assert_eq!(kept(&read, None, &held), 1, "the list read failed");
        assert_eq!(kept(&read, None, &[]), 0, "with nothing proven, it holds");
        assert_eq!(kept(&read, Some(false), &held), 0, "the list names it now");
        let row = forge::parse_gitlab_env("staging", r#"[{"status":"success","sha":"x"}]"#);
        assert_eq!(kept(&[row.unwrap()], Some(true), &held), 0, "a deployment there");
        let mut other = held.clone();
        other[0].merge_oid = "another".into();
        assert_eq!(kept(&[], Some(true), &other), 0, "another merge commit's");
    }

    #[test]
    fn a_repository_is_listed_every_five_minutes_and_at_once_for_a_new_merge() {
        let set = [mr("acme/app", 1, &[])];
        let read = [empty("staging")];
        let mut looks = HashMap::new();
        let mut asked = |set: &[Pr], now: u64, absent: Option<bool>| {
            pass(set, &[], now, &mut looks, &read, absent).1
        };
        assert_eq!(asked(&set, NOW, None), 1);
        assert_eq!(asked(&set, NOW + 4 * MIN, Some(true)), 0, "a failed look waits too");
        assert_eq!(asked(&set, NOW + 5 * MIN, Some(true)), 1);
        let newer = [mr("acme/app", 2, &[]), set[0].clone()];
        assert_eq!(asked(&newer, NOW + 6 * MIN, Some(true)), 1, "a new merge there");
        assert_eq!(asked(&set, NOW + 6 * MIN, Some(true)), 0, "another ticket's older one");
        assert_eq!(asked(&newer, NOW + 7 * MIN, Some(true)), 0);
    }

    /// A restart keeps what was proven, so the arrival is no second edge,
    /// and a file from before the field reads as nothing proven.
    #[test]
    fn a_restart_makes_no_second_arrival() {
        let t = ulid::Ulid::new();
        let mut site = mr("acme/site", 1, &["staging"]);
        let mut app = mr("acme/app", 2, &[]);
        app.lacks = envs(&["staging"]);
        let restart = |set: Vec<Pr>, old_file: bool| {
            let mut s = State::default();
            s.sets.insert(t, set);
            let mut file = serde_json::to_value(ForgeFile::of(&s)).unwrap();
            if old_file {
                for row in file["sets"][t.to_string()].as_array_mut().unwrap() {
                    row.as_object_mut().unwrap().remove("lacks");
                }
            }
            let mut back = State::default();
            let text = file.to_string();
            back.restore(crate::store::parse_versioned(&text, FORGE_SCHEMA).unwrap(), |_| true);
            back.sets.remove(&t).unwrap()
        };
        let set = vec![site.clone(), app.clone()];
        let back = restart(set.clone(), false);
        assert_eq!(arrived_envs(&back), ["staging"]);
        // The first pass after it, its reads failing and then answering.
        let mut looks = HashMap::new();
        for read in [&[][..], &[empty("staging")][..]] {
            let mut now = set.clone();
            prove(
                &mut now,
                &back,
                &envs(&["staging"]),
                NOW,
                &mut looks,
                |repo| if repo == "acme/app" { read } else { &[] },
                |_, _| Some(true),
            );
            assert!(!edge(&back, &now, &[], true).any());
        }
        // An older file held no proof: every PR deployed there had arrived
        // already, and does not again.
        app.lacks.clear();
        app.deployed = envs(&["staging"]);
        site.lacks.clear();
        let set = vec![site, app];
        let back = restart(set.clone(), true);
        assert!(!edge(&back, &set, &[], true).any());
    }
}
