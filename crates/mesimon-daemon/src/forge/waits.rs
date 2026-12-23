//! Why a deploy arrival waits (T-2053): what a pass found of each merged PR
//! that has not reached an environment a column waits for, and the words the
//! ticket page and `get_ticket` say of it, on the line a refused move uses.
//!
//! A pass keeps its findings per ticket (`State::waits`), so the words are
//! read off memory and never fork or call. They are said only where they
//! answer a question: one PR of the ticket is already in the environment and
//! another is not, or no repository of the ticket has it. A PR merely not
//! deployed there yet is no reason, so a card parked in STAGING says nothing
//! of PRODUCTION.

use std::collections::HashMap;

use mesimon_core::forge::{self, EnvRead, Pipeline, Pr, PrState, Remote};

use super::lacks::EnvLook;
use super::{arrived, CarriedKey};

/// What a repository's wanted environments run, as one pass read them, and
/// the ones that could not be read, each with the CLI's words.
#[derive(Debug, Clone, Default)]
pub(super) struct EnvReads {
    pub reads: Vec<EnvRead>,
    pub failed: Vec<(String, String)>,
}

/// Why a merged PR is not known to be in an environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    /// The environment's deployments could not be read.
    Deployments(String),
    /// The repository's own list of environments could not be read.
    Environments(String),
    /// That list goes on past what a look reads.
    TooMany,
    /// The repository calls an environment nearly the same.
    Near(String),
    /// The merge commit's pipeline runs.
    Running,
    /// The merge commit's pipeline has not been read.
    Unread,
    /// The commit deployed there is not in the checkout, so git cannot say
    /// whether it carries the merge.
    Missing(String),
    /// The deployed commit is in the checkout and this merge commit is not.
    MergeMissing(String),
    /// Git did not say whether the commit deployed there carries the merge,
    /// and neither is known to be missing.
    Unsure(String),
}

/// One merged PR's reason for one environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wait {
    /// The host the PR was read from: two can serve one path.
    pub host: String,
    /// The host its own URL names, which a forge may spell another way.
    /// With the path and number, which PR this is (`Wait::of`).
    pub pr_host: Option<String>,
    pub repo: String,
    pub number: u64,
    pub env: String,
    pub why: Why,
}

impl Wait {
    /// Whether this is `p`'s: another host's PR of the same path and number
    /// is another PR.
    fn of(&self, p: &Pr) -> bool {
        self.number == p.number && self.repo == p.repo && self.pr_host == url_host(p)
    }
}

fn url_host(p: &Pr) -> Option<String> {
    forge::repo_of_url(&p.url).map(|r| r.host)
}

/// What this pass found of `set`: a reason per merged PR and environment it
/// has not reached, where there is one. A PR whose repository was not read
/// has none here, and keeps what the last pass said (`absorb`). `here` asks
/// git whether a commit is in the PR's checkout, `None` where it cannot say.
pub(super) fn read<'a>(
    set: &[Pr],
    envs: &[String],
    carried: &HashMap<CarriedKey, bool>,
    looks: &HashMap<Remote, EnvLook>,
    home: impl Fn(&Pr) -> Option<Remote>,
    reads: impl Fn(&Remote) -> Option<&'a EnvReads>,
    here: impl Fn(&Pr, &str) -> Option<bool>,
) -> Vec<Wait> {
    let newest = forge::current_merges(set);
    let mut out = Vec::new();
    for p in set.iter().filter(|p| p.state == PrState::Merged && !p.merge_oid.is_empty()) {
        let Some(repo) = home(p) else { continue };
        let Some(reads) = reads(&repo) else { continue };
        let newest = newest.iter().any(|n| std::ptr::eq(*n, p));
        for env in envs.iter().filter(|e| !p.deployed.contains(e) && !p.lacks.contains(e)) {
            let why = why(p, newest, env, reads, carried, looks.get(&repo), &here);
            out.extend(why.map(|why| Wait {
                host: repo.host.clone(),
                pr_host: url_host(p),
                repo: p.repo.clone(),
                number: p.number,
                env: env.clone(),
                why,
            }));
        }
    }
    out
}

