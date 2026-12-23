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
//!    name (`list`);
//! 3. nor one near it (`forge::near_env`: `Staging`, `staging/eu`);
//! 4. its newest merge has settled (`merge_settled`): what that merge's
//!    pipeline was going to create, it has created. One the person set
//!    aside (T-2055) is not waited for there either: the newest that counts
//!    settles it, for the PRs that count alone.
//!
//! A repository is its host and path: two hosts can serve one path, and
//! each answers for its own alone (`Readers`).

use std::collections::HashMap;
use std::time::Duration;

use mesimon_core::forge::{self, EnvRead, Forge, Pipeline, Pr, PrState, Remote};

use super::waits::Why;

/// How long after a merge its pipeline may still be about to start.
const SETTLE_MS: u64 = 10 * 60 * 1000;
/// How often one repository's environments are listed.
const LOOK_EVERY: Duration = Duration::from_secs(300);
const PAGE: usize = 100;
/// A longer list is not read whole, and proves nothing.
const PAGES: usize = 5;

/// `MESIMON_FORGE_ENVS_MS`: how often a repository's environments are
/// listed, a test seam.
fn look_every_ms() -> u64 {
    super::seam_ms("MESIMON_FORGE_ENVS_MS", LOOK_EVERY).as_millis() as u64
}

/// A repository's own list of environments, as far as one look read it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnvList {
    names: Vec<String>,
    /// Every environment is in `names`.
    whole: bool,
    /// The list goes on past `PAGES`: no look will ever read it whole.
    cut: bool,
    /// Why the look could not say, where it could not: the CLI's words
    /// (T-2053).
    error: Option<String>,
}

impl EnvList {
    /// Whether the repository has neither `env` nor a name near it. A list
    /// past the cap is no proof, and takes back an earlier one; `None`
    /// where a failed call left the look unable to say.
    fn lacks(&self, env: &str) -> Option<bool> {
        if self.cut || self.names.iter().any(|n| forge::near_env(n, env)) {
            return Some(false);
        }
        self.whole.then_some(true)
    }
}

/// The last look at one repository's environments, whichever environment
/// asked for it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnvLook {
    pub at_ms: u64,
    /// The settled merge commits looked for so far: one not among them asks
    /// for a new look at once, since its pipeline may have made the
    /// environment after the last.
    pub merges: Vec<String>,
    list: EnvList,
    /// The environments whose last answer held a deployment.
    rows: Vec<String>,
}

impl EnvLook {
    /// Why the last look proves nothing for `env`, which has no deployment
    /// here (T-2053). `None` where it does, where the repository has the
    /// environment, and before any look.
    pub(super) fn trouble(&self, env: &str) -> Option<Why> {
        let list = &self.list;
        if list.names.iter().any(|n| n == env) {
            return None;
        }
        if let Some(near) = list.names.iter().find(|n| forge::near_env(n, env)) {
            return Some(Why::Near(near.clone()));
        }
        if list.cut {
            return Some(Why::TooMany);
        }
        list.error.clone().map(Why::Environments)
    }

    /// An answer for `env`, holding a deployment or not. A deployment where
    /// the list has no such environment, and an emptied answer after a
    /// deployment, each say the list is out of date: the next proof here
    /// reads it again. A repository that goes on deploying to one
    /// environment keeps its list for the others.
    fn answered(&mut self, env: &str, row: bool, now_ms: u64) {
        let had = self.rows.iter().position(|e| e == env);
        let stale = match (row, had) {
            (true, None) => {
                self.rows.push(env.to_string());
                self.list.lacks(env) == Some(true)
            }
            (false, Some(at)) => {
                self.rows.remove(at);
                true
            }
            _ => false,
        };
        if stale {
            self.merges.clear();
            self.list = EnvList::default();
            // The later look wins in `State::take_looks`.
            self.at_ms = now_ms;
        }
    }
}

/// Puts on each merged PR of `set` the environments its repository lacks
/// (`Pr::lacks`). What `held`, the ticket's last reading, had proven for the
/// same merge commit stands through a call that failed, which says nothing,
/// only while the repository's merges are settled, and until its list of
/// environments, read for any of them, says otherwise. `home` names a PR's
/// repository, host and path, `None` where nothing says the host: such a PR
/// is never excused. `reads` is what this pass read of a repository's
/// deployments, `list` its environments, asked only once everything else
/// holds and a look is due.
#[allow(clippy::too_many_arguments)]
pub(super) fn prove<'a>(
    set: &mut [Pr],
    held: &[Pr],
    envs: &[String],
    now_ms: u64,
    looks: &mut HashMap<Remote, EnvLook>,
    home: impl Fn(&Pr) -> Option<Remote>,
    reads: impl Fn(&Remote) -> &'a [EnvRead],
    mut list: impl FnMut(&Remote) -> EnvList,
) {
    let mut repos: Vec<(Remote, Vec<usize>)> = Vec::new();
    for (i, p) in set.iter_mut().enumerate() {
        p.lacks.clear();
        if p.state != PrState::Merged {
            continue;
        }
        let Some(at) = home(p) else { continue };
        match repos.iter_mut().find(|(r, _)| *r == at) {
            Some((_, prs)) => prs.push(i),
            None => repos.push((at, vec![i])),
        }
    }
    for (repo, prs) in &repos {
        let merged: Vec<&Pr> = prs.iter().map(|i| &set[*i]).collect();
        let settled =
            merge_settled(&judged(&merged), now_ms).map(|newest| newest.merge_oid.clone());
        // What one set aside is excused of rests on every merge, its own
        // among them: taken back, it is waited for as ever.
        let all_settled = merge_settled(&merged, now_ms).is_some();
        // The list is the repository's, whichever environment asked for it:
        // one that cannot say `lacks` takes back a proof whose own
        // deployments read failed. In reading order, the last word wins.
        let ours = held.iter().filter(|h| home(h).as_ref() == Some(repo));
        let known: Vec<&String> = envs.iter().chain(ours.flat_map(|h| &h.lacks)).collect();
        let refuted = |list: &EnvList| -> Vec<(&String, bool)> {
            let named = known.iter().filter(|env| list.lacks(env) == Some(false));
            named.map(|env| (*env, false)).collect()
        };
        let mut lacks = looks.get(repo).map(|look| refuted(&look.list)).unwrap_or_default();
        for env in envs {
            let Some(read) = reads(repo).iter().find(|r| r.env == *env) else { continue };
            let look = looks.entry(repo.clone()).or_default();
            look.answered(env, !read.empty, now_ms);
            if !read.empty || merged.iter().any(|p| p.deployed.contains(env)) {
                lacks.push((env, false));
                continue;
            }
            let Some(newest) = &settled else { continue };
            let seen = look.merges.contains(newest);
            if !seen || now_ms.saturating_sub(look.at_ms) >= look_every_ms() {
                look.list = list(repo);
                look.at_ms = now_ms;
                lacks.extend(refuted(&look.list));
                if !seen {
                    look.merges.push(newest.clone());
                }
            }
            lacks.extend(look.list.lacks(env).map(|absent| (env, absent)));
        }
        if settled.is_none() {
            continue;
        }
        for p in prs {
            let p = &mut set[*p];
            if p.aside && !all_settled {
                continue;
            }
            let had = held.iter().find(|h| {
                h.merge_oid == p.merge_oid && h.repo == p.repo && home(h).as_ref() == Some(repo)
            });
            p.lacks = had.map(|h| h.lacks.clone()).unwrap_or_default();
            for (env, absent) in &lacks {
                p.lacks.retain(|e| e != *env);
                if *absent {
                    p.lacks.push(env.to_string());
                }
            }
        }
    }
}

/// Takes back from every set of a pass what the repository's list refutes,
/// once all are proven: `read` holds the lists this pass read, `before` the
/// looks it began with, which stand where it read none that can say. A
/// ticket proven before another had the list read again, or after another's
/// deployment put it out of date, has not seen it.
pub(super) fn take_back<'a>(
    sets: impl Iterator<Item = &'a mut Vec<Pr>>,
    before: &HashMap<Remote, EnvLook>,
    read: &HashMap<Remote, EnvList>,
    home: impl Fn(&Pr) -> Option<Remote>,
) {
    for p in sets.flatten().filter(|p| !p.lacks.is_empty()) {
        let Some(repo) = home(p) else { continue };
        let (now, then) = (read.get(&repo), before.get(&repo).map(|look| &look.list));
        p.lacks.retain(|env| {
            let says = |list: Option<&EnvList>| list.and_then(|l| l.lacks(env));
            says(now).or_else(|| says(then)) != Some(false)
        });
    }
}

/// Takes back what `set` was excused of on the word of a merge that no
/// longer speaks for its repository (T-2055): the proof rests on the newest
/// merge that counts, and the person's marks changed which one that is since
/// it was made. `before` is the same set under the marks it was proven
/// under. Another newest settles nothing by itself: its own pipeline may run
/// yet, or have made the environment after the list was read, so the next
/// pass proves it anew. What the ticket had arrived in and still has
/// (`stands`) is left to that pass. True where something was taken back.
pub(super) fn unexcuse(before: &[Pr], set: &mut [Pr], stands: &[String]) -> bool {
    let home = |p: &Pr| Some((forge::repo_of_url(&p.url)?.host, p.repo.clone()));
    let speaks = |set: &[Pr], repo: &(String, String)| {
        let merged = |p: &&Pr| p.state == PrState::Merged && home(p).as_ref() == Some(repo);
        let all: Vec<&Pr> = set.iter().filter(merged).collect();
        newest_merge(&judged(&all)).map(|p| (p.number, p.merge_oid.clone()))
    };
    let mut stale: Vec<usize> = Vec::new();
    for (i, p) in set.iter().enumerate().filter(|(_, p)| !p.lacks.is_empty()) {
        if home(p).is_none_or(|repo| speaks(before, &repo) != speaks(set, &repo)) {
            stale.push(i);
        }
    }
    let mut taken = false;
    for i in stale {
        let had = set[i].lacks.len();
        set[i].lacks.retain(|env| stands.contains(env));
        taken |= set[i].lacks.len() != had;
    }
    taken
}

/// The merged PRs a repository's proof rests on: those that count, or all of
/// them where the person set every one aside.
fn judged<'a>(merged: &[&'a Pr]) -> Vec<&'a Pr> {
    let counted: Vec<&Pr> = merged.iter().copied().filter(|p| !p.aside).collect();
    if counted.is_empty() {
        merged.to_vec()
    } else {
        counted
    }
}

/// The newest of one repository's merged PRs, where its merge has settled:
/// every one of them with the forge's own merge time (never `updated_ms`,
/// which a comment moves) and its commit, the newest `SETTLE_MS` old and its
/// pipeline final. A manual job's wait is final here: the forge makes the
/// job's environment with the pipeline, so the list would name it.
fn merge_settled<'a>(merged: &[&'a Pr], now_ms: u64) -> Option<&'a Pr> {
    let newest = newest_merge(merged)?;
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

/// The newest of them by the forge's own merge time, where every one has it
/// and its commit.
fn newest_merge<'a>(merged: &[&'a Pr]) -> Option<&'a Pr> {
    if merged.iter().any(|p| p.merged_ms == 0 || p.merge_oid.is_empty()) {
        return None;
    }
    merged.iter().copied().max_by_key(|p| (p.merged_ms, p.number))
}