fn why(
    p: &Pr,
    newest: bool,
    env: &str,
    reads: &EnvReads,
    carried: &HashMap<CarriedKey, bool>,
    look: Option<&EnvLook>,
    here: &impl Fn(&Pr, &str) -> Option<bool>,
) -> Option<Why> {
    if let Some((_, error)) = reads.failed.iter().find(|(e, _)| e == env) {
        return Some(Why::Deployments(error.clone()));
    }
    let read = reads.reads.iter().find(|r| r.env == env)?;
    // The newest merge's alone, or the newest's that counts beside one set
    // aside (T-2055), as the proof's settlement (`merge_settled`):
    // an older one's goes unread on purpose (`merged_reads`), so its word is
    // whatever it was last read at.
    match p.pipeline {
        Pipeline::Running(_) if newest => return Some(Why::Running),
        Pipeline::Unknown if newest => return Some(Why::Unread),
        _ => {}
    }
    if read.empty {
        return look.and_then(|l| l.trouble(env));
    }
    let key = (p.repo.clone(), p.merge_oid.clone(), read.latest.clone());
    if read.latest.is_empty() || carried.contains_key(&key) {
        return None;
    }
    // Git could not compare the two: whichever is not here is why.
    Some(if here(p, &read.latest) == Some(false) {
        Why::Missing(read.latest.clone())
    } else if here(p, &p.merge_oid) == Some(false) {
        Why::MergeMissing(p.merge_oid.clone())
    } else {
        Why::Unsure(read.latest.clone())
    })
}

/// A pass's findings laid over the last's: the ones it made, and the last's
/// for a PR still in `set` whose repository did not answer it. `answered`
/// is asked by the repository's `host/path` (`Remote::key`).
pub fn absorb(
    old: &[Wait],
    new: Vec<Wait>,
    set: &[Pr],
    answered: impl Fn(&str) -> bool,
) -> Vec<Wait> {
    let answered = |w: &Wait| answered(&format!("{}/{}", w.host, w.repo));
    let mut out: Vec<Wait> = new.into_iter().filter(|w| answered(w)).collect();
    let stands = |w: &&Wait| !answered(w) && set.iter().any(|p| w.of(p));
    out.extend(old.iter().filter(stands).cloned());
    out
}

/// Whether a wait on the way to `env` is said at all: a merged PR of the
/// ticket is there already, or no repository has it. `next`: `env` is the
/// first the ticket has yet to reach, the only one whose absence everywhere
/// is said, or a ticket on its way to staging would read that nobody has
/// production.
pub fn speaks(set: &[Pr], env: &str, next: bool) -> bool {
    let mut merged = set.iter().filter(|p| p.state == PrState::Merged).peekable();
    let has = |of: &[String]| of.iter().any(|e| e == env);
    merged.clone().any(|p| has(&p.deployed))
        || next && merged.peek().is_some() && merged.all(|p| has(&p.lacks))
}

/// Why `set` has not arrived in `env`, in words with no column, or `None`
/// where there is nothing to say (`speaks`). `errors` are the repositories
/// whose own list call failed, by `Remote::key`, `fetches` whether the board
/// fetches on its own.
pub fn words(
    set: &[Pr],
    waits: &[Wait],
    errors: &[(String, String)],
    env: &str,
    next: bool,
    fetches: bool,
) -> Option<String> {
    if set.iter().any(|p| p.state.is_open()) || arrived(set, env) || !speaks(set, env, next) {
        return None;
    }
    let merged: Vec<&Pr> = set.iter().filter(|p| p.state == PrState::Merged).collect();
    let there = |p: &Pr| p.deployed.iter().any(|e| e == env);
    let lacks = |p: &Pr| p.lacks.iter().any(|e| e == env);
    let named = forge::job_word(env);
    if merged.iter().all(|p| lacks(p)) {
        return Some(format!("no repository has {named}"));
    }
    merged.iter().filter(|p| !there(p) && !lacks(p)).find_map(|p| {
        let repo = repo_word(set, &p.repo);
        let wait = waits.iter().find(|w| w.of(p) && w.env == env);
        // A repository that did not answer at all: nothing newer is known.
        // Its host is the one it was read from, else its URL's; one nothing
        // names is told no failure, which may be another host's.
        let host = wait.map(|w| w.host.clone()).or_else(|| url_host(p));
        let key = host.map(|host| format!("{host}/{}", p.repo));
        let down = key.and_then(|key| errors.iter().find(|(k, _)| k.eq_ignore_ascii_case(&key)));
        if let Some((_, error)) = down {
            return Some(format!("{repo} could not be read{}", because(error)));
        }
        let off = if fetches { "" } else { " (fetch is off)" };
        Some(match &wait?.why {
            Why::Deployments(e) => {
                format!("{repo} deployments could not be read{}", because(e))
            }
            Why::Environments(e) => {
                format!("{repo} environments could not be read{}", because(e))
            }
            Why::TooMany => format!("{repo} has too many environments to check (500 or more)"),
            Why::Near(name) => format!("{repo} has {}, not {named}", forge::job_word(name)),
            Why::Running => format!("{repo} {} pipeline running", p.label()),
            Why::Unread => format!("{repo} {} pipeline not read", p.label()),
            Why::Missing(oid) => {
                format!("{repo} deployed commit {} is not in the checkout{off}", short(oid))
            }
            Why::MergeMissing(oid) => {
                let (pr, oid) = (p.label(), short(oid));
                format!("{repo} {pr} merge commit {oid} is not in the checkout{off}")
            }
            Why::Unsure(oid) => {
                format!("{repo} {} not compared with deployed commit {}", p.label(), short(oid))
            }
        })
    })
}