/// The repository's own list of environments, read through `api`, five
/// pages at most. GitHub's is whole once the names read are its
/// `total_count`; GitLab's at a page that is not full. A name read twice
/// says the list moved between two pages and may hide one, so that look
/// proves nothing. GitLab's `search` is never asked: it matches the start
/// of a name, or of what follows its first folder, and passes over
/// `a/b/staging`.
pub(super) fn list(
    forge: Forge,
    path: &str,
    mut api: impl FnMut(&str) -> Result<String, String>,
) -> EnvList {
    let mut out = EnvList::default();
    let mut moved = false;
    for page in 1..=PAGES {
        let (total, names) = match forge {
            Forge::GitHub => {
                let url = format!("repos/{path}/environments?per_page={PAGE}&page={page}");
                match super::parsed(api(&url), forge::parse_gh_environments) {
                    Ok((total, names)) => (Some(total), names),
                    Err(e) => return EnvList { error: Some(e), ..out },
                }
            }
            Forge::GitLab => {
                let project = super::query_word(path);
                let url = format!("projects/{project}/environments?per_page={PAGE}&page={page}");
                match super::parsed(api(&url), forge::parse_gitlab_environments) {
                    Ok(names) => (None, names),
                    Err(e) => return EnvList { error: Some(e), ..out },
                }
            }
        };
        let last = names.len() < PAGE;
        for name in names {
            if out.names.contains(&name) {
                moved = true;
            } else {
                out.names.push(name);
            }
        }
        if total.is_some_and(|t| t > (PAGE * PAGES) as u64) {
            out.cut = true;
            return out;
        }
        let whole = total.map_or(last, |t| out.names.len() as u64 == t);
        if whole || last {
            out.whole = whole && !moved;
            out.error = (!out.whole).then(|| MOVED.to_string());
            return out;
        }
    }
    // Five full pages. GitLab gives no count, so its list may go on past
    // them, a name read twice or not; GitHub's own count is within the cap.
    out.cut = forge == Forge::GitLab || !moved;
    out.error = (!out.cut).then(|| MOVED.to_string());
    out
}

/// What a look says of a list whose pages do not add up.
const MOVED: &str = "the list changed while it was read";

#[cfg(test)]
mod tests {
    use super::super::{
        arrived_envs, edge, gh_environment, lacking, prepare, sample, Cli, ForgeFile, Query,
        RepoQuery, State, TicketQuery, FORGE_SCHEMA,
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

    fn at(p: &Pr) -> Option<Remote> {
        forge::repo_of_url(&p.url)
    }

    /// A look that found no `staging`, found it, or could not say.
    fn answer(absent: Option<bool>) -> EnvList {
        let names = if absent == Some(false) { envs(&["staging"]) } else { Vec::new() };
        EnvList { names, whole: absent.is_some(), ..EnvList::default() }
    }

    /// One pass for `staging` over a set whose repositories all read `read`,
    /// the environment list answering `absent`: the set, and how often the
    /// list was asked.
    fn pass(
        set: &[Pr],
        held: &[Pr],
        now: u64,
        looks: &mut HashMap<Remote, EnvLook>,
        read: &[EnvRead],
        absent: Option<bool>,
    ) -> (Vec<Pr>, usize) {
        let list = answer(absent);
        let mut set = set.to_vec();
        let mut asked = 0;
        prove(
            &mut set,
            held,
            &envs(&["staging"]),
            now,
            looks,
            at,
            |_| read,
            |_| {
                asked += 1;
                list.clone()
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
                at,
                |repo| if repo.path == "acme/app" { &none[..] } else { &[] },
                |_| answer(Some(true)),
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
            gh_environment(&q, "staging").ok().map(|(r, _)| r.empty)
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
        let got = list(forge, "acme/app", |url| {
            asked.push(url.to_string());
            pages.get(asked.len() - 1).cloned().ok_or_else(|| "HTTP 502".to_string())
        });
        (got.lacks(env), asked)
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
        assert_eq!((got, asked.len()), (Some(false), 1), "past the cap, no more is asked");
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
    fn a_gitlab_list_proves_an_absence_only_read_to_its_end() {
        let gl = |pages: &[String]| listed(Forge::GitLab, "staging", pages).0;
        assert_eq!(gl(&[gitlab(&names(0..99))]), Some(true));
        let near = [gitlab(&envs(&["eu/staging"]))];
        assert_eq!(gl(&near), Some(false));

        let page = |n: usize| gitlab(&names(n * 100..n * 100 + 100));
        let (got, asked) = listed(Forge::GitLab, "staging", &[page(0), page(1), gitlab(&[])]);
        assert_eq!((got, asked.len()), (Some(true), 3));
        assert!(asked[2].ends_with("&page=3"), "{asked:?}");
        assert!(asked.iter().all(|u| !u.contains("search")), "{asked:?}");
        assert_eq!(gl(&[page(0), page(1), gitlab(&envs(&["a/b/Staging"]))]), Some(false));
        assert_eq!(gl(&[page(0), gitlab(&names(99..150))]), None, "the list moved");
        assert_eq!(gl(&[page(0)]), None, "the second page failed");
        assert_eq!(gl(&[r#"{"message":"403"}"#.into()]), None);

        // Past the cap no proof is left standing, an earlier one's included.
        let pages: Vec<String> = (0..9).map(page).collect();
        let (got, asked) = listed(Forge::GitLab, "staging", &pages);
        assert_eq!((got, asked.len()), (Some(false), PAGES));
        // Nor where the list moved between two of the five full pages.
        let drifted: Vec<String> = (0..5).map(|n| gitlab(&names(n * 99..n * 99 + 100))).collect();
        let (got, asked) = listed(Forge::GitLab, "staging", &drifted);
        assert_eq!((got, asked.len()), (Some(false), PAGES), "a name read twice");
        // GitHub's own count says this one is within the cap.
        let drifted: Vec<String> =
            (0..5).map(|n| github(500, &names(n * 99..n * 99 + 100))).collect();
        assert_eq!(listed(Forge::GitHub, "staging", &drifted).0, None);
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

    /// The list is the repository's, whichever environment asked for it: a
    /// proof whose own deployments read failed goes once a list says
    /// otherwise, and the site's deployment is then no arrival.
    #[test]
    fn a_list_another_environment_read_takes_a_proof_back() {
        let all = envs(&["staging", "qa", "production"]);
        let app = |repo: &Remote| repo.path == "acme/app";
        let one_pass = |site: &[&str],
                        held: &[Pr],
                        now: u64,
                        looks: &mut HashMap<Remote, EnvLook>,
                        read: &[EnvRead],
                        list: &EnvList| {
            let mut set = vec![mr("acme/site", 1, site), mr("acme/app", 2, &[])];
            let reads = |repo: &Remote| if app(repo) { read } else { &[] };
            prove(&mut set, held, &all, now, looks, at, reads, |_| list.clone());
            set
        };
        let whole =
            |names: &[&str]| EnvList { names: envs(names), whole: true, ..EnvList::default() };
        let mut looks = HashMap::new();
        let read = [empty("staging"), empty("production")];
        let held = one_pass(&[], &[], NOW, &mut looks, &read, &whole(&[]));
        assert_eq!(held[1].lacks, ["staging", "production"]);

        // Six minutes on, staging's read fails and production's asks again.
        let later = NOW + 6 * MIN;
        let production = [empty("production")];
        let arrives = |looks: &mut HashMap<Remote, EnvLook>, read: &[EnvRead], list: &EnvList| {
            let now = one_pass(&["staging"], &held, later, looks, read, list);
            let arrived = edge(&held, &now, &[], true).deployed == ["staging"];
            assert_eq!(now[1].lacks.contains(&"staging".to_string()), arrived);
            assert!(now[1].lacks.contains(&"production".to_string()) || list.cut);
            arrived
        };
        assert!(arrives(&mut looks.clone(), &production, &whole(&["review/1"])), "still absent");
        for name in ["staging", "Staging", "staging/eu"] {
            assert!(!arrives(&mut looks.clone(), &production, &whole(&[name])), "{name}");
        }
        let cut = EnvList { cut: true, ..EnvList::default() };
        assert!(!arrives(&mut looks.clone(), &production, &cut), "past the cap");

        // Another ticket's pass read the list a minute before: none is due.
        let mut shared = looks.clone();
        for look in shared.values_mut() {
            look.at_ms = later - MIN;
            look.list = whole(&["staging"]);
        }
        assert!(!arrives(&mut shared.clone(), &production, &whole(&[])), "a list not yet due");
        // What it named stands though a deployment it did not know of, read
        // on the same pass, puts that list out of date.
        let row = forge::parse_gitlab_env("qa", r#"[{"status":"success","sha":"x"}]"#).unwrap();
        assert!(!arrives(&mut shared, &[row], &whole(&[])), "a list since dropped");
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
                at,
                |repo| if repo.path == "acme/app" { read } else { &[] },
                |_| answer(Some(true)),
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

    /// What a call whose words hold the first answers: the second, or a
    /// failure. The first rule that fits wins, and a call none fits fails.
    type Rule<'a> = (&'a str, Option<&'a str>);

    const APP: &str = r#"{"iid":1,"state":"merged","sha":"h1","merge_commit_sha":"m1",
        "target_branch":"main","merged_at":"2026-10-14T17:00:00Z",
        "web_url":"https://HOST/acme/app/-/merge_requests/1"}"#;
    const GH_APP: &str = r#"[{"number":1,"url":"https://github.com/acme/app/pull/1",
        "state":"MERGED","headRefOid":"h1","headRefName":"b","baseRefName":"main",
        "mergeCommit":{"oid":"m1"},"mergedAt":"2026-10-14T17:00:00Z"}]"#;
    const PASSED: Rule = ("/pipelines?", Some(r#"[{"id":9,"status":"success","ref":"main"}]"#));
    const GH_PASSED: Rule = (
        "/check-runs",
        Some(r#"{"check_runs":[{"name":"b","status":"completed","conclusion":"success"}]}"#),
    );
    const GH_STATUS: Rule = ("/status", Some(r#"{"state":"pending","statuses":[]}"#));

    fn on(host: &str) -> String {
        APP.replace("HOST", host)
    }

    /// Whole passes over a stand-in CLI, each told what the last one held.
    #[cfg(unix)]
    struct Bed {
        dir: tempfile::TempDir,
        repos: Vec<RepoQuery>,
        envs: Vec<String>,
        held: Vec<Pr>,
        state: State,
    }

    #[cfg(unix)]
    impl Bed {
        fn new(forge: Forge, hosts: &[&str], envs: &[&str], held: Vec<Pr>) -> Bed {
            let dir = tempfile::tempdir().unwrap();
            let repo = |host: &&str| RepoQuery {
                remote: forge::Remote { host: host.to_string(), path: "acme/app".into() },
                cli: Cli { forge, bin: dir.path().join("cli") },
                viewer: Some("me".into()),
                dir: dir.path().to_path_buf(),
            };
            Bed {
                repos: hosts.iter().map(repo).collect(),
                envs: envs.iter().map(|e| e.to_string()).collect(),
                state: State::default(),
                held,
                dir,
            }
        }

        fn gitlab(envs: &[&str]) -> Bed {
            let held = forge::parse_glab("acme/app", &format!("[{}]", on("gitlab.com")));
            Bed::new(Forge::GitLab, &["gitlab.com"], envs, held)
        }

        fn github(envs: &[&str]) -> Bed {
            let held = forge::parse_gh("acme/app", GH_APP);
            Bed::new(Forge::GitHub, &["github.com"], envs, held)
        }

        /// The ticket's set after a pass at `now`, and the calls it made.
        fn pass(&mut self, now: u64, rules: &[Rule]) -> (Vec<Pr>, Vec<String>) {
            let (mut sets, calls) = self.pass_of(now, &[self.held.clone()], rules);
            self.held = sets.remove(0);
            (self.held.clone(), calls)
        }

        /// The same over a ticket for each of `held`, read in that order.
        fn pass_of(
            &mut self,
            now: u64,
            held: &[Vec<Pr>],
            rules: &[Rule],
        ) -> (Vec<Vec<Pr>>, Vec<String>) {
            use std::os::unix::fs::PermissionsExt;
            let at = |f: String| self.dir.path().join(f).display().to_string();
            let log = at("log".into());
            let mut script = format!("#!/bin/sh\necho \"$*\" >> '{log}'\ncase \"$*\" in\n");
            for (n, (words, answer)) in rules.iter().enumerate() {
                let body = at(format!("body{n}"));
                std::fs::write(&body, answer.unwrap_or_default()).unwrap();
                let act = if answer.is_some() { format!("cat '{body}'") } else { "exit 1".into() };
                script.push_str(&format!("  *'{words}'*) {act} ;;\n"));
            }
            script.push_str("  *) exit 1 ;;\nesac\n");
            let bin = self.dir.path().join("cli");
            std::fs::write(&bin, script).unwrap();
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::write(&log, "").unwrap();
            let merged = |p: &&Pr| p.pipeline != Pipeline::Unknown;
            let key = |p: &Pr| (p.repo.clone(), p.merge_oid.clone());
            let ticket = |held: &Vec<Pr>| TicketQuery {
                ticket: ulid::Ulid::new(),
                branch: String::new(),
                multi_repo: false,
                legs: Vec::new(),
                created: Vec::new(),
                theirs: Vec::new(),
                repos: self.repos.iter().map(|r| r.remote.clone()).collect(),
                held: held.clone(),
                aside: Vec::new(),
            };
            let tickets: Vec<TicketQuery> = held.iter().map(ticket).collect();
            let order: Vec<ulid::Ulid> = tickets.iter().map(|t| t.ticket).collect();
            let prs = || held.iter().flatten();
            let q = Query {
                repos: self.repos.clone(),
                envs: self.envs.clone(),
                tickets,
                commit_pipelines: prs()
                    .filter(merged)
                    .map(|p| (key(p), (p.pipeline.clone(), p.pipeline_run)))
                    .collect(),
                deployed: prs().map(|p| (key(p), p.deployed.clone())).collect(),
                env_looks: self.state.env_looks.clone(),
                ..Default::default()
            };
            let mut out = sample(prepare(q, now), now);
            self.state.take_looks(std::mem::take(&mut out.env_looks));
            self.state.waits = std::mem::take(&mut out.waits);
            let sets = order.iter().map(|t| out.sets.remove(t).unwrap()).collect();
            let calls = std::fs::read_to_string(&log).unwrap();
            (sets, calls.lines().map(str::to_string).collect())
        }
    }

    /// A read that failed keeps the CLI's words, and a look that proves
    /// nothing says why (T-2053): each by a whole pass, GitLab's and
    /// GitHub's.
    #[cfg(unix)]
    #[test]
    fn a_pass_keeps_why_an_environment_is_unread() {
        let mrs = format!("[{}]", on("gitlab.com"));
        let full = gitlab(&names(0..100));
        let near = gitlab(&envs(&["Staging"]));
        let has = gitlab(&envs(&["staging"]));
        let why = |bed: Bed| bed.state.waits.into_values().flatten().next().map(|w| w.why);
        for (deployments, list, want) in [
            (None, None, "deployments"),
            (Some("[]"), None, "environments"),
            (Some("[]"), Some(full.as_str()), "too many"),
            (Some("[]"), Some(near.as_str()), "near"),
            (Some("[]"), Some(has.as_str()), "nothing"),
            (Some("[]"), Some("[]"), "nothing"),
            (Some(r#"{"message":"404"}"#), None, "not a list"),
        ] {
            let mut bed = Bed::gitlab(&["staging"]);
            bed.pass(
                NOW,
                &[
                    ("/environments?", list),
                    ("/deployments?", deployments),
                    ("merge_requests?", Some(&mrs)),
                    PASSED,
                ],
            );
            let got = why(bed);
            let ok = match want {
                "deployments" => matches!(&got, Some(Why::Deployments(e)) if !e.is_empty()),
                "environments" => matches!(&got, Some(Why::Environments(e)) if !e.is_empty()),
                "too many" => got == Some(Why::TooMany),
                "near" => got == Some(Why::Near("Staging".into())),
                "not a list" => {
                    matches!(&got, Some(Why::Deployments(e)) if e.contains("not a list"))
                }
                _ => got.is_none(),
            };
            assert!(ok, "{want}: {got:?}");
        }
        // GitHub's deployment whose status fails is a read with a failure.
        let mut bed = Bed::github(&["staging"]);
        bed.pass(
            NOW,
            &[
                ("/statuses?", None),
                ("/deployments?", Some(r#"[{"id":7,"environment":"staging","sha":"x"}]"#)),
                ("pr list", Some(GH_APP)),
                GH_PASSED,
                GH_STATUS,
            ],
        );
        let got = why(bed);
        assert!(matches!(got, Some(Why::Deployments(_))), "{got:?}");
    }

    /// What the board would say of `staging` after `bed`'s last pass, the
    /// ticket holding `others` beside the set it read.
    #[cfg(unix)]
    fn said(bed: &Bed, others: &[Pr]) -> Option<String> {
        let set: Vec<Pr> = bed.held.iter().chain(others).cloned().collect();
        let waits: Vec<_> = bed.state.waits.values().flatten().cloned().collect();
        super::super::waits::words(&set, &waits, &[], "staging", true, false)
    }

    /// Git cannot compare two commits where either is not here (T-2053):
    /// the line names the one that is missing, never the deployed one for
    /// the merge's absence.
    #[cfg(unix)]
    #[test]
    fn a_missing_merge_commit_is_not_told_as_the_deployed_one() {
        let git = |dir: &std::path::Path, args: &[&str]| {
            let who = ["-c", "user.name=t", "-c", "user.email=t@localhost"];
            let out = crate::git::git(dir).args(who).args(args).output().unwrap();
            assert!(out.status.success(), "{out:?}");
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        };
        let site = mr("acme/site", 9, &["staging"]);
        let (gone, lost) = ("ab".repeat(20), "cd".repeat(20));
        // What is deployed, the merge commit, and the commit the line names.
        for (deployed_here, merge_here) in [(true, false), (false, true), (false, false)] {
            let mut bed = Bed::gitlab(&["staging"]);
            let dir = bed.dir.path().to_path_buf();
            git(&dir, &["init", "-q"]);
            git(&dir, &["commit", "-q", "--allow-empty", "-m", "one"]);
            let here = git(&dir, &["rev-parse", "HEAD"]);
            let deployed = if deployed_here { &here } else { &gone };
            let merge = if merge_here { &here } else { &lost };
            let mrs = format!("[{}]", on("gitlab.com").replace("\"m1\"", &format!("{merge:?}")));
            bed.held = forge::parse_glab("acme/app", &mrs);
            let row = format!(r#"[{{"id":1,"status":"success","sha":"{deployed}"}}]"#);
            let rules = [("/deployments?", Some(&*row)), ("merge_requests?", Some(&*mrs)), PASSED];
            bed.pass(NOW, &rules);
            let words = said(&bed, std::slice::from_ref(&site)).expect("a reason");
            assert_eq!(words.contains(&deployed[..7]), !deployed_here, "{words}");
            assert_eq!(words.contains(&merge[..7]), deployed_here, "{words}");
            assert!(words.contains("not in the checkout"), "{words}");
        }
    }

    /// An older merge's pipeline is not read again (T-800), so the `running`
    /// it was last read at says nothing: the newest merge of a repository is
    /// the one an arrival waits for (T-2053).
    #[cfg(unix)]
    #[test]
    fn a_superseded_merge_is_never_told_as_running() {
        let newer = on("gitlab.com")
            .replace("\"iid\":1", "\"iid\":2")
            .replace("\"h1\"", "\"h2\"")
            .replace("\"m1\"", "\"m2\"")
            .replace("merge_requests/1", "merge_requests/2")
            .replace("2026-10-14", "2026-10-17");
        let mrs = format!("[{},{newer}]", on("gitlab.com"));
        let site = mr("acme/site", 9, &["staging"]);
        let mut bed = Bed::gitlab(&["staging"]);
        bed.held = forge::parse_glab("acme/app", &mrs);
        for p in &mut bed.held {
            p.pipeline =
                if p.number == 1 { Pipeline::Running(String::new()) } else { Pipeline::Unknown };
        }
        let has = gitlab(&envs(&["staging"]));
        let rules = |sha2: Rule<'static>| {
            [
                ("/environments?", Some(has.as_str())),
                ("/deployments?", Some("[]")),
                ("merge_requests?", Some(mrs.as_str())),
                sha2,
            ]
        };
        let (set, calls) = bed.pass(NOW, &rules(PASSED));
        let old = set.iter().find(|p| p.number == 1).unwrap();
        assert!(matches!(old.pipeline, Pipeline::Running(_)), "its cached word stands");
        assert!(!calls.iter().any(|c| c.contains("sha=m1")), "never asked again: {calls:?}");
        assert_eq!(said(&bed, std::slice::from_ref(&site)), None);
        // The newest one's own is still said.
        bed.held.iter_mut().find(|p| p.number == 2).unwrap().pipeline = Pipeline::Unknown;
        let running = ("/pipelines?", Some(r#"[{"id":9,"status":"running","ref":"main"}]"#));
        bed.pass(NOW, &rules(running));
        assert_eq!(said(&bed, &[site]).as_deref(), Some("app !2 pipeline running"));
    }

    /// The latest deployment's statuses, answered by something that is no
    /// list of them (`gh` exiting 0), end the walk: an older deployment's
    /// success is not what runs there, and the ticket has not arrived
    /// (T-2053).
    #[cfg(unix)]
    #[test]
    fn an_unreadable_latest_status_is_no_older_deployments_success() {
        let mut site = mr("acme/site", 9, &["staging"]);
        site.url = "https://github.com/acme/site/pull/9".into();
        for body in [r#"{"message":"Server Error"}"#, "<html>", r#"[{"message":"x"}]"#] {
            let mut bed = Bed::github(&["staging"]);
            let rows = r#"[{"id":8,"environment":"staging","sha":"m2"},
                {"id":7,"environment":"staging","sha":"m1"}]"#;
            let (set, calls) = bed.pass(
                NOW,
                &[
                    ("/deployments/8/statuses?", Some(body)),
                    ("/deployments/7/statuses?", Some(r#"[{"state":"success"}]"#)),
                    ("/deployments?", Some(rows)),
                    ("pr list", Some(GH_APP)),
                    GH_PASSED,
                    GH_STATUS,
                ],
            );
            assert!(set[0].deployed.is_empty(), "{body}: {:?}", set[0].deployed);
            assert!(!calls.iter().any(|c| c.contains("/deployments/7/")), "{calls:?}");
            assert_eq!(
                said(&bed, std::slice::from_ref(&site)).as_deref(),
                Some("app deployments could not be read (the answer is not a list)"),
            );
        }
    }

    /// How many of `calls` asked for an environment list.
    fn lists(calls: &[String]) -> usize {
        calls.iter().filter(|c| c.contains("/environments?")).count()
    }

    /// GitLab's `search` matches the start of a name alone, so a name deep
    /// in folders on a later page is found by reading that page.
    #[cfg(unix)]
    #[test]
    fn a_gitlab_name_deep_in_folders_on_a_later_page_refutes_the_absence() {
        let mrs = format!("[{}]", on("gitlab.com"));
        let full = gitlab(&names(0..100));
        let deep = gitlab(&envs(&["a/b/Staging"]));
        let (set, calls) = Bed::gitlab(&["staging"]).pass(
            NOW,
            &[
                ("search=", Some("[]")),
                ("/environments?per_page=100&page=2", Some(&deep)),
                ("/environments?", Some(&full)),
                ("/deployments?", Some("[]")),
                ("merge_requests?", Some(&mrs)),
                PASSED,
            ],
        );
        assert_eq!(set[0].pipeline, Pipeline::Passed, "{calls:?}");
        assert!(set[0].lacks.is_empty(), "{calls:?}");
        assert_eq!(lists(&calls), 2);

        // Past five pages it holds, having asked five in all.
        let (set, calls) = Bed::gitlab(&["staging"]).pass(
            NOW,
            &[
                ("/environments?", Some(&full)),
                ("/deployments?", Some("[]")),
                ("merge_requests?", Some(&mrs)),
                PASSED,
            ],
        );
        assert!(set[0].lacks.is_empty());
        assert_eq!(lists(&calls), PAGES, "{calls:?}");
    }

    /// The proof is of a settled merge: a manual job someone starts, or a
    /// merge time the forge no longer gives, takes back what was proven.
    #[cfg(unix)]
    #[test]
    fn a_proof_does_not_outlive_the_settled_merge_it_stood_on() {
        let mrs = format!("[{}]", on("gitlab.com"));
        let undated = mrs.replace("merged_at", "was_merged_at");
        let waiting = r#"[{"id":9,"status":"manual","ref":"main"}]"#;
        let running = r#"[{"id":9,"status":"running","ref":"main"}]"#;
        for (why, mrs2, pipelines, deployments) in [
            ("the job runs", &mrs, running, Some("[]")),
            ("the job runs and the read fails", &mrs, running, None),
            ("no merge time", &undated, waiting, Some("[]")),
        ] {
            let mut bed = Bed::gitlab(&["staging"]);
            let mut pass = |now: u64, mrs: &str, pipelines: &str, deployments: Option<&str>| {
                bed.pass(
                    now,
                    &[
                        ("/jobs?", Some("[]")),
                        ("/pipelines?", Some(pipelines)),
                        ("/environments?", Some("[]")),
                        ("/deployments?", deployments),
                        ("merge_requests?", Some(mrs)),
                    ],
                )
                .0
            };
            assert_eq!(pass(NOW, &mrs, waiting, Some("[]"))[0].lacks, ["staging"], "{why}");
            assert_eq!(pass(NOW + MIN, &mrs, waiting, None)[0].lacks, ["staging"], "{why}");
            let set = pass(NOW + 2 * MIN, mrs2, pipelines, deployments);
            assert!(set[0].lacks.is_empty(), "{why}: {:?}", set[0]);
        }
    }

    /// A GitHub deployment whose status cannot be read is a deployment all
    /// the same: it takes back the proof, and moves no `deployed`.
    #[cfg(unix)]
    #[test]
    fn a_github_deployment_with_an_unread_status_is_no_empty_list() {
        let mut bed = Bed::github(&["staging"]);
        let mut pass = |now: u64, deployments: Option<&str>| {
            bed.pass(
                now,
                &[
                    ("/statuses?", None),
                    ("/deployments?", deployments),
                    ("/environments?", Some(r#"{"total_count":0,"environments":[]}"#)),
                    ("pr list", Some(GH_APP)),
                    GH_PASSED,
                    GH_STATUS,
                ],
            )
            .0
        };
        assert_eq!(pass(NOW, Some("[]"))[0].lacks, ["staging"]);
        assert_eq!(pass(NOW + MIN, None)[0].lacks, ["staging"], "a failed list says nothing");
        let row = r#"[{"id":7,"environment":"staging","sha":"x"}]"#;
        let set = pass(NOW + 2 * MIN, Some(row));
        assert!(set[0].lacks.is_empty(), "{:?}", set[0]);
        assert!(set[0].deployed.is_empty());
    }

    /// A deployment there shows the list the absence was read from is out
    /// of date, so an empty answer after it asks for the list again.
    #[cfg(unix)]
    #[test]
    fn a_deployment_makes_the_next_proof_read_the_list_again() {
        let mrs = format!("[{}]", on("gitlab.com"));
        let mut bed = Bed::gitlab(&["staging"]);
        let mut pass = |now: u64, deployments: &str, environments: Option<&str>| {
            let (set, calls) = bed.pass(
                now,
                &[
                    ("/environments?", environments),
                    ("/deployments?", Some(deployments)),
                    ("merge_requests?", Some(&mrs)),
                    PASSED,
                ],
            );
            (set[0].lacks.clone(), lists(&calls))
        };
        let proven = (envs(&["staging"]), 1);
        assert_eq!(pass(NOW, "[]", Some("[]")), proven);
        let row = r#"[{"status":"success","sha":"x"}]"#;
        assert_eq!(pass(NOW + MIN, row, Some("[]")), (vec![], 0));
        assert_eq!(pass(NOW + 2 * MIN, "[]", None), (vec![], 1), "the list is asked, and fails");
        assert_eq!(pass(NOW + 3 * MIN, "[]", Some("[]")), (vec![], 0), "once in five minutes");
        assert_eq!(pass(NOW + 7 * MIN, "[]", Some("[]")), proven);
    }

    /// Two hosts serving one path: each answers for its own alone.
    #[cfg(unix)]
    #[test]
    fn a_public_hosts_list_excuses_no_pr_of_an_internal_host() {
        let (public, internal) = ("public.example.com", "internal.example.com");
        let inside = format!("[{}]", on(internal));
        let outside = format!("[{}]", on(public).replace("/1\"", "/2\"").replace(":1,", ":2,"));
        let outside = outside.replace("m1", "m2");
        let held: Vec<Pr> = [&inside, &outside]
            .iter()
            .flat_map(|list| forge::parse_glab("acme/app", list))
            .collect();
        let named = gitlab(&envs(&["staging"]));
        let rules = [
            ("internal.example.com projects/acme%2Fapp/environments?", Some(named.as_str())),
            ("/environments?", Some("[]")),
            ("/deployments?", Some("[]")),
            ("internal.example.com projects/acme%2Fapp/merge_requests?", Some(&inside)),
            ("merge_requests?", Some(&outside)),
            PASSED,
        ];
        for hosts in [[public, internal], [internal, public]] {
            let mut bed = Bed::new(Forge::GitLab, &hosts, &["staging"], held.clone());
            for now in [NOW, NOW + MIN] {
                let (set, calls) = bed.pass(now, &rules);
                assert_eq!(set.len(), 2);
                let lacks = |n: u64| set.iter().find(|p| p.number == n).unwrap().lacks.len();
                assert_eq!((lacks(1), lacks(2)), (0, 1), "{hosts:?} {calls:?}");
                let own = format!("{internal} projects/acme%2Fapp/pipelines?sha=m1");
                assert!(now > NOW || calls.iter().any(|c| c.contains(&own)), "{calls:?}");
            }
        }
        // With the internal host's reader gone, the public one stands in
        // for nothing.
        let held = held[..1].to_vec();
        let mut bed = Bed::new(Forge::GitLab, &[public], &["staging"], held.clone());
        bed.held[0].pipeline = Pipeline::Passed;
        let rules: Vec<Rule> = rules.iter().filter(|r| !r.0.contains("merge")).copied().collect();
        let full: Vec<String> = (100..200)
            .map(|n| {
                on(public).replace("/1\"", &format!("/{n}\"")).replace(":1,", &format!(":{n},"))
            })
            .collect();
        let full = format!("[{}]", full.join(","));
        let rules = [&[("merge_requests?", Some(full.as_str()))][..], &rules].concat();
        let (set, calls) = bed.pass(NOW, &rules);
        assert_eq!(set.len(), 1, "a full list cut it, and it keeps its reading");
        assert!(set[0].lacks.is_empty(), "{calls:?}");
    }

    /// The list is the repository's, whichever environment asked for it.
    #[cfg(unix)]
    #[test]
    fn two_environments_share_one_reading_of_the_list() {
        let mut bed = Bed::github(&["staging", "production"]);
        let mut pass = |now: u64, production: Option<&str>| {
            let (set, calls) = bed.pass(
                now,
                &[
                    ("environment=production", production),
                    ("/deployments?", Some("[]")),
                    ("/environments?", Some(r#"{"total_count":0,"environments":[]}"#)),
                    ("pr list", Some(GH_APP)),
                    GH_PASSED,
                    GH_STATUS,
                ],
            );
            (set[0].lacks.clone(), lists(&calls))
        };
        assert_eq!(pass(NOW, None), (envs(&["staging"]), 1));
        let both = envs(&["staging", "production"]);
        assert_eq!(pass(NOW + MIN, Some("[]")), (both.clone(), 0));
        assert_eq!(pass(NOW + 5 * MIN, Some("[]")), (both, 1));
    }

    /// Two tickets over one repository: the later merge has the list read
    /// again, and what it says is the older ticket's too, whichever of the
    /// two the pass reads first.
    #[cfg(unix)]
    #[test]
    fn a_list_one_ticket_read_takes_back_every_tickets_proof() {
        let older = on("gitlab.com");
        let newer = older.replace("/1\"", "/2\"").replace(":1,", ":2,").replace("m1", "m2");
        let newer = newer.replace("T17", "T18");
        let mrs = format!("[{older},{newer}]");
        let set = |mr: &str| forge::parse_glab("acme/app", &format!("[{mr}]"));
        let rest = [("/deployments?", Some("[]")), ("merge_requests?", Some(mrs.as_str())), PASSED];
        let proven = || {
            let mut bed = Bed::gitlab(&["staging", "qa"]);
            let rules = [&[("/environments?", Some("[]"))][..], &rest].concat();
            let (sets, _) = bed.pass_of(NOW, &[set(&older)], &rules);
            assert_eq!(sets[0][0].lacks, ["staging", "qa"]);
            (bed, sets[0].clone())
        };
        let staging = gitlab(&envs(&["staging"]));
        let named = [("/environments?", Some(staging.as_str()))];
        let full: Vec<(String, String)> = (0..PAGES)
            .map(|n| (format!("&page={}", n + 1), gitlab(&names(n * 100..n * 100 + 100))))
            .collect();
        let full: Vec<Rule> = full.iter().map(|(u, b)| (u.as_str(), Some(b.as_str()))).collect();
        for older_first in [true, false] {
            let order = |held: &[Pr]| {
                let mut sets = vec![held.to_vec(), set(&newer)];
                if !older_first {
                    sets.reverse();
                }
                sets
            };
            let lacks = |sets: &[Vec<Pr>]| {
                sets.iter().flatten().find(|p| p.number == 1).unwrap().lacks.clone()
            };
            for (why, list, asked, left) in
                [("named", &named[..], 1, &["qa"][..]), ("past the cap", &full, PAGES, &[])]
            {
                let (mut bed, held) = proven();
                let rules = [list, &rest].concat();
                let (sets, calls) = bed.pass_of(NOW + MIN, &order(&held), &rules);
                assert_eq!(lists(&calls), asked, "{why}: {calls:?}");
                assert_eq!(lacks(&sets), left, "{why}, older first: {older_first}");
            }

            // The newer ticket's own pass read the list, and a deployment
            // to an environment it did not name puts it out of date on the
            // pass both are in, where staging's deployments read fails.
            let (mut bed, held) = proven();
            bed.pass_of(NOW + MIN, &[set(&newer)], &[&named[..], &rest].concat());
            let row = r#"[{"status":"success","sha":"x"}]"#;
            let reads = [("environment=staging", None), ("environment=qa", Some(row))];
            let (sets, calls) =
                bed.pass_of(NOW + 2 * MIN, &order(&held), &[&reads[..], &rest].concat());
            assert_eq!(lists(&calls), 0, "{calls:?}");
            assert!(lacks(&sets).is_empty(), "since dropped, older first: {older_first}");
        }
    }
}