fn short(oid: &str) -> String {
    oid.chars().filter(char::is_ascii_hexdigit).take(7).collect()
}

/// ` (HTTP 403)`, on one line and capped as a forge's name is, or nothing
/// where the CLI said nothing.
fn because(error: &str) -> String {
    if super::rate_limited(error) {
        return " (rate limited by the forge)".into();
    }
    match forge::job_word(error) {
        e if e.is_empty() => String::new(),
        e => format!(" ({e})"),
    }
}

/// A repository by its own name, `app-v2`, or by its whole path where
/// another of the set has the same one.
fn repo_word(set: &[Pr], repo: &str) -> String {
    let leaf = |r: &str| r.rsplit('/').next().unwrap_or(r).to_ascii_lowercase();
    let shared = set.iter().any(|p| p.repo != repo && leaf(&p.repo) == leaf(repo));
    let word = if shared { repo } else { repo.rsplit('/').next().unwrap_or(repo) };
    forge::job_word(word)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mr(repo: &str, number: u64, deployed: &[&str]) -> Pr {
        let json = format!(
            r#"[{{"iid":{number},"state":"merged","sha":"h{number}","merge_commit_sha":"m{number}",
                "web_url":"https://gitlab.example.com/{repo}/-/merge_requests/{number}"}}]"#
        );
        let mut p = forge::parse_glab(repo, &json).remove(0);
        p.pipeline = Pipeline::Passed;
        p.deployed = deployed.iter().map(|e| e.to_string()).collect();
        p
    }

    fn wait(why: Why) -> Vec<Wait> {
        let (host, repo) = ("gitlab.example.com".to_string(), "lab/app-v2".into());
        let pr_host = Some(host.clone());
        vec![Wait { host, pr_host, repo, number: 45, env: "staging".into(), why }]
    }

    fn set() -> Vec<Pr> {
        vec![mr("lab/app-v2", 45, &[]), mr("lab/backend", 93, &["staging"])]
    }

    #[test]
    fn every_reason_has_its_words() {
        let said = |why| words(&set(), &wait(why), &[], "staging", true, false);
        for (why, want) in [
            (Why::Running, "app-v2 !45 pipeline running"),
            (Why::Unread, "app-v2 !45 pipeline not read"),
            (
                Why::Deployments("HTTP 403".into()),
                "app-v2 deployments could not be read (HTTP 403)",
            ),
            (Why::Deployments(String::new()), "app-v2 deployments could not be read"),
            (
                Why::Environments("glab: 429 Too Many Requests".into()),
                "app-v2 environments could not be read (rate limited by the forge)",
            ),
            (Why::TooMany, "app-v2 has too many environments to check (500 or more)"),
            (Why::Near("Staging".into()), "app-v2 has Staging, not staging"),
            (
                Why::Missing("1a2b3c4d5e".into()),
                "app-v2 deployed commit 1a2b3c4 is not in the checkout (fetch is off)",
            ),
            (
                Why::MergeMissing("1a2b3c4d5e".into()),
                "app-v2 !45 merge commit 1a2b3c4 is not in the checkout (fetch is off)",
            ),
            (
                Why::Unsure("1a2b3c4d5e".into()),
                "app-v2 !45 not compared with deployed commit 1a2b3c4",
            ),
        ] {
            assert_eq!(said(why).as_deref(), Some(want));
        }
        assert_eq!(
            words(&set(), &wait(Why::Missing("1a2b3c4d5e".into())), &[], "staging", true, true)
                .as_deref(),
            Some("app-v2 deployed commit 1a2b3c4 is not in the checkout"),
            "a board that fetches"
        );
        // The forge's words leave the process scrubbed, on one line.
        let raw = said(Why::Deployments("a\u{1b}[31m\nb".into())).unwrap();
        assert!(!raw.contains(['\u{1b}', '\n']), "{raw:?}");
        // The repository's own call failed: its last reasons are old.
        let down = [("gitlab.example.com/lab/app-v2".to_string(), "timeout".to_string())];
        assert_eq!(
            words(&set(), &wait(Why::Running), &down, "staging", true, false).as_deref(),
            Some("app-v2 could not be read (timeout)")
        );
        // Two repositories of one name are told apart.
        let mut two = set();
        two.push(mr("other/app-v2", 3, &["staging"]));
        assert_eq!(
            words(&two, &wait(Why::Running), &[], "staging", true, false).as_deref(),
            Some("lab/app-v2 !45 pipeline running")
        );
    }

    #[test]
    fn nothing_is_said_where_nothing_is_there_yet() {
        let say = |set: &[Pr], next| words(set, &wait(Why::Running), &[], "staging", next, false);
        let none = [mr("lab/app-v2", 45, &[]), mr("lab/backend", 93, &["dev"])];
        assert_eq!(say(&none, true), None, "no PR is on staging");
        assert_eq!(words(&set(), &[], &[], "staging", true, false), None, "not deployed yet");
        let mut open = set();
        open.push(mr("lab/site", 7, &[]));
        open[2].state = PrState::Open;
        assert_eq!(say(&open, true), None, "the open PR says it itself");
        let all = [mr("lab/app-v2", 45, &["staging"]), mr("lab/backend", 93, &["staging"])];
        assert_eq!(say(&all, true), None, "arrived");
        assert_eq!(say(&[], true), None);

        // No repository has it: said of the next environment alone.
        let mut nowhere = none.to_vec();
        for p in &mut nowhere {
            p.lacks = vec!["staging".into()];
        }
        assert_eq!(say(&nowhere, true).as_deref(), Some("no repository has staging"));
        assert_eq!(say(&nowhere, false), None);
        nowhere.pop();
        nowhere.push(mr("lab/backend", 93, &[]));
        assert_eq!(say(&nowhere, true), None, "one may yet deploy there");
    }

    /// Which reason a pass finds, the nearest first.
    #[test]
    fn a_pass_finds_the_reason_nearest_the_merge() {
        let app = mr("lab/app-v2", 45, &[]);
        let row = r#"[{"id":1,"status":"success","sha":"d1"}]"#;
        let found = |p: &Pr, body: Option<&str>, carried: &HashMap<CarriedKey, bool>| {
            let reads = match body {
                Some(b) => EnvReads {
                    reads: vec![forge::parse_gitlab_env("staging", b).unwrap()],
                    failed: Vec::new(),
                },
                None => EnvReads {
                    reads: Vec::new(),
                    failed: vec![("staging".into(), "HTTP 500".into())],
                },
            };
            let home = |p: &Pr| forge::repo_of_url(&p.url);
            let envs = ["staging".to_string()];
            let set = [p.clone()];
            let here = |_: &Pr, oid: &str| (oid != "d2").then_some(false);
            let mut w = read(&set, &envs, carried, &HashMap::new(), home, |_| Some(&reads), here);
            w.pop().map(|w| w.why)
        };
        let none = HashMap::new();
        let mut running = app.clone();
        running.pipeline = Pipeline::Running(String::new());
        assert_eq!(found(&running, None, &none), Some(Why::Deployments("HTTP 500".into())));
        assert_eq!(found(&running, Some("[]"), &none), Some(Why::Running));
        let mut unread = app.clone();
        unread.pipeline = Pipeline::Unknown;
        assert_eq!(found(&unread, Some(row), &none), Some(Why::Unread));
        assert_eq!(found(&app, Some(row), &none), Some(Why::Missing("d1".into())));
        let known = HashMap::from([(("lab/app-v2".into(), "m45".into(), "d1".into()), false)]);
        assert_eq!(found(&app, Some(row), &known), None, "git says it is not there yet");
        assert_eq!(found(&app, Some("[]"), &none), None, "no look yet");
    }

    /// An older merge of one repository has no pipeline read, on purpose.
    #[test]
    fn an_older_merge_is_not_told_its_pipeline_is_unread() {
        let mut set = [mr("lab/app-v2", 46, &[]), mr("lab/app-v2", 45, &[])];
        for p in &mut set {
            p.pipeline = Pipeline::Unknown;
            p.merged_ms = p.number;
        }
        let reads = EnvReads {
            reads: vec![forge::parse_gitlab_env("staging", "[]").unwrap()],
            failed: Vec::new(),
        };
        let home = |p: &Pr| forge::repo_of_url(&p.url);
        let envs = ["staging".to_string()];
        let w = read(
            &set,
            &envs,
            &HashMap::new(),
            &HashMap::new(),
            home,
            |_| Some(&reads),
            |_, _| None,
        );
        assert_eq!(w.iter().map(|w| w.number).collect::<Vec<_>>(), [46], "{w:?}");
    }

    /// Two hosts can serve one path: a call that failed on one says nothing
    /// of the other's repository, read clean on this same pass.
    #[test]
    fn a_failure_on_another_host_is_not_this_repositorys() {
        let other = [("other.example.com/lab/app-v2".to_string(), "HTTP 403".to_string())];
        let say = |waits: &[Wait], errors: &[(String, String)]| {
            words(&set(), waits, errors, "staging", true, false)
        };
        assert_eq!(say(&[], &other), None);
        assert_eq!(
            say(&wait(Why::Running), &other).as_deref(),
            Some("app-v2 !45 pipeline running")
        );
        let ours = [("gitlab.example.com/lab/app-v2".to_string(), "HTTP 403".to_string())];
        assert_eq!(say(&[], &ours).as_deref(), Some("app-v2 could not be read (HTTP 403)"));
    }

    #[test]
    fn a_repository_that_did_not_answer_keeps_its_last_reason() {
        let old = wait(Why::Running);
        assert_eq!(absorb(&old, Vec::new(), &set(), |_| false), old);
        assert!(absorb(&old, Vec::new(), &set(), |_| true).is_empty(), "read again, no reason");
        assert!(absorb(&old, Vec::new(), &set()[1..], |_| false).is_empty(), "no longer its PR");
        assert_eq!(absorb(&old, wait(Why::Unread), &set(), |_| true), wait(Why::Unread));
        // Another host of the same path answering is not this one answering.
        let other = |key: &str| key == "other.example.com/lab/app-v2";
        assert_eq!(absorb(&old, Vec::new(), &set(), other), old);
    }

    /// A Summary's `B/acme/app#1` replaced by `A/acme/app#1`: one path and
    /// number, another PR. B's last reason, and its failed call, are not A's.
    #[test]
    fn a_pr_replaced_by_another_hosts_takes_none_of_its_reasons() {
        let (a, b) = ("a.example.com", "b.example.com");
        let set = |host: &str, pipeline| {
            let mut app = mr("acme/app", 1, &[]);
            app.url = app.url.replace("gitlab.example.com", host);
            app.pipeline = pipeline;
            [app, mr("acme/site", 9, &["staging"])]
        };
        let reads = EnvReads {
            reads: vec![forge::parse_gitlab_env("staging", "[]").unwrap()],
            failed: Vec::new(),
        };
        let (envs, none, looks) = (["staging".to_string()], HashMap::new(), HashMap::new());
        // One pass in which `up` alone answered, a PR read through `via`,
        // else through its URL's host.
        let pass = |had: &[Wait], set: &[Pr], up: &str, via: Option<&str>| {
            let home = |p: &Pr| {
                let mut repo = forge::repo_of_url(&p.url)?;
                repo.host = via.map_or(repo.host, str::to_string);
                Some(repo)
            };
            let read_of = |r: &Remote| (r.host == up).then_some(&reads);
            let found = read(set, &envs, &none, &looks, home, read_of, |_, _| None);
            absorb(had, found, set, |key| key == format!("{up}/acme/app"))
        };
        let say = |set: &[Pr], waits: &[Wait], errors: &[(String, String)]| {
            words(set, waits, errors, "staging", true, false)
        };
        let down = |host: &str| [(format!("{host}/acme/app"), "HTTP 403".to_string())];
        let running = Some("app !1 pipeline running".to_string());

        let old = set(b, Pipeline::Running(String::new()));
        let first = pass(&[], &old, b, None);
        let new = set(a, Pipeline::Passed);
        let second = pass(&first, &new, a, None);
        let third = pass(&second, &new, a, None);
        assert_eq!(
            [say(&old, &first, &[]), say(&new, &second, &down(b)), say(&new, &third, &[])],
            [running.clone(), None, None],
        );
        assert!(second.is_empty(), "not kept: {second:?}");
        assert_eq!(say(&new, &first, &down(b)), None, "nor looked up");

        // One forge under two names is one PR: read through its remote's
        // host, it keeps its reason and is told that host's failure.
        let ssh = "ssh.example.com";
        let first = pass(&[], &old, ssh, Some(ssh));
        let second = pass(&first, &old, a, Some(ssh));
        assert_eq!(say(&old, &second, &[]), running);
        let failed = Some("app could not be read (HTTP 403)".to_string());
        assert_eq!(say(&old, &second, &down(ssh)), failed);
    }
}
