//! The forge sample (T-739): the daemon's half of `mesimon_core::forge`.
//!
//! On the slow bucket, at most once a minute, a worker thread asks the
//! forge CLI the person already signed in to — `gh` on github.com, `glab`
//! on a GitLab host, found on the captured shell `PATH` — for the pull
//! requests the signed-in account authored in each repository the board's
//! tickets touch: one list call per repository, never one per ticket. The
//! worker then binds each PR to a ticket by a fact (the head a commit a
//! worktree leg wrote, the ticket's own branch, a URL a `pr create` of
//! the ticket's own session printed) and hands the writer thread each
//! ticket's set. Reads only: no `create`, no merge, no comment, no push,
//! and the CLI's own update notifier and prompts are off, so nothing is
//! written anywhere on mesimon's account (promise 1).
//!
//! Every call is fenced as a fetch is (`gitstatus::fetch`): its own
//! session, a deadline, the process group killed on overrun, every prompt
//! door shut. A repository whose call failed is reported, not retried in a
//! loop: that repository waits `BACKOFF` (T-800), the rest are read. A
//! host no CLI reads (its sign-in lost, its account unknown, no CLI on
//! PATH) is asked again on every minute's pass (T-1115): a sign-in the
//! person just fixed is found within the minute, never after the backoff.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mesimon_core::command::Notice;
use mesimon_core::forge::{
    self, CommitRead, Facts, Forge, JobRun, Pipeline, Pr, PrState, Remote, Review,
};
use serde::{Deserialize, Serialize};

use crate::paths::{FileStamp, Paths};

mod lacks;
pub mod waits;
pub use lacks::EnvLook;
use waits::{EnvReads, Wait};

/// How long one CLI call may take before its group is killed.
const CALL_TIMEOUT: Duration = Duration::from_secs(20);
/// A remote-only PR can leave no local trace even after its branch is
/// deleted. Sweep idle workspace repositories at a lower cadence.
pub const DISCOVER_EVERY: Duration = Duration::from_secs(300);
/// `ssh -G`'s deadline (T-838): it runs once per
/// SSH alias, and evaluates `Match exec` blocks of the person's own
/// config, so a slow one must not hold the board for a CLI call's 20 s.
const SSH_TIMEOUT: Duration = Duration::from_secs(3);
/// The cadence between samples with every repository answering.
pub const EVERY: Duration = Duration::from_secs(60);
/// The cadence for a repository holding a PR whose pipeline runs or waits
/// (T-781): a deploy job can take seconds, and a minute's read never sees
/// it run.
pub const BUSY_EVERY: Duration = Duration::from_secs(15);
/// The cadence after a repository failed to answer.
pub const BACKOFF: Duration = Duration::from_secs(300);
/// How long a ticket stays warm after news on its pull request (T-895): a
/// PR that just opened, changed head, got a review or merged is read on
/// `BUSY_EVERY` for this long, so its first pipeline run, a quick review
/// and a quick merge land in seconds. Past it the minute's pass is enough.
pub const WARM_MS: u64 = 3 * 60 * 1000;
/// The floor between two reads of one repository (T-761): a turn's end
/// asks its ticket's repositories at once, at most this often each.
pub const BURST_MS: u64 = 10_000;
/// How long a host's probe (which CLI, signed in or not) is believed.
const PROBE_FOR: Duration = Duration::from_secs(6 * 3600);
/// How many reflog entries a leg offers for binding.
const REFLOG_CAP: &str = "2000";
/// How many PRs one list call brings back. A list that comes back full may
/// have left an older PR out (T-800): a ticket's PR it does not name is
/// read by itself (`unlisted`).
const LIST_LIMIT: usize = 100;
/// The fields one GitHub PR is read with, listed or viewed.
const GH_FIELDS: &str =
    "number,title,url,state,isDraft,headRefName,headRefOid,baseRefName,mergeCommit,\
                         mergeable,reviewDecision,updatedAt,mergedAt,statusCheckRollup";
/// How long a merge commit a newer one superseded is still read (T-771): a
/// day is past any deploy run, and the PR keeps what was read by then.
pub const SUPERSEDED_READ_MS: u64 = 24 * 3600 * 1000;
/// A read that took longer than this says so in `daemon.log` (T-1317): a
/// busy pipeline's 15 s read waits behind it, so a late card is answered by
/// that line.
pub const SLOW_READ: Duration = Duration::from_secs(20);

std::thread_local! {
    /// The CLI calls this thread has made (T-1317): a pass runs on a
    /// worker of its own, so the count from its start to its end is the
    /// pass's.
    static CALLS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// The CLI a host is read through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cli {
    pub forge: Forge,
    pub bin: PathBuf,
}

impl Cli {
    fn name(forge: Forge) -> &'static str {
        match forge {
            Forge::GitHub => "gh",
            Forge::GitLab => "glab",
        }
    }
}

/// A cadence in milliseconds from a test seam, else `default`.
fn seam_ms(var: &str, default: Duration) -> Duration {
    std::env::var(var)
        .ok()
        .and_then(|v| v.parse().ok())
        .map(Duration::from_millis)
        .unwrap_or(default)
}

/// `MESIMON_FORGE_EVERY_MS`: the sample cadence, a test seam.
pub fn every() -> Duration {
    seam_ms("MESIMON_FORGE_EVERY_MS", EVERY)
}

/// `MESIMON_FORGE_BUSY_MS`: the busy cadence, a test seam.
pub fn busy_every() -> Duration {
    seam_ms("MESIMON_FORGE_BUSY_MS", BUSY_EVERY)
}

/// `MESIMON_FORGE_BACKOFF_MS`: the backoff, a test seam.
pub fn backoff() -> Duration {
    seam_ms("MESIMON_FORGE_BACKOFF_MS", BACKOFF)
}

/// The backoff in whole minutes, at least one: the "read again in N min"
/// a person is told.
fn backoff_minutes() -> u64 {
    backoff().as_secs().div_ceil(60).max(1)
}

/// The minute's cadence in whole minutes, at least one: the "asked again
/// in N min" a lost host's line says (T-1115), since a lost host is probed
/// again on every pass.
fn probe_minutes() -> u64 {
    every().as_secs().div_ceil(60).max(1)
}

/// `MESIMON_FORGE_BURST_MS`: the floor between two reads of one repository
/// off the minute, a test seam.
pub fn burst_ms() -> u64 {
    seam_ms("MESIMON_FORGE_BURST_MS", Duration::from_millis(BURST_MS)).as_millis() as u64
}

/// `MESIMON_FORGE_WARM_MS`: the warm window, a test seam.
pub fn warm_ms() -> u64 {
    seam_ms("MESIMON_FORGE_WARM_MS", Duration::from_millis(WARM_MS)).as_millis() as u64
}

/// Whether a CLI's error is the forge's rate limit (T-895): GitHub's
/// primary (`API rate limit exceeded`, HTTP 403) or secondary (`secondary
/// rate limit`, HTTP 429), GitLab's `429 Too Many Requests`. The backoff
/// is the same; the advisory row names the limit rather than the CLI's
/// paragraph.
pub fn rate_limited(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    lower.contains("rate limit")
        || lower.contains("http 429")
        || lower.contains("429 too many")
        || lower.contains("too many requests")
}

/// `gh` or `glab` on the captured shell `PATH`, else the daemon's own.
pub fn find_cli(forge: Forge, captured_path: Option<&str>) -> Option<Cli> {
    let name = Cli::name(forge);
    let on = |var: &str| std::env::split_paths(var).map(|d| d.join(name)).find(|p| p.is_file());
    let bin =
        captured_path.and_then(on).or_else(|| std::env::var("PATH").ok().and_then(|p| on(&p)))?;
    Some(Cli { forge, bin })
}

/// A host's probe as the daemon keeps it: which CLI reads it, if any, and
/// when that was decided.
#[derive(Debug, Clone)]
pub struct HostProbe {
    pub cli: Option<Cli>,
    pub at: Instant,
    /// The signed-in account's username, where the CLI needs it on the
    /// command line (glab's `--author`).
    pub viewer: Option<String>,
    /// Why nothing reads the host, in the advisory row's words with the
    /// fix (`forge::sign_in_trouble`, `forge::missing_trouble`): a CLI that
    /// did not confirm its sign-in (T-798: no network yet, a timeout, a
    /// stale token, never signed in), or no CLI on PATH at all. On a board
    /// that merges through pull requests, the only one that reads a forge,
    /// every such host is trouble (T-810): asked again on every minute's
    /// pass (T-1115: a sign-in the person fixed heals within the minute,
    /// where the backoff left the board lost for five), said on the
    /// advisory row and in `ForgeStatus.trouble`, never "no forge".
    /// A GitLab host signed in whose account did not answer is lost too
    /// (`forge::account_trouble`, T-1067), its `cli` kept: glab lists by
    /// that account, so nothing lists the host (`reader`) while the host
    /// is still one a CLI reads, and what it owes still waits for it.
    pub lost: Option<String>,
}

impl HostProbe {
    /// No CLI was found for the host, and none was lost: nothing reads it.
    /// Since T-810 the probe always says why, so this is a probe from
    /// before one was made.
    pub fn reads_nothing(&self) -> bool {
        self.cli.is_none() && self.lost.is_none()
    }

    /// The CLI a list goes through: none while the host is lost, a GitLab
    /// account unknown included (T-1067), so no list is ever unfiltered.
    pub fn reader(&self) -> Option<&Cli> {
        self.cli.as_ref().filter(|_| self.lost.is_none())
    }

    /// Whether the probe is asked again: a host read by a CLI is believed
    /// for `PROBE_FOR`; a lost one is asked on every pass (`every()`,
    /// T-1115), since the person's fix is a sign-in the board cannot see.
    pub fn stale(&self) -> bool {
        self.at.elapsed() >= if self.lost.is_some() { every() } else { PROBE_FOR }
    }
}

/// One repository to list: where it is and how it is read.
#[derive(Debug, Clone)]
pub struct RepoQuery {
    pub remote: Remote,
    pub cli: Cli,
    pub viewer: Option<String>,
    /// A directory the CLI runs in; any checkout of it.
    pub dir: PathBuf,
}

impl RepoQuery {
    pub fn key(&self) -> String {
        self.remote.key()
    }

    /// One `api` read of `path` on the repository's host.
    fn api(&self, path: &str) -> Result<String, String> {
        run(&self.cli.bin, &["api", "--hostname", &self.remote.host, path], Some(&self.dir))
    }

    /// The repository's path as GitLab's API names a project.
    fn project(&self) -> String {
        query_word(&self.remote.path)
    }
}

/// Which of a pass's repositories a PR is read through (T-2052): its own
/// host's, never another host's that serves the same path.
struct Readers<'a> {
    repos: &'a [RepoQuery],
    /// The repository whose list named each PR this pass, by the PR's URL:
    /// a forge can print its URLs under another host name than its remote's.
    homes: HashMap<String, Remote>,
}

impl<'a> Readers<'a> {
    fn listed(&mut self, r: &RepoQuery, found: &[Pr]) {
        for p in found.iter().filter(|p| !p.url.is_empty()) {
            self.homes.insert(p.url.clone(), r.remote.clone());
        }
    }

    /// The PR's repository: the one whose list named it, else its URL's
    /// host. `None` where its URL names none, as an old file's row may.
    fn home(&self, pr: &Pr) -> Option<Remote> {
        self.homes.get(&pr.url).cloned().or_else(|| {
            let host = forge::repo_of_url(&pr.url)?.host;
            Some(Remote { host, path: pr.repo.clone() })
        })
    }

    fn at(&self, repo: &Remote) -> Option<&'a RepoQuery> {
        self.repos.iter().find(|r| r.remote == *repo)
    }

    /// The reader of a PR. One with no home is read through the only
    /// repository of its path, where there is one alone.
    fn of(&self, pr: &Pr) -> Option<&'a RepoQuery> {
        match self.home(pr) {
            Some(repo) => self.at(&repo),
            None => {
                let mut same = self.repos.iter().filter(|r| r.remote.path == pr.repo);
                same.next().filter(|_| same.next().is_none())
            }
        }
    }
}

/// One leg of a ticket's worktree: the repository it is a checkout of, by
/// the remote's path, and where it stands.
#[derive(Debug, Clone)]
pub struct LegQuery {
    /// Local checkout sharing this leg's remote-tracking refs.
    pub repo: PathBuf,
    pub reflog: ReflogCache,
    pub remote: Remote,
    /// Every path a PR of this repository may name (`State::repo_paths`,
    /// T-800): a commit made here binds a PR opened against the fork's
    /// upstream too.
    pub repo_paths: Vec<String>,
    pub dir: PathBuf,
    /// The commit the leg was cut at: a tip still there is no work of the
    /// ticket's, and no merged head is asked whether it carries it (T-799).
    pub base_oid: String,
}

/// A merged head and a branch tip, by repository path: the key a "does
/// this head carry this tip" answer is kept under (T-799). Both are
/// commits, so the answer never changes.
pub type LandedKey = (String, String, String);

/// One ticket's facts, to bind by.
#[derive(Debug, Clone)]
pub struct TicketQuery {
    pub ticket: ulid::Ulid,
    /// The ticket's own `msmn/` branch; empty for a ticket on the checkout
    /// (T-859), which is asked about for the PRs it named alone.
    pub branch: String,
    /// A multi-repository workspace can have untouched sibling legs.
    pub multi_repo: bool,
    pub legs: Vec<LegQuery>,
    /// The URLs the ticket's `pr create`s printed (T-739), as addresses.
    pub created: Vec<String>,
    /// The other PRs it named, none of them in `created` (T-859, T-875):
    /// the ones its acts were about and the ones its notes' `Summary`
    /// holds. A PR found among these by itself alone is someone else's,
    /// and reads reviewed.
    pub theirs: Vec<String>,
    /// The repositories required for a whole read (T-795). Starts with
    /// named and held PRs and gains the relevant legs in `prepare`.
    pub repos: Vec<Remote>,
    /// The ticket's set as the board holds it: a PR in it a full list did
    /// not name is read by itself (`unlisted`, T-800).
    pub held: Vec<Pr>,
    /// The addresses the person set aside (`Ticket::prs_aside`, T-2055): a
    /// newer merge among them supersedes no reading of one that counts.
    pub aside: Vec<String>,
}

impl TicketQuery {
    /// Every PR the ticket named, each with whether it is someone else's
    /// (`theirs`), the `pr create`s' first. One a list of the account's
    /// own does not name is read by itself.
    pub fn named(&self) -> impl Iterator<Item = (&String, bool)> {
        self.created.iter().map(|u| (u, false)).chain(self.theirs.iter().map(|u| (u, true)))
    }

    /// Whether nothing keeps a held PR on the ticket any more (T-2054): a
    /// reviewed one is there by its address alone, and that has gone (its
    /// `Summary` line removed), or the board no longer takes such PRs. A list
    /// that cut it off says nothing against that.
    fn let_go(&self, held: &Pr, others: bool) -> bool {
        held.reviewed && !(others && self.named().any(|(url, _)| names(url, held)))
    }
}

/// Whether a listed PR is one the ticket's last reading held: its forge,
/// host, repository in any case, and number (T-2055). A forge that spells
/// the path another way must not take the PR off a ticket nothing else
/// binds it to. An old file's row may have no URL.
fn holds(old: &Pr, p: &Pr) -> bool {
    old.number == p.number
        && old.forge == p.forge
        && old.repo.eq_ignore_ascii_case(&p.repo)
        && (old.url.is_empty() || forge::same_address(&old.url, &p.url))
}

/// Whether an address names this PR: the same URL, or its number and
/// repository as either forge routes them.
fn names(url: &str, p: &Pr) -> bool {
    forge::same_url(&p.url, url)
        || forge::repo_of_url(url).is_some_and(|r| {
            forge::url_names(url, &p.repo, p.number) && r.path.eq_ignore_ascii_case(&p.repo)
        })
}

/// A host to probe on this pass: the candidate CLIs in the order to try.
#[derive(Debug, Clone)]
pub struct ProbeQuery {
    pub host: String,
    pub candidates: Vec<Cli>,
}

/// A repository whose host is probed on this same pass (T-752): listed
/// once the probe found its CLI, so a fresh daemon's first pass lists too.
#[derive(Debug, Clone)]
pub struct PendingRepo {
    pub remote: Remote,
    pub dir: PathBuf,
}

/// What one pass is asked.
#[derive(Debug, Clone, Default)]
pub struct Query {
    pub probes: Vec<ProbeQuery>,
    pub repos: Vec<RepoQuery>,
    /// The repositories of the hosts in `probes`, listed after the probe.
    pub pending: Vec<PendingRepo>,
    /// Idle repositories included for periodic remote-only discovery.
    pub discovery: HashSet<String>,
    pub tickets: Vec<TicketQuery>,
    /// Whether a PR someone else opened may bind (`Board::reviewed_prs`,
    /// T-859): off, a named address no list holds is matched against the
    /// lists alone and never read by itself.
    pub others: bool,
    /// The environments some column waits for: a deployment is read only
    /// where one is asked for.
    pub envs: Vec<String>,
    /// Merge commits' pipelines as earlier passes read them, by repository
    /// path and oid, each with the run it was read from where the forge
    /// gave one (T-1065, 0 otherwise): a passed or failed one is not asked
    /// again, and a pipeline kept from an earlier pass keeps its run.
    pub commit_pipelines: HashMap<(String, String), (Pipeline, u64)>,
    /// The environments each merge commit was deployed to as the last pass
    /// read it (T-801): what stands where this pass cannot say otherwise.
    pub deployed: HashMap<(String, String), Vec<String>>,
    /// Each ticket's answers to "does this merged head carry this tip"
    /// (T-799), so a pass asks git or the forge only what moved.
    pub landed: HashMap<ulid::Ulid, HashMap<LandedKey, bool>>,
    /// Git's answers to "does this deployed commit carry this merge commit"
    /// (T-801), so a pass asks only what moved.
    pub carried: HashMap<CarriedKey, bool>,
    /// The last look at each repository's own list of environments
    /// (T-2052), so a pass lists again only when one is due.
    pub env_looks: HashMap<Remote, EnvLook>,
}

/// A repository path, a merge commit and a deployed commit: the key a "does
/// the deployed commit carry the merge" answer is kept under (T-801). Both
/// are commits, so the answer never changes.
pub type CarriedKey = (String, String, String);

/// What a pass saw change in a ticket's set (T-739): the edges a column's
/// `Arrives here when` fires on, and the ones the crown hears (T-744). Read
/// against the previous read, never a first one, which is a baseline.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Edge {
    /// Open PRs, by label, its ticket's reads never held (T-767): an
    /// opening, never a re-read.
    pub opened: Vec<String>,
    /// Newly held open PRs, by label, bound with a settled pipeline:
    /// passed, failed or waiting (T-769). A PR opened and judged between
    /// two reads says that state as its first edge.
    pub bound: Vec<(String, Pipeline)>,
    /// The worst pipeline over the open PRs turned passed (T-767): what
    /// `requires_pipeline` waits for, never a merged commit's pipeline,
    /// which has its own news (`merged_passed`, `stopped`, `reached`).
    pub passed: bool,
    /// Merged PRs whose merge commit turned passed, heard only where the
    /// query reads no environment (T-1043). News alone, never an arrival.
    pub merged_passed: Vec<String>,
    /// Every PR of the set is merged, and was not before: the ticket's
    /// arrival, on every repository at once (T-768). A closed PR is no PR
    /// to wait for (T-797): the set merged is one merged and none open.
    pub merged: bool,
    /// PRs, by label, read merged that were read open before (T-757): what
    /// the crown hears of a merge the worktree flags cannot say, the caller
    /// keeping them only then.
    pub landed: Vec<String>,
    /// Environments the ticket reached since, as a whole (T-801,
    /// `arrived_envs`): no PR open, and every merged PR's merge commit
    /// deployed there or of a repository with no such environment
    /// (T-2052). One PR's progress is not the ticket's.
    pub deployed: Vec<String>,
    /// The repositories `deployed` did not wait for, each with the
    /// environment it lacks (T-2052): what the move's feed line and the
    /// crown's wake name, said with the arrival and so once.
    pub lacking: Vec<(String, String)>,
    /// PRs, by label, whose merge commit reached an environment since, with
    /// the environment: what the crown hears, per PR, before the ticket
    /// has arrived.
    pub reached: Vec<(String, String)>,
    /// The set's pipeline turned failed: the job's word, empty where the
    /// forge named none.
    pub failed: Option<String>,
    /// Merged PRs, by label, whose merge commit's pipeline turned failed
    /// where `failed` does not say it (T-1960), with the job: said per PR, as
    /// a wait is (`stopped`), beside an open PR or another repository's
    /// merge that failed before.
    pub merged_failed: Vec<(String, String)>,
    /// PRs, by label, a new run of a job failed on where the last read had
    /// failed too (T-1960, `failed_again`), with the job.
    pub failed_again: Vec<(String, String)>,
    /// The open PRs' pipeline stopped on a person at a job it was not
    /// stopped on before: the job's word, empty where the forge named none.
    /// A merged PR's wait is its own (`stopped`).
    pub waiting: Option<String>,
    /// Merged PRs, by label, whose merge commit's pipeline stopped on a
    /// person at a job it was not stopped on before, with the job (T-782):
    /// said per PR, whatever the ticket's other PRs are doing, as a
    /// deployment is (`reached`).
    pub stopped: Vec<(String, String)>,
    /// Open PRs whose conflict appeared or cleared, and newly held ones
    /// bound in conflict (T-769). The caller keeps a clear only where its
    /// conflict was said (`State::say_conflicts`).
    pub conflict: Vec<Conflict>,
    /// Open PRs, by label, a reviewer's verdict newly landed on, a newly
    /// held one's included (T-769): approved or changes requested.
    pub review: Vec<(String, Review)>,
}

/// A conflict edge (T-744): which PR, and whether it appeared or cleared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub repo: String,
    pub number: u64,
    pub label: String,
    pub on: bool,
}

impl Edge {
    pub fn any(&self) -> bool {
        *self != Edge::default()
    }

    /// The openings in the crown's words (T-773): `opened !2`, said only
    /// on the wake of the turn that opened them.
    pub fn opening(&self) -> Vec<String> {
        self.opened.iter().map(|l| format!("opened {l}")).collect()
    }

    /// What the crown hears of the edge (T-744), one phrase per edge, each
    /// naming its PR: `merged !2`, `pipeline passed !1`,
    /// `merged pipeline passed !2` (where no environment is read), `waiting on
    /// deploy:production !1`, `deployed to staging !1`, `acme/app has no
    /// staging` (with the arrival it was not waited for, T-2052), `conflict !1`,
    /// `conflict cleared !1`, `review approved !1`, `changes requested !1`,
    /// `pipeline failed !1: test-linux`, `pipeline failed again !1:
    /// test-linux` (a retry's, T-1960), in the forge's order: merged, then
    /// the pipelines, then deployed, then waiting (T-769, T-782) — a merge
    /// commit's deployment ran before the job its pipeline now waits on.
    /// Never an opening, which wakes no one by itself: the worker's turn
    /// end carries it (`opening`, T-773). A newly bound PR's settled state
    /// is said (T-769). A merge is said only where the caller left it in
    /// `landed`: the flags' merged wake says the one that lands the
    /// worktree's branch (T-757). `new` is the read the edge was taken on,
    /// for the labels.
    pub fn news(&self, new: &[Pr]) -> Vec<String> {
        let new = &*forge::counted_set(new);
        let labels = |pick: &dyn Fn(&Pr) -> bool| -> String {
            new.iter().filter(|p| pick(p)).map(Pr::label).collect::<Vec<_>>().join(" ")
        };
        let tail =
            |label: String| if label.is_empty() { String::new() } else { format!(" {label}") };
        let mut out: Vec<String> = self.landed.iter().map(|l| format!("merged {l}")).collect();
        // The open PRs' failure where one is open, as `failed` is theirs
        // (T-795): a merged PR's settled failure is not this one.
        let open = new.iter().any(|p| p.state.is_open());
        if let Some(job) = &self.failed {
            let failing =
                |p: &Pr| matches!(p.pipeline, Pipeline::Failed(_)) && (!open || p.state.is_open());
            out.push(failed_words(&labels(&failing), job));
        }
        out.extend(self.merged_failed.iter().map(|(label, job)| failed_words(label, job)));
        out.extend(self.failed_again.iter().map(|(label, job)| failed_again_words(label, job)));
        if self.passed {
            out.push(format!("pipeline passed{}", tail(labels(&|p| p.state.is_open()))));
        }
        // A newly bound PR's pipeline, where the set's own edge above did
        // not already name it.
        for (label, pipeline) in &self.bound {
            match pipeline {
                Pipeline::Passed if !self.passed => out.push(format!("pipeline passed {label}")),
                Pipeline::Failed(job) if self.failed.is_none() => {
                    out.push(failed_words(label, job))
                }
                _ => {}
            }
        }
        for label in &self.merged_passed {
            out.push(format!("merged pipeline passed {label}"));
        }
        for (label, env) in &self.reached {
            out.push(format!("deployed to {} {label}", forge::job_word(env)));
        }
        out.extend(self.lacking.iter().map(|(repo, env)| lacks_words(repo, env)));
        let wait = |job: &str, label: String| match forge::job_word(job) {
            j if j.is_empty() => format!("waiting on a manual job{}", tail(label)),
            j => format!("waiting on {j}{}", tail(label)),
        };
        if let Some(job) = &self.waiting {
            out.push(wait(
                job,
                labels(&|p| p.state.is_open() && matches!(p.pipeline, Pipeline::Waiting(_))),
            ));
        }
        for (label, pipeline) in &self.bound {
            if let Pipeline::Waiting(job) = pipeline {
                if self.waiting.is_none() {
                    out.push(wait(job, label.clone()));
                }
            }
        }
        for (label, job) in &self.stopped {
            out.push(wait(job, label.clone()));
        }
        for c in &self.conflict {
            out.push(if c.on {
                format!("conflict {}", c.label)
            } else {
                format!("conflict cleared {}", c.label)
            });
        }
        for (label, verdict) in &self.review {
            match verdict {
                Review::Approved => out.push(format!("review approved {label}")),
                Review::ChangesRequested => out.push(format!("changes requested {label}")),
                Review::None | Review::Required => {}
            }
        }
        out
    }
}

/// The environments a ticket's set has reached as a whole (T-801): none
/// while a PR is open, else those every merged PR's merge commit is
/// deployed to. A deploy of a later commit carries an earlier merge
/// (`forge::deployed_after`), so a batched deploy brings every PR it holds;
/// a closed PR waits for nothing (T-797). This replaced T-768's "each
/// repository's newest merged PR", which took an older merge being in the
/// newer one's history on trust. A merged PR whose repository was proven to
/// have no such environment (`Pr::lacks`, T-2052) is not waited for, and
/// brings none either: one merged PR at least is deployed there. One the
/// person set aside (T-2055) is neither waited for nor counted as there.
fn arrived_envs(set: &[Pr]) -> Vec<String> {
    if forge::counted(set).any(|p| p.state.is_open()) {
        return Vec::new();
    }
    let merged: Vec<&Pr> = forge::counted(set).filter(|p| p.state == PrState::Merged).collect();
    let mut out: Vec<String> = Vec::new();
    for e in merged.iter().flat_map(|p| &p.deployed) {
        if !out.contains(e) && merged.iter().all(|p| p.deployed.contains(e) || p.lacks.contains(e))
        {
            out.push(e.clone());
        }
    }
    out
}

/// Whether the ticket has reached `env` as a whole.
pub fn arrived(set: &[Pr], env: &str) -> bool {
    arrived_envs(set).iter().any(|e| e == env)
}

/// The repositories of `set` an arrival in `envs` did not wait for, each
/// once per environment it lacks (T-2052).
fn lacking(set: &[Pr], envs: &[String]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for env in envs {
        let merged = forge::counted(set).filter(|p| p.state == PrState::Merged);
        for p in merged.filter(|p| p.lacks.contains(env)) {
            let one = (p.repo.clone(), env.clone());
            if !p.deployed.contains(env) && !out.contains(&one) {
                out.push(one);
            }
        }
    }
    out
}

/// `acme/app has no staging` (T-2052), both the forge's words.
pub fn lacks_words(repo: &str, env: &str) -> String {
    format!("{} has no {}", mesimon_core::text::scrub_text(repo), forge::job_word(env))
}

/// One PR in two readings (T-2054): its repository, that one's host and its
/// number. Never its label: `#1` names a PR in every repository of a ticket.
pub fn same_pr(a: &Pr, b: &Pr) -> bool {
    let host = |p: &Pr| forge::repo_of_url(&p.url).map(|r| r.host);
    a.number == b.number && a.repo == b.repo && host(a) == host(b)
}

/// The PRs of `new` read merged that `old` held open.
pub fn landings<'a>(old: &'a [Pr], new: &'a [Pr]) -> impl Iterator<Item = &'a Pr> {
    new.iter().filter(|p| {
        p.state == PrState::Merged && old.iter().any(|o| o.state.is_open() && same_pr(o, p))
    })
}

/// The environments a merged PR's merge commit reached since `old`.
pub fn newly_reached<'a>(old: &[Pr], p: &'a Pr) -> impl Iterator<Item = &'a String> {
    let had: Vec<String> = old
        .iter()
        .find(|o| o.state == PrState::Merged && same_pr(o, p))
        .map(|o| o.deployed.clone())
        .unwrap_or_default();
    let merged = p.state == PrState::Merged;
    p.deployed.iter().filter(move |e| merged && !had.contains(e))
}

/// What a read says where the ticket's last open PR closed unmerged, or left
/// its set, rather than merged (T-2054): `closed !6, the rest merged`. No
/// merge's line says it, and it ends a crown's watch. Every PR of the ticket
/// counts, a reviewed one too, since the crown hears its merge as well. Every
/// closed one is named, or the rest did not all merge. One set aside
/// (T-2055) is nothing the watch waits for, and no part of `merged`.
pub fn closing(old: &[Pr], new: &[Pr]) -> Option<String> {
    let aside = new.iter().any(|p| p.aside && p.state != PrState::Merged);
    let (old, new) = (&*forge::counted_set(old), &*forge::counted_set(new));
    if new.iter().any(|p| p.state.is_open()) {
        return None;
    }
    let now = |o: &Pr| new.iter().find(|p| same_pr(o, p));
    let open: Vec<&Pr> = old.iter().filter(|o| o.state.is_open()).collect();
    if open.iter().all(|o| now(o).is_some_and(|p| p.state == PrState::Merged)) {
        return None;
    }
    let of = |state: PrState| new.iter().filter(move |p| p.state == state);
    let closed: Vec<String> = of(PrState::Closed).map(Pr::label).collect();
    let gone: Vec<String> = open.iter().filter(|o| now(o).is_none()).map(|o| o.label()).collect();
    let mut out = Vec::new();
    if !closed.is_empty() {
        out.push(format!("closed {}", closed.join(" ")));
    }
    if !gone.is_empty() {
        out.push(format!("{} off the ticket", gone.join(" ")));
    }
    if of(PrState::Merged).next().is_some() {
        out.push(if aside { "the rest merged or set aside" } else { "the rest merged" }.into());
    }
    Some(out.join(", "))
}

/// Every PR of the set merged, and one at least (T-768): a closed PR is no
/// PR to wait for (T-797), nor is one set aside (T-2055).
fn all_merged(set: &[Pr]) -> bool {
    forge::counted(set).any(|p| p.state == PrState::Merged)
        && !forge::counted(set).any(|p| p.state.is_open())
}

/// What setting a PR aside made true of its ticket (T-2055): `before` and
/// `after` are one read of the set, without the mark and with it, so the
/// merge and the environments are all the edge can hold.
pub fn freed(before: &[Pr], after: &[Pr]) -> Edge {
    let had = arrived_envs(before);
    let deployed: Vec<String> =
        arrived_envs(after).into_iter().filter(|e| !had.contains(e)).collect();
    Edge {
        merged: all_merged(after) && !all_merged(before),
        lacking: lacking(after, &deployed),
        deployed,
        ..Edge::default()
    }
}

/// Lays the ticket's marks as they are now on `set`, read or held under
/// others, and takes back the proofs they leave no ground for
/// (`lacks::unexcuse`, T-2055).
pub fn remark(set: &mut [Pr], marks: &[String]) {
    let before = set.to_vec();
    forge::mark_aside(set, marks);
    if before != *set {
        lacks::unexcuse(&before, set);
    }
}

/// A merged PR as an arrival had stood on it: its repository in lower case,
/// as the forges route it in any, its number and its merge commit.
type MergeKey = (String, u64, String);

/// An arrival in one environment the ticket has had, whose proof has lapsed
/// since (T-2055): `Pr::lacks` says what is proven now, and this what was
/// already said and moved, so the proof made again on the same deployment is
/// no second arrival. It holds no card and excuses no repository.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Had {
    pub env: String,
    /// Every merged PR of the ticket then, one set aside too.
    pub merges: Vec<MergeKey>,
    /// Those of them deployed there.
    pub there: Vec<MergeKey>,
}

impl Had {
    fn key(p: &Pr) -> MergeKey {
        (p.repo.to_ascii_lowercase(), p.number, p.merge_oid.clone())
    }

    fn of(env: &str, set: &[Pr]) -> Self {
        let merged = || set.iter().filter(|p| p.state == PrState::Merged);
        let there = merged().filter(|p| p.deployed.iter().any(|e| e == env));
        Had {
            env: env.into(),
            merges: merged().map(Self::key).collect(),
            there: there.map(Self::key).collect(),
        }
    }

    /// Whether `set` tells of nothing since but its proofs: no PR it waits
    /// for is open, none merged that was not merged then, and each is where
    /// it was. Anything else is waited for anew, and its arrival is news.
    fn stands(&self, set: &[Pr]) -> bool {
        forge::counted(set).all(|p| match p.state {
            PrState::Merged => {
                let key = Self::key(p);
                self.merges.contains(&key)
                    && p.deployed.contains(&self.env) == self.there.contains(&key)
            }
            PrState::Closed => true,
            PrState::Open | PrState::Draft => false,
        })
    }
}

/// A finished arrival a pass held back (T-1275): the merge, and the
/// environments, an edge brought while the ticket's own work was not what
/// arrived — its agent working, or a leg's branch past what the set
/// carries. Kept, in `forge.json` too, until that stops; then it is
/// rechecked against the set as it stands (`still`), so a later PR opened
/// meanwhile drops it, and the later PR's own merge and deployment are new
/// edges that need nothing kept.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Deferred {
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub merged: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub deployed: Vec<String>,
}

impl Deferred {
    /// The finished part of `edge`, added to what was already held.
    pub fn add(&mut self, edge: &Edge) {
        self.merged |= edge.merged;
        for env in &edge.deployed {
            if !self.deployed.contains(env) {
                self.deployed.push(env.clone());
            }
        }
    }

    /// The held arrival as an edge, where `set` still stands on it: every
    /// PR merged for the merge, the set reached as a whole for each
    /// environment (`arrived_envs`).
    pub fn still(&self, set: &[Pr]) -> Edge {
        let reached = arrived_envs(set);
        let deployed: Vec<String> =
            self.deployed.iter().filter(|e| reached.contains(e)).cloned().collect();
        Edge {
            merged: self.merged && all_merged(set),
            lacking: lacking(set, &deployed),
            deployed,
            ..Edge::default()
        }
    }
}

/// Whether two readings of one PR are of one commit's pipeline: both open at
/// one head, or both merged as one commit, the commit known.
fn same_commit(o: &Pr, p: &Pr) -> bool {
    let commit = |p: &Pr| match p.state {
        PrState::Open | PrState::Draft => p.head_oid.clone(),
        PrState::Merged => p.merge_oid.clone(),
        PrState::Closed => String::new(),
    };
    let at = commit(p);
    !at.is_empty() && o.state.is_open() == p.state.is_open() && commit(o) == at
}

/// The failed runs of `p`'s pipeline as they stand after the last read, `o`
/// (T-1960): those of the last read that found it failed, until it passes.
/// Under any other word they stand as they were. A job that failed anew while
/// another still runs is no news yet, and taken in there it would be none
/// when the pipeline fails. In a failed pipeline, a job with no verdict yet,
/// or at an older run than the last read had (an answer begun earlier and
/// landing later), keeps its last run. Two jobs of one name are two runs. A
/// failed read that names none (its jobs call failed) forgets none.
fn keep_failed_runs(o: Option<&Pr>, p: &mut Pr) {
    let last =
        o.filter(|o| same_commit(o, p)).map(|o| o.failed_runs.as_slice()).unwrap_or_default();
    match p.pipeline {
        Pipeline::Failed(_) if !p.failed_runs.is_empty() => {}
        Pipeline::Passed | Pipeline::None => return p.failed_runs.clear(),
        _ => return p.failed_runs = last.to_vec(),
    }
    let mut left: Vec<&JobRun> = last.iter().filter(|r| !p.failed_runs.contains(r)).collect();
    for run in &mut p.failed_runs {
        if let Some(i) = left.iter().position(|l| l.job == run.job && l.ended_ms > run.ended_ms) {
            *run = left.remove(i).clone();
        }
    }
    p.failed_runs.retain(|r| r.ended_ms != 0);
}

/// The job a retry failed at since the last read, `o` (T-1960): a run that
/// ended after every failed one `o` had, where one of those is gone, its job
/// run anew or passed. A pipeline's first run failing one job after another
/// takes none away, and is the one failure already said.
fn failed_again(o: &Pr, p: &Pr) -> Option<String> {
    if !matches!(p.pipeline, Pipeline::Failed(_)) || !same_commit(o, p) {
        return None;
    }
    let newest = o.failed_runs.iter().map(|r| r.ended_ms).max()?;
    let gone = o.failed_runs.iter().any(|r| !p.failed_runs.contains(r));
    let run = p.failed_runs.iter().find(|r| r.ended_ms > newest)?;
    gone.then(|| run.job.clone())
}

/// The edge between two reads of one ticket's set. `held` is every PR, by
/// repository and number, the ticket's reads held before this one
/// (`State::held`): an open PR outside it is newly bound, and brings its
/// settled state in as its first edge (T-769). `reads_envs` is this pass's
/// query: merged passes are news only where it reads no environment (T-1043).
/// A PR set aside (T-2055) is no part of either read: the caller marks both
/// with what the ticket says now.
pub fn edge(old: &[Pr], new: &[Pr], held: &[(String, u64)], reads_envs: bool) -> Edge {
    let (old, new) = (&*forge::counted_set(old), &*forge::counted_set(new));
    let was = |p: &Pr| old.iter().find(|o| same_pr(o, p));
    // A reviewed PR newly bound is no opening (T-859): the worker reviewed
    // it, and the feed's line says so; its settled state is still news.
    let fresh: Vec<&Pr> = new
        .iter()
        .filter(|p| p.state.is_open() && !held.iter().any(|(r, n)| *r == p.repo && *n == p.number))
        .collect();
    let before = arrived_envs(old);
    let arrived: Vec<String> =
        arrived_envs(new).into_iter().filter(|e| !before.contains(e)).collect();
    let (then, now) = (forge::pipeline_of(old), forge::pipeline_of(new));
    // The open PRs' own wait; a merged PR's is said per PR (T-782).
    let open_of = |s: &[Pr]| {
        if s.iter().any(|p| p.state.is_open()) {
            forge::pipeline_of(s)
        } else {
            Pipeline::None
        }
    };
    // The open set's own: a merged commit's pipeline passing is its deploy
    // run finishing, never a ticket's pipeline passing (T-767).
    let (then_open, now_open) = (open_of(old), open_of(new));
    // An open PR read open before too: its conflict and its review are
    // edges between the two reads. One newly bound says them as they stand.
    let kept: Vec<(&Pr, &Pr)> = new
        .iter()
        .filter(|p| p.state.is_open())
        .filter_map(|p| was(p).filter(|o| o.state.is_open()).map(|o| (o, p)))
        .collect();
    let verdict = |r: Review| matches!(r, Review::Approved | Review::ChangesRequested);
    // The PRs a failure of the set is about, as `news` names them. Not one of
    // them failed since where each stood merged and failed in the same runs:
    // the last open PR merging brought theirs to the front, said when it
    // happened (T-1960).
    let open = new.iter().any(|p| p.state.is_open());
    let failing =
        |p: &Pr| matches!(p.pipeline, Pipeline::Failed(_)) && (!open || p.state.is_open());
    let stood = |p: &Pr| {
        was(p).is_some_and(|o| {
            p.state == PrState::Merged
                && same_commit(o, p)
                && matches!(o.pipeline, Pipeline::Failed(_))
                && !p.failed_runs.is_empty()
                && o.failed_runs == p.failed_runs
        })
    };
    let failed = match &now {
        Pipeline::Failed(job)
            if !matches!(then, Pipeline::Failed(_))
                && !new.iter().filter(|p| failing(p)).all(stood) =>
        {
            Some(job.clone())
        }
        _ => None,
    };
    // What the set's own line does not say, per PR.
    let apart = |p: &&Pr| failed.is_none() || !failing(p);
    let again = |p: &Pr| was(p).and_then(|o| failed_again(o, p));
    Edge {
        merged_failed: new
            .iter()
            .filter(|p| p.state == PrState::Merged && !p.merge_oid.is_empty())
            .filter(|p| again(p).is_none())
            .filter(apart)
            .filter(|p| {
                was(p).is_some_and(|o| {
                    !(same_commit(o, p) && matches!(o.pipeline, Pipeline::Failed(_)))
                })
            })
            .filter_map(|p| match &p.pipeline {
                Pipeline::Failed(job) => Some((p.label(), job.clone())),
                _ => None,
            })
            .collect(),
        failed_again: new
            .iter()
            .filter(apart)
            .filter_map(|p| Some((p.label(), again(p)?)))
            .collect(),
        opened: fresh.iter().filter(|p| !p.reviewed).map(|p| p.label()).collect(),
        bound: fresh
            .iter()
            .filter(|p| {
                matches!(p.pipeline, Pipeline::Passed | Pipeline::Failed(_) | Pipeline::Waiting(_))
            })
            .map(|p| (p.label(), p.pipeline.clone()))
            .collect(),
        // A PR whose head moved since (T-780) runs a new commit's pipeline:
        // its pass is an edge though the last read's passed too.
        passed: now_open == Pipeline::Passed
            && (then_open != Pipeline::Passed
                || kept.iter().any(|(o, p)| o.head_oid != p.head_oid)),
        merged_passed: new
            .iter()
            .filter(|p| {
                !reads_envs
                    && p.state == PrState::Merged
                    && !p.merge_oid.is_empty()
                    && p.pipeline == Pipeline::Passed
                    && !was(p).is_some_and(|o| {
                        o.state == PrState::Merged
                            && o.merge_oid == p.merge_oid
                            && o.pipeline == Pipeline::Passed
                    })
            })
            .map(Pr::label)
            .collect(),
        merged: all_merged(new) && !all_merged(old),
        landed: landings(old, new).map(Pr::label).collect(),
        lacking: lacking(new, &arrived),
        deployed: arrived,
        reached: new
            .iter()
            .flat_map(|p| newly_reached(old, p).map(|e| (p.label(), e.clone())))
            .collect(),
        failed,
        waiting: match &now_open {
            Pipeline::Waiting(job) if then_open != now_open => Some(job.clone()),
            _ => None,
        },
        stopped: new
            .iter()
            .filter(|p| p.state == PrState::Merged)
            .filter_map(|p| match &p.pipeline {
                Pipeline::Waiting(job)
                    if !was(p).is_some_and(|o| {
                        o.state == PrState::Merged && o.pipeline == p.pipeline
                    }) =>
                {
                    Some((p.label(), job.clone()))
                }
                _ => None,
            })
            .collect(),
        conflict: kept
            .iter()
            .filter(|(o, p)| o.conflict != p.conflict)
            .map(|(_, p)| *p)
            .chain(fresh.iter().filter(|p| p.conflict).copied())
            .map(|p| Conflict {
                repo: p.repo.clone(),
                number: p.number,
                label: p.label(),
                on: p.conflict,
            })
            .collect(),
        review: kept
            .iter()
            .filter(|(o, p)| o.review != p.review && verdict(p.review))
            .map(|(_, p)| *p)
            .chain(fresh.iter().filter(|p| verdict(p.review)).copied())
            .map(|p| (p.label(), p.review))
            .collect(),
    }
}

/// One repository's answer: its PRs, or why not.
#[derive(Debug, Clone)]
pub struct RepoReport {
    pub key: String,
    /// The remote's path, as a `Pr`'s `repo` spells it.
    pub path: String,
    pub error: Option<String>,
}

/// What one pass found.
#[derive(Debug, Clone, Default)]
pub struct Sample {
    pub at_ms: u64,
    /// Whether this pass asked for any deployment environments.
    pub reads_envs: bool,
    pub probes: Vec<(String, HostProbe)>,
    pub repos: Vec<RepoReport>,
    pub discovery: HashSet<String>,
    /// Locally idle tickets whose repositories have yet to confirm an empty set.
    pub unconfirmed_idle: HashSet<ulid::Ulid>,
    /// Each queried ticket's set, newest first; a ticket with nothing bound
    /// is present with an empty set, so the writer can tell "read, none"
    /// from "not read".
    pub sets: HashMap<ulid::Ulid, Vec<Pr>>,
    /// What each queried ticket had pushed and opened as the pass began
    /// (T-761): a later look that finds the same knows the set still holds.
    pub basis: HashMap<ulid::Ulid, Basis>,
    /// Each queried ticket's repositories, as its query named them.
    pub repos_of: HashMap<ulid::Ulid, Vec<Remote>>,
    /// Each queried ticket's "does this merged head carry this tip" answers
    /// this pass stood on (T-799), kept or new: what the next pass is told.
    pub landed: HashMap<ulid::Ulid, HashMap<LandedKey, bool>>,
    /// The "does this deployed commit carry this merge" answers this pass
    /// stood on (T-801), kept or new.
    pub carried: HashMap<CarriedKey, bool>,
    /// The looks at repositories' own lists of environments this pass stood
    /// on (T-2052), kept or new.
    pub env_looks: HashMap<Remote, EnvLook>,
    /// Why each ticket's merged PRs have not reached an environment, where
    /// this pass found a reason (T-2053).
    pub waits: HashMap<ulid::Ulid, Vec<Wait>>,
    /// The addresses read by themselves this pass that the forge answered
    /// nothing for (T-859), per ticket: a `pr create`'s URL whose PR is
    /// gone, a number that names no PR. Owed no further read.
    pub unfound: HashMap<ulid::Ulid, Vec<String>>,
    /// How long the pass took, and how many CLI calls it made (T-1317).
    pub took: Duration,
    pub calls: u32,
}

/// The local facts a ticket's set was read on (T-761): what its legs had
/// pushed (`pushed`) and the PR URLs its sessions had printed. A PR the
/// forge would show that this read did not is one a push or a `pr create`
/// made since, and each leaves a local trace.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Basis {
    pub pushed: Option<Vec<String>>,
    pub opened: Vec<String>,
}

/// A look at a ticket after its turn ended (T-761): what its legs have
/// pushed now, and whether a transcript tail the cost pass has not reached
/// holds a `pr create`. `None` in either is unknown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Local {
    pub at_ms: u64,
    pub pushed: Option<Vec<String>>,
    pub tail_opened: Option<bool>,
}

/// One snapshot of each local repository's remote-tracking refs per pass.
/// Separate clones of the same remote can have different refs.
#[derive(Default)]
struct RemoteRefs {
    repos: HashMap<PathBuf, Option<RefSnapshot>>,
}

#[derive(Default)]
struct RefSnapshot {
    heads: HashMap<String, String>,
    tracking_by_oid: HashMap<String, Vec<String>>,
    tracking_by_branch: HashMap<String, Vec<(String, String)>>,
}

impl RemoteRefs {
    fn get(&mut self, repo: &Path) -> Option<&RefSnapshot> {
        self.repos.entry(repo.to_owned()).or_insert_with(|| Self::read(repo)).as_ref()
    }

    fn read(repo: &Path) -> Option<RefSnapshot> {
        let output = crate::git::git(repo)
            .args([
                "--no-optional-locks",
                "for-each-ref",
                "--format=%(objectname) %(refname)",
                "refs/heads",
                "refs/remotes",
            ])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let mut refs = RefSnapshot::default();
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            let Some((oid, name)) = line.split_once(' ') else { continue };
            if let Some(branch) = name.strip_prefix("refs/heads/") {
                refs.heads.insert(branch.to_owned(), oid.to_owned());
            } else if let Some((_, branch)) =
                name.strip_prefix("refs/remotes/").and_then(|tail| tail.split_once('/'))
            {
                refs.tracking_by_oid.entry(oid.to_owned()).or_default().push(name.to_owned());
                refs.tracking_by_branch
                    .entry(branch.to_owned())
                    .or_default()
                    .push((name.to_owned(), oid.to_owned()));
            }
        }
        Some(refs)
    }

    /// Remote refs at commits the worktree held, or naming the ticket's
    /// branch outright (a push from another checkout may have a new tip).
    fn pushed(
        &mut self,
        branch: &str,
        legs: &[LegQuery],
        logs: &[Option<Arc<[Moved]>>],
    ) -> Option<Vec<String>> {
        let mut out = Vec::new();
        for (leg, log) in legs.iter().zip(logs) {
            let refs = self.get(&leg.repo)?;
            let repo = &leg.remote.path;
            if let Some(tracked) = refs.tracking_by_branch.get(branch) {
                out.extend(tracked.iter().map(|(name, oid)| format!("{repo} {name} {oid}")));
            }
            for oid in log.as_deref()?.iter().map(|m| m.oid.as_str()) {
                if let Some(names) = refs.tracking_by_oid.get(oid) {
                    out.extend(names.iter().map(|name| format!("{repo} {name} {oid}")));
                }
            }
        }
        out.sort();
        out.dedup();
        Some(out)
    }
}

fn leg_logs(legs: &[LegQuery]) -> Vec<Option<Arc<[Moved]>>> {
    legs.iter().map(|l| l.reflog.read(&l.dir)).collect()
}

/// The look's half (T-761), on a worker: the legs' pushes and the tails.
pub fn look(
    branch: &str,
    legs: &[LegQuery],
    tails: &[(String, std::sync::Arc<crate::cost::Cursor>)],
    at_ms: u64,
) -> Local {
    Local {
        at_ms,
        pushed: RemoteRefs::default().pushed(branch, legs, &leg_logs(legs)),
        tail_opened: crate::cost::opened_in_tails(tails),
    }
}

pub struct Prepared {
    pub query: Query,
    logs: Vec<Vec<Option<Arc<[Moved]>>>>,
    basis: HashMap<ulid::Ulid, Basis>,
    pub at_ms: u64,
    began: Instant,
}

/// Judge the legs and the freshness basis from the same local Git reads
/// before the writer reserves any forge calls.
pub fn prepare(mut query: Query, at_ms: u64) -> Prepared {
    // What each ticket had pushed, read before any list (T-761): a push
    // after this read is one the lists may miss, so it must move the basis.
    let began = Instant::now();
    let mut logs = Vec::new();
    let mut basis = HashMap::new();
    let mut refs = RemoteRefs::default();
    for t in &mut query.tickets {
        let legs = leg_logs(&t.legs);
        for (leg, log) in t.legs.iter().zip(&legs) {
            let untouched = !leg.base_oid.is_empty()
                && log.as_deref().is_some_and(|moves| !moves.iter().any(|m| m.wrote))
                && refs.get(&leg.repo).is_some_and(|refs| {
                    refs.heads.get(&t.branch) == Some(&leg.base_oid)
                        && !refs.tracking_by_branch.contains_key(&t.branch)
                });
            if (!t.multi_repo || !untouched) && !t.repos.contains(&leg.remote) {
                t.repos.push(leg.remote.clone());
            }
        }
        let opened = t.named().map(|(u, _)| u.clone()).collect();
        basis.insert(t.ticket, Basis { pushed: refs.pushed(&t.branch, &t.legs, &legs), opened });
        logs.push(legs);
    }
    Prepared { query, logs, basis, at_ms, began }
}

/// The forge calls for the prepared pass, on a worker thread.
pub fn sample(prepared: Prepared, now_ms: u64) -> Sample {
    let Prepared { query: mut q, logs, basis, at_ms, began } = prepared;
    let calls_before = CALLS.with(std::cell::Cell::get);
    let mut out = Sample {
        at_ms,
        basis,
        reads_envs: !q.envs.is_empty(),
        discovery: std::mem::take(&mut q.discovery),
        ..Default::default()
    };
    let mut one = OneReads::default();
    for p in &q.probes {
        out.probes.push((p.host.clone(), probe_host(&p.host, &p.candidates)));
    }
    list_probed(&mut q, &out.probes);
    out.probes.retain(|(host, probe)| {
        probe.lost.is_none() || q.tickets.iter().any(|t| t.repos.iter().any(|r| &r.host == host))
    });
    let mut prs: Vec<Pr> = Vec::new();
    let mut full: HashSet<String> = HashSet::new();
    // GitLab's repositories are listed a host and an account at a time
    // (T-1243), each reported as its own answer.
    type Account = (String, PathBuf, Option<String>);
    let account =
        |r: &RepoQuery| -> Account { (r.remote.host.clone(), r.cli.bin.clone(), r.viewer.clone()) };
    let mut gitlab: HashMap<Account, Result<(Vec<Pr>, bool), String>> = HashMap::new();
    out.env_looks = q.env_looks.clone();
    let mut readers = Readers { repos: &q.repos, homes: HashMap::new() };
    for r in &q.repos {
        let listed = match r.cli.forge {
            Forge::GitHub => list(r).map(|found| {
                let cut = found.len() >= LIST_LIMIT;
                (found, cut)
            }),
            Forge::GitLab => {
                let key = account(r);
                let read = gitlab.entry(key.clone()).or_insert_with(|| {
                    let group: Vec<&RepoQuery> = q
                        .repos
                        .iter()
                        .filter(|o| o.cli.forge == Forge::GitLab && account(o) == key)
                        .collect();
                    list_gitlab(&group)
                });
                read.clone().map(|(all, cut)| {
                    (all.into_iter().filter(|p| p.repo == r.remote.path).collect(), cut)
                })
            }
        };
        let error = match listed {
            Ok((mut found, cut)) => {
                if cut {
                    full.insert(r.remote.path.clone());
                }
                readers.listed(r, &found);
                prs.append(&mut found);
                None
            }
            Err(e) => Some(e),
        };
        out.repos.push(RepoReport { key: r.key(), path: r.remote.path.clone(), error });
    }
    // What each repository's wanted environments run, read once a pass and
    // only where a set holds a merged PR there (T-801), and git's answers
    // on what a deployed commit carries.
    let mut env_reads: HashMap<Remote, EnvReads> = HashMap::new();
    let mut carried: HashMap<CarriedKey, bool> = HashMap::new();
    let mut env_lists: HashMap<Remote, lacks::EnvList> = HashMap::new();
    let heard: HashSet<&str> =
        out.repos.iter().filter(|r| r.error.is_none()).map(|r| r.key.as_str()).collect();
    for (t, logs) in q.tickets.iter().zip(logs) {
        out.repos_of.insert(t.ticket, t.repos.clone());
        if t.repos.is_empty() && t.legs.iter().any(|leg| !heard.contains(leg.remote.key().as_str()))
        {
            out.unconfirmed_idle.insert(t.ticket);
        }
        // Only the commits a leg wrote (T-796): the one it was cut at and
        // the ones a rebase, a pull or a reset brought in are the base's,
        // and under a fast-forward merge one of those is a merged PR's head.
        let facts = Facts {
            branch: t.branch.clone(),
            made: t
                .legs
                .iter()
                .zip(logs)
                .map(|(l, log)| {
                    let wrote = log
                        .as_deref()
                        .unwrap_or_default()
                        .iter()
                        .filter(|m| m.wrote)
                        .map(|m| m.oid.clone())
                        .collect();
                    (l.repo_paths.clone(), wrote)
                })
                .collect(),
            opened: t.named().map(|(u, _)| u.clone()).collect(),
        };
        let mut bound: Vec<Pr> = prs
            .iter()
            .filter(|p| {
                forge::binds(p, &facts) || t.held.iter().any(|old| !old.reviewed && holds(old, p))
            })
            .cloned()
            .collect();
        // A PR a full list cut off is read by itself, and keeps its last
        // reading where that read fails (T-800).
        // One whose state is final is its last reading (T-1317): nothing of
        // it a read by itself says can change, and its merge commit's
        // pipeline and deployments are read by commit below.
        let cut: Vec<Pr> = unlisted(&t.held, &bound, &full).into_iter().cloned().collect();
        for old in cut {
            if t.let_go(&old, q.others) {
                continue;
            }
            if settled(&old) {
                bound.push(old);
                continue;
            }
            // Whose it is stays what the last read said (T-859): a fresh
            // read says nothing of it, and a reviewed PR read as the
            // ticket's own would hold its merge.
            let read = readers.of(&old).and_then(|r| one.pr(r, old.number).ok()).map(|mut p| {
                p.reviewed = old.reviewed;
                p
            });
            bound.push(read.unwrap_or(old));
        }
        // An address the ticket named that no list holds is read by itself
        // (T-859): a `pr create`'s URL the list lags behind or cut off, and,
        // where the board takes them, a PR someone else opened that the
        // agent acted on or the Summary names. The last reading stands
        // where the read fails; one that answers nothing is `unfound`, and
        // owed no further read. Found only this way and not a `pr create`'s,
        // it is someone else's: reviewed.
        for (url, theirs) in t.named() {
            let named = |p: &Pr| names(url, p);
            if bound.iter().any(named) {
                continue;
            }
            if theirs && !q.others {
                continue;
            }
            // Read once and settled (T-1317): its last reading stands.
            if let Some(last) = t.held.iter().find(|h| named(h) && settled(h)) {
                bound.push(last.clone());
                continue;
            }
            let (Some(remote), Some((_, number))) =
                (forge::repo_of_url(url), forge::pr_number_of(url))
            else {
                continue;
            };
            let Some(r) = q.repos.iter().find(|r| r.remote == remote) else { continue };
            match one.pr(r, number) {
                Ok(mut pr) => {
                    pr.reviewed = theirs;
                    bound.push(pr);
                }
                Err(why) => match t.held.iter().find(|h| named(h)) {
                    Some(last) => bound.push(last.clone()),
                    None if why == Missing::Gone => {
                        out.unfound.entry(t.ticket).or_default().push(url.clone())
                    }
                    // A call that failed: still owed, as a `pr create`'s
                    // URL was before (T-750).
                    None => {}
                },
            }
        }
        let mut set = forge::ticket_set(bound);
        // GitLab's list lags the MR by minutes: a head after a push (T-784),
        // a state after a merge (T-787). Every MR it calls open is read by
        // itself, a handful of calls on a board, and the read's state, head,
        // conflict and merge commit win; its head pipeline is the pipeline.
        // A failed read keeps the list's row, and the T-780 gate holds it.
        // The rest are asked by sha, one call each.
        let mut read = false;
        for pr in set.iter_mut().filter(|p| p.forge == Forge::GitLab && p.state.is_open()) {
            let Some(r) = readers.of(pr) else { continue };
            let head = one.mr(r, pr.number).ok().and_then(|mr| {
                read = true;
                pr.take_read(&mr.pr);
                mr.pipeline
            });
            if !pr.state.is_open() {
                // Merged or closed after all: `merged_reads` reads the
                // merge commit's pipeline, never the head's.
                pr.take_pipeline((Pipeline::Unknown, 0).into());
                continue;
            }
            pr.take_pipeline(one.head(r, pr.number, &pr.head_oid, head));
        }
        if read {
            // A read's state and time reorder the set, and a closed one
            // sheds its pipeline, as the list's would.
            set = forge::ticket_set(set);
        }
        forge::mark_aside(&mut set, &t.aside);
        merged_reads(
            &mut set,
            &q,
            now_ms,
            |pr| match readers.of(pr) {
                Some(r) => commit_pipeline(r, &pr.merge_oid, &pr.target_ref),
                None => (Pipeline::Unknown, 0).into(),
            },
            |pr| {
                let Some(r) = readers.of(pr) else { return Vec::new() };
                env_reads
                    .entry(r.remote.clone())
                    .or_insert_with(|| environments(r, &q.envs))
                    .reads
                    .clone()
            },
            |pr, latest| {
                let key = (pr.repo.clone(), pr.merge_oid.clone(), latest.to_string());
                let answer = q.carried.get(&key).copied().or_else(|| {
                    let r = readers.of(pr)?;
                    carries_here(&r.dir, latest, &pr.merge_oid)
                })?;
                carried.insert(key, answer);
                Some(answer)
            },
        );
        keep_waiting_jobs(&t.held, &mut set);
        lacks::prove(
            &mut set,
            &t.held,
            &q.envs,
            now_ms,
            &mut out.env_looks,
            |pr| readers.home(pr),
            |repo| env_reads.get(repo).map(|r| r.reads.as_slice()).unwrap_or_default(),
            |repo| {
                let Some(r) = readers.at(repo) else { return lacks::EnvList::default() };
                env_lists
                    .entry(repo.clone())
                    .or_insert_with(|| lacks::list(r.cli.forge, &r.remote.path, |path| r.api(path)))
                    .clone()
            },
        );
        let landed = landed_reads(&mut set, t, q.landed.get(&t.ticket), |pr, tip| {
            pr_carries(readers.of(pr)?, pr, tip)
        });
        out.landed.insert(t.ticket, landed);
        out.sets.insert(t.ticket, set);
    }
    lacks::take_back(out.sets.values_mut(), &q.env_looks, &env_lists, |pr| readers.home(pr));
    // Last, once what each repository lacks is settled (T-2053).
    for (t, set) in &out.sets {
        let found = waits::read(
            set,
            &q.envs,
            &carried,
            &out.env_looks,
            |pr| readers.home(pr),
            |repo| env_reads.get(repo),
            |pr, oid| commit_here(&readers.of(pr)?.dir, oid),
        );
        out.waits.insert(*t, found);
    }
    out.carried = carried;
    out.took = began.elapsed();
    out.calls = CALLS.with(std::cell::Cell::get).wrapping_sub(calls_before);
    out
}

/// A wait whose job this read could not name keeps the name the last read
/// gave it (T-1065): GitLab names a wait by a second call, of the run's
/// jobs, and one that fails or names nothing left `Waiting("")` where the
/// last read held `Waiting(job)`, so the same wait read as a new one twice,
/// bare and then named again, and each was crown news. Only the same wait:
/// the same PR, open or merged as before, at the same commit (an open PR's
/// head, a merged one's merge commit), held at a named wait, and the same
/// run, which both reads must know: GitLab runs a commit's pipeline again
/// under a new id, so a commit alone, or a run one read does not know (an
/// older file's, a read that gave none), is no proof. A new run, a new
/// head, another job named, a pass or a failure is read as it stands, and a
/// wait never named before is said bare, its name news when it comes.
pub fn keep_waiting_jobs(held: &[Pr], set: &mut [Pr]) {
    let commit = |p: &Pr| match p.state {
        PrState::Open | PrState::Draft => Some(p.head_oid.clone()),
        PrState::Merged => Some(p.merge_oid.clone()),
        PrState::Closed => None,
    };
    for p in set.iter_mut().filter(|p| p.pipeline == Pipeline::Waiting(String::new())) {
        let Some(at) = commit(p).filter(|c| !c.is_empty()) else { continue };
        let last = held.iter().find(|o| {
            o.repo == p.repo
                && o.number == p.number
                && o.state.is_open() == p.state.is_open()
                && commit(o).as_ref() == Some(&at)
                && matches!(&o.pipeline, Pipeline::Waiting(job) if !job.is_empty())
                && p.pipeline_run != 0
                && o.pipeline_run == p.pipeline_run
        });
        if let Some(o) = last {
            p.pipeline = o.pipeline.clone();
        }
    }
}

/// Each merged PR of a set, per PR (T-771): its merge commit's pipeline
/// (the build-and-deploy run on main) and the environments it is deployed
/// to. A pipeline is read until it passes, or until it has failed or been
/// cancelled for `SUPERSEDED_READ_MS` after its merge (T-800): a run is
/// retried, and a retried green one must not stay failed. A merge commit a
/// newer one of the same repository superseded — newer by when it merged —
/// has its pipeline read only for `SUPERSEDED_READ_MS` after its merge, so
/// a ticket's old PRs cost nothing once the forge has moved on. One the
/// person set aside supersedes none that counts, nor a reviewed one the
/// ticket's own (`forge::read_merges`, T-2055). A merge commit never read is
/// `Unknown`, and so is one the forge names none for (GitHub's
/// `mergeCommit: null`): GitHub's list has its head's result there, which
/// says nothing of the merge.
///
/// Deployments are every merged PR's, on every pass a column asks for one
/// (T-801): `environments` names what each wanted environment of the PR's
/// repository runs, read once a pass for the repository, and `carries`
/// whether a deployed commit carries the PR's merge commit, asked of git
/// here (`forge::deployed_after`). A batched deploy can come days after an
/// old PR merged, and a rollback can take one back, so no PR settles.
pub fn merged_reads<R: Into<CommitRead>>(
    set: &mut [Pr],
    q: &Query,
    now_ms: u64,
    mut pipeline: impl FnMut(&Pr) -> R,
    mut environments: impl FnMut(&Pr) -> Vec<forge::EnvRead>,
    mut carries: impl FnMut(&Pr, &str) -> Option<bool>,
) {
    let newest: Vec<(String, String, u64)> =
        forge::read_merges(set).iter().map(|p| (p.url.clone(), p.repo.clone(), p.number)).collect();
    for pr in set.iter_mut().filter(|p| p.state == PrState::Merged) {
        if pr.merge_oid.is_empty() {
            pr.take_pipeline((Pipeline::Unknown, 0).into());
            continue;
        }
        let superseded =
            !newest.iter().any(|(url, r, n)| *url == pr.url && *r == pr.repo && *n == pr.number);
        let young = now_ms.saturating_sub(pr.merged_order()) < SUPERSEDED_READ_MS;
        let live = !superseded || young;
        let key = (pr.repo.clone(), pr.merge_oid.clone());
        // A pipeline kept from an earlier pass keeps the run it was read
        // from (T-1065); the list's row knows none.
        let (last, last_run) = match q.commit_pipelines.get(&key) {
            Some((p, run)) => (Some(p), *run),
            None => (None, 0),
        };
        // Its failed runs too, by the set's last read (`keep_failed_runs`).
        let kept = |p: &Pipeline| CommitRead::from((p.clone(), last_run));
        let read = match last {
            Some(p @ Pipeline::Passed) => kept(p),
            Some(p @ (Pipeline::Failed(_) | Pipeline::Cancelled(_))) if !young => kept(p),
            _ if live => {
                let read: CommitRead = pipeline(pr).into();
                match last {
                    _ if read.pipeline != Pipeline::Unknown => read,
                    Some(p) => kept(p),
                    None => (Pipeline::Unknown, 0).into(),
                }
            }
            Some(p) => kept(p),
            None => (Pipeline::Unknown, 0).into(),
        };
        pr.take_pipeline(read);
        let was = q.deployed.get(&key).cloned().unwrap_or_default();
        if q.envs.is_empty() {
            pr.deployed = was;
            continue;
        }
        let reads = environments(pr);
        let now = forge::deployed_after(&pr.merge_oid, &was, &reads, |latest| carries(pr, latest));
        pr.deployed = now;
    }
}

/// Each merged PR of the ticket's own branch whose head is past a leg's
/// tip (`forge::merged_past`, T-799): does that head carry the tip? A
/// reviewer's commit on the forge puts the head one past the worktree, and
/// a squash of it lands the tip all the same, though no fetch brought the
/// head and no patch-id matches. Asked of git first, where the head is here
/// (a fetch brought it, or it was this worktree's own commit): exact and
/// free. Else of the forge, by the PR's commits (`forge`). Each answer is
/// kept by head and tip, so a pass asks only what moved, and a tip the
/// head carries is put on the PR (`Pr::landed_tips`) for `merged_at`. A leg
/// at the commit it was cut at is not asked: every PR descends from that.
/// Returns the answers this pass stood on, for the next pass.
pub fn landed_reads(
    set: &mut [Pr],
    t: &TicketQuery,
    known: Option<&HashMap<LandedKey, bool>>,
    mut forge: impl FnMut(&Pr, &str) -> Option<bool>,
) -> HashMap<LandedKey, bool> {
    let mut answers = HashMap::new();
    if !set.iter().any(|p| p.state == PrState::Merged && p.head_ref == t.branch) {
        return answers;
    }
    for leg in &t.legs {
        let tip = crate::worktree::branch_tip(&leg.dir, &t.branch);
        if tip == leg.base_oid {
            continue;
        }
        for pr in set.iter_mut() {
            // Its PRs name the leg's repository, or its fork's upstream (T-800).
            if !leg.repo_paths.contains(&pr.repo) || !forge::merged_past(pr, &t.branch, &tip) {
                continue;
            }
            let key = (pr.repo.clone(), pr.head_oid.clone(), tip.clone());
            let answer = known
                .and_then(|k| k.get(&key).copied())
                .or_else(|| carries_here(&leg.dir, &pr.head_oid, &tip))
                .or_else(|| forge(pr, &tip));
            // A forge that did not answer is asked again on the next pass.
            let Some(carries) = answer else { continue };
            answers.insert(key, carries);
            if carries && !pr.landed_tips.contains(&tip) {
                pr.landed_tips.push(tip.clone());
            }
        }
    }
    answers
}

/// Whether `head` carries `tip`, by git in `dir` (T-799): `None` where the
/// head is not here. Reads only — `merge-base` writes nothing, and a
/// partial clone is told not to fetch a missing head (`GIT_NO_LAZY_FETCH`),
/// which would write a pack into the repository (promise 1).
pub fn carries_here(dir: &Path, head: &str, tip: &str) -> Option<bool> {
    if !forge::is_oid(head) || !forge::is_oid(tip) {
        return None;
    }
    let status = crate::git::git(dir)
        .args(["--no-optional-locks", "merge-base", "--is-ancestor", tip, head])
        .env("GIT_NO_LAZY_FETCH", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok()?;
    match status.code() {
        Some(0) => Some(true),
        Some(1) => Some(false),
        // 128: a commit git does not have.
        _ => None,
    }
}

/// Whether git in `dir` has the commit (T-2053): what `carries_here` cannot
/// say of a pair it did not compare. `None` where `dir` is no repository or
/// git failed. Reads only, as `carries_here` does.
fn commit_here(dir: &Path, oid: &str) -> Option<bool> {
    if !forge::is_oid(oid) {
        return None;
    }
    let status = crate::git::git(dir)
        .args(["--no-optional-locks", "cat-file", "-e", oid])
        .env("GIT_NO_LAZY_FETCH", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok()?;
    match status.code() {
        Some(0) => Some(true),
        Some(1) => Some(false),
        _ => None,
    }
}

/// How many commits one page of a PR's commits holds.
const COMMITS_PAGE: usize = 100;

/// Whether a merged PR's commits hold `tip` (T-799), on the forge: GitHub's
/// `pulls/:n/commits`, GitLab's merge request `commits`, a page at a time up
/// to the 250 commits GitHub lists. `None` when a call failed or answered
/// something else.
fn pr_carries(r: &RepoQuery, pr: &Pr, tip: &str) -> Option<bool> {
    for page in 1..=3 {
        let path = match r.cli.forge {
            Forge::GitHub => format!(
                "repos/{}/pulls/{}/commits?per_page={COMMITS_PAGE}&page={page}",
                r.remote.path, pr.number
            ),
            Forge::GitLab => format!(
                "projects/{}/merge_requests/{}/commits?per_page={COMMITS_PAGE}&page={page}",
                r.project(),
                pr.number
            ),
        };
        let oids = forge::parse_pr_commits(&r.api(&path).ok()?)?;
        if oids.iter().any(|o| o == tip) {
            return Some(true);
        }
        if oids.len() < COMMITS_PAGE {
            return Some(false);
        }
    }
    Some(false)
}

/// The pending repositories whose host's probe, answered on this pass,
/// found a CLI join the pass's list (T-752); the rest are not read.
pub fn list_probed(q: &mut Query, answered: &[(String, HostProbe)]) {
    for p in std::mem::take(&mut q.pending) {
        let Some((_, probe)) = answered.iter().find(|(h, _)| *h == p.remote.host) else { continue };
        let Some(cli) = probe.reader().cloned() else { continue };
        if q.repos.iter().any(|r| r.remote == p.remote) {
            continue;
        }
        q.repos.push(RepoQuery { remote: p.remote, cli, viewer: probe.viewer.clone(), dir: p.dir });
    }
}

/// How a pass lists each repository: through its host's kept probe, or,
/// for a host probed on this same pass, first or again, on the worker once
/// that probe answers (`pending`, T-752) and with what it found, so a
/// GitLab account that answers again lists its MRs on that pass (T-1067),
/// never through the stale probe. A repository whose call failed waits out its
/// backoff alone (T-800, a rate limit's included). The minute owns the
/// retry, including when a burst runs after the backoff. A host lost, its GitLab account
/// unknown included, lists nothing (`HostProbe::reader`).
pub fn split_repos(
    repos: &[(Remote, PathBuf)],
    probing: &[ProbeQuery],
    state: &State,
    burst: bool,
) -> (Vec<RepoQuery>, Vec<PendingRepo>) {
    let mut listed = Vec::new();
    let mut pending = Vec::new();
    for (remote, dir) in repos {
        let key = remote.key();
        if state.backing_off(&key) || (burst && state.failed(&key)) {
            continue;
        }
        if probing.iter().any(|p| p.host == remote.host) {
            pending.push(PendingRepo { remote: remote.clone(), dir: dir.clone() });
            continue;
        }
        let Some(probe) = state.probes.get(&remote.host) else { continue };
        let Some(cli) = probe.reader() else { continue };
        listed.push(RepoQuery {
            remote: remote.clone(),
            cli: cli.clone(),
            viewer: probe.viewer.clone(),
            dir: dir.clone(),
        });
    }
    (listed, pending)
}

/// Setup's question (T-816): which forge the repository at `dir` is on, a
/// signed-in CLI's answer first. `None` where the repository has no
/// `origin` a forge could serve. Runs git and the CLIs, so off any thread
/// that draws.
pub fn setup_probe(dir: &Path) -> Option<Forge> {
    let out = crate::git::git(dir).args(["remote", "get-url", "origin"]).output().ok()?;
    let remote = forge::Remote::parse(&String::from_utf8_lossy(&out.stdout))?;
    let found: Vec<Cli> = remote.candidates().iter().filter_map(|f| find_cli(*f, None)).collect();
    if let Some(cli) = probe_host(&remote.host, &found).cli {
        return Some(cli.forge);
    }
    let guess = remote
        .known_forge()
        .or_else(|| remote.host.contains("gitlab").then_some(Forge::GitLab))
        .or_else(|| found.first().map(|c| c.forge))
        .unwrap_or(Forge::GitHub);
    Some(guess)
}

/// Which candidate is signed in to the host, in order; the viewer's
/// username beside it where the CLI needs one. Where none is, the first
/// one's words.
fn probe_host(host: &str, candidates: &[Cli]) -> HostProbe {
    let mut lost = None;
    for c in candidates {
        if let Err(e) = auth_status(c, host, CALL_TIMEOUT) {
            lost.get_or_insert_with(|| forge::sign_in_trouble(c.forge, host, &e));
            continue;
        }
        let viewer = match c.forge {
            Forge::GitHub => None,
            // glab lists by the account's name, and a sign-in alone lists
            // nothing (T-1067): an account the forge did not name (no
            // network yet after a wake, a 502, an answer with no username)
            // is lost like a sign-in, asked again on the minute (T-1115)
            // and never believed for `PROBE_FOR`. The CLI stays named: the
            // host is still the board's to read, so what it owes still waits.
            Forge::GitLab => match run(&c.bin, &["api", "--hostname", host, "user"], None)
                .and_then(|answer| viewer_of(&answer))
            {
                Ok(viewer) => Some(viewer),
                Err(why) => {
                    let minutes = probe_minutes();
                    return HostProbe {
                        cli: Some(c.clone()),
                        at: Instant::now(),
                        viewer: None,
                        lost: Some(forge::account_trouble(host, &why, minutes)),
                    };
                }
            },
        };
        return HostProbe { cli: Some(c.clone()), at: Instant::now(), viewer, lost: None };
    }
    HostProbe { cli: None, at: Instant::now(), viewer: None, lost }
}

/// The username in `glab api user`'s answer, or why there is none.
fn viewer_of(answer: &str) -> Result<String, String> {
    let user: serde_json::Value =
        serde_json::from_str(answer).map_err(|_| "its answer was not JSON".to_string())?;
    user.get("username")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .ok_or_else(|| "its answer named no username".into())
}

/// `auth status` for the host. gh checks only the active account where it
/// can (T-798): a second account's stale token fails the plain call, and a
/// gh older than `--active` is asked without it.
fn auth_status(c: &Cli, host: &str, timeout: Duration) -> Result<String, String> {
    let status = ["auth", "status", "--hostname", host];
    if c.forge == Forge::GitHub {
        match run_for(&c.bin, &[&status[..], &["--active"]].concat(), None, timeout) {
            Err(e) if e.contains("unknown flag") => {}
            other => return other,
        }
    }
    run_for(&c.bin, &status, None, timeout)
}

/// The signed-in account's PRs in one GitHub repository, every state.
fn list(r: &RepoQuery) -> Result<Vec<Pr>, String> {
    let repo = r.key();
    let out = run(
        &r.cli.bin,
        &[
            "pr",
            "list",
            "--repo",
            &repo,
            "--author",
            "@me",
            "--state",
            "all",
            "--limit",
            &LIST_LIMIT.to_string(),
            "--json",
            GH_FIELDS,
        ],
        Some(&r.dir),
    )?;
    Ok(forge::parse_gh(&r.remote.path, &out))
}

/// The signed-in account's MRs in every repository of `group`, one host's
/// under one account, every state, and whether the answer was cut at
/// `LIST_LIMIT` (T-1243). One project is asked by itself; more are asked in
/// one account-wide read, so a pass costs one call a host, not one a
/// repository, against GitLab's per-minute limit (100 on gitlab.com's free
/// plan). Both go through `api`, which answers a 429 at once in words
/// `rate_limited` reads: `glab mr list` sleeps to the limit's reset and
/// tries again, past `CALL_TIMEOUT`.
fn list_gitlab(group: &[&RepoQuery]) -> Result<(Vec<Pr>, bool), String> {
    let Some(r) = group.first() else { return Ok((Vec::new(), false)) };
    // The signed-in account's MRs are the whole candidate set: with the
    // account unknown there is no list, never an unfiltered one a
    // stranger's MR could bind through.
    let Some(viewer) = r.viewer.as_deref() else {
        return Err("signed-in account unknown; glab api user did not answer".into());
    };
    let filter = format!(
        "merge_requests?author_username={}&scope=all&state=all&order_by=updated_at&per_page={LIST_LIMIT}",
        query_word(viewer)
    );
    if let [one] = group {
        let out = one.api(&format!("projects/{}/{filter}", one.project()))?;
        let found = forge::parse_glab(&one.remote.path, &out);
        let cut = found.len() >= LIST_LIMIT;
        return Ok((found, cut));
    }
    let paths: Vec<String> = group.iter().map(|g| g.remote.path.clone()).collect();
    let out = r.api(&filter)?;
    let (found, held) = forge::parse_glab_host(&paths, &out);
    Ok((found, held >= LIST_LIMIT))
}

/// One pass's reads of a PR by itself (T-800, T-859, T-784), by
/// repository and number (T-1317): two tickets holding one MR, or an
/// MR a full list cut that is open and so read again for its head, cost
/// one call a pass.
#[derive(Default)]
struct OneReads {
    gitlab: HashMap<(Remote, u64), Result<forge::MrRead, Missing>>,
    github: HashMap<(Remote, u64), Result<Pr, Missing>>,
    /// An open MR's head pipeline, by repository, number and head.
    heads: HashMap<(Remote, u64, String), CommitRead>,
}

impl OneReads {
    fn mr(&mut self, r: &RepoQuery, iid: u64) -> Result<forge::MrRead, Missing> {
        self.gitlab.entry((r.remote.clone(), iid)).or_insert_with(|| gitlab_mr(r, iid)).clone()
    }

    /// An open MR's pipeline at `head`: the run its read named, by its
    /// jobs, else the head's own pipelines.
    fn head(
        &mut self,
        r: &RepoQuery,
        iid: u64,
        head: &str,
        read: Option<(Pipeline, u64)>,
    ) -> CommitRead {
        self.heads
            .entry((r.remote.clone(), iid, head.to_string()))
            .or_insert_with(|| match read {
                Some((pipeline, id)) => named_job(r, pipeline, id),
                None => gitlab_pipeline(r, head, ""),
            })
            .clone()
    }

    fn pr(&mut self, r: &RepoQuery, number: u64) -> Result<Pr, Missing> {
        match r.cli.forge {
            Forge::GitLab => self.mr(r, number).map(|m| m.pr),
            Forge::GitHub => self
                .github
                .entry((r.remote.clone(), number))
                .or_insert_with(|| read_one(r, number))
                .clone(),
        }
    }
}

/// Whether a held PR's own reading is final (T-1317), so a list that left
/// it out owes no read of it by itself: merged, with its merge commit known
/// (GitLab's list can lag the commit behind the state, T-787); or a GitLab
/// MR closed, since the list is ordered by `updated_at` and a reopened MR
/// comes back at its head. A GitHub PR closed is still read: `gh pr list`
/// is newest-created first, so a reopened old one stays cut.
pub fn settled(pr: &Pr) -> bool {
    match pr.state {
        PrState::Merged => !pr.merge_oid.is_empty(),
        PrState::Closed => pr.forge == Forge::GitLab,
        _ => false,
    }
}

/// Why a PR read by itself answered nothing (T-859).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missing {
    /// The forge says there is no such PR: gh's "Could not resolve to a
    /// PullRequest" or "no pull requests found", GitLab's 404. An address
    /// so answered is owed no further read.
    Gone,
    /// The call failed, or said something else: the last reading stands,
    /// and a first read is still owed.
    Failed,
}

/// A forge's "no such PR": gh's two spellings, GitLab's 404.
fn gone(e: &str) -> bool {
    e.contains("Could not resolve")
        || e.contains("no pull requests found")
        || e.contains("404")
        || e.contains("Not Found")
}

/// `one_pr`, saying why it found nothing.
fn read_one(r: &RepoQuery, number: u64) -> Result<Pr, Missing> {
    match r.cli.forge {
        Forge::GitHub => github_pr(r, number, CALL_TIMEOUT).map_err(|e| e.missing()),
        Forge::GitLab => gitlab_mr(r, number).map(|mr| mr.pr),
    }
}

#[derive(Debug)]
enum OneError {
    Cli(String),
    Invalid,
}

impl OneError {
    fn missing(&self) -> Missing {
        match self {
            Self::Cli(e) if gone(e) => Missing::Gone,
            _ => Missing::Failed,
        }
    }
}

fn github_pr(r: &RepoQuery, number: u64, timeout: Duration) -> Result<Pr, OneError> {
    let n = number.to_string();
    let repo = r.key();
    let out = run_for(
        &r.cli.bin,
        &["pr", "view", &n, "--repo", &repo, "--json", GH_FIELDS],
        Some(&r.dir),
        timeout,
    )
    .map_err(OneError::Cli)?;
    forge::parse_gh(&r.remote.path, &out)
        .into_iter()
        .find(|p| p.number == number)
        .ok_or(OneError::Invalid)
}

/// The PRs a ticket held that this pass's lists did not name though their
/// repository's list came back full (T-800): the account authored
/// `LIST_LIMIT` newer ones there, and the list cut the ticket's off. Each is
/// read by itself. A list with room to spare that leaves one out has said
/// it is gone.
pub fn unlisted<'a>(held: &'a [Pr], listed: &[Pr], full: &HashSet<String>) -> Vec<&'a Pr> {
    held.iter()
        .filter(|h| full.iter().any(|path| path.eq_ignore_ascii_case(&h.repo)))
        .filter(|h| {
            !listed.iter().any(|p| p.number == h.number && p.repo.eq_ignore_ascii_case(&h.repo))
        })
        .collect()
}

/// One MR read by itself (T-784, T-787), saying why it found nothing. On
/// an open one's pass a miss leaves the list's row standing, and the
/// pipeline gate holds it.
fn gitlab_mr(r: &RepoQuery, iid: u64) -> Result<forge::MrRead, Missing> {
    gitlab_mr_for(r, iid, CALL_TIMEOUT).map_err(|e| e.missing())
}

fn gitlab_mr_for(r: &RepoQuery, iid: u64, timeout: Duration) -> Result<forge::MrRead, OneError> {
    let path = format!("projects/{}/merge_requests/{iid}", r.project());
    let out =
        run_for(&r.cli.bin, &["api", "--hostname", &r.remote.host, &path], Some(&r.dir), timeout)
            .map_err(OneError::Cli)?;
    forge::parse_glab_mr(&r.remote.path, &out)
        .filter(|m| m.pr.number == iid)
        .ok_or(OneError::Invalid)
}

pub(crate) enum PreviewRead {
    Found(Box<Pr>),
    Gone,
    Failed,
    RateLimited(Duration),
}

const PREVIEW_TIMEOUT: Duration = Duration::from_secs(3);

pub(crate) fn read_preview(query: &RepoQuery, identity: &forge::PrIdentity) -> PreviewRead {
    let result = match identity.forge {
        Forge::GitHub => github_pr(query, identity.number, PREVIEW_TIMEOUT),
        Forge::GitLab => gitlab_mr_for(query, identity.number, PREVIEW_TIMEOUT).map(|read| {
            let mut pr = read.pr;
            if let Some((pipeline, id)) = read.pipeline {
                pr.pipeline = pipeline;
                pr.pipeline_run = id;
            }
            pr
        }),
    };
    match result {
        Ok(pr) if forge::PrIdentity::from_url(&pr.url).as_ref() == Some(identity) => {
            PreviewRead::Found(Box::new(pr))
        }
        Err(OneError::Cli(e)) if rate_limited(&e) => {
            let lower = e.to_ascii_lowercase();
            let retry = lower
                .split_once("retry-after:")
                .and_then(|(_, seconds)| {
                    seconds.trim_start().split(|c: char| !c.is_ascii_digit()).next()
                })
                .and_then(|seconds| seconds.parse().ok())
                .map(Duration::from_secs)
                .unwrap_or_default();
            PreviewRead::RateLimited(backoff().max(retry))
        }
        Err(e) if e.missing() == Missing::Gone => PreviewRead::Gone,
        _ => PreviewRead::Failed,
    }
}

/// How many of a commit's pipelines one read lists (T-1130): the commit's
/// own is found among a few triggers and schedules at the same sha.
const GITLAB_PIPELINES_PAGE: usize = 20;

/// A GitLab commit's newest own pipeline, by sha and, where known, on
/// `target` (T-1130: the MR's target branch for a merge commit; empty for
/// an open head, whose merge request pipelines run on a ref of their own),
/// with its run's id (zero where none is). `Unknown` when the call fails:
/// never read as green.
fn gitlab_pipeline(r: &RepoQuery, sha: &str, target: &str) -> CommitRead {
    let on = if target.is_empty() { String::new() } else { format!("&ref={}", query_word(target)) };
    let path = format!(
        "projects/{}/pipelines?sha={sha}{on}&per_page={GITLAB_PIPELINES_PAGE}",
        r.project()
    );
    let Ok(out) = r.api(&path) else {
        return (Pipeline::Unknown, 0).into();
    };
    match forge::parse_gitlab_pipelines(&out, target) {
        (pipeline, Some(id)) => named_job(r, pipeline, id),
        (pipeline, None) => (pipeline, 0).into(),
    }
}

/// GitLab pipeline `id`, its run, wait or failure named by one more read, of
/// its jobs (T-772, T-794), which gives their failed runs too (T-1960); a
/// failed read, or any other word, leaves it as it is. A wait left bare that
/// the last read named is that read's again where it is the same run
/// (`keep_waiting_jobs`, T-1065).
fn named_job(r: &RepoQuery, pipeline: Pipeline, id: u64) -> CommitRead {
    let Some(status) = pipeline.gitlab_job_status() else { return (pipeline, id).into() };
    match r.api(&format!("projects/{}/pipelines/{id}/jobs?per_page=100", r.project())) {
        Ok(jobs) => CommitRead {
            pipeline: pipeline.with_job(forge::parse_gitlab_job(&jobs, status)),
            run: id,
            failed_runs: forge::parse_gitlab_failures(&jobs),
        },
        Err(_) => (pipeline, id).into(),
    }
}

/// A merge commit's pipeline on the forge, with its run's id where the
/// forge has one: GitHub's check runs for the commit and its commit
/// statuses, the worse of the two (T-800); GitLab's newest own pipeline by
/// sha on the target branch (T-1130). `Unknown` when a call fails.
fn commit_pipeline(r: &RepoQuery, oid: &str, target: &str) -> CommitRead {
    match r.cli.forge {
        Forge::GitHub => {
            let path = &r.remote.path;
            let checks = r.api(&format!("repos/{path}/commits/{oid}/check-runs?per_page=100"));
            let Ok(checks) = checks else { return (Pipeline::Unknown, 0).into() };
            let statuses = r.api(&format!("repos/{path}/commits/{oid}/status")).unwrap_or_default();
            CommitRead {
                pipeline: forge::gh_commit_pipeline(
                    forge::parse_gh_check_runs(&checks),
                    forge::parse_gh_commit_status(&statuses),
                ),
                run: 0,
                failed_runs: forge::parse_gh_commit_failures(&checks, &statuses),
            }
        }
        Forge::GitLab => gitlab_pipeline(r, oid, target),
    }
}

/// How many of an environment's deployments one read lists: GitLab's
/// successes, among which the one that finished last runs there.
const GITLAB_DEPLOYS_PAGE: usize = 20;
/// How many of an environment's newest GitHub deployments are walked for
/// the first that succeeded, one status read each.
const GH_DEPLOYS_WALK: usize = 10;

/// What each wanted environment of a repository runs (T-801), one read per
/// environment for the whole pass rather than one per merge commit. An
/// environment whose list of deployments failed has no read, only the CLI's
/// words (T-2053): this pass knows nothing of it, and what its PRs held
/// stands.
fn environments(r: &RepoQuery, envs: &[String]) -> EnvReads {
    let mut out = EnvReads::default();
    for env in envs {
        let read = match r.cli.forge {
            Forge::GitHub => gh_environment(r, env),
            Forge::GitLab => {
                // A name may hold a space, a `+` or a `#` (T-795).
                let path = format!(
                    "projects/{}/deployments?environment={}&status=success\
                     &order_by=created_at&sort=desc&per_page={GITLAB_DEPLOYS_PAGE}",
                    r.project(),
                    query_word(env)
                );
                parsed(r.api(&path), |body| forge::parse_gitlab_env(env, body)).map(|r| (r, None))
            }
        };
        let failed = match read {
            Ok((read, partly)) => {
                out.reads.push(read);
                partly
            }
            Err(e) => Some(e),
        };
        out.failed.extend(failed.map(|e| (env.clone(), e)));
    }
    out
}

/// A CLI's answer as `parse` reads it, or why there is none: the CLI's own
/// words, or that it answered something else (T-2053).
fn parsed<T>(
    answer: Result<String, String>,
    parse: impl FnOnce(&str) -> Option<T>,
) -> Result<T, String> {
    parse(&answer?).ok_or_else(|| "the answer is not a list".to_string())
}

/// A GitHub environment's latest successful deployment: its deployments
/// newest first, and the first whose statuses hold a success. Any success
/// counts, not the newest status alone (T-800): GitHub marks a deployment
/// `inactive` once a newer one succeeds. A status read that fails, or that
/// answers no list of statuses, ends the walk with no latest, never an older deployment read as the latest, which
/// would read a merge it lacks as a rollback: what the PRs held stands
/// (`forge::deployed_after`), but the environment has a deployment, so it is
/// not `empty` (T-2052), and the CLI's words come beside the read (T-2053).
fn gh_environment(r: &RepoQuery, env: &str) -> Result<(forge::EnvRead, Option<String>), String> {
    let path = format!(
        "repos/{}/deployments?environment={}&per_page={GH_DEPLOYS_WALK}",
        r.remote.path,
        query_word(env)
    );
    let list = r.api(&path)?;
    let mut read = forge::EnvRead {
        env: env.to_string(),
        empty: forge::is_empty_list(&list),
        ..forge::EnvRead::default()
    };
    let rows = parsed(Ok(list), forge::parse_gh_deployments)?;
    for (id, named, sha) in rows {
        if named != env || sha.is_empty() {
            continue;
        }
        let statuses = format!("repos/{}/deployments/{id}/statuses?per_page=100", r.remote.path);
        let success = match parsed(r.api(&statuses), forge::parse_gh_deployment_success) {
            Ok(success) => success,
            Err(e) => return Ok((read, Some(e))),
        };
        if let Some(at) = success {
            read.latest = sha.clone();
            read.at_ms = at;
            read.seen.push(sha);
            break;
        }
    }
    Ok((read, None))
}

/// One move of a worktree's HEAD, as its reflog records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moved {
    /// The commit HEAD moved to.
    pub oid: String,
    /// The move wrote that commit (`forge::wrote_commit`): the worktree's
    /// own work, not the commit it was cut at or one a pull brought in.
    pub wrote: bool,
}

/// The stamp of a worktree's files-backend HEAD reflog.
fn reflog_stamp(dir: &Path) -> Option<FileStamp> {
    let dot = dir.join(".git");
    let gitdir = if dot.is_file() {
        let pointer = std::fs::read_to_string(&dot).ok()?;
        dir.join(pointer.trim_end_matches(['\r', '\n']).strip_prefix("gitdir: ")?)
    } else {
        dot
    };
    FileStamp::of(&gitdir.join("logs/HEAD"))
}

#[derive(Debug)]
struct SavedReflog {
    stamp: FileStamp,
    moves: Arc<[Moved]>,
}

/// One leg's in-memory cache. Workers hold the lock only to copy or replace
/// a completed read, so a busy pass never waits for the minute's git call.
#[derive(Debug, Clone, Default)]
pub struct ReflogCache(Arc<Mutex<Option<SavedReflog>>>);

impl ReflogCache {
    fn read(&self, dir: &Path) -> Option<Arc<[Moved]>> {
        let saved = || self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if !dir.is_dir() {
            saved().take();
            return None;
        }
        // Stamp before running git. A concurrent append invalidates this
        // entry on the next read. Missing stamps and failed reads retry.
        let stamp = reflog_stamp(dir);
        if let Some(hit) = saved().as_ref().filter(|r| Some(&r.stamp) == stamp.as_ref()) {
            return Some(Arc::clone(&hit.moves));
        }
        let moves = read_reflog(dir)?;
        let moves = Arc::from(moves);
        if let Some(stamp) = stamp {
            *saved() = Some(SavedReflog { stamp, moves: Arc::clone(&moves) });
        }
        Some(moves)
    }
}

/// Every commit a worktree's HEAD pointed at, newest first.
fn read_reflog(dir: &Path) -> Option<Vec<Moved>> {
    let out = crate::git::git(dir)
        .args([
            "--no-optional-locks",
            "reflog",
            "show",
            "--format=%H %gs",
            "-n",
            REFLOG_CAP,
            "HEAD",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| {
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| {
                let (oid, subject) = l.split_once(' ').unwrap_or((l, ""));
                let oid = oid.trim();
                (!oid.is_empty())
                    .then(|| Moved { oid: oid.to_string(), wrote: forge::wrote_commit(subject) })
            })
            .collect()
    })
}

/// The remote a repository's base branch is judged against, parsed: the
/// branch's own remote, else `origin`, else the one remote there is.
pub fn remote_of(repo: &Path, base: &str) -> Option<Remote> {
    remotes_of(repo, base).ok().map(|r| r.remote)
}

/// A repository's remotes as the forge reads them (T-800).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remotes {
    /// The one its base branch is judged against (`remote_of`): what is
    /// listed.
    pub remote: Remote,
    /// The repository path of every remote URL, fetch and push, on that
    /// one's host, its own first: a fork's `origin` beside its `upstream`.
    /// A PR opened against the upstream names the upstream's path, and is
    /// this repository's all the same.
    pub paths: Vec<String>,
}

/// Only a successful, empty git listing establishes that a local merge is needed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteMissing {
    NoRemotes,
    Unresolved,
}

pub type RemoteRead = Result<Remotes, RemoteMissing>;

/// `remote_of`, with every remote's path beside it (`Remotes`). One `git
/// remote -v`, which spells each URL after git's `insteadOf`, and one
/// `ssh -G` per SSH host, which names the host an `~/.ssh/config` alias
/// reaches (T-800): `git@github-work:o/r.git` is github.com's.
pub fn remotes_of(repo: &Path, base: &str) -> RemoteRead {
    let out = crate::git::git(repo)
        .args(["--no-optional-locks", "remote", "-v"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .ok_or(RemoteMissing::Unresolved)?;
    if out.stdout.is_empty() {
        return Err(RemoteMissing::NoRemotes);
    }
    let listed = String::from_utf8_lossy(&out.stdout).into_owned();
    // `<name>\t<url> (fetch|push)`.
    let urls: Vec<(&str, &str, bool)> = listed
        .lines()
        .filter_map(|l| {
            let (name, rest) = l.split_once('\t')?;
            let (url, kind) = rest.rsplit_once(' ')?;
            Some((name, url, kind == "(fetch)"))
        })
        .collect();
    let mut names: Vec<&str> = Vec::new();
    for (name, _, _) in &urls {
        if !names.contains(name) {
            names.push(name);
        }
    }
    let tracking = crate::gitstatus::remote_of(repo, base);
    let mut order: Vec<&str> = tracking.iter().map(String::as_str).collect();
    order.push("origin");
    if let [only] = names.as_slice() {
        order.push(only);
    }
    let mut hosts: HashMap<String, Option<String>> = HashMap::new();
    let mut parse = |url: &str| {
        let mut r = Remote::parse(url)?;
        if let Some(alias) = forge::ssh_alias(url) {
            let resolved = hosts.entry(alias.clone()).or_insert_with(|| ssh_hostname(&alias, None));
            if let Some(host) = resolved {
                r.host = forge::canonical_host(host);
            }
        }
        Some(r)
    };
    let remote = order
        .iter()
        .find_map(|name| {
            let (_, url, _) = urls.iter().find(|(n, _, fetch)| n == name && *fetch)?;
            parse(url)
        })
        .ok_or(RemoteMissing::Unresolved)?;
    let mut paths = vec![remote.path.clone()];
    for (_, url, _) in &urls {
        if let Some(r) = parse(url).filter(|r| r.host == remote.host) {
            if !paths.contains(&r.path) {
                paths.push(r.path);
            }
        }
    }
    Ok(Remotes { remote, paths })
}

/// The host `ssh` reaches for `alias`, by `ssh -G` (which prints the
/// resolved configuration and connects to nothing), read from `config`
/// where given, else the person's own. `None` where ssh did not answer.
pub fn ssh_hostname(alias: &str, config: Option<&Path>) -> Option<String> {
    let mut args: Vec<&str> = vec!["-G"];
    let config = config.map(|c| c.to_string_lossy().into_owned());
    if let Some(c) = &config {
        args.extend(["-F", c]);
    }
    args.extend(["--", alias]);
    let out = run_for(Path::new("ssh"), &args, None, SSH_TIMEOUT).ok()?;
    forge::ssh_config_hostname(&out)
}

/// Whether `cli` holds a signed-in account for `host` (T-800), as the
/// probe asks it: `Err` with the CLI's own words where not. For `doctor`,
/// on a shorter deadline than a sample's.
pub fn signed_in(cli: &Cli, host: &str) -> Result<(), String> {
    auth_status(cli, host, Duration::from_secs(8)).map(|_| ())
}

/// One fenced CLI call: stdout on success, the first stderr line (the
/// CLI's own words) or the timeout on failure.
fn run(bin: &Path, args: &[&str], cwd: Option<&Path>) -> Result<String, String> {
    run_for(bin, args, cwd, CALL_TIMEOUT)
}

/// `run` with its own deadline.
fn run_for(
    bin: &Path,
    args: &[&str],
    cwd: Option<&Path>,
    timeout: Duration,
) -> Result<String, String> {
    CALLS.with(|c| c.set(c.get().saturating_add(1)));
    let mut cmd = Command::new(bin);
    cmd.args(args);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    // No prompt, no pager, no colour, no update stamp of its own: the CLI
    // writes nothing on mesimon's account, and nothing waits on a tty.
    for (k, v) in [
        ("GH_NO_UPDATE_NOTIFIER", "1"),
        ("GH_PROMPT_DISABLED", "1"),
        ("GH_PAGER", "cat"),
        ("PAGER", "cat"),
        ("NO_COLOR", "1"),
        ("CLICOLOR", "0"),
        ("GLAB_CHECK_UPDATE", "false"),
        ("GLAB_NO_PROMPT", "1"),
        ("GLAB_SHOW_WHATS_NEW", "false"),
        ("GLAB_PAGER", "cat"),
        ("TERM", "dumb"),
    ] {
        cmd.env(k, v);
    }
    cmd.env_remove("GH_FORCE_TTY");
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // Its own session: no controlling tty even under a foreground daemon, and
    // a process group of its own to kill whole on the deadline.
    unsafe {
        use std::os::unix::process::CommandExt;
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let name = bin.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut child = cmd.spawn().map_err(|e| format!("{name}: {e}"))?;
    let stderr = child.stderr.take();
    let first_line = std::thread::spawn(move || {
        let Some(stderr) = stderr else { return String::new() };
        let mut first = String::new();
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            // Drain to EOF so the child never blocks on a full pipe; keep the
            // first line that says something — a deprecation notice is not it.
            let t = line.trim();
            if first.is_empty() && !t.is_empty() && !t.starts_with("DEPRECATION") {
                first = t.to_string();
            }
        }
        first
    });
    let mut stdout = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(o) = stdout.as_mut() {
            let _ = o.read_to_string(&mut s);
        }
        s
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                // SAFETY: a signal to a process group this daemon created.
                unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
                let _ = child.wait();
                let _ = first_line.join();
                let _ = reader.join();
                return Err(format!("{name} did not finish within {}s", timeout.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(e) => return Err(format!("{name}: {e}")),
        }
    };
    if !first_line.is_finished() || !reader.is_finished() {
        // The CLI may have exited while a helper still owns one of its pipes.
        // Clean up the CLI's group before waiting on the drains.
        unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
    }
    let first = first_line.join().unwrap_or_default();
    let out = reader.join().unwrap_or_default();
    if status.success() {
        Ok(out)
    } else if first.is_empty() {
        Err(format!("{name} exited {}", status.code().unwrap_or(-1)))
    } else {
        Err(mesimon_core::text::scrub_text(&first))
    }
}

/// The daemon's standing knowledge of the forge road.
#[derive(Debug, Default)]
pub struct State {
    /// Worker-owned cached reads, shared by minute, burst and turn-end looks.
    pub reflogs: HashMap<PathBuf, ReflogCache>,
    /// Per host: which CLI reads it, and the signed-in account.
    pub probes: HashMap<String, HostProbe>,
    /// Per repository directory: its remote, parsed once.
    pub remotes: HashMap<PathBuf, Option<Remote>>,
    /// The subset of cached misses where git listed zero remotes.
    pub without_remotes: HashSet<PathBuf>,
    pub reading_remotes: bool,
    /// Per repository directory: every remote's path on its remote's host
    /// (`Remotes::paths`, T-800), what a PR's `repo` is matched against.
    pub paths: HashMap<PathBuf, Vec<String>>,
    /// Each ticket's set, newest first, and when it was read.
    pub sets: HashMap<ulid::Ulid, Vec<Pr>>,
    pub at_ms: HashMap<ulid::Ulid, u64>,
    /// Every PR, by repository path and number, a ticket's reads have held
    /// since this start or in `forge.json` (T-767): a PR read again after
    /// a read that missed it, or reopened, is no opening.
    pub held: HashMap<ulid::Ulid, Vec<(String, u64)>>,
    /// The open PRs, by repository and number, whose `conflict` edge was
    /// said and not cleared (T-769): a clear is said only where its
    /// conflict was. In `forge.json` beside the sets (T-785), so a conflict
    /// said before a restart says its clear after it.
    pub conflicted: HashMap<ulid::Ulid, Vec<(String, u64)>>,
    /// A recovery-window marker per ticket (T-937): its set came back from
    /// `forge.json` and the ticket has not completed its first whole
    /// refresh since restoration. News read while it holds is owed as
    /// `late` (`after a restart`): the edge may predate this daemon. The
    /// mark is no proof that it does (one repository can answer twice
    /// while another fails, and the first one's second change is live).
    pub restored: HashSet<ulid::Ulid>,
    /// URLs the backfill found in a ticket's old transcripts (T-810), each
    /// bound as a baseline by the read that first finds its PR
    /// (`baseline`): the work is old, so its binding is no news. Memory
    /// only; a restart's backfill has nothing left to find.
    pub quiet: HashMap<ulid::Ulid, Vec<String>>,
    /// The repositories whose last call failed, with the CLI's words.
    pub errors: Vec<(String, String)>,
    /// Merge commits' pipelines as last read, by repository path and oid
    /// (T-771), each with the run it was read from where the forge gave one
    /// (T-1065, 0 otherwise): settled once passed or failed.
    pub commit_pipelines: HashMap<(String, String), (Pipeline, u64)>,
    /// The environments each merge commit was deployed to as last read
    /// (T-801): a rollback takes one away, so it is the last read's word,
    /// never a sum of every read's.
    pub deployed: HashMap<(String, String), Vec<String>>,
    /// Each ticket's answers to "does this merged head carry this tip"
    /// (T-799), as its last read stood on them; a carried tip is also on
    /// its PR in `forge.json`, which seeds this after a restart.
    pub landed: HashMap<ulid::Ulid, HashMap<LandedKey, bool>>,
    /// Git's answers to "does this deployed commit carry this merge commit"
    /// (T-801): the minute's pass's replace them, a burst's add to them.
    /// Memory only: a restart asks git again, which is cheap.
    pub carried: HashMap<CarriedKey, bool>,
    /// The last look at each repository's own list of environments
    /// (T-2052). Memory only: what a look proved is on its PRs in
    /// `forge.json`, and a restart looks once more.
    pub env_looks: HashMap<Remote, EnvLook>,
    /// Why each ticket's merged PRs have not reached an environment, as its
    /// last read found (T-2053). Memory only: the next pass finds it again.
    pub waits: HashMap<ulid::Ulid, Vec<Wait>>,
    /// The hosts a person asked to have probed again now (T-2177,
    /// `ask_again`): the next pass asks them whatever the probe's age.
    pub forced: HashSet<String>,
    pub last: Option<Instant>,
    pub last_discovery: Option<Instant>,
    /// Unix ms of the last pass that answered, for the snapshot.
    pub last_ms: u64,
    pub inflight: bool,
    pub gen: u64,
    /// Bumped, like `gen` kept, when the forge is let go: a turn's end's
    /// read asked before lands on nothing (`gen` moves with every minute's
    /// pass, which a burst outlives).
    pub epoch: u64,
    /// What each ticket's last read was taken on, and the look after its
    /// last turn (T-761): equal, the set read then still holds.
    pub basis: HashMap<ulid::Ulid, Basis>,
    pub local: HashMap<ulid::Ulid, Local>,
    /// The tickets whose turn's end asked a read (T-761), with when: a
    /// pass begun since answers them.
    pub owed: HashMap<ulid::Ulid, u64>,
    /// When each repository was last asked, by `RepoQuery::key`.
    pub asked: HashMap<String, Instant>,
    /// The latest prepared repository scope per ticket, used to avoid Git
    /// work while the burst cannot run. A new owed read can refresh it.
    pub burst_scopes: HashMap<ulid::Ulid, (u64, Vec<Remote>)>,
    /// A turn's end's read is out.
    pub burst_inflight: bool,
    /// The tickets whose own look (T-761's) is out with a forge half: not
    /// yet known whether their turn's end owes a read (T-773).
    pub looking: HashSet<ulid::Ulid>,
    /// The addresses a read by itself answered nothing for (T-859), per
    /// ticket: `held_url` reads them as answered, so a `pr create` whose PR
    /// was deleted, or a number that names none, holds no gate forever.
    /// Memory only: a restart asks once more.
    pub unfound: HashMap<ulid::Ulid, Vec<String>>,
    /// Unix ms of the last news on each ticket's pull requests (T-895): a
    /// read that changed its set, a `pr create` seen, an address written
    /// under its `Summary`. For `warm_ms()` after it the ticket is read on
    /// the busy cadence (`busy`). Memory only: a restart's first pass reads
    /// everything, and what changed while it was down warms again.
    pub warm: HashMap<ulid::Ulid, u64>,
    /// Each ticket's finished arrival held back (T-1275), until its work is
    /// what arrived. In `forge.json`: the edge that brought it is not seen
    /// again.
    pub deferred: HashMap<ulid::Ulid, Deferred>,
    /// Each ticket's arrivals already had whose proof has lapsed (`Had`,
    /// T-2055). One whose proof stands is read off the set itself. In
    /// `forge.json`: a restart must not have them again.
    pub had: HashMap<ulid::Ulid, Vec<Had>>,
}

impl State {
    /// Takes out of `edge`, the one between `old` and `new`, the arrivals the
    /// ticket has had (T-2055), and keeps those whose proof is not in `new`.
    /// What `old` had reached was had when it was read, unless it is still
    /// held back (`deferred`).
    pub fn had_already(&mut self, t: ulid::Ulid, old: &[Pr], new: &[Pr], edge: &mut Edge) {
        let mut had = self.had.remove(&t).unwrap_or_default();
        let held = self.deferred.get(&t).map(|d| d.deployed.as_slice()).unwrap_or_default();
        for env in arrived_envs(old).iter().filter(|e| !held.contains(e)) {
            had.retain(|h| h.env != *env);
            had.push(Had::of(env, old));
        }
        had.retain(|h| h.stands(new));
        let again = |env: &String| had.iter().any(|h| h.env == *env);
        edge.deployed.retain(|env| !again(env));
        edge.lacking.retain(|(_, env)| !again(env));
        let now = arrived_envs(new);
        had.retain(|h| !now.contains(&h.env));
        if !had.is_empty() {
            self.had.insert(t, had);
        }
    }

    /// Explicitly owed reads (such as a newly named PR) still run. An
    /// empty set from a partial or missing first read proves nothing. A PR
    /// set aside (T-2055) is waited for by nothing here either.
    pub fn archive_settled(&self, ticket: ulid::Ulid) -> bool {
        !self.owed.contains_key(&ticket)
            && self.sets.get(&ticket).is_some_and(|set| {
                let known = self.at_ms.contains_key(&ticket)
                    || (!set.is_empty() && self.restored.contains(&ticket));
                known && forge::counted(set).all(settled)
            })
    }

    /// Whether `set` holds an open PR its ticket's reads never held
    /// (T-767), remembering every PR of it.
    pub fn opens(&mut self, t: ulid::Ulid, set: &[Pr]) -> bool {
        let held = self.held.entry(t).or_default();
        let mut opens = false;
        for p in set {
            let id = (p.repo.clone(), p.number);
            if !held.contains(&id) {
                opens |= p.state.is_open();
                held.push(id);
            }
        }
        opens
    }

    /// Whether `t`'s recovery window (`restored`, T-937) holds for this
    /// read: its news is owed as `late`. A whole read closes the window, so
    /// the next read's news is not marked.
    pub fn since_restart(&mut self, t: ulid::Ulid, whole: bool) -> bool {
        if whole {
            self.restored.remove(&t)
        } else {
            self.restored.contains(&t)
        }
    }

    /// Keeps the conflict edges that are news (T-769): a conflict once,
    /// until a clear that follows it, which is said only where the conflict
    /// was. The first read after a restart is no baseline (T-785): what was
    /// said came back with the sets, so it is judged like any other.
    pub fn say_conflicts(&mut self, t: ulid::Ulid, edge: &mut Edge) {
        let said = self.conflicted.entry(t).or_default();
        edge.conflict.retain(|c| {
            let id = (c.repo.clone(), c.number);
            let was = said.contains(&id);
            if !c.on {
                said.retain(|s| *s != id);
                return was;
            }
            if was {
                return false;
            }
            said.push(id);
            true
        });
    }

    /// A conflict that cleared while its PR was set aside (T-2055) made no
    /// edge, so what was said of it goes here: taken back, its next conflict
    /// is news again.
    pub fn forget_aside_conflicts(&mut self, t: ulid::Ulid, set: &[Pr]) {
        if let Some(said) = self.conflicted.get_mut(&t) {
            said.retain(|(repo, number)| {
                !set.iter().any(|p| {
                    p.aside
                        && !p.conflict
                        && p.repo.eq_ignore_ascii_case(repo)
                        && p.number == *number
                })
            });
        }
    }

    /// Something reads a forge on this board: a probe found a CLI.
    pub fn present(&self) -> bool {
        self.probes.values().any(|p| p.cli.is_some())
    }

    /// Takes a pass's probe of `host`, a failed sign-in kept as it came.
    /// T-798 kept one only where the host had a CLI or held PRs, and read
    /// any other as a board of no forge; on a board that merges through
    /// pull requests, the only one that probes, every worktree's host is
    /// one the person means read (T-810), so a CLI never signed in is
    /// trouble as a lost one is.
    pub fn take_probe(&mut self, host: String, probe: HostProbe) {
        self.probes.insert(host, probe);
    }

    /// Whether a pass is due: not in flight, and the cadence passed. A
    /// repository whose call failed backs off on its own
    /// (`backing_off`, T-800): one failing repository does not slow the
    /// board's every other one.
    pub fn due(&self) -> bool {
        !self.inflight && self.last.is_none_or(|t| t.elapsed() >= every())
    }

    /// Whether the minute's pass leaves a repository out: its last call
    /// failed less than `backoff()` ago.
    pub fn backing_off(&self, key: &str) -> bool {
        self.errors.iter().any(|(k, _)| k == key)
            && self.asked.get(key).is_some_and(|t| t.elapsed() < backoff())
    }

    /// Whether a repository may be read off the minute: for a turn's end
    /// (T-761, `floor` is `BURST_MS`) or a pipeline in flight (T-781,
    /// `busy_every`): not read inside `floor`, and not one whose last call
    /// failed (the minute's backoff has it).
    pub fn due_for(&self, key: &str, floor: Duration) -> bool {
        !self.failed(key) && self.asked.get(key).is_none_or(|t| t.elapsed() >= floor)
    }

    /// Whether a repository's last call failed: the minute's backoff reads
    /// it again, and a read off the minute leaves it out (T-1317).
    pub fn failed(&self, key: &str) -> bool {
        self.errors.iter().any(|(k, _)| k == key)
    }

    /// Whether a read off the minute over `keys` waits (T-761, T-781): one
    /// of them was asked inside `floor`. A failed one is left out of the
    /// read (`failed`) and holds none of the others (T-1317): on a
    /// thirteen-repository workspace one failing repository held every
    /// busy read of the board until the minute's backoff read it again.
    pub fn burst_held(&self, keys: &[String], floor: Duration) -> bool {
        keys.iter().any(|k| !self.failed(k) && !self.due_for(k, floor))
    }

    pub fn burst_reader(&self, remote: &Remote) -> bool {
        !self.failed(&remote.key())
            && self.probes.get(&remote.host).and_then(HostProbe::reader).is_some()
    }

    /// Owed reads need all their required repositories. Busy reads can
    /// still refresh healthy pipelines when another host is unavailable.
    pub fn burst_repos_blocked(&self, repos: &[Remote], owed_only: bool) -> bool {
        if owed_only {
            repos.iter().any(|r| {
                !self.burst_reader(r)
                    && !self.probes.get(&r.host).is_some_and(HostProbe::reads_nothing)
            })
        } else {
            !repos.is_empty() && repos.iter().all(|r| !self.burst_reader(r))
        }
    }

    pub fn burst_needs_prepare(
        &self,
        ticket: ulid::Ulid,
        floor: Duration,
        owed_only: bool,
    ) -> bool {
        let Some((at_ms, repos)) = self.burst_scopes.get(&ticket) else { return true };
        if self.owed.get(&ticket).is_some_and(|since| since > at_ms) {
            return true;
        }
        let mut readers = repos.iter().filter(|r| self.burst_reader(r)).peekable();
        readers.peek().is_some()
            && !self.burst_repos_blocked(repos, owed_only)
            && readers.all(|r| self.due_for(&r.key(), floor))
    }

    /// The tickets holding an open or merged PR whose pipeline runs or
    /// waits on a person (T-781), and those warm with news (T-895,
    /// `warm`): their repositories are read every `busy_every`, so a
    /// deploy job of seconds shows on the card, and a PR that just opened
    /// or changed has its first pipeline run, its review and its merge read
    /// in seconds.
    pub fn busy(&self, now_ms: u64) -> HashSet<ulid::Ulid> {
        let window = warm_ms();
        self.sets
            .iter()
            .filter(|(_, set)| {
                set.iter().any(|p| {
                    p.state != PrState::Closed
                        && matches!(p.pipeline, Pipeline::Running(_) | Pipeline::Waiting(_))
                })
            })
            .map(|(t, _)| *t)
            .chain(
                self.warm
                    .iter()
                    .filter(|(_, at)| now_ms.saturating_sub(**at) < window)
                    .map(|(t, _)| *t),
            )
            .collect()
    }

    /// News on `t`'s pull requests at `now_ms` (T-895): the ticket is
    /// read on the busy cadence for the warm window from here.
    pub fn warm(&mut self, t: ulid::Ulid, now_ms: u64) {
        let at = self.warm.entry(t).or_insert(now_ms);
        *at = (*at).max(now_ms);
    }

    /// Drops the owed reads that are answered (T-895): a read begun since
    /// the ask landed (`at_ms`), or no forge reads this board, so nothing
    /// could; and the `unnamed`, which no read can answer — a checkout
    /// ticket whose `pr create` printed no address names nothing, and
    /// `at_ms` is written only for a ticket a query names, so one owed
    /// all the same would hold every crown wake for it `FORGE_WAIT_MS`
    /// and price a query every tick until a restart. What `answer` does
    /// as a read lands, judged again before a burst is asked, since a
    /// ticket is owed from its own moment — a Summary write, a `pr create`
    /// seen mid-turn, a look after a turn — and never from its agent's
    /// last end of turn (`fresh`), which a ticket with no agent or one
    /// mid-turn has at zero.
    pub fn settle_owed(&mut self, unnamed: &[ulid::Ulid]) {
        if self.none() {
            self.owed.clear();
            return;
        }
        let at_ms = &self.at_ms;
        self.owed
            .retain(|t, since| !unnamed.contains(t) && at_ms.get(t).is_none_or(|at| at < since));
    }

    /// The forge's verdict on a ticket is current (T-739): no forge reads
    /// this board (every remote parsed to none, or every host probed to no
    /// CLI), or the ticket's set was read since its agent's last end of
    /// turn (`turn_end`, unix ms) — the turn that may have opened the PR —
    /// or the look after that turn found nothing a read could miss
    /// (`unchanged`, T-761). Before the first probe nothing is known and
    /// nothing is fresh: the train waits a bucket.
    /// `opened` is asked only where the third clause needs it: the tick
    /// prices every owed ticket by this.
    pub fn fresh(
        &self,
        ticket: ulid::Ulid,
        turn_end: u64,
        opened: impl FnOnce() -> Vec<String>,
    ) -> bool {
        self.none()
            || self.at_ms.get(&ticket).is_some_and(|read_at| *read_at >= turn_end)
            || self.unchanged(ticket, turn_end, &opened())
    }

    /// No forge reads this board: every remote parsed to none, or every
    /// host probed to no CLI. A host whose sign-in was lost is not one
    /// (T-798): its tickets wait for it as for a repository that failed.
    pub fn none(&self) -> bool {
        !self.remotes.is_empty()
            && (self.remotes.values().all(Option::is_none)
                || (!self.probes.is_empty() && self.probes.values().all(HostProbe::reads_nothing)))
    }

    /// A read the ticket's turn's end waits for (T-773): its look is out
    /// and may find a push, or it found one and no read begun since has
    /// answered. Nothing on a board no forge reads.
    pub fn awaited(&self, ticket: ulid::Ulid) -> bool {
        !self.none() && (self.looking.contains(&ticket) || self.owed.contains_key(&ticket))
    }

    /// A read begun at `at_ms` landed with these tickets' sets: each owed
    /// since then is answered.
    pub fn answer<'a>(&mut self, tickets: impl IntoIterator<Item = &'a ulid::Ulid>, at_ms: u64) {
        for t in tickets {
            if self.owed.get(t).is_some_and(|since| at_ms >= *since) {
                self.owed.remove(t);
            }
        }
    }

    /// The set read before `ticket`'s turn ended still holds (T-761): the
    /// look after the turn found the legs' pushes as the read did, no `pr
    /// create` in a tail the cost pass has not reached, and no URL in
    /// `opened` (the ledger's now) that the read did not have.
    pub fn unchanged(&self, ticket: ulid::Ulid, turn_end: u64, opened: &[String]) -> bool {
        let (Some(basis), Some(local)) = (self.basis.get(&ticket), self.local.get(&ticket)) else {
            return false;
        };
        local.at_ms >= turn_end
            && local.pushed.is_some()
            && local.pushed == basis.pushed
            && local.tail_opened == Some(false)
            && opened.iter().all(|u| basis.opened.iter().any(|b| forge::same_url(b, u)))
    }

    /// Install the first completed read, including aliases used to match a PR.
    pub fn remember_remote(&mut self, repo: PathBuf, found: RemoteRead) {
        self.remotes.entry(repo.clone()).or_insert_with(|| match found {
            Ok(r) => {
                self.paths.insert(repo, r.paths);
                Some(r.remote)
            }
            Err(RemoteMissing::NoRemotes) => {
                self.without_remotes.insert(repo);
                None
            }
            Err(RemoteMissing::Unresolved) => None,
        });
    }

    /// Every path a PR of the repository at `dir` may name (T-800): its
    /// remote's, and its other remotes' on that host. Empty where no forge
    /// reads it.
    pub fn repo_paths(&self, dir: &Path) -> Vec<String> {
        match (self.remotes.get(dir), self.paths.get(dir)) {
            (Some(Some(_)), Some(paths)) => paths.clone(),
            (Some(Some(r)), None) => vec![r.path.clone()],
            _ => Vec::new(),
        }
    }

    /// Forgets every ticket not in `live`, in each per-ticket map.
    /// What a pass read of a merged PR's merge commit (T-771, T-801): its
    /// pipeline and that pipeline's run (T-1065), kept for the next pass
    /// where the read said one, and where it is deployed, which is this
    /// read's word.
    pub fn take_commit(&mut self, pr: &Pr) {
        if pr.state != PrState::Merged || pr.merge_oid.is_empty() {
            return;
        }
        let key = (pr.repo.clone(), pr.merge_oid.clone());
        if pr.pipeline != Pipeline::Unknown {
            self.commit_pipelines.insert(key.clone(), (pr.pipeline.clone(), pr.pipeline_run));
        }
        if pr.deployed.is_empty() {
            self.deployed.remove(&key);
        } else {
            self.deployed.insert(key, pr.deployed.clone());
        }
    }

    pub fn keep_tickets(&mut self, live: &HashSet<ulid::Ulid>) {
        self.sets.retain(|t, _| live.contains(t));
        self.at_ms.retain(|t, _| live.contains(t));
        self.held.retain(|t, _| live.contains(t));
        self.conflicted.retain(|t, _| live.contains(t));
        self.restored.retain(|t| live.contains(t));
        self.basis.retain(|t, _| live.contains(t));
        self.local.retain(|t, _| live.contains(t));
        self.owed.retain(|t, _| live.contains(t));
        self.burst_scopes.retain(|t, _| live.contains(t));
        self.landed.retain(|t, _| live.contains(t));
        self.quiet.retain(|t, _| live.contains(t));
        self.unfound.retain(|t, _| live.contains(t));
        self.warm.retain(|t, _| live.contains(t));
        self.deferred.retain(|t, _| live.contains(t));
        self.had.retain(|t, _| live.contains(t));
        self.waits.retain(|t, _| live.contains(t));
        // And the merge commits no kept set names (T-838): the two maps
        // grew by every PR ever merged, were written whole to `forge.json`
        // and copied into every pass's and burst's query.
        let named: HashSet<(String, String)> = self
            .sets
            .values()
            .flatten()
            .filter(|p| p.state == PrState::Merged && !p.merge_oid.is_empty())
            .map(|p| (p.repo.clone(), p.merge_oid.clone()))
            .collect();
        self.commit_pipelines.retain(|k, _| named.contains(k));
        self.deployed.retain(|k, _| named.contains(k));
        // A look with no merges left stays while its repository is named: it
        // is one a deployment put out of date, and an older read still out
        // must not bring the old list back (`take_looks`).
        self.env_looks.retain(|repo, look| {
            look.merges.retain(|oid| named.contains(&(repo.path.clone(), oid.clone())));
            named.iter().any(|(path, _)| *path == repo.path)
        });
    }

    /// The looks a read made (T-2052), the later one kept of each: a turn's
    /// end's read and the minute's can be out at once.
    pub fn take_looks(&mut self, looks: HashMap<Remote, EnvLook>) {
        for (key, look) in looks {
            if self.env_looks.get(&key).is_none_or(|had| had.at_ms <= look.at_ms) {
                self.env_looks.insert(key, look);
            }
        }
    }

    /// The PRs of `set` the backfill's URLs name for `t` (T-810), taken as
    /// already held: the caller reads them as its last read's too, so
    /// binding one is no opening, no feed line, no edge and no arrival.
    /// Each URL is spent on the read that finds its PR.
    pub fn baseline(&mut self, t: ulid::Ulid, set: &[Pr]) -> Vec<Pr> {
        let Some(urls) = self.quiet.get_mut(&t) else { return Vec::new() };
        let found: Vec<Pr> = set
            .iter()
            .filter(|p| urls.iter().any(|u| forge::same_url(u, &p.url)))
            .cloned()
            .collect();
        urls.retain(|u| !found.iter().any(|p| forge::same_url(u, &p.url)));
        if urls.is_empty() {
            self.quiet.remove(&t);
        }
        let held = self.held.entry(t).or_default();
        for p in &found {
            let id = (p.repo.clone(), p.number);
            if !held.contains(&id) {
                held.push(id);
            }
        }
        found
    }

    /// Whether the ticket's last read held an open PR (T-2054), a reviewed
    /// one too: the crown is told of either's merge. Never one set aside
    /// (T-2055), whose merge it is not told of.
    pub fn open_pr(&self, ticket: ulid::Ulid) -> bool {
        self.sets.get(&ticket).is_some_and(|s| forge::counted(s).any(|p| p.state.is_open()))
    }

    /// Whether an open PR of the ticket's set has the forge's conflict, one
    /// set aside (T-2055) left out: nobody is asked to resolve it.
    pub fn pr_conflict(&self, ticket: ulid::Ulid) -> bool {
        self.sets
            .get(&ticket)
            .is_some_and(|s| forge::counted(s).any(|p| p.state.is_open() && p.conflict))
    }

    /// Any PR of the ticket's own bound to it, open, merged or closed
    /// (T-778): its work goes through pull requests, and the forge merges
    /// it. A closed one stays in the set for this (T-797); a reviewed one
    /// is another ticket's work and says nothing of this one's (T-859).
    pub fn has_pr(&self, ticket: ulid::Ulid) -> bool {
        self.sets.get(&ticket).is_some_and(|s| forge::own(s).next().is_some())
    }

    /// Any PR bound to the ticket, the ticket's own or one it reviewed
    /// (T-890): what the crown follows on a ticket with no agent. A PR the
    /// crown opened itself and named under the ticket's `Summary` is read
    /// by itself and binds reviewed (T-859), and its edges are the ticket's
    /// all the same.
    pub fn carries_pr(&self, ticket: ulid::Ulid) -> bool {
        self.sets.get(&ticket).is_some_and(|s| !s.is_empty())
    }

    /// Whether the ticket's reads ever held the PR a printed URL names
    /// (T-797): in any state, a closed one included, and one a later list
    /// no longer shows. `held` holds every PR of every set.
    pub fn held_url(&self, ticket: ulid::Ulid, url: &str) -> bool {
        self.held.get(&ticket).is_some_and(|held| {
            held.iter().any(|(repo, number)| forge::url_names(url, repo, *number))
        }) || self.sets.get(&ticket).is_some_and(|s| s.iter().any(|p| forge::same_url(&p.url, url)))
            // Read by itself and found nothing (T-859): answered.
            || self
                .unfound
                .get(&ticket)
                .is_some_and(|gone| gone.iter().any(|u| forge::same_url(u, url)))
    }

    /// The ticket's merged PR for the repository at `dir` at a tip
    /// (`forge::merged_at`), under any of its remotes' paths (T-800).
    pub fn merged_at(&self, ticket: ulid::Ulid, dir: &Path, tip: &str) -> Option<&Pr> {
        let paths = self.repo_paths(dir);
        self.sets.get(&ticket).and_then(|s| forge::merged_at(s, &paths, tip))
    }

    /// The ticket's PR for the repository at `dir` closed unmerged at
    /// exactly `tip` (`forge::closed_at`, T-1301).
    pub fn closed_at(&self, ticket: ulid::Ulid, dir: &Path, tip: &str) -> Option<&Pr> {
        let paths = self.repo_paths(dir);
        self.sets.get(&ticket).and_then(|s| forge::closed_at(s, &paths, tip))
    }

    /// Everything that keeps pull requests from being read, one a target
    /// (T-2177): each host no CLI reads (T-798, T-810: its sign-in failed
    /// or no CLI is on PATH, with the fix), by name, then each repository
    /// whose last call failed. A warning each on the board, so one host's
    /// lost sign-in never hides another's rate limit.
    pub fn troubles(&self) -> Vec<Trouble> {
        let mut out: Vec<Trouble> = self
            .probes
            .iter()
            .filter_map(|(host, p)| {
                let line = p.lost.as_ref()?;
                // A host that answers 429 (GitLab's account lookup does) is
                // rate limited like a repository: asked again by the minute
                // alone, with no sign-in to offer and no check by hand.
                let limited = rate_limited(line);
                let command = forge::trouble_command(line).filter(|_| !limited);
                // The CLI's words without the fix in brackets after them,
                // which the dialog shows as a line of its own.
                let why = match line.rfind(" (").filter(|_| command.is_some()) {
                    Some(at) => line[..at].to_string(),
                    None => line.clone(),
                };
                Some(Trouble {
                    id: format!("forge:host:{host}"),
                    reason: if limited { "rate_limited" } else { forge::trouble_reason(line) },
                    target: mesimon_core::text::scrub_text(host),
                    line: line.clone(),
                    why,
                    command,
                })
            })
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        for (key, why) in &self.errors {
            // A key can come from a URL a session printed (T-795).
            let target = mesimon_core::text::scrub_text(key);
            let limited = rate_limited(why);
            let line = if limited {
                let minutes = backoff_minutes();
                format!("{target}: rate limited by the forge ∙ read again in {minutes} min")
            } else {
                format!("{target}: {why}")
            };
            out.push(Trouble {
                id: format!("forge:repo:{key}"),
                reason: if limited { "rate_limited" } else { "" },
                target,
                line,
                why: mesimon_core::text::scrub_text(why),
                command: None,
            });
        }
        out
    }

    /// A person asked for this trouble's target to be read now (T-2177):
    /// its host's probe is asked on the next pass whatever its age, its
    /// repository is taken out of its backoff. A rate-limited target is
    /// never one: `warning::rechecks` refuses it at the press, and again
    /// when the read is begun (`Daemon::launch_rechecks`).
    pub fn ask_again(&mut self, id: &str) {
        if let Some(host) = id.strip_prefix("forge:host:") {
            self.forced.insert(host.to_string());
        } else if let Some(key) = id.strip_prefix("forge:repo:") {
            self.asked.remove(key);
        }
    }

    /// The one line `ForgeStatus.trouble` carries to every client: the
    /// first of `troubles`, a lost host before a repository.
    pub fn trouble(&self) -> Option<String> {
        self.troubles().into_iter().next().map(|t| t.line)
    }
}

/// One thing that keeps pull requests from being read (`State::troubles`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trouble {
    /// `forge:host:<host>` or `forge:repo:<key>`: stable while it stands.
    pub id: String,
    /// The warnings table's reason (`core/src/warning.rs`).
    pub reason: &'static str,
    /// The host or repository, as a person names it.
    pub target: String,
    /// The one line it has always been said in.
    pub line: String,
    /// The CLI's own words.
    pub why: String,
    /// The sign-in command that fixes it, where one does.
    pub command: Option<String>,
}

/// The `daemon.log` line for a read that took `SLOW_READ` or longer
/// (T-1317), `road` naming it (`minute`, `burst`): how long, how many CLI
/// calls, over how many repositories and tickets. `None` for a quick one.
pub fn slow_read(road: &str, s: &Sample) -> Option<String> {
    (s.took >= SLOW_READ).then(|| {
        format!(
            "forge: the {road} read took {:.1} s, {} calls over {} repositories and {} tickets",
            s.took.as_secs_f64(),
            s.calls,
            s.repos.len(),
            s.sets.len()
        )
    })
}

/// The `daemon.log` lines for a read's repositories (T-1317) against the
/// errors held before it: each call that failed, with when the minute
/// reads that repository again, and each one that answers after failing.
/// A repository left out of the read (backing off) says nothing.
pub fn read_lines(before: &[(String, String)], reports: &[RepoReport]) -> Vec<String> {
    let mut lines = Vec::new();
    for r in reports {
        // A key can come from a URL a session printed (T-795).
        let key = mesimon_core::text::scrub_text(&r.key);
        let was = before.iter().any(|(k, _)| *k == r.key);
        match &r.error {
            Some(why) => {
                let why = if rate_limited(why) { "rate limited by the forge" } else { why };
                lines.push(format!(
                    "forge: {key} failed: {why} ∙ read again in {} min",
                    backoff_minutes()
                ));
            }
            None if was => lines.push(format!("forge: {key} answers again")),
            None => {}
        }
    }
    lines
}

/// `forge.json`'s schema (T-752).
pub const FORGE_SCHEMA: u32 = 1;

/// One PR as `forge.json` keeps it: the wire's words, so the file reads
/// as the snapshot does and a word this build does not know drops the PR
/// rather than the file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrRecord {
    pub forge: String,
    pub repo: String,
    pub number: u64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    pub url: String,
    pub state: String,
    pub head_oid: String,
    pub head_ref: String,
    /// The branch it targets (T-1130). Absent in an older file; the next
    /// list fills it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub target_ref: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub merge_oid: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub conflict: bool,
    pub review: String,
    pub pipeline: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub job: String,
    /// The pipeline's run (T-1065); zero, and absent, in an older file or
    /// where the forge gave none.
    #[serde(skip_serializing_if = "is_zero")]
    pub pipeline_run: u64,
    /// The pipeline's failed runs (T-1960), so a restart says none again.
    /// Absent in an older file: the first read is the baseline.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub failed_runs: Vec<JobRun>,
    pub updated_ms: u64,
    /// When it merged (T-800); zero, and absent, in an older build's file.
    #[serde(skip_serializing_if = "is_zero")]
    pub merged_ms: u64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub deployed: Vec<String>,
    /// The branch tips its merged head carries (T-799). An older file has
    /// none, and the first pass asks again.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub landed_tips: Vec<String>,
    /// The environments its repository was proven not to have (T-2052),
    /// kept so a restart takes no arrival back and makes none twice. Absent
    /// in an older file: nothing was proven.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub lacks: Vec<String>,
    /// Someone else's PR the ticket's agent reviewed (T-859). Absent in an
    /// older file, which read every PR as the ticket's own.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub reviewed: bool,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl PrRecord {
    fn of(p: &Pr) -> Self {
        PrRecord {
            forge: p.forge.word().into(),
            repo: p.repo.clone(),
            number: p.number,
            title: p.title.clone(),
            url: p.url.clone(),
            state: p.state.word().into(),
            head_oid: p.head_oid.clone(),
            head_ref: p.head_ref.clone(),
            target_ref: p.target_ref.clone(),
            merge_oid: p.merge_oid.clone(),
            conflict: p.conflict,
            review: p.review.word().into(),
            pipeline: p.pipeline.word().into(),
            job: p.pipeline.job().unwrap_or_default().into(),
            pipeline_run: p.pipeline_run,
            failed_runs: p.failed_runs.clone(),
            updated_ms: p.updated_ms,
            merged_ms: p.merged_ms,
            deployed: p.deployed.clone(),
            landed_tips: p.landed_tips.clone(),
            lacks: p.lacks.clone(),
            reviewed: p.reviewed,
        }
    }

    fn pr(self) -> Option<Pr> {
        Some(Pr {
            forge: Forge::from_word(&self.forge)?,
            state: PrState::from_word(&self.state)?,
            pipeline: Pipeline::from_words(&self.pipeline, &self.job),
            pipeline_run: self.pipeline_run,
            failed_runs: self.failed_runs,
            review: Review::from_word(&self.review),
            repo: self.repo,
            number: self.number,
            title: self.title,
            url: self.url,
            head_oid: self.head_oid,
            head_ref: self.head_ref,
            target_ref: self.target_ref,
            merge_oid: self.merge_oid,
            conflict: self.conflict,
            updated_ms: self.updated_ms,
            merged_ms: self.merged_ms,
            deployed: self.deployed,
            landed_tips: self.landed_tips,
            lacks: self.lacks,
            reviewed: self.reviewed,
            // The ticket's to say (`Ticket::prs_aside`), laid on by the reader.
            aside: false,
        })
    }
}

/// What the passes read of one merge commit: its pipeline as last read and
/// the environments it was seen reaching.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CommitRecord {
    pub repo: String,
    pub oid: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub pipeline: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub job: String,
    /// The run the pipeline was read from (T-1065); zero, and absent, in an
    /// older file or where the forge gave none.
    #[serde(skip_serializing_if = "is_zero")]
    pub pipeline_run: u64,
    /// The pipeline was read on the merge commit itself (T-2055). An older
    /// build also kept a GitHub PR's head result here, so `restore` lets go
    /// of one without it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub on_merge: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub deployed: Vec<String>,
}

/// `forge.json` (T-752): each ticket's set as the last pass read it, and
/// what the passes settled, so a restart's first snapshot carries the PRs.
/// No time in it: a quiet board writes nothing. Every field defaults, so a
/// file from an older build of this schema reads as what it held.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ForgeFile {
    pub schema_version: u32,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub sets: BTreeMap<ulid::Ulid, Vec<PrRecord>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub commits: Vec<CommitRecord>,
    /// Each ticket's PRs whose conflict was said and not cleared (T-785):
    /// `State::conflicted`, PRs its set still holds. An older file has
    /// none, and a clear of a conflict it said is then silent.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub conflicts: BTreeMap<ulid::Ulid, Vec<(String, u64)>>,
    /// `State::deferred` (T-1275), for tickets with a set. An older file has
    /// none: nothing was held.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub deferred: BTreeMap<ulid::Ulid, Deferred>,
    /// `State::had` (T-2055), for tickets with a set. An older file has
    /// none, and what its sets had reached is read off them.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub had: BTreeMap<ulid::Ulid, Vec<Had>>,
}

impl ForgeFile {
    pub fn of(state: &State) -> Self {
        let sets = state
            .sets
            .iter()
            .map(|(t, set)| (*t, set.iter().map(PrRecord::of).collect()))
            .collect();
        let mut keys: Vec<&(String, String)> =
            state.commit_pipelines.keys().chain(state.deployed.keys()).collect();
        keys.sort();
        keys.dedup();
        let commits = keys
            .into_iter()
            .map(|key| {
                let (pipeline, run) = match state.commit_pipelines.get(key) {
                    Some((p, run)) => (Some(p), *run),
                    None => (None, 0),
                };
                CommitRecord {
                    repo: key.0.clone(),
                    oid: key.1.clone(),
                    pipeline: pipeline.map(|p| p.word().to_string()).unwrap_or_default(),
                    job: pipeline.and_then(Pipeline::job).unwrap_or_default().into(),
                    pipeline_run: run,
                    on_merge: pipeline.is_some(),
                    deployed: state.deployed.get(key).cloned().unwrap_or_default(),
                }
            })
            .collect();
        let conflicts = state
            .conflicted
            .iter()
            .filter_map(|(t, said)| {
                let set = state.sets.get(t)?;
                let kept: Vec<(String, u64)> = said
                    .iter()
                    .filter(|(r, n)| set.iter().any(|p| p.repo == *r && p.number == *n))
                    .cloned()
                    .collect();
                (!kept.is_empty()).then_some((*t, kept))
            })
            .collect();
        let deferred = state
            .deferred
            .iter()
            .filter(|(t, _)| state.sets.contains_key(t))
            .map(|(t, d)| (*t, d.clone()))
            .collect();
        let had = state
            .had
            .iter()
            .filter(|(t, _)| state.sets.contains_key(t))
            .map(|(t, h)| (*t, h.clone()))
            .collect();
        ForgeFile { schema_version: FORGE_SCHEMA, sets, commits, conflicts, deferred, had }
    }

    /// No sets, at this build's schema: what an absent file reads as.
    pub fn default_of_schema() -> Self {
        ForgeFile { schema_version: FORGE_SCHEMA, ..ForgeFile::default() }
    }
}

impl State {
    /// Take a loaded `forge.json` back (T-752): the sets of the tickets the
    /// board still has, the conflicts said on them (T-785), and the settled
    /// commits. `at_ms` stays empty — it
    /// is "read live since this start", what the train's freshness and the
    /// pipeline gate wait for.
    pub fn restore(&mut self, file: ForgeFile, live: impl Fn(ulid::Ulid) -> bool) {
        // What an older file kept of a merge commit may be its PR's head
        // result (T-2055), and is let go of whoever held the PR, a deleted
        // ticket included. GitLab's list gives no head result, so a commit
        // the file has as a GitLab merge alone was read on the merge.
        let merges = |forge: Forge| -> HashSet<(String, String)> {
            let rows = file.sets.values().flatten().filter(|p| p.forge == forge.word());
            rows.map(|p| (p.repo.clone(), p.merge_oid.clone())).collect()
        };
        let (gitlab, github) = (merges(Forge::GitLab), merges(Forge::GitHub));
        for (t, records) in file.sets {
            if !live(t) {
                continue;
            }
            let set = forge::ticket_set(records.into_iter().filter_map(PrRecord::pr).collect());
            self.opens(t, &set);
            // What the file says a head carries is not asked again (T-799).
            let landed: HashMap<LandedKey, bool> = set
                .iter()
                .flat_map(|p| {
                    p.landed_tips
                        .iter()
                        .map(|tip| ((p.repo.clone(), p.head_oid.clone(), tip.clone()), true))
                })
                .collect();
            if !landed.is_empty() {
                self.landed.insert(t, landed);
            }
            self.sets.insert(t, set);
            self.restored.insert(t);
        }
        for (t, said) in file.conflicts {
            if self.sets.contains_key(&t) {
                self.conflicted.insert(t, said);
            }
        }
        for (t, held) in file.deferred {
            if self.sets.contains_key(&t) {
                self.deferred.insert(t, held);
            }
        }
        for (t, had) in file.had {
            if self.sets.contains_key(&t) {
                self.had.insert(t, had);
            }
        }
        for c in file.commits {
            let key = (c.repo, c.oid);
            let read = c.on_merge || (gitlab.contains(&key) && !github.contains(&key));
            match Pipeline::from_words(&c.pipeline, &c.job) {
                Pipeline::Unknown => {}
                _ if !read => {}
                p => {
                    self.commit_pipelines.insert(key.clone(), (p, c.pipeline_run));
                }
            }
            if !c.deployed.is_empty() {
                self.deployed.insert(key, c.deployed);
            }
        }
    }
}

/// Startup loader: the file, any notices, and whether writes are barred,
/// on the other state files' contract (`store::load_versioned`).
pub fn load_or_recover(paths: &Paths) -> (ForgeFile, Vec<Notice>, bool) {
    let (file, notices, barred) = crate::store::load_versioned(
        &paths.forge_file(),
        FORGE_SCHEMA,
        "the board's pull requests",
        "",
    );
    (file.unwrap_or_default(), notices, barred)
}

/// A ticket's set as a pass read it, with the previous read's PRs of every
/// repository that did not answer on this pass carried over (T-752,
/// T-795): one whose call failed, one on a host no CLI was found for, one
/// the pass did not list. A forge that did not answer said nothing, and a
/// card does not lose its PRs to a timeout, nor a loaded set to the first
/// pass after a restart. An open PR whose pipeline read failed keeps the
/// pipeline last read at the same head: unknown is no news. A pipeline's
/// failed runs are settled against the last read's here (`keep_failed_runs`,
/// T-1960), a first read's too. A repository
/// answers for its path in any case (T-2055), or one spelled another way
/// since would stand beside itself.
pub fn carry(old: Option<&[Pr]>, new: Vec<Pr>, answered: &HashSet<&str>) -> Vec<Pr> {
    let Some(old) = old else {
        let mut new = new;
        new.iter_mut().for_each(|p| keep_failed_runs(None, p));
        return new;
    };
    let heard = |p: &Pr| answered.iter().any(|path| path.eq_ignore_ascii_case(&p.repo));
    let kept = old.iter().filter(|p| !heard(p)).cloned();
    let mut set: Vec<Pr> = new.into_iter().filter(heard).collect();
    for p in set.iter_mut().filter(|p| p.state.is_open() && p.pipeline == Pipeline::Unknown) {
        let last = old.iter().find(|o| {
            o.repo == p.repo
                && o.number == p.number
                && o.head_oid == p.head_oid
                && o.pipeline != Pipeline::Unknown
        });
        if let Some(o) = last {
            p.pipeline = o.pipeline.clone();
            p.pipeline_run = o.pipeline_run;
        }
    }
    for p in &mut set {
        keep_failed_runs(old.iter().find(|o| same_pr(o, p)), p);
    }
    set.extend(kept);
    forge::ticket_set(set)
}

/// Whether a pass read all of a ticket's set (T-795): every repository it
/// comes from answered, or sits on a host whose probe found no CLI
/// (`no_cli`), which nothing reads. One that failed, or that the pass did
/// not list (a burst skips a host not yet probed), leaves the ticket
/// unread: not current for the train, its owed read still owed.
pub fn read_whole(
    repos: Option<&Vec<Remote>>,
    reports: &[RepoReport],
    no_cli: impl Fn(&str) -> bool,
) -> bool {
    repos.into_iter().flatten().all(|r| {
        let key = r.key();
        reports.iter().any(|x| x.key == key && x.error.is_none()) || no_cli(&r.host)
    })
}

/// `s` as one segment or value of an API path: every byte but the
/// unreserved ones percent-encoded, `/` included.
fn query_word(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `pipeline failed !1: test-linux`, bare where no job is named, and with
/// no label where none is.
fn failed_words(label: &str, job: &str) -> String {
    let at = if label.is_empty() { String::new() } else { format!(" {label}") };
    match forge::job_word(job) {
        j if j.is_empty() => format!("pipeline failed{at}"),
        j => format!("pipeline failed{at}: {j}"),
    }
}

/// `pipeline failed again !1: test-linux`: a retry's failure (T-1960).
fn failed_again_words(label: &str, job: &str) -> String {
    failed_words(&format!("again {label}"), job)
}

/// The feed's words for what changed in a ticket's set between two reads:
/// a PR newly bound, one merged or closed, a pipeline that failed or
/// passed. Nothing on the first read, which would say every old PR over.
pub fn delta(old: Option<&[Pr]>, new: &[Pr]) -> Vec<String> {
    let Some(old) = old else { return Vec::new() };
    let mut out = Vec::new();
    for pr in new {
        let label = pr.label();
        match old.iter().find(|o| o.repo == pr.repo && o.number == pr.number) {
            // A reviewed PR says so (T-859): the ticket's agent acted on
            // someone else's.
            None if pr.reviewed => {
                out.push(format!("{} {label} bound, reviewed here", pr.state.word()))
            }
            None => out.push(format!("{} {label} bound", pr.state.word())),
            Some(was) => {
                if was.state != pr.state && matches!(pr.state, PrState::Merged | PrState::Closed) {
                    out.push(format!("{} {label}", pr.state.word()));
                }
                if let Some(job) = failed_again(was, pr) {
                    out.push(failed_again_words(&label, &job));
                } else if was.pipeline != pr.pipeline {
                    match &pr.pipeline {
                        Pipeline::Failed(job) => out.push(failed_words(&label, job)),
                        Pipeline::Passed if was.pipeline != Pipeline::None => {
                            out.push(format!("pipeline passed {label}"))
                        }
                        Pipeline::Cancelled(_) => out.push(format!("pipeline cancelled {label}")),
                        _ => {}
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The edge with `old` as everything held before: a PR outside it is
    /// newly bound.
    fn edge(old: &[Pr], new: &[Pr]) -> Edge {
        let held: Vec<(String, u64)> = old.iter().map(|p| (p.repo.clone(), p.number)).collect();
        super::edge(old, new, &held, true)
    }

    /// A restart: the state as `forge.json` brings it back.
    fn restarted(s: &State) -> State {
        let text = serde_json::to_string(&ForgeFile::of(s)).unwrap();
        let mut back = State::default();
        back.restore(crate::store::parse_versioned(&text, FORGE_SCHEMA).unwrap(), |_| true);
        back
    }

    fn pr(number: u64, state: PrState, pipeline: Pipeline) -> Pr {
        Pr {
            forge: Forge::GitHub,
            repo: "o/r".into(),
            number,
            title: String::new(),
            url: format!("https://github.com/o/r/pull/{number}"),
            state,
            head_oid: "h".into(),
            head_ref: "b".into(),
            target_ref: "main".into(),
            merge_oid: String::new(),
            conflict: false,
            review: Default::default(),
            pipeline,
            pipeline_run: 0,
            failed_runs: Vec::new(),
            updated_ms: number,
            merged_ms: 0,
            deployed: Vec::new(),
            landed_tips: Vec::new(),
            lacks: Vec::new(),
            reviewed: false,
            aside: false,
        }
    }

    #[test]
    fn the_delta_says_what_moved_and_nothing_on_the_first_read() {
        let before = [
            pr(1, PrState::Open, Pipeline::Running(String::new())),
            pr(2, PrState::Open, Pipeline::None),
        ];
        let after = [
            pr(1, PrState::Merged, Pipeline::Passed),
            pr(2, PrState::Open, Pipeline::Failed("test-linux".into())),
            pr(3, PrState::Open, Pipeline::Running(String::new())),
        ];
        assert!(delta(None, &after).is_empty());
        assert_eq!(
            delta(Some(&before), &after),
            ["merged #1", "pipeline passed #1", "pipeline failed #2: test-linux", "open #3 bound"]
        );
        let bare = [pr(2, PrState::Open, Pipeline::Failed(String::new()))];
        assert_eq!(delta(Some(&before), &bare), ["pipeline failed #2"]);
    }

    /// T-797: a closed PR stays in the set. The feed says the closing, the
    /// other PR merging beside it is the ticket's arrival, a closed PR
    /// alone arrives nowhere, and a URL its ticket's reads ever held is
    /// read, by number and path, whatever the case of the remote's path.
    #[test]
    fn a_closed_pr_stays_and_waits_for_nothing() {
        let open = [
            pr(1, PrState::Open, Pipeline::Running(String::new())),
            pr(2, PrState::Open, Pipeline::None),
        ];
        let closed = forge::ticket_set(vec![pr(2, PrState::Closed, Pipeline::Failed("t".into()))]);
        let mut merged = pr(1, PrState::Merged, Pipeline::Passed);
        merged.merge_oid = "m1".into();
        let now = forge::ticket_set(vec![merged, closed[0].clone()]);
        // Newest first: #2 closed after #1 merged.
        assert_eq!(delta(Some(&open), &now), ["closed #2", "merged #1", "pipeline passed #1"]);
        let e = edge(&open, &now);
        assert!(e.merged, "the open one merged; the closed one waits for nothing");
        assert!(e.failed.is_none(), "a closed PR's pipeline is none");
        assert!(!edge(&open[1..], &closed).merged, "closing alone merges nothing");
        assert!(!edge(&now, &now).merged);

        let mut s = State::default();
        let t = ulid::Ulid::new();
        s.opens(t, &closed);
        s.sets.insert(t, closed);
        assert!(s.has_pr(t));
        assert!(s.held_url(t, "https://github.com/o/r/pull/2"));
        assert!(s.held_url(t, "https://github.com/O/R/pull/2"));
        assert!(!s.held_url(t, "https://github.com/o/r/pull/3"));
        assert!(!s.held_url(ulid::Ulid::new(), "https://github.com/o/r/pull/2"));
    }

    #[test]
    fn the_edge_between_two_reads_names_what_a_column_waits_for() {
        let mut m = pr(1, PrState::Merged, Pipeline::Passed);
        m.merge_oid = "m1".into();
        let old = [pr(1, PrState::Open, Pipeline::Running(String::new()))];
        let e = edge(&old, &[m.clone()]);
        assert!(e.merged && e.opened.is_empty() && e.deployed.is_empty());
        assert!(!e.passed, "the merge commit's pipeline is no pass (T-767)");
        m.deployed = vec!["staging".into()];
        let e = edge(&[pr(1, PrState::Merged, Pipeline::Passed)], &[m.clone()]);
        assert_eq!(e.deployed, ["staging"]);
        assert!(!e.merged, "merged before too");
        let e = edge(&[m.clone()], &[pr(2, PrState::Open, Pipeline::None), m.clone()]);
        assert!(!e.opened.is_empty() && !e.merged, "a follow-up PR opens");
        assert!(!edge(&[], &[]).any());
    }

    /// An environment read: `env` runs `latest`, seen deployed alone.
    fn runs(env: &str, latest: &str) -> forge::EnvRead {
        forge::EnvRead {
            env: env.into(),
            latest: latest.into(),
            at_ms: 0,
            seen: vec![latest.to_string()],
            empty: false,
        }
    }

    /// T-771: two merged PRs on one ticket keep each its own merge commit's
    /// pipeline and deployments; the newer one's reads do not clear the
    /// older one's, and a settled PR's pipeline is never read again. Every
    /// merged PR's deployments are judged on every pass (T-801).
    #[test]
    fn each_merged_pr_keeps_its_own_pipeline_and_deployments() {
        let merged = |number: u64, oid: &str, updated_ms: u64| {
            let mut p = pr(number, PrState::Merged, Pipeline::Unknown);
            p.forge = Forge::GitLab;
            p.merge_oid = oid.into();
            p.updated_ms = updated_ms;
            p
        };
        let now = 10 * SUPERSEDED_READ_MS;
        let key = |oid: &str| ("o/r".to_string(), oid.to_string());
        let mut q =
            Query { envs: vec!["staging".into(), "production".into()], ..Default::default() };
        q.commit_pipelines.insert(key("m1"), (Pipeline::Passed, 0));
        q.deployed.insert(key("m1"), vec!["staging".into(), "production".into()]);
        let mut set = [merged(2, "m2", now - 1000), merged(1, "m1", now - 2000)];
        let mut asked: Vec<String> = Vec::new();
        let mut deploys: Vec<String> = Vec::new();
        merged_reads(
            &mut set,
            &q,
            now,
            |p| {
                asked.push(p.merge_oid.clone());
                (Pipeline::Running(String::new()), 0)
            },
            |p| {
                deploys.push(p.merge_oid.clone());
                // Staging runs m2; production's read failed.
                vec![runs("staging", "m2")]
            },
            // Neither commit is here: git cannot say.
            |_, _| None,
        );
        assert_eq!(asked, ["m2"], "a passed pipeline is settled");
        assert_eq!(deploys, ["m2", "m1"], "every merged PR's deployments are judged");
        assert_eq!(
            (&set[0].pipeline, &set[0].deployed[..]),
            (&Pipeline::Running(String::new()), &["staging".to_string()][..])
        );
        assert_eq!(set[1].pipeline, Pipeline::Passed, "the older PR keeps its own");
        assert_eq!(set[1].deployed, ["staging", "production"], "what git cannot undo stands");

        // An unsettled older PR is read while its merge is recent, and keeps
        // what was read once the day is past; a failed read is no reading.
        q.commit_pipelines.insert(key("m1"), (Pipeline::Running(String::new()), 0));
        q.deployed.insert(key("m1"), vec!["staging".into()]);
        let mut set = [merged(2, "m2", now - 1000), merged(1, "m1", now - 2000)];
        let mut asked = 0;
        merged_reads(
            &mut set,
            &q,
            now,
            |_| {
                asked += 1;
                (Pipeline::Unknown, 0)
            },
            |_| Vec::new(),
            |_, _| None,
        );
        assert_eq!(asked, 2);
        assert_eq!(
            set[1].pipeline,
            Pipeline::Running(String::new()),
            "an unanswered call keeps the last read"
        );
        assert_eq!(set[1].deployed, ["staging"], "no environment read: what was stands");
        let mut set = [merged(2, "m2", now - 1000), merged(1, "m1", now - SUPERSEDED_READ_MS)];
        let asked = std::cell::RefCell::new(Vec::<String>::new());
        merged_reads(
            &mut set,
            &q,
            now,
            |p| {
                asked.borrow_mut().push(p.merge_oid.clone());
                (Pipeline::Passed, 0)
            },
            |_| Vec::new(),
            |_, _| None,
        );
        assert_eq!(*asked.borrow(), ["m2"], "a superseded day-old merge's pipeline is not read");
        assert_eq!(set[1].pipeline, Pipeline::Running(String::new()));
        assert_eq!(set[1].deployed, ["staging"]);
        // No column waits for a deployment: nothing is read, nothing drops.
        let quiet = Query { envs: Vec::new(), ..q.clone() };
        let mut set = [merged(1, "m1", now - 2000)];
        merged_reads(
            &mut set,
            &quiet,
            now,
            |_| (Pipeline::Passed, 0),
            |_| panic!("read"),
            |_, _| None,
        );
        assert_eq!(set[0].deployed, ["staging"]);

        // The newer PR reaching an environment the older one stands in is
        // news; the older one's standing deployment is not said again.
        let mut one = merged(1, "m1", 1);
        one.pipeline = Pipeline::Passed;
        one.deployed = vec!["staging".into(), "production".into()];
        let two = merged(2, "m2", 2);
        let mut two_deployed = two.clone();
        two_deployed.deployed = vec!["staging".into()];
        let old = [two.clone(), one.clone()];
        let new = [two_deployed, one];
        let e = edge(&old, &new);
        assert_eq!(e.deployed, ["staging"]);
        assert_eq!(e.news(&new), ["deployed to staging !2"]);
        assert!(edge(&new, &new).deployed.is_empty());
    }

    /// T-801, forge lab run 4: !13 and !15 merged and were never deployed
    /// by their own pipelines; production then ran !14's merge commit, which
    /// carries both. Each PR reads deployed, the crown hears each, and the
    /// ticket arrives. Where the history is not here only the exact commit
    /// counts; a rollback takes production back off both, and nothing moves
    /// the ticket out.
    #[test]
    fn a_batched_deploy_brings_every_merged_pr_it_carries() {
        let merged = |number: u64, oid: &str| {
            let mut p = pr(number, PrState::Merged, Pipeline::Waiting("deploy:production".into()));
            p.forge = Forge::GitLab;
            p.merge_oid = oid.into();
            p.merged_ms = number;
            p.deployed = vec!["staging".into()];
            p
        };
        let key = |oid: &str| ("o/r".to_string(), oid.to_string());
        let mut q =
            Query { envs: vec!["staging".into(), "production".into()], ..Default::default() };
        q.deployed.insert(key("e1b"), vec!["staging".into()]);
        q.deployed.insert(key("4e1"), vec!["staging".into()]);
        let old = [merged(15, "4e1"), merged(13, "e1b")];
        // ddc carries both merges; staging still runs !15's.
        let history = |merge: &str, latest: &str| match (merge, latest) {
            ("e1b" | "4e1", "ddc") | ("e1b", "4e1") => Some(true),
            (_, "old") => Some(false),
            _ => None,
        };
        let read = |q: &Query, prod: &str, git: &dyn Fn(&str, &str) -> Option<bool>| {
            let mut set = old.clone();
            merged_reads(
                &mut set,
                q,
                0,
                |p| (p.pipeline.clone(), 0),
                |_| vec![runs("staging", "4e1"), runs("production", prod)],
                |p, latest| git(&p.merge_oid, latest),
            );
            set
        };
        let new = read(&q, "ddc", &history);
        assert_eq!(new[0].deployed, ["staging", "production"]);
        assert_eq!(new[1].deployed, ["staging", "production"], "!13 by ancestry");
        assert_eq!(new[1].pipeline, old[1].pipeline, "a waiting job is never read as passed");
        let e = edge(&old, &new);
        assert_eq!(e.deployed, ["production"], "every merged PR is there");
        assert_eq!(e.news(&new), ["deployed to production !15", "deployed to production !13"]);

        // The history not fetched: only the exact commit counts.
        let none = |_: &str, _: &str| -> Option<bool> { None };
        let unfetched = read(&q, "ddc", &none);
        assert!(unfetched.iter().all(|p| p.deployed == ["staging"]), "{unfetched:?}");
        assert!(edge(&old, &unfetched).deployed.is_empty());
        // One PR there and one not: no arrival, the one is heard.
        let only = |m: &str, l: &str| (m == "e1b" && l == "ddc").then_some(true);
        let half = read(&q, "ddc", &only);
        let e = edge(&old, &half);
        assert!(e.deployed.is_empty(), "!15 is not on production");
        assert_eq!(e.news(&half), ["deployed to production !13"]);

        // A rollback: production runs a commit carrying neither.
        for p in &new {
            q.deployed.insert(key(&p.merge_oid), p.deployed.clone());
        }
        let back = read(&q, "old", &history);
        assert!(back.iter().all(|p| p.deployed == ["staging"]), "{back:?}");
        let e = edge(&new, &back);
        assert!(e.deployed.is_empty() && e.reached.is_empty(), "a lost deploy is no edge: {e:?}");
        assert!(!e.any(), "nothing moves the card back");
        // Production deploys it again: heard again, the ticket arrives again.
        let again = edge(&back, &new);
        assert_eq!(again.deployed, ["production"]);
    }

    /// T-800: a merge commit's failure or cancel is read again while its
    /// merge is young, so a retried run that passed reads passed, and
    /// settles once the day is past; the newest merged PR is the one that
    /// merged last, whatever a comment did to the older one's time.
    #[test]
    fn a_failed_merge_pipeline_is_read_again_while_young() {
        let now = 10 * SUPERSEDED_READ_MS;
        let merged = |number: u64, oid: &str, merged_ms: u64, updated_ms: u64| {
            let mut p = pr(number, PrState::Merged, Pipeline::Unknown);
            p.merge_oid = oid.into();
            p.merged_ms = merged_ms;
            p.updated_ms = updated_ms;
            p
        };
        let key = |oid: &str| ("o/r".to_string(), oid.to_string());
        let mut q = Query::default();
        for last in [Pipeline::Failed("deploy".into()), Pipeline::Cancelled(String::new())] {
            q.commit_pipelines.insert(key("m1"), (last.clone(), 0));
            let mut set = [merged(1, "m1", now - 60_000, now - 60_000)];
            merged_reads(&mut set, &q, now, |_| (Pipeline::Passed, 0), |_| Vec::new(), |_, _| None);
            assert_eq!(set[0].pipeline, Pipeline::Passed, "{last:?} retried green reads green");
            let mut set = [merged(1, "m1", now - 60_000, now - 60_000)];
            merged_reads(
                &mut set,
                &q,
                now,
                |_| (Pipeline::Unknown, 0),
                |_| Vec::new(),
                |_, _| None,
            );
            assert_eq!(set[0].pipeline, last, "an unanswered read keeps the last");
            let mut set = [merged(1, "m1", now - SUPERSEDED_READ_MS, now)];
            let mut asked = 0;
            merged_reads(
                &mut set,
                &q,
                now,
                |_| {
                    asked += 1;
                    (Pipeline::Passed, 0)
                },
                |_| Vec::new(),
                |_, _| None,
            );
            assert_eq!((asked, &set[0].pipeline), (0, &last), "settled a day after its merge");
        }
        q.commit_pipelines.insert(key("m1"), (Pipeline::Passed, 0));
        let mut set = [merged(1, "m1", now - 60_000, now - 60_000)];
        merged_reads(
            &mut set,
            &q,
            now,
            |_| (Pipeline::Failed(String::new()), 0),
            |_| Vec::new(),
            |_, _| None,
        );
        assert_eq!(set[0].pipeline, Pipeline::Passed, "a pass is settled at once");

        // #1 merged two days ago and was commented on just now: #2, merged
        // yesterday, is the newest, and #1 is superseded and old.
        q.commit_pipelines.clear();
        let mut set = [
            merged(1, "m1", now - 2 * SUPERSEDED_READ_MS, now - 1000),
            merged(2, "m2", now - SUPERSEDED_READ_MS - 1000, now - SUPERSEDED_READ_MS - 1000),
        ];
        let mut asked: Vec<String> = Vec::new();
        merged_reads(
            &mut set,
            &q,
            now,
            |p| {
                asked.push(p.merge_oid.clone());
                (Pipeline::Passed, 0)
            },
            |_| Vec::new(),
            |_, _| None,
        );
        assert_eq!(asked, ["m2"], "the PR that merged last is read, the commented one is not");
        let mut one = set[0].clone();
        one.deployed = vec!["staging".into()];
        let mut two = set[1].clone();
        two.deployed = vec!["production".into()];
        assert!(
            arrived_envs(&[one.clone(), two.clone()]).is_empty(),
            "every merged PR stands somewhere else (T-801)"
        );
        one.deployed.push("production".into());
        assert_eq!(arrived_envs(&[one, two]), ["production"]);
    }

    /// T-767: with every PR merged, the merge commit's pipeline passing is
    /// the deploy run finishing — no `passed`, no `pipeline passed` words,
    /// the deployment as before; an open PR's pass is one.
    #[test]
    fn a_merged_commits_pipeline_passing_is_no_pass() {
        let merged = |pipeline: Pipeline, deployed: &[&str]| {
            let mut p = pr(1, PrState::Merged, pipeline);
            p.forge = Forge::GitLab;
            p.merge_oid = "m1".into();
            p.deployed = deployed.iter().map(|d| d.to_string()).collect();
            p
        };
        let running = [merged(Pipeline::Running(String::new()), &["staging"])];
        let after = [merged(Pipeline::Passed, &["staging", "production"])];
        let e = edge(&running, &after);
        assert!(!e.passed);
        assert_eq!(e.deployed, ["production"]);
        assert_eq!(e.news(&after), ["deployed to production !1"]);
        let waiting = [merged(Pipeline::Waiting("deploy:production".into()), &["staging"])];
        let e = edge(&waiting, &after);
        assert!(!e.passed && e.waiting.is_none() && e.stopped.is_empty());
        assert_eq!(e.news(&after), ["deployed to production !1"]);
        // A merged commit's job stopping on a person is still heard, as
        // that PR's own (T-782).
        let e = edge(&running, &waiting);
        assert!(e.waiting.is_none());
        assert_eq!(e.stopped, [("!1".to_string(), "deploy:production".to_string())]);
        assert_eq!(e.news(&waiting), ["waiting on deploy:production !1"]);
        // One open PR passing beside a merged one: a pass, by its label.
        let open = |pipeline: Pipeline| {
            let mut p = pr(2, PrState::Open, pipeline);
            p.forge = Forge::GitLab;
            p
        };
        let before =
            [open(Pipeline::Running(String::new())), merged(Pipeline::Running(String::new()), &[])];
        let now = [open(Pipeline::Passed), merged(Pipeline::Running(String::new()), &[])];
        let e = edge(&before, &now);
        assert!(e.passed);
        assert_eq!(e.news(&now), ["pipeline passed !2"]);
        // A follow-up PR opening green on a merged, passed set is a pass too.
        let done = [merged(Pipeline::Passed, &[])];
        let e = edge(&done, &[open(Pipeline::Passed), merged(Pipeline::Passed, &[])]);
        assert!(e.passed && !e.opened.is_empty());
    }

    #[test]
    fn merged_pass_news_is_per_commit_and_never_an_arrival() {
        for forge in [Forge::GitHub, Forge::GitLab] {
            let mut p = pr(1, PrState::Merged, Pipeline::Running(String::new()));
            p.forge = forge;
            p.merge_oid = "merge-one".into();
            let old = [p.clone()];
            p.pipeline = Pipeline::Passed;
            let new = [p.clone()];
            let e = super::edge(&old, &new, &[], false);
            assert_eq!(e.news(&new), [format!("merged pipeline passed {}", p.label())]);
            assert!(!e.passed && !e.merged && e.deployed.is_empty());
            assert!(!super::edge(&new, &new, &[], false).any(), "said once");
            assert!(!super::edge(&old, &new, &[], true).any(), "environments replace pass news");
            let mut open = p.clone();
            open.state = PrState::Open;
            assert_eq!(
                super::edge(&[open], &new, &[], false).merged_passed,
                [p.label()],
                "the open pipeline passing never hides the merge commit's pass"
            );
            p.merge_oid = "merge-two".into();
            assert_eq!(
                super::edge(&new, &[p.clone()], &[], false).merged_passed,
                [p.label()],
                "another merge commit is another pass"
            );
            p.merge_oid.clear();
            assert!(super::edge(&old, &[p], &[], false).merged_passed.is_empty());
        }
    }

    /// T-767: an opening is a PR the ticket's reads never held; one read
    /// again after a read that missed it, or a baseline's, is not.
    #[test]
    fn an_opening_is_said_once() {
        let mut s = State::default();
        let t = ulid::Ulid::new();
        let one = pr(1, PrState::Open, Pipeline::Running(String::new()));
        assert!(s.opens(t, std::slice::from_ref(&one)), "the first read holds it");
        assert!(!s.opens(t, std::slice::from_ref(&one)));
        assert!(!s.opens(t, &[]));
        assert!(!s.opens(t, std::slice::from_ref(&one)), "back after a read that missed it");
        let two = pr(2, PrState::Merged, Pipeline::Passed);
        assert!(!s.opens(t, &[two, one.clone()]), "a merged PR opens nothing");
        assert!(s.opens(t, &[pr(3, PrState::Draft, Pipeline::None), one]));
        assert!(!s.opens(ulid::Ulid::new(), &[]));
    }

    /// T-768: a ticket with a PR on two repositories arrives as its least
    /// advanced PR: one merged and deployed beside one open is neither
    /// merged nor deployed, both merged and one deployed is merged and not
    /// deployed, both deployed is deployed. The crown hears each PR's
    /// deployment as it comes.
    #[test]
    fn a_ticket_arrives_as_its_least_advanced_pr() {
        let gl = |repo: &str, n: u64, state: PrState, deployed: &[&str]| {
            let mut p = pr(n, state, Pipeline::Passed);
            p.forge = Forge::GitLab;
            p.repo = repo.into();
            p.merge_oid = if state == PrState::Merged { format!("m{n}") } else { String::new() };
            p.deployed = deployed.iter().map(|d| d.to_string()).collect();
            p
        };
        let open = [gl("g/web", 1, PrState::Open, &[]), gl("g/api", 3, PrState::Open, &[])];
        let web =
            [gl("g/web", 1, PrState::Merged, &["staging"]), gl("g/api", 3, PrState::Open, &[])];
        let e = edge(&open, &web);
        assert!(!e.merged && e.deployed.is_empty(), "api's !3 is open: {e:?}");
        assert_eq!(e.news(&web), ["merged !1", "deployed to staging !1"]);
        let both =
            [gl("g/web", 1, PrState::Merged, &["staging"]), gl("g/api", 3, PrState::Merged, &[])];
        let e = edge(&web, &both);
        assert!(e.merged && e.deployed.is_empty(), "api's merge commit is not on staging: {e:?}");
        assert_eq!(e.news(&both), ["merged !3"]);
        let staged = [
            gl("g/web", 1, PrState::Merged, &["staging"]),
            gl("g/api", 3, PrState::Merged, &["staging"]),
        ];
        let e = edge(&both, &staged);
        assert!(!e.merged);
        assert_eq!(e.deployed, ["staging"]);
        assert_eq!(e.news(&staged), ["deployed to staging !3"]);
        // web on production first: heard, and no arrival until api is too.
        let prod = [
            gl("g/web", 1, PrState::Merged, &["staging", "production"]),
            gl("g/api", 3, PrState::Merged, &["staging"]),
        ];
        let e = edge(&staged, &prod);
        assert!(e.deployed.is_empty());
        assert_eq!(e.news(&prod), ["deployed to production !1"]);
        let all = [
            gl("g/web", 1, PrState::Merged, &["staging", "production"]),
            gl("g/api", 3, PrState::Merged, &["staging", "production"]),
        ];
        assert_eq!(edge(&prod, &all).deployed, ["production"]);
        // An older merged PR on a repository must be there too (T-801): the
        // newest one's deploy stands for it only where git said it carries
        // it, which put the environment on the older PR's own row.
        let older = [all[0].clone(), all[1].clone(), gl("g/api", 2, PrState::Merged, &[])];
        assert!(edge(&both, &older).deployed.is_empty());
        let carried = [
            all[0].clone(),
            all[1].clone(),
            gl("g/api", 2, PrState::Merged, &["staging", "production"]),
        ];
        assert_eq!(edge(&both, &carried).deployed, ["staging", "production"]);
        // A pass is every open PR's.
        let running = [gl("g/web", 1, PrState::Open, &[]), {
            let mut p = gl("g/api", 3, PrState::Open, &[]);
            p.pipeline = Pipeline::Running(String::new());
            p
        }];
        assert!(!edge(&running, &running).passed);
        assert!(edge(&running, &open).passed);
    }

    /// T-780: a push the forge ran and passed between two reads is a new
    /// commit's pass, though the read before passed too; the same head
    /// passing again is none.
    #[test]
    fn a_pass_on_a_moved_head_is_an_edge() {
        let was = [pr(5, PrState::Open, Pipeline::Passed)];
        let mut pushed = was.clone();
        pushed[0].head_oid = "h2".into();
        assert!(!edge(&was, &was).passed);
        let e = edge(&was, &pushed);
        assert!(e.passed);
        assert_eq!(e.news(&pushed), ["pipeline passed #5"]);
        pushed[0].pipeline = Pipeline::Running(String::new());
        assert!(!edge(&was, &pushed).passed);
    }

    /// T-757: a PR read open and then merged is `landed`, by label, and the
    /// crown hears `merged !2` — a later PR's too, beside one merged before.
    #[test]
    fn a_pr_that_merges_lands_by_its_label() {
        let gl = |n: u64, state: PrState| {
            let mut p = pr(n, state, Pipeline::Passed);
            p.forge = Forge::GitLab;
            p
        };
        let (one, two) = (gl(1, PrState::Merged), gl(2, PrState::Open));
        let after = [gl(2, PrState::Merged), one.clone()];
        let e = edge(&[two.clone(), one.clone()], &after);
        assert_eq!(e.landed, ["!2"]);
        assert!(e.any());
        assert_eq!(e.news(&after), ["merged !2"]);
        // Merged on both reads, or first read merged: no landing.
        assert!(edge(&after, &after).landed.is_empty());
        assert_eq!(edge(std::slice::from_ref(&two), &after).landed, ["!2"]);
        assert!(edge(&[], &after).landed.is_empty(), "never read open");
        // The caller keeps it out where the flags say the merge.
        let mut quiet = edge(&[two], &after);
        quiet.landed.clear();
        assert!(quiet.news(&after).is_empty());
    }

    /// T-744: each edge the crown hears, in its words, naming its PR — and
    /// nothing for a first read's facts, an opening, or a comment.
    #[test]
    fn the_crown_hears_each_forge_edge_by_its_pr() {
        let gl = |n: u64, pipeline: Pipeline| {
            let mut p = pr(n, PrState::Open, pipeline);
            p.forge = Forge::GitLab;
            p
        };
        let running = gl(1, Pipeline::Running(String::new()));
        let words = |old: &[Pr], new: &[Pr]| edge(old, new).news(new);
        assert_eq!(
            words(std::slice::from_ref(&running), &[gl(1, Pipeline::Passed)]),
            ["pipeline passed !1"]
        );
        let e = edge(
            std::slice::from_ref(&running),
            &[gl(1, Pipeline::Waiting("deploy:production".into()))],
        );
        assert_eq!(e.waiting.as_deref(), Some("deploy:production"));
        assert_eq!(
            e.news(&[gl(1, Pipeline::Waiting("deploy:production".into()))]),
            ["waiting on deploy:production !1"]
        );
        // A manual job GitLab named nothing for; the same wait read twice
        // is no second edge.
        let manual = gl(1, Pipeline::Waiting(String::new()));
        assert_eq!(
            words(std::slice::from_ref(&running), std::slice::from_ref(&manual)),
            ["waiting on a manual job !1"]
        );
        assert!(words(std::slice::from_ref(&manual), std::slice::from_ref(&manual)).is_empty());
        assert_eq!(
            words(std::slice::from_ref(&running), &[gl(1, Pipeline::Failed("test".into()))]),
            ["pipeline failed !1: test"]
        );
        let mut conflicted = gl(1, Pipeline::Running(String::new()));
        conflicted.conflict = true;
        assert_eq!(
            words(std::slice::from_ref(&running), std::slice::from_ref(&conflicted)),
            ["conflict !1"]
        );
        assert_eq!(
            words(std::slice::from_ref(&conflicted), std::slice::from_ref(&running)),
            ["conflict cleared !1"]
        );
        let mut approved = gl(1, Pipeline::Running(String::new()));
        approved.review = Review::Approved;
        assert_eq!(
            words(std::slice::from_ref(&running), std::slice::from_ref(&approved)),
            ["review approved !1"]
        );
        let mut asked = approved.clone();
        asked.review = Review::ChangesRequested;
        assert_eq!(words(std::slice::from_ref(&approved), &[asked]), ["changes requested !1"]);
        let mut required = approved.clone();
        required.review = Review::Required;
        assert!(
            words(std::slice::from_ref(&approved), &[required]).is_empty(),
            "a dismissal is no verdict"
        );
        // A comment moves `updated_ms` alone: no edge.
        let mut touched = running.clone();
        touched.updated_ms += 1000;
        assert!(!edge(std::slice::from_ref(&running), &[touched]).any());
        // A PR bound already conflicted and approved says both (T-769);
        // bound running and clean, its opening alone, which is not news.
        let mut fresh = gl(2, Pipeline::Running(String::new()));
        fresh.conflict = true;
        fresh.review = Review::Approved;
        let e = edge(std::slice::from_ref(&running), &[fresh.clone(), running.clone()]);
        assert!(!e.opened.is_empty());
        assert_eq!(e.news(&[fresh, running.clone()]), ["conflict !2", "review approved !2"]);
        let quiet = gl(2, Pipeline::Running(String::new()));
        let e = edge(std::slice::from_ref(&running), &[quiet.clone(), running.clone()]);
        assert!(!e.opened.is_empty());
        assert!(e.news(&[quiet, running.clone()]).is_empty());
        // The merge commit reached an environment; several edges on one
        // pass are one list.
        let mut merged = gl(1, Pipeline::Passed);
        merged.state = PrState::Merged;
        let mut deployed = merged.clone();
        deployed.deployed = vec!["staging".into()];
        assert_eq!(words(std::slice::from_ref(&merged), &[deployed]), ["deployed to staging !1"]);
        let mut both = gl(1, Pipeline::Passed);
        both.review = Review::Approved;
        assert_eq!(
            words(std::slice::from_ref(&running), &[both]),
            ["pipeline passed !1", "review approved !1"]
        );
    }

    /// T-769, finding 4: a PR bound with a settled state says it as its
    /// first edge — a pipeline passed, failed or waiting beside a set whose
    /// own edge does not name it, a conflict, a verdict — and one read
    /// again after a read that missed it says nothing.
    /// T-1065: a wait whose job read named nothing, between two reads that
    /// named it, is the same wait, open or merged and across a restart; a
    /// new run, a new commit, another job, or a name first heard is news.
    #[test]
    fn a_wait_its_job_read_missed_is_the_same_wait() {
        let job = "smoke:staging";
        let gl = |state: PrState, waits: &str, run: u64| {
            let mut p = pr(1, state, Pipeline::Waiting(waits.into()));
            p.forge = Forge::GitLab;
            if state == PrState::Merged {
                p.merge_oid = "m".into();
            }
            p.pipeline_run = run;
            p
        };
        // One pass: the read kept against what the board held, and the
        // crown's words for it.
        let pass = |held: &[Pr], read: Pr| {
            let mut set = vec![read];
            keep_waiting_jobs(held, &mut set);
            let words = edge(held, &set).news(&set);
            (set, words)
        };
        let restart = |set: &[Pr]| {
            let t = ulid::Ulid::new();
            let mut s = State::default();
            s.sets.insert(t, set.to_vec());
            restarted(&s).sets.remove(&t).unwrap()
        };
        for state in [PrState::Open, PrState::Merged] {
            let named = gl(state, job, 44);
            let held = restart(std::slice::from_ref(&named));
            assert_eq!(
                held,
                std::slice::from_ref(&named),
                "{state:?}: the run comes back with forge.json"
            );
            let (set, words) = pass(&held, gl(state, "", 44));
            assert_eq!(set, std::slice::from_ref(&named), "{state:?}");
            assert!(words.is_empty(), "{state:?}: {words:?}");
            let (_, words) = pass(&restart(&set), named.clone());
            assert!(words.is_empty(), "{state:?}: {words:?}");
            // A run one read does not know is no proof of the same run, the
            // commit alone neither: an older file's record, and a read that
            // gave none.
            let mut unrun = named.clone();
            unrun.pipeline_run = 0;
            let (set, words) = pass(&[unrun], gl(state, "", 44));
            assert_eq!(set[0].pipeline, Pipeline::Waiting(String::new()), "{state:?}");
            assert_eq!(words, ["waiting on a manual job !1"], "{state:?}");
            let (set, words) = pass(std::slice::from_ref(&named), gl(state, "", 0));
            assert_eq!(set[0].pipeline, Pipeline::Waiting(String::new()), "{state:?}");
            assert_eq!(words, ["waiting on a manual job !1"], "{state:?}");
            // Unchanged by T-1065: a new run named at the same job as the
            // last is read as the same wait, as before, since the edge
            // compares the pipeline's word and job and never its run.
            let (_, words) = pass(std::slice::from_ref(&named), gl(state, job, 45));
            assert!(words.is_empty(), "{state:?}: {words:?}");

            // A new run stopped bare is news, and its name after it.
            let (set, words) = pass(std::slice::from_ref(&named), gl(state, "", 45));
            assert_eq!(words, ["waiting on a manual job !1"], "{state:?}");
            let (_, words) = pass(&set, gl(state, job, 45));
            assert_eq!(words, [format!("waiting on {job} !1")], "{state:?}");
            // Another job of the same run.
            let (_, words) = pass(std::slice::from_ref(&named), gl(state, "deploy:production", 44));
            assert_eq!(words, ["waiting on deploy:production !1"], "{state:?}");
            // A new commit's pipeline carries no old name.
            let mut moved = gl(state, "", 0);
            if state == PrState::Merged {
                moved.merge_oid = "m2".into();
            } else {
                moved.head_oid = "h2".into();
            }
            let (_, words) = pass(std::slice::from_ref(&named), moved);
            assert_eq!(words, ["waiting on a manual job !1"], "{state:?}");
            // A wait never named is said bare, and its name is news.
            let (_, words) = pass(&[gl(state, "", 44)], named.clone());
            assert_eq!(words, [format!("waiting on {job} !1")], "{state:?}");
            // A failure and a pass read as they stand.
            for now in [Pipeline::Failed(String::new()), Pipeline::Passed] {
                let mut read = named.clone();
                read.pipeline = now.clone();
                let (set, _) = pass(std::slice::from_ref(&named), read);
                assert_eq!(set[0].pipeline, now, "{state:?}");
            }
        }
    }

    /// T-1065's review: a merge commit's pipeline kept from an earlier pass
    /// while its read fails keeps its run, across a restart, so the same
    /// run read bare later is the same wait; a later run at the same merge
    /// commit read bare never takes the old run's name, before or after a
    /// restart, and an older file's kept pipeline, with no run, lends none.
    /// Each pass runs as `sample` and the server do: the list's row, the
    /// merge commit's read (`merged_reads`), the kept name, the edge, and
    /// what the state keeps (`take_commit`).
    #[test]
    fn a_kept_merge_pipeline_keeps_its_run_and_lends_no_name_to_the_next() {
        let job = "smoke:staging";
        let now = 10 * SUPERSEDED_READ_MS;
        let t = ulid::Ulid::new();
        let key = ("o/r".to_string(), "m".to_string());
        let merged = |pipeline: Pipeline, run: u64| {
            let mut p = pr(1, PrState::Merged, pipeline);
            p.forge = Forge::GitLab;
            p.merge_oid = "m".into();
            p.merged_ms = now - 1000;
            p.pipeline_run = run;
            p
        };
        let pass = |s: &mut State, read: (Pipeline, u64)| -> Vec<String> {
            let held = s.sets.get(&t).cloned().unwrap_or_default();
            let q = Query { commit_pipelines: s.commit_pipelines.clone(), ..Query::default() };
            let mut set = vec![merged(Pipeline::Unknown, 0)];
            merged_reads(&mut set, &q, now, |_| read.clone(), |_| Vec::new(), |_, _| None);
            keep_waiting_jobs(&held, &mut set);
            let words = edge(&held, &set).news(&set);
            for p in &set {
                s.take_commit(p);
            }
            s.sets.insert(t, set);
            words
        };
        let named = Pipeline::Waiting(job.into());
        let bare = Pipeline::Waiting(String::new());

        let mut s = State::default();
        pass(&mut s, (named.clone(), 44));
        assert_eq!(s.commit_pipelines[&key].1, 44);
        // The whole pipeline read fails: the kept pipeline keeps run 44.
        assert!(pass(&mut s, (Pipeline::Unknown, 0)).is_empty());
        assert_eq!((&s.sets[&t][0].pipeline, s.sets[&t][0].pipeline_run), (&named, 44));
        assert_eq!(s.commit_pipelines[&key].1, 44);
        let mut s = restarted(&s);
        assert_eq!(s.commit_pipelines[&key].1, 44, "forge.json keeps the commit's run");
        assert_eq!(s.sets[&t][0].pipeline_run, 44, "and the PR's");
        // Run 44 again, its jobs read missing: the same wait.
        assert!(pass(&mut s, (bare.clone(), 44)).is_empty());
        assert_eq!(s.sets[&t][0].pipeline, named);
        // Run 45 at the same merge commit, read bare: news, never run 44's job.
        assert_eq!(pass(&mut s, (bare.clone(), 45)), ["waiting on a manual job !1"]);
        assert_eq!((&s.sets[&t][0].pipeline, s.sets[&t][0].pipeline_run), (&bare, 45));
        // Its read failing, and a restart, keep it bare and run 45's.
        assert!(pass(&mut s, (Pipeline::Unknown, 0)).is_empty());
        let mut s = restarted(&s);
        assert_eq!((&s.sets[&t][0].pipeline, s.sets[&t][0].pipeline_run), (&bare, 45));
        // Its own name, when a read gives it, is news.
        assert_eq!(pass(&mut s, (named.clone(), 45)), [format!("waiting on {job} !1")]);

        // An older file's kept pipeline has no run: it lends its name to no
        // run read bare, whatever the merge commit.
        let mut s = State::default();
        s.sets.insert(t, vec![merged(named.clone(), 0)]);
        s.commit_pipelines.insert(key.clone(), (named.clone(), 0));
        let mut s = restarted(&s);
        assert_eq!(s.commit_pipelines[&key].1, 0);
        assert!(pass(&mut s, (Pipeline::Unknown, 0)).is_empty(), "a failed read keeps it");
        assert_eq!(s.sets[&t][0].pipeline_run, 0);
        assert_eq!(pass(&mut s, (bare.clone(), 45)), ["waiting on a manual job !1"]);
        assert_eq!(s.sets[&t][0].pipeline, bare);
    }

    /// One job of a pipeline as the tests below spell it: its name, its
    /// GitLab status, its id and the minute it ended.
    type Job = (&'static str, &'static str, u64, u64);

    /// PR 1's pipeline as `jobs` leave it, read by the parsers of the road
    /// `forge` and `state` take.
    fn piped(forge: Forge, state: PrState, jobs: &[Job]) -> Pr {
        let at = |m: u64| format!("2026-12-19T10:{m:02}:00Z");
        let read = if forge == Forge::GitLab {
            let row = |&(name, status, id, m): &Job| {
                let ended = if m == 0 { "null".into() } else { format!("\"{}\"", at(m)) };
                format!(
                    r#"{{"id":{id},"name":"{name}","status":"{status}","finished_at":{ended}}}"#
                )
            };
            let rows = format!("[{}]", jobs.iter().map(row).collect::<Vec<_>>().join(","));
            let has = |s: &str| jobs.iter().any(|j| j.1 == s);
            let word = ["running", "failed", "canceled"].into_iter().find(|s| has(s));
            let word = forge::gitlab_status(word.unwrap_or("success"));
            match word.gitlab_job_status() {
                Some(status) => CommitRead {
                    pipeline: word.with_job(forge::parse_gitlab_job(&rows, status)),
                    run: 44,
                    failed_runs: forge::parse_gitlab_failures(&rows),
                },
                None => (word, 44).into(),
            }
        } else {
            let open = state.is_open();
            let row = |&(name, status, id, m): &Job| {
                let (status, conclusion) = match status {
                    "running" => ("in_progress", "null"),
                    "failed" => ("completed", "\"failure\""),
                    "canceled" => ("completed", "\"cancelled\""),
                    _ => ("completed", "\"success\""),
                };
                let ended = if m == 0 { "null".into() } else { format!("\"{}\"", at(m)) };
                if open {
                    let conclusion = conclusion.replace("null", "\"\"").to_uppercase();
                    let status = status.to_uppercase();
                    format!(
                        r#"{{"__typename":"CheckRun","name":"{name}","workflowName":"CI","status":"{status}","conclusion":{conclusion},"completedAt":{ended},"detailsUrl":"https://github.com/o/r/actions/runs/7/job/{id}"}}"#
                    )
                } else {
                    format!(
                        r#"{{"id":{id},"name":"{name}","status":"{status}","conclusion":{conclusion},"completed_at":{ended}}}"#
                    )
                }
            };
            let rows = jobs.iter().map(row).collect::<Vec<_>>().join(",");
            if open {
                let found = forge::parse_gh(
                    "o/r",
                    &format!(r#"[{{"number":1,"state":"OPEN","statusCheckRollup":[{rows}]}}]"#),
                );
                let failed_runs = found[0].failed_runs.clone();
                CommitRead { pipeline: found[0].pipeline.clone(), run: 0, failed_runs }
            } else {
                let checks = format!(r#"{{"check_runs":[{rows}]}}"#);
                let statuses = r#"{"statuses":[]}"#;
                CommitRead {
                    pipeline: forge::gh_commit_pipeline(
                        forge::parse_gh_check_runs(&checks),
                        forge::parse_gh_commit_status(statuses),
                    ),
                    run: 0,
                    failed_runs: forge::parse_gh_commit_failures(&checks, statuses),
                }
            }
        };
        let mut p = pr(1, state, Pipeline::Unknown);
        p.forge = forge;
        if state == PrState::Merged {
            p.merge_oid = "m".into();
        }
        p.take_pipeline(read);
        p
    }

    /// One pass over the last read, kept in `held`: the feed's lines and the
    /// crown's words.
    fn retry_pass(held: &mut Vec<Pr>, read: Vec<Pr>) -> (Vec<String>, Vec<String>) {
        let set = carry(Some(held), read, &HashSet::from(["o/r"]));
        let said = (delta(Some(held), &set), edge(held, &set).news(&set));
        *held = set;
        said
    }

    const ROADS: [(Forge, PrState); 4] = [
        (Forge::GitLab, PrState::Merged),
        (Forge::GitLab, PrState::Open),
        (Forge::GitHub, PrState::Merged),
        (Forge::GitHub, PrState::Open),
    ];

    /// T-1960: a retried job that failed again is news once, naming the PR
    /// and the job, though no read saw it run; the same run read again is
    /// none. On both forges, open and merged, each held read against the
    /// next.
    #[test]
    fn a_retried_job_that_fails_again_is_news_once() {
        const TEST: Job = ("test", "failed", 101, 1);
        const LINT: Job = ("lint", "failed", 103, 3);
        type Case = (&'static str, &'static [Job], &'static [Job], Option<&'static str>);
        let cases: &[Case] = &[
            ("the same run", &[TEST], &[TEST], None),
            ("a retry failed", &[TEST], &[("test", "failed", 109, 9)], Some("test")),
            ("the first run goes on", &[TEST], &[TEST, LINT], None),
            (
                "the retry passed and a job created before it failed",
                &[("test", "failed", 109, 5)],
                &[("test", "success", 110, 8), ("deploy", "failed", 102, 9)],
                Some("deploy"),
            ),
            ("one retry of two passed", &[TEST, LINT], &[("test", "success", 109, 9), LINT], None),
            (
                "one retry of two failed",
                &[TEST, LINT],
                &[LINT, ("test", "failed", 109, 9)],
                Some("test"),
            ),
            ("an older answer landing late", &[("test", "failed", 109, 9)], &[TEST], None),
            // GitHub's rerun gives a job that did not run again a new id.
            ("a new id at the old end", &[TEST], &[("test", "failed", 901, 1)], None),
            (
                "two workflows' jobs of one name",
                &[TEST, ("test", "failed", 102, 2)],
                &[TEST, ("test", "failed", 109, 9)],
                Some("test"),
            ),
        ];
        for (forge, state) in ROADS {
            for (what, then, now, news) in cases {
                let what = format!("{what}, {forge:?} {state:?}");
                let mut held = Vec::new();
                retry_pass(&mut held, vec![piped(forge, state, then)]);
                let label = held[0].label();
                let (feed, words) = retry_pass(&mut held, vec![piped(forge, state, now)]);
                let want: Vec<String> = news
                    .iter()
                    .map(|job| format!("pipeline failed again {label}: {job}"))
                    .collect();
                assert_eq!(words, want, "{what}");
                if news.is_some() {
                    assert_eq!(feed, want, "{what}: the feed");
                }
                // Read again, after a restart too: nothing.
                let t = ulid::Ulid::new();
                let mut s = State::default();
                s.sets.insert(t, held);
                let mut held = restarted(&s).sets.remove(&t).unwrap();
                let again = retry_pass(&mut held, vec![piped(forge, state, now)]);
                assert_eq!(again, (vec![], vec![]), "{what}: read again");
            }
        }
    }

    /// T-1960: what comes between two failures loses neither the first nor a
    /// second line. A retry read running, or cancelled, or whose jobs were
    /// not read; and the first failure read as it was.
    #[test]
    fn a_failure_is_remembered_until_its_job_passes() {
        const LINT: Job = ("lint", "failed", 103, 3);
        let first: Job = ("test", "failed", 101, 1);
        let second: Job = ("test", "failed", 109, 9);
        for (forge, state) in ROADS {
            let what = format!("{forge:?} {state:?}");
            let read = |jobs: &[Job]| vec![piped(forge, state, jobs)];
            // Alone: the pipeline runs, and its failure is one line.
            let mut held = read(&[first]);
            let label = held[0].label();
            assert!(retry_pass(&mut held, read(&[("test", "running", 109, 0)])).1.is_empty());
            let (_, words) = retry_pass(&mut held, read(&[second]));
            assert_eq!(words, [format!("pipeline failed {label}: test")], "{what}");
            assert!(retry_pass(&mut held, read(&[second])).1.is_empty(), "{what}");
            // Beside another PR's failure the set stays failed throughout.
            for between in ["running", "canceled"] {
                let mut beside = pr(2, state, Pipeline::Failed("unit".into()));
                beside.repo = "o/two".into();
                beside.url = "https://github.com/o/two/pull/2".into();
                beside.merge_oid = "m2".into();
                beside.failed_runs = vec![JobRun { job: "unit".into(), ended_ms: 5 }];
                let mut held = vec![read(&[first]).remove(0), beside.clone()];
                let pass = |held: &mut Vec<Pr>, jobs: &[Job]| {
                    let set = carry(
                        Some(held),
                        vec![piped(forge, state, jobs), beside.clone()],
                        &HashSet::from(["o/r", "o/two"]),
                    );
                    let words = edge(held, &set).news(&set);
                    *held = set;
                    words
                };
                let quiet = pass(&mut held, &[("test", between, 109, 0)]);
                assert!(quiet.is_empty(), "{what} {between}: {quiet:?}");
                let words = pass(&mut held, &[second]);
                assert_eq!(words, [format!("pipeline failed again {label}: test")], "{what}");
                assert!(pass(&mut held, &[second]).is_empty(), "{what}");
            }
            // Beside its own other failure, on GitHub, which reads failed.
            let mut held = read(&[first, LINT]);
            retry_pass(&mut held, read(&[("test", "running", 109, 0), LINT]));
            let (_, words) = retry_pass(&mut held, read(&[second, LINT]));
            let again = if forge == Forge::GitHub { " again" } else { "" };
            assert_eq!(words, [format!("pipeline failed{again} {label}: test")], "{what}");
            // The jobs call failed between: the word alone, then the retry.
            let mut held = read(&[first]);
            let mut bare = read(&[]).remove(0);
            bare.take_pipeline((Pipeline::Failed(String::new()), 44).into());
            assert!(retry_pass(&mut held, vec![bare]).1.is_empty(), "{what}");
            assert!(retry_pass(&mut held, read(&[first])).1.is_empty(), "{what}");
            let (_, words) = retry_pass(&mut held, read(&[second]));
            assert_eq!(words, [format!("pipeline failed again {label}: test")], "{what}");
            // A new commit's failure is no retry of the last one's.
            let mut held = read(&[first]);
            let mut moved = read(&[second]);
            (moved[0].head_oid, moved[0].merge_oid) = ("h2".into(), "m3".into());
            let (_, words) = retry_pass(&mut held, moved);
            assert!(!words.iter().any(|w| w.contains("again")), "{what}: {words:?}");
            // An older build's file names no run: the first read is quiet.
            let mut held = read(&[first]);
            held[0].failed_runs.clear();
            assert!(retry_pass(&mut held, read(&[first])).1.is_empty(), "{what}");
            let (_, words) = retry_pass(&mut held, read(&[second]));
            assert_eq!(words, [format!("pipeline failed again {label}: test")], "{what}");
        }
    }

    /// T-1960: a job that failed again while another of its pipeline still
    /// ran is said once, whichever read the forge first calls failed, though
    /// another PR kept the set failed throughout.
    #[test]
    fn a_retry_that_fails_while_another_job_runs_is_said_once() {
        let (mut all, mut wants) = (Vec::new(), Vec::new());
        for (forge, state) in ROADS {
            let mut beside = pr(2, state, Pipeline::Failed("unit".into()));
            beside.repo = "o/two".into();
            beside.url = "https://github.com/o/two/pull/2".into();
            beside.merge_oid = "m2".into();
            beside.failed_runs = vec![JobRun { job: "unit".into(), ended_ms: 5 }];
            let failed: [Job; 2] = [("test", "failed", 101, 1), ("slow", "failed", 102, 2)];
            let mut held = vec![piped(forge, state, &failed), beside.clone()];
            let label = held[0].label();
            let again: Job = ("test", "failed", 109, 9);
            let reads: [&[Job]; 4] = [
                &[("test", "running", 109, 0), ("slow", "running", 110, 0)],
                &[again, ("slow", "running", 110, 0)],
                &[again, ("slow", "success", 110, 12)],
                &[again, ("slow", "success", 110, 12)],
            ];
            let mut said = Vec::new();
            for jobs in reads {
                let read = vec![piped(forge, state, jobs), beside.clone()];
                let set = carry(Some(&held), read, &HashSet::from(["o/r", "o/two"]));
                said.extend(edge(&held, &set).news(&set));
                held = set;
            }
            all.push((forge, state, said));
            wants.push((forge, state, vec![format!("pipeline failed again {label}: test")]));
        }
        assert_eq!(all, wants);
    }

    /// T-1960: a merged PR's failure beside an open PR is said when it
    /// happens, its retry's too, and not once more as the open one merges
    /// and leaves the merged ones the set's word.
    #[test]
    fn a_merged_failure_beside_an_open_pr_is_said_once() {
        let two = |state: PrState| {
            let mut p = pr(2, state, Pipeline::Passed);
            p.repo = "o/two".into();
            p.url = "https://github.com/o/two/pull/2".into();
            p.merge_oid = "m2".into();
            p
        };
        let pass = |held: &mut Vec<Pr>, jobs: &[Job], other: PrState| {
            let read = vec![piped(Forge::GitHub, PrState::Merged, jobs), two(other)];
            let set = carry(Some(held), read, &HashSet::from(["o/r", "o/two"]));
            let words = edge(held, &set).news(&set);
            *held = set;
            words
        };
        let mut held = vec![two(PrState::Open)];
        pass(&mut held, &[("test", "running", 101, 0)], PrState::Open);
        let first: Job = ("test", "failed", 101, 1);
        let second: Job = ("test", "failed", 109, 9);
        assert_eq!(pass(&mut held, &[first], PrState::Open), ["pipeline failed #1: test"]);
        assert!(pass(&mut held, &[first], PrState::Open).is_empty());
        assert_eq!(pass(&mut held, &[second], PrState::Open), ["pipeline failed again #1: test"]);
        assert_eq!(pass(&mut held, &[second], PrState::Merged), ["merged #2"]);
        assert!(pass(&mut held, &[second], PrState::Merged).is_empty());
    }

    #[test]
    fn a_freshly_bound_pr_says_its_settled_state() {
        let gl = |n: u64, state: PrState, pipeline: Pipeline| {
            let mut p = pr(n, state, pipeline);
            p.forge = Forge::GitLab;
            p
        };
        // B3: !1 merged, !2 bound already passed.
        let one = gl(1, PrState::Merged, Pipeline::Passed);
        let now = [gl(2, PrState::Open, Pipeline::Passed), one.clone()];
        let e = edge(std::slice::from_ref(&one), &now);
        assert!(!e.opened.is_empty() && e.passed);
        assert_eq!(e.news(&now), ["pipeline passed !2"]);
        // Beside an open PR that passed already: the set's edge is silent,
        // the new PR's is not.
        let green = gl(1, PrState::Open, Pipeline::Passed);
        let now = [gl(2, PrState::Open, Pipeline::Passed), green.clone()];
        let e = edge(std::slice::from_ref(&green), &now);
        assert!(!e.passed, "the set was green before");
        assert_eq!(e.news(&now), ["pipeline passed !2"]);
        let red = gl(1, PrState::Open, Pipeline::Failed("lint".into()));
        let now = [gl(2, PrState::Open, Pipeline::Failed("test".into())), red.clone()];
        assert_eq!(edge(std::slice::from_ref(&red), &now).news(&now), ["pipeline failed !2: test"]);
        let now = [gl(2, PrState::Open, Pipeline::Waiting("deploy".into())), red.clone()];
        assert_eq!(edge(std::slice::from_ref(&red), &now).news(&now), ["waiting on deploy !2"]);
        // C1: !3 bound in conflict, with changes requested.
        let mut three = gl(3, PrState::Open, Pipeline::Running(String::new()));
        three.conflict = true;
        three.review = Review::ChangesRequested;
        let now = [three.clone()];
        let e = edge(&[], &now);
        assert_eq!(e.news(&now), ["conflict !3", "changes requested !3"]);
        assert!(e.conflict[0].on);
        // Held before (a read missed it): no opening, nothing said.
        let held = [("o/r".to_string(), 3)];
        let e = super::edge(&[], &now, &held, true);
        assert!(!e.any(), "{e:?}");
    }

    /// T-769, finding 6: a conflict is said once, and its clear only after
    /// it; a newly bound PR's conflict is said. And T-785: what was said
    /// rides `forge.json`, so a conflict said before a restart says its
    /// clear after it, and one never said stays silent across it.
    #[test]
    fn a_conflict_cleared_follows_a_conflict_said() {
        let t = ulid::Ulid::new();
        let mut s = State::default();
        let clean = pr(4, PrState::Open, Pipeline::Running(String::new()));
        let mut stuck = clean.clone();
        stuck.conflict = true;
        let said = |s: &mut State, old: &Pr, new: &Pr| {
            let mut e = edge(std::slice::from_ref(old), std::slice::from_ref(new));
            s.say_conflicts(t, &mut e);
            s.sets.insert(t, vec![new.clone()]);
            e.news(std::slice::from_ref(new))
        };
        // D1: the set held !4 in conflict from a read whose edge said
        // nothing; its clear is no news.
        assert!(said(&mut s, &stuck, &clean).is_empty(), "a phantom clear");
        // Said, then cleared: both.
        assert_eq!(said(&mut s, &clean, &stuck), ["conflict #4"]);
        assert_eq!(said(&mut s, &stuck, &clean), ["conflict cleared #4"]);
        assert!(said(&mut s, &stuck, &clean).is_empty(), "cleared once");
        // Lab run 3's D1: said, a restart, still in conflict on the first
        // read, then clear: the clear is said, once.
        assert_eq!(said(&mut s, &clean, &stuck), ["conflict #4"]);
        let mut s = restarted(&s);
        assert!(said(&mut s, &stuck, &stuck).is_empty(), "the first read after it");
        assert_eq!(said(&mut s, &stuck, &clean), ["conflict cleared #4"]);
        let mut s = restarted(&s);
        assert!(said(&mut s, &stuck, &clean).is_empty(), "cleared once, across a restart");
        // Said, and cleared while the daemon was down: the first read says
        // it, inside the ticket's recovery window (T-937); a partial read
        // leaves the window open, the first whole read closes it.
        assert_eq!(said(&mut s, &clean, &stuck), ["conflict #4"]);
        let mut s = restarted(&s);
        assert!(s.since_restart(t, false), "a partial read");
        assert!(s.since_restart(t, true), "the first whole read");
        assert!(!s.since_restart(t, true), "and only it");
        assert_eq!(said(&mut s, &stuck, &clean), ["conflict cleared #4"]);
        // Never said: a restart does not make its clear news.
        s.sets.insert(t, vec![stuck.clone()]);
        let mut s = restarted(&s);
        assert!(said(&mut s, &stuck, &clean).is_empty(), "never said, never cleared");
        // A conflict that came while the daemon was down is news.
        let mut s = restarted(&s);
        assert_eq!(said(&mut s, &clean, &stuck), ["conflict #4"]);
        // A PR bound since: its conflict is said, and said once.
        let mut s = State::default();
        let mut e = edge(&[], std::slice::from_ref(&stuck));
        s.say_conflicts(t, &mut e);
        assert_eq!(e.news(std::slice::from_ref(&stuck)), ["conflict #4"]);
        let mut again = edge(&[], std::slice::from_ref(&stuck));
        s.say_conflicts(t, &mut again);
        assert!(again.conflict.is_empty(), "said already");
        assert_eq!(said(&mut s, &stuck, &clean), ["conflict cleared #4"]);
    }

    /// The recovery window (T-937) across two restarts: restored, a partial
    /// read that updates the set keeps it open, a second save and restore
    /// rebuilds it from the surviving (updated) set, the first whole read
    /// closes it, and a later read is outside it.
    #[test]
    fn the_recovery_window_survives_a_partial_read_and_a_second_restart() {
        let t = ulid::Ulid::new();
        let mut s = State::default();
        s.sets.insert(t, vec![pr(4, PrState::Open, Pipeline::Running(String::new()))]);
        assert!(!s.since_restart(t, false), "a live set is no recovery");
        let mut s = restarted(&s);
        assert!(s.restored.contains(&t));
        // A partial read updates the set and leaves the window open.
        assert!(s.since_restart(t, false));
        let updated = pr(4, PrState::Open, Pipeline::Passed);
        s.sets.insert(t, vec![updated.clone()]);
        assert!(s.restored.contains(&t), "still open");
        // Saved and restored again before any whole read: the window is
        // rebuilt from the set that survived, the partial read's.
        let mut s = restarted(&s);
        assert_eq!(s.sets.get(&t).map(Vec::as_slice), Some(std::slice::from_ref(&updated)));
        assert!(s.restored.contains(&t));
        // The first whole read is inside it and closes it.
        assert!(s.since_restart(t, true));
        assert!(!s.restored.contains(&t));
        // A later read, partial or whole, is outside it.
        assert!(!s.since_restart(t, false));
        assert!(!s.since_restart(t, true));
        // And a ticket the board no longer holds leaves it.
        let mut s = restarted(&s);
        s.keep_tickets(&HashSet::new());
        assert!(s.restored.is_empty());
    }

    /// T-1070: intact restored facts make no deployment edge. Two GitLab
    /// tickets are read, deployed as git proves by ancestry (T-801), saved
    /// and restored as a `U` handover does; the first pass after (the forge
    /// helpers as `absorb_forge` uses them, not the daemon itself), on the
    /// same environments, says nothing, where git can say and where it
    /// cannot. Production
    /// moving on while no daemon read is said once, late, for the merge it
    /// newly carries alone; a rollback and its redeploy are said as any are.
    #[test]
    fn a_restart_replays_no_deployment_and_says_one_made_while_down() {
        let merged = |number: u64, oid: &str| {
            let mut p = pr(number, PrState::Merged, Pipeline::Unknown);
            p.forge = Forge::GitLab;
            p.repo = "g/p".into();
            p.url = format!("https://gitlab.com/g/p/-/merge_requests/{number}");
            p.merge_oid = oid.into();
            p.merged_ms = number;
            p
        };
        // !10 (a CI-only change, say) merged before !12 on main; !13 later.
        let history = |merge: &str, latest: &str| match (merge, latest) {
            ("m10", "m12" | "m13") | ("m12", "m13") => Some(true),
            (m, l) if m == l => Some(true),
            _ => Some(false),
        };
        let (a, b) = (ulid::Ulid::new(), ulid::Ulid::new());
        let envs = ["staging".to_string(), "production".to_string()];
        // One pass as `absorb_forge` takes it: the list's merged rows, the
        // merge commits' reads against what the state held, the edge against
        // the last set, then the sets and the commits' facts kept.
        let pass = |s: &mut State,
                    staging: &str,
                    production: &str,
                    git: &dyn Fn(&str, &str) -> Option<bool>,
                    seen: bool|
         -> Vec<(ulid::Ulid, Vec<String>, bool)> {
            let q = Query {
                envs: envs.to_vec(),
                commit_pipelines: s.commit_pipelines.clone(),
                deployed: s.deployed.clone(),
                ..Default::default()
            };
            let read = |env: &str, latest: &str| forge::EnvRead {
                env: env.into(),
                latest: latest.into(),
                at_ms: 0,
                seen: if seen { vec![latest.to_string()] } else { Vec::new() },
                empty: false,
            };
            let mut out = Vec::new();
            for (t, list) in [(a, vec![merged(10, "m10")]), (b, vec![merged(12, "m12")])] {
                let mut set = list;
                merged_reads(
                    &mut set,
                    &q,
                    0,
                    // Each merge commit's own run (T-1065).
                    |p| (Pipeline::Passed, if p.merge_oid == "m10" { 110 } else { 112 }),
                    |_| vec![read("staging", staging), read("production", production)],
                    |p, latest| git(&p.merge_oid, latest),
                );
                for p in &set {
                    s.take_commit(p);
                }
                let late = s.since_restart(t, true);
                if let Some(old) = s.sets.get(&t) {
                    let held = s.held.get(&t).cloned().unwrap_or_default();
                    let e = super::edge(old, &set, &held, true);
                    if e.any() {
                        out.push((t, e.news(&set), late));
                    }
                }
                s.opens(t, &set);
                s.sets.insert(t, set);
            }
            out
        };
        let mut s = State::default();
        assert!(pass(&mut s, "m10", "", &history, true).is_empty(), "a first read is a baseline");
        // Staging runs !12's merge commit, production !10's: !10 reaches
        // production, and !12 staging, which carries !10 by ancestry too.
        let heard = pass(&mut s, "m12", "m10", &history, true);
        assert_eq!(
            heard,
            [
                (a, vec!["deployed to production !10".to_string()], false),
                (b, vec!["deployed to staging !12".to_string()], false),
            ]
        );
        assert!(pass(&mut s, "m12", "m10", &history, true).is_empty(), "said once");

        // Restored, the same environments: nothing, where git can say and
        // where it cannot (no fetch, and the read's page has moved on).
        let mut r = restarted(&s);
        assert_eq!(
            r.commit_pipelines, s.commit_pipelines,
            "each commit's run comes back beside its facts"
        );
        assert!(pass(&mut r, "m12", "m10", &history, true).is_empty());
        let mut r = restarted(&s);
        assert!(pass(&mut r, "m12", "m10", &|_, _| None, false).is_empty());
        // A handover after a handover.
        let mut r = restarted(&restarted(&s));
        assert!(pass(&mut r, "m12", "m10", &history, true).is_empty());
        // The first read after it finds no successful deployment on
        // production (a page that answered empty): what was held stands, and
        // the read that finds it again says nothing.
        let mut r = restarted(&s);
        assert!(pass(&mut r, "m12", "", &history, false).is_empty());
        assert!(r.sets[&a][0].deployed.contains(&"production".to_string()), "held, not dropped");
        assert!(pass(&mut r, "m12", "m10", &history, true).is_empty());

        // Production moved on to !13's merge while no daemon read: !12 is
        // there now, said once and late; !10, there already, is not said.
        let mut r = restarted(&s);
        let heard = pass(&mut r, "m12", "m13", &history, true);
        assert_eq!(heard, [(b, vec!["deployed to production !12".to_string()], true)]);
        assert!(pass(&mut r, "m12", "m13", &history, true).is_empty(), "and once only");

        // A rollback read after the restart takes production off !10; the
        // redeploy after it is a deployment, said again, outside the window.
        let mut r = restarted(&s);
        assert!(pass(&mut r, "m12", "old", &history, true).is_empty(), "a loss is no edge");
        let heard = pass(&mut r, "m12", "m10", &history, true);
        assert_eq!(heard, [(a, vec!["deployed to production !10".to_string()], false)]);
    }

    /// T-769, finding 3, and T-782: one pass's words in the forge's order
    /// — merged, the pipeline, deployed, waiting: the deployment to staging
    /// ran before the job the pipeline waits on.
    #[test]
    fn a_pass_says_merged_before_its_pipeline_and_its_deployment() {
        let open = pr(1, PrState::Open, Pipeline::Passed);
        let mut merged = pr(1, PrState::Merged, Pipeline::Waiting("deploy:production".into()));
        merged.merge_oid = "m1".into();
        merged.deployed = vec!["staging".into()];
        let now = [merged];
        assert_eq!(
            edge(&[open], &now).news(&now),
            ["merged #1", "deployed to staging #1", "waiting on deploy:production #1"]
        );
        // A bound PR's failure is a pipeline word, its wait comes last.
        let red = pr(2, PrState::Open, Pipeline::Failed("lint".into()));
        let mut held = pr(3, PrState::Open, Pipeline::Waiting("deploy".into()));
        held.repo = "o/s".into();
        let mut fresh_red = red.clone();
        fresh_red.repo = "o/t".into();
        let now = [held, fresh_red];
        assert_eq!(
            edge(&[], &now).news(&now),
            ["pipeline failed #2: lint", "waiting on deploy #3"]
        );
    }

    /// T-782, lab finding 1: on a ticket of two repositories, the merged
    /// PR's own wait is said while the other PR is open — the set's
    /// pipeline is the open one's — and said once; an open PR's wait names
    /// that PR alone.
    #[test]
    fn a_merged_prs_wait_is_its_own_beside_an_open_one() {
        let gl = |repo: &str, n: u64, state: PrState, pipeline: Pipeline| {
            let mut p = pr(n, state, pipeline);
            p.forge = Forge::GitLab;
            p.repo = repo.into();
            if state == PrState::Merged {
                p.merge_oid = format!("m{n}");
            }
            p
        };
        let open = [
            gl("g/web", 2, PrState::Open, Pipeline::Passed),
            gl("g/api", 8, PrState::Open, Pipeline::Running(String::new())),
        ];
        let merged = [
            gl("g/web", 2, PrState::Merged, Pipeline::Running(String::new())),
            gl("g/api", 8, PrState::Open, Pipeline::Running(String::new())),
        ];
        let e = edge(&open, &merged);
        assert_eq!(e.landed, ["!2"]);
        assert!(e.stopped.is_empty() && e.waiting.is_none());
        let mut waits = merged.clone();
        waits[0].pipeline = Pipeline::Waiting("deploy:production".into());
        waits[0].deployed = vec!["staging".into()];
        let e = edge(&merged, &waits);
        assert!(e.waiting.is_none(), "api's !8 is running: {e:?}");
        assert_eq!(e.news(&waits), ["deployed to staging !2", "waiting on deploy:production !2"]);
        assert!(!edge(&waits, &waits).any(), "said once");
        // api's !8 stops on its own job: its label alone.
        let mut both = waits.clone();
        both[1].pipeline = Pipeline::Waiting("approve".into());
        assert_eq!(edge(&waits, &both).news(&both), ["waiting on approve !8"]);
        // Merged and waiting on the same read it was open: both words.
        let e = edge(&open, &waits);
        assert_eq!(
            e.news(&waits),
            ["merged !2", "deployed to staging !2", "waiting on deploy:production !2"]
        );
    }

    #[test]
    fn the_forge_is_current_with_no_forge_after_a_read_or_on_a_look_that_found_nothing() {
        let t = ulid::Ulid::new();
        let remote = Remote { host: "github.com".into(), path: "o/r".into() };
        let cli = Cli { forge: Forge::GitHub, bin: PathBuf::from("/bin/gh") };
        // No forge: every remote parsed to none.
        let mut s = State::default();
        s.remotes.insert(PathBuf::from("/r"), None);
        assert!(s.fresh(t, 5_000, Vec::new), "no forge reads this board");
        // A forge: nothing read, nothing known.
        let mut s = State::default();
        s.remotes.insert(PathBuf::from("/r"), Some(remote));
        s.probes.insert(
            "github.com".into(),
            HostProbe { cli: Some(cli), at: Instant::now(), viewer: None, lost: None },
        );
        assert!(!s.fresh(t, 5_000, Vec::new), "never read");
        // Read before the turn ended, on a basis that had pushed one ref.
        let pushed = vec!["o/r refs/remotes/origin/msmn/T-1 abc".to_string()];
        s.at_ms.insert(t, 4_000);
        s.basis.insert(t, Basis { pushed: Some(pushed.clone()), opened: Vec::new() });
        assert!(!s.fresh(t, 5_000, Vec::new), "no look yet: wait for the read");
        // The look after the turn found the same: current, no network.
        s.local.insert(
            t,
            Local { at_ms: 5_100, pushed: Some(pushed.clone()), tail_opened: Some(false) },
        );
        assert!(s.fresh(t, 5_000, Vec::new), "nothing pushed, nothing opened");
        // A URL the read did not have, or a `pr create` in the unread tail.
        let url = "https://github.com/o/r/pull/7".to_string();
        assert!(!s.fresh(t, 5_000, || vec![url.clone()]), "a PR opened since");
        s.basis.get_mut(&t).unwrap().opened.push(url.clone());
        assert!(s.fresh(t, 5_000, || vec![url.clone()]), "that URL the read had");
        s.local.get_mut(&t).unwrap().tail_opened = Some(true);
        assert!(!s.fresh(t, 5_000, Vec::new), "a pr create the ledger has not reached");
        s.local.get_mut(&t).unwrap().tail_opened = None;
        assert!(!s.fresh(t, 5_000, Vec::new), "an unreadable tail is unknown");
        // Pushed in the turn: waits for a read begun after the turn's end.
        s.local.insert(
            t,
            Local {
                at_ms: 5_100,
                pushed: Some(vec!["o/r refs/remotes/origin/msmn/T-1 def".into()]),
                tail_opened: Some(false),
            },
        );
        assert!(!s.fresh(t, 5_000, Vec::new), "pushed: the read is owed");
        s.at_ms.insert(t, 5_000);
        assert!(s.fresh(t, 5_000, Vec::new), "a read at the turn's end answers it");
        // A look from before the turn's end proves nothing about it.
        s.at_ms.insert(t, 4_000);
        s.local.insert(t, Local { at_ms: 4_900, pushed: Some(pushed), tail_opened: Some(false) });
        assert!(!s.fresh(t, 5_000, Vec::new), "the look predates the turn's end");
        // Git could not say what was pushed: unknown, never unchanged.
        s.basis.insert(t, Basis { pushed: None, opened: Vec::new() });
        s.local.insert(t, Local { at_ms: 5_100, pushed: None, tail_opened: Some(false) });
        assert!(!s.fresh(t, 5_000, Vec::new));
    }

    /// T-810: a PR a backfilled URL names is taken as held the read it
    /// first binds, so the caller reads it as no news; the URL is spent,
    /// and a PR no URL names is left to the read's own edges.
    #[test]
    fn a_backfilled_url_binds_its_pr_as_a_baseline_once() {
        let t = ulid::Ulid::new();
        let mut s = State::default();
        let old = pr(7, PrState::Open, Pipeline::Passed);
        let new = pr(8, PrState::Merged, Pipeline::Passed);
        s.quiet.insert(t, vec![old.url.clone(), "https://github.com/o/r/pull/500".into()]);
        let set = vec![old.clone(), new];
        let quiet = s.baseline(t, &set);
        assert_eq!(quiet.iter().map(|p| p.number).collect::<Vec<_>>(), [7]);
        assert!(s.held[&t].contains(&(old.repo.clone(), 7)), "held, so no opening");
        assert!(!s.held[&t].iter().any(|(_, n)| *n == 8), "the read's own PR is its own");
        assert_eq!(s.quiet[&t], ["https://github.com/o/r/pull/500"], "spent on its read");
        assert!(s.baseline(t, &set).is_empty(), "once");
        assert!(s.baseline(ulid::Ulid::new(), &set).is_empty());
    }

    /// A host nothing reads is trouble, never a board of no forge (T-798,
    /// T-810): a CLI that did not confirm its sign-in, held PRs or not, and
    /// no CLI on PATH at all. Each is asked again on the minute (T-1115),
    /// named on the advisory row with its fix, and the trouble clears once
    /// a CLI reads the host.
    #[test]
    fn a_host_nothing_reads_is_trouble_never_no_forge() {
        let t = ulid::Ulid::new();
        let cli = Cli { forge: Forge::GitHub, bin: PathBuf::from("/bin/gh") };
        let lost = |why: String| HostProbe {
            cli: None,
            at: Instant::now(),
            viewer: None,
            lost: Some(why),
        };
        let failed = || lost(forge::sign_in_trouble(Forge::GitHub, "github.com", "not logged in"));
        let board = || {
            let mut s = State::default();
            let remote = Remote { host: "github.com".into(), path: "o/r".into() };
            s.remotes.insert(PathBuf::from("/r"), Some(remote));
            s
        };
        // Never read, no PR: a CLI never signed in is trouble all the same.
        let mut s = board();
        s.take_probe("github.com".into(), failed());
        assert!(!s.probes["github.com"].reads_nothing());
        assert!(
            !s.fresh(t, 5_000, Vec::new),
            "a forge that did not answer is no board of no forge"
        );
        assert_eq!(
            s.trouble().as_deref(),
            Some("github.com sign-in: not logged in (gh auth login --hostname github.com)")
        );
        // No CLI on PATH: the same, with its fix.
        let mut s = board();
        let missing = forge::missing_trouble("gitlab.com", &[Forge::GitLab, Forge::GitHub]);
        s.take_probe("gitlab.com".into(), lost(missing));
        assert_eq!(
            s.trouble().as_deref(),
            Some(
                "gitlab.com: no glab or gh on PATH (install glab, then glab auth login --hostname \
                 gitlab.com)"
            )
        );
        // Asked again on the minute (T-1115), never the backoff.
        let mut old = failed();
        old.at = Instant::now() - EVERY;
        assert!(old.stale());
        old.at = Instant::now() - EVERY / 2;
        assert!(!old.stale(), "once a pass, not every tick");
        // Signed in again: the trouble clears.
        let mut s = board();
        s.sets.insert(t, vec![pr(7, PrState::Open, Pipeline::Passed)]);
        s.take_probe("github.com".into(), failed());
        s.take_probe(
            "github.com".into(),
            HostProbe { cli: Some(cli), at: Instant::now(), viewer: None, lost: None },
        );
        assert_eq!(s.trouble(), None);
    }

    /// T-1067: glab signed in whose `api user` did not name the account (a
    /// wake before the network, a 502, an answer with no username) reads
    /// nothing, since a GitLab list is the account's own or none: the
    /// host is lost, said as the account and not the sign-in, and asked
    /// again on the minute (T-1115). Once the account answers the probe
    /// carries it, the trouble clears and the probe is believed for
    /// `PROBE_FOR`.
    #[test]
    fn a_gitlab_account_that_did_not_answer_is_lost_and_asked_again_on_the_minute() {
        assert_eq!(viewer_of(r#"{"id":1,"username":"me"}"#), Ok("me".into()));
        assert_eq!(viewer_of("<html>502</html>"), Err("its answer was not JSON".into()));
        for answer in [r#"{"id":1}"#, r#"{"username":""}"#, r#"{"username":null}"#, "[]"] {
            assert_eq!(viewer_of(answer), Err("its answer named no username".into()), "{answer}");
        }

        let dir = std::env::temp_dir().join(format!("msmn-forge-account-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let user = dir.join("user");
        let bin = dir.join("glab");
        std::fs::write(
            &bin,
            format!(
                "#!/bin/sh\ncase \"$1 $2\" in\n  \"auth status\") exit 0 ;;\n  \"api --hostname\") \
                 [ -f '{u}' ] && {{ cat '{u}'; exit 0; }}; echo 'dial tcp: lookup gitlab.lab: no \
                 such host' >&2; exit 1 ;;\nesac\nexit 1\n",
                u = user.display()
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let glab = Cli { forge: Forge::GitLab, bin };
        let mut s = State::default();
        s.remotes.insert(
            PathBuf::from("/r"),
            Some(Remote { host: "gitlab.lab".into(), path: "g/a".into() }),
        );

        // Offline: signed in, the account unknown. Nothing lists the host.
        let probe = probe_host("gitlab.lab", std::slice::from_ref(&glab));
        assert_eq!((probe.cli.as_ref(), probe.viewer.as_deref()), (Some(&glab), None));
        assert_eq!(probe.reader(), None, "nothing lists through it");
        assert!(!probe.reads_nothing(), "lost, never a board of no forge");
        let words = "gitlab.lab account unknown: glab api user: dial tcp: lookup gitlab.lab: no \
                     such host ∙ asked again in 1 min";
        assert_eq!(probe.lost.as_deref(), Some(words));
        let query = || Query {
            pending: vec![PendingRepo {
                remote: Remote { host: "gitlab.lab".into(), path: "g/a".into() },
                dir: "/r".into(),
            }],
            ..Default::default()
        };
        let mut q = query();
        list_probed(&mut q, &[("gitlab.lab".into(), probe.clone())]);
        assert!(q.repos.is_empty(), "no list, and never an unfiltered one");
        let mut old = probe.clone();
        old.at = Instant::now() - EVERY;
        assert!(old.stale(), "asked again on the minute, not in six hours");
        s.take_probe("gitlab.lab".into(), probe);
        assert_eq!(s.trouble().as_deref(), Some(words));

        // An answer with no username is the same, in its own words.
        std::fs::write(&user, r#"{"id":1}"#).unwrap();
        let probe = probe_host("gitlab.lab", std::slice::from_ref(&glab));
        assert_eq!(
            probe.lost.as_deref(),
            Some(
                "gitlab.lab account unknown: glab api user: its answer named no username ∙ asked \
                  again in 1 min"
            )
        );

        // The network is back: the account is named and believed.
        std::fs::write(&user, r#"{"id":1,"username":"me"}"#).unwrap();
        let probe = probe_host("gitlab.lab", std::slice::from_ref(&glab));
        assert_eq!((probe.cli.as_ref(), probe.viewer.as_deref()), (Some(&glab), Some("me")));
        assert_eq!((probe.lost.as_ref(), probe.reader()), (None, Some(&glab)));
        let mut held = probe.clone();
        held.at = Instant::now() - BACKOFF;
        assert!(!held.stale(), "a named account is believed past the minute and the backoff");
        held.at = Instant::now() - PROBE_FOR;
        assert!(held.stale());
        let mut q = query();
        list_probed(&mut q, &[("gitlab.lab".into(), probe.clone())]);
        assert_eq!(q.repos.len(), 1);
        assert_eq!(q.repos[0].viewer.as_deref(), Some("me"), "listed by the account");
        s.take_probe("gitlab.lab".into(), probe);
        assert_eq!(s.trouble(), None, "the advisory row clears");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A stub CLI in `dir` named `name`: logs its argv to `<name>.log`,
    /// passes `auth status` unless `<name>.out` exists (then says it is not
    /// signed in), and answers `api … user` with an account.
    fn probe_stub(dir: &Path, name: &str) -> PathBuf {
        let bin = dir.join(name);
        let (log, out) = (dir.join(format!("{name}.log")), dir.join(format!("{name}.out")));
        std::fs::write(
            &bin,
            format!(
                "#!/bin/sh\necho \"$*\" >> '{log}'\ncase \"$1 $2\" in\n  \"auth status\") [ -f \
                 '{out}' ] && {{ echo 'not logged in' >&2; exit 1; }}; exit 0 ;;\n  \"api \
                 --hostname\") echo '{{\"username\":\"me\"}}' ;;\nesac\n",
                log = log.display(),
                out = out.display()
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        bin
    }

    /// What T-1067 keeps as it was: GitHub's probe asks no account (its
    /// list is `--author @me`); a CLI not signed in is the sign-in's
    /// trouble with its fix, its account never asked; and the first
    /// candidate signed in reads the host, in order.
    #[test]
    fn a_probe_asks_glab_alone_for_the_account_and_keeps_the_sign_in_and_the_order() {
        let dir = std::env::temp_dir().join(format!("msmn-forge-order-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let gh = Cli { forge: Forge::GitHub, bin: probe_stub(&dir, "gh") };
        let glab = Cli { forge: Forge::GitLab, bin: probe_stub(&dir, "glab") };
        let calls = |name: &str| std::fs::read_to_string(dir.join(format!("{name}.log")));
        let calls = |name: &str| calls(name).unwrap_or_default();

        // GitHub, signed in: read, no account asked, believed for PROBE_FOR.
        let probe = probe_host("github.com", std::slice::from_ref(&gh));
        assert_eq!(
            (probe.reader(), probe.viewer.as_deref(), probe.lost.as_ref()),
            (Some(&gh), None, None)
        );
        assert!(!calls("gh").contains("user"), "{}", calls("gh"));
        let mut held = probe.clone();
        held.at = Instant::now() - BACKOFF;
        assert!(!held.stale());

        // glab not signed in: the sign-in's words and fix, no account asked.
        std::fs::write(dir.join("glab.out"), "").unwrap();
        let probe = probe_host("gitlab.lab", std::slice::from_ref(&glab));
        assert_eq!(probe.cli, None);
        assert_eq!(
            probe.lost.as_deref(),
            Some("gitlab.lab sign-in: not logged in (glab auth login --hostname gitlab.lab)")
        );
        assert!(!calls("glab").contains("user"), "{}", calls("glab"));

        // In order: glab first, not signed in; gh signed in reads the host.
        let probe = probe_host("git.lab", &[glab.clone(), gh.clone()]);
        assert_eq!((probe.reader(), probe.lost.as_ref()), (Some(&gh), None));
        // glab signed in, its account answering: glab reads it, by name.
        let _ = std::fs::remove_file(dir.join("glab.out"));
        let probe = probe_host("git.lab", &[glab.clone(), gh.clone()]);
        assert_eq!((probe.reader(), probe.viewer.as_deref()), (Some(&glab), Some("me")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A pass lists a host probed on it from that probe (T-1067), a kept
    /// probe's host from the kept probe, a lost host not at all, and a
    /// repository backing off (a rate limit, T-800, T-895) not at all, a
    /// burst's pass aside.
    #[test]
    fn a_pass_lists_a_reprobed_host_from_the_new_probe_and_keeps_each_backoff() {
        let remote = |host: &str, path: &str| Remote { host: host.into(), path: path.into() };
        let gh = Cli { forge: Forge::GitHub, bin: "/bin/gh".into() };
        let glab = Cli { forge: Forge::GitLab, bin: "/bin/glab".into() };
        let probe = |cli: &Cli, viewer: Option<&str>, lost: Option<&str>| HostProbe {
            cli: Some(cli.clone()),
            at: Instant::now(),
            viewer: viewer.map(str::to_string),
            lost: lost.map(str::to_string),
        };
        let mut s = State::default();
        s.probes.insert("github.com".into(), probe(&gh, None, None));
        // Its account unknown, and stale: probed again on this pass.
        s.probes.insert("gitlab.lab".into(), probe(&glab, None, Some("account unknown")));
        // Its account unknown, not yet due again.
        s.probes.insert("gitlab.down".into(), probe(&glab, None, Some("account unknown")));
        let repos = vec![
            (remote("github.com", "o/a"), PathBuf::from("/a")),
            (remote("github.com", "o/limited"), PathBuf::from("/l")),
            (remote("gitlab.lab", "g/b"), PathBuf::from("/b")),
            (remote("gitlab.lab", "g/limited"), PathBuf::from("/m")),
            (remote("gitlab.down", "g/c"), PathBuf::from("/c")),
        ];
        let limited = "rate limited by the forge: HTTP 429".to_string();
        for key in ["github.com/o/limited", "gitlab.lab/g/limited"] {
            s.errors.push((key.into(), limited.clone()));
            s.asked.insert(key.into(), Instant::now());
        }
        let probing =
            vec![ProbeQuery { host: "gitlab.lab".into(), candidates: vec![glab.clone()] }];
        let keys = |q: &[RepoQuery]| q.iter().map(RepoQuery::key).collect::<Vec<_>>();
        let pend = |p: &[PendingRepo]| p.iter().map(|p| p.remote.key()).collect::<Vec<_>>();

        let (listed, pending) = split_repos(&repos, &probing, &s, false);
        assert_eq!(keys(&listed), ["github.com/o/a"], "the kept probe's host, by its CLI");
        assert_eq!(listed[0].cli, gh);
        assert_eq!(pend(&pending), ["gitlab.lab/g/b"], "the reprobed host waits for its probe");

        // The probe answers with the account: listed by it on this pass.
        let mut q = Query { pending, ..Default::default() };
        list_probed(&mut q, &[("gitlab.lab".into(), probe(&glab, Some("me"), None))]);
        assert_eq!(keys(&q.repos), ["gitlab.lab/g/b"]);
        assert_eq!(q.repos[0].viewer.as_deref(), Some("me"));

        // The minute owns retries, including after the backoff expires.
        for asked in s.asked.values_mut() {
            *asked -= backoff();
        }
        let (listed, pending) = split_repos(&repos, &probing, &s, true);
        assert_eq!(keys(&listed), ["github.com/o/a"]);
        assert_eq!(pend(&pending), ["gitlab.lab/g/b"]);
    }

    #[test]
    fn the_floor_holds_a_repository_read_inside_the_burst_and_one_that_failed() {
        let mut s = State::default();
        let burst = Duration::from_millis(BURST_MS);
        assert!(s.due_for("github.com/o/r", burst), "never asked");
        s.asked.insert("github.com/o/r".into(), Instant::now());
        assert!(!s.due_for("github.com/o/r", burst), "inside the floor");
        s.asked
            .insert("github.com/o/r".into(), Instant::now() - Duration::from_millis(BURST_MS + 1));
        assert!(s.due_for("github.com/o/r", burst), "past the floor");
        s.errors.push(("github.com/o/r".into(), "boom".into()));
        assert!(!s.due_for("github.com/o/r", burst), "a failing repository waits for the backoff");
    }

    #[test]
    fn a_pipeline_in_flight_reads_its_repository_every_fifteen_seconds() {
        let mut s = State::default();
        let (open, merged, settled, closed) =
            (ulid::Ulid::new(), ulid::Ulid::new(), ulid::Ulid::new(), ulid::Ulid::new());
        s.sets.insert(open, vec![pr(1, PrState::Open, Pipeline::Running(String::new()))]);
        // Deployed to staging, waiting on the manual production job.
        s.sets.insert(
            merged,
            vec![pr(2, PrState::Merged, Pipeline::Waiting("deploy:production".into()))],
        );
        s.sets.insert(settled, vec![pr(3, PrState::Merged, Pipeline::Passed)]);
        s.sets.insert(closed, vec![pr(4, PrState::Closed, Pipeline::Running(String::new()))]);
        assert_eq!(s.busy(0), HashSet::from([open, merged]));
        // The minute's pass is not due, the busy repository is at 15 s.
        s.last = Some(Instant::now());
        assert!(!s.due());
        s.asked.insert("github.com/o/r".into(), Instant::now() - Duration::from_secs(14));
        assert!(!s.due_for("github.com/o/r", BUSY_EVERY));
        s.asked.insert("github.com/o/r".into(), Instant::now() - BUSY_EVERY);
        assert!(s.due_for("github.com/o/r", BUSY_EVERY));
        // A repository whose call failed waits for the backoff.
        s.errors.push(("github.com/o/r".into(), "boom".into()));
        assert!(!s.due_for("github.com/o/r", BUSY_EVERY));
        assert!(BUSY_EVERY < EVERY && EVERY < BACKOFF);
    }

    /// T-895: a ticket with news is read on the busy cadence for the warm
    /// window and on the minute after it; an owed read settles on a read
    /// begun since the ask, never on one before it, and a board no forge
    /// reads owes nothing; the forge's rate limit is named with its
    /// backoff.
    #[test]
    fn a_warm_ticket_is_busy_for_the_window_and_an_owed_read_settles_on_a_read_since() {
        let mut s = State::default();
        let (warm, quiet, closed) = (ulid::Ulid::new(), ulid::Ulid::new(), ulid::Ulid::new());
        s.sets.insert(warm, vec![pr(1, PrState::Open, Pipeline::Unknown)]);
        s.sets.insert(quiet, vec![pr(2, PrState::Open, Pipeline::Unknown)]);
        s.sets.insert(closed, vec![pr(3, PrState::Closed, Pipeline::Unknown)]);
        assert!(s.busy(10_000).is_empty(), "nothing runs and nothing is warm");
        s.warm(warm, 10_000);
        s.warm(warm, 9_000);
        assert_eq!(s.warm[&warm], 10_000, "news keeps its latest moment");
        assert_eq!(s.busy(10_000 + WARM_MS - 1), HashSet::from([warm]), "inside the window");
        assert!(s.busy(10_000 + WARM_MS).is_empty(), "the minute's pass after it");
        // A ticket with no set yet (a Summary address just written) is warm
        // all the same: the busy road reads it by its addresses.
        let named = ulid::Ulid::new();
        s.warm(named, 20_000);
        assert_eq!(s.busy(20_000), HashSet::from([warm, named]));
        s.keep_tickets(&HashSet::from([warm, quiet, closed]));
        assert!(!s.warm.contains_key(&named), "a ticket gone is forgotten");

        // Owed from the ask's own moment.
        s.owed.insert(warm, 30_000);
        s.owed.insert(quiet, 30_000);
        s.at_ms.insert(warm, 29_999);
        s.at_ms.insert(quiet, 30_000);
        s.remotes
            .insert(PathBuf::from("/r"), Some(Remote::parse("https://github.com/o/r").unwrap()));
        s.settle_owed(&[]);
        assert!(s.owed.contains_key(&warm), "a read begun before the ask answers nothing");
        assert!(!s.owed.contains_key(&quiet), "a read begun at the ask answers it");
        assert!(s.awaited(warm));
        // A ticket no read can name (a checkout ticket with no address) is
        // owed nothing, whatever it was owed.
        s.settle_owed(&[warm]);
        assert!(!s.owed.contains_key(&warm), "unnamed: dropped, never read");
        assert!(!s.awaited(warm));
        // No forge reads this board: nothing is owed.
        s.owed.insert(quiet, 40_000);
        s.remotes.insert(PathBuf::from("/r"), None);
        s.settle_owed(&[]);
        assert!(s.owed.is_empty());

        // The rate limit, named.
        assert!(rate_limited("HTTP 429: You have exceeded a secondary rate limit."));
        assert!(rate_limited("API rate limit exceeded for user ID 1 (HTTP 403)"));
        assert!(rate_limited("GET https://gitlab.example.com/api/v4/x: 429 Too Many Requests"));
        assert!(!rate_limited("HTTP 502: Bad Gateway"));
        s.errors.push(("github.com/o/r".into(), "HTTP 429: secondary rate limit".into()));
        assert_eq!(
            s.trouble().as_deref(),
            Some("github.com/o/r: rate limited by the forge ∙ read again in 5 min")
        );
        assert!(WARM_MS > BUSY_EVERY.as_millis() as u64 && WARM_MS < backoff().as_millis() as u64);
    }

    #[test]
    fn a_push_moves_what_a_ticket_pushed_and_a_commit_alone_does_not() {
        let dir = std::env::temp_dir().join(format!("msmn-forge-pushed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(args)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@t")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@t")
                .stderr(Stdio::null())
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}");
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("a"), "a").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "one"]);
        let legs = vec![LegQuery {
            repo: dir.clone(),
            reflog: Default::default(),
            remote: Remote::parse("https://github.com/o/r").unwrap(),
            repo_paths: vec!["o/r".into()],
            dir: dir.clone(),
            base_oid: String::new(),
        }];
        let now =
            |legs: &[LegQuery]| RemoteRefs::default().pushed("msmn/T-1", legs, &leg_logs(legs));
        assert_eq!(now(&legs), Some(Vec::new()), "nothing pushed");
        std::fs::write(dir.join("a"), "b").unwrap();
        git(&["commit", "-qam", "two"]);
        let mut pass = RemoteRefs::default();
        assert_eq!(
            pass.pushed("msmn/T-1", &legs, &leg_logs(&legs)),
            Some(Vec::new()),
            "a commit is not a push"
        );
        // A push updates the remote-tracking ref to the pushed commit.
        let tip = git(&["rev-parse", "HEAD"]);
        git(&["update-ref", "refs/remotes/origin/msmn/T-1", &tip]);
        assert_eq!(
            pass.pushed("msmn/T-1", &legs, &leg_logs(&legs)),
            Some(vec![]),
            "one ref snapshot per pass"
        );
        assert_eq!(now(&legs), Some(vec![format!("o/r refs/remotes/origin/msmn/T-1 {tip}")]));
        // A ref at a commit this worktree never held is someone else's.
        git(&["commit", "-q", "--allow-empty", "-m", "three"]);
        let other = git(&["commit-tree", "-m", "x", &format!("{tip}^{{tree}}")]);
        git(&["update-ref", "refs/remotes/origin/other", &other]);
        assert_eq!(now(&legs).unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn workspace_reads_require_written_pushed_and_named_legs() {
        use crate::testrepo::{init, read, run};

        let root = tempfile::tempdir().unwrap();
        let branch = "msmn/T-1-topic";
        let leg = |name: &str| {
            let repo = root.path().join(name);
            let dir = root.path().join(format!("{name}-worktree"));
            init(&repo, "file", "base");
            let base_oid = read(&repo, &["rev-parse", "HEAD"]).trim().to_owned();
            run(&repo, &["worktree", "add", "-qb", branch, dir.to_str().unwrap()]);
            LegQuery {
                repo,
                reflog: Default::default(),
                remote: Remote { host: "github.com".into(), path: format!("o/{name}") },
                repo_paths: vec![format!("o/{name}")],
                dir,
                base_oid,
            }
        };
        let written = leg("written");
        let pushed = leg("pushed");
        let named = leg("named");
        let idle = leg("idle");
        // A merged or reset ticket can have no commits ahead, despite its
        // worktree's reflog still identifying its PR.
        run(&written.dir, &["commit", "-q", "--allow-empty", "-m", "work"]);
        run(&written.dir, &["reset", "-q", "--hard", &written.base_oid]);
        // A push from another checkout can advance the tracking ref to a
        // commit the worktree has never seen, with its local HEAD unchanged.
        run(&pushed.repo, &["commit", "-q", "--allow-empty", "-m", "remote work"]);
        run(&pushed.repo, &["update-ref", &format!("refs/remotes/origin/{branch}"), "HEAD"]);
        run(&idle.repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);

        let id = ulid::Ulid(1);
        let query = Query {
            tickets: vec![TicketQuery {
                ticket: id,
                branch: branch.into(),
                multi_repo: true,
                repos: vec![named.remote.clone()],
                legs: vec![written.clone(), pushed.clone(), named.clone(), idle],
                created: vec!["https://github.com/o/named/pull/42".into()],
                theirs: Vec::new(),
                held: Vec::new(),
                aside: Vec::new(),
            }],
            ..Default::default()
        };
        let sample = sample(prepare(query, 1), 1);
        assert_eq!(sample.repos_of[&id], [named.remote, written.remote, pushed.remote]);
        assert!(sample.basis[&id]
            .pushed
            .as_ref()
            .unwrap()
            .iter()
            .any(|r| { r.starts_with(&format!("o/pushed refs/remotes/origin/{branch} ")) }));
        assert!(!read_whole(sample.repos_of.get(&id), &sample.repos, |_| false));
    }

    /// T-800: a full list (the account authored a hundred newer PRs in the
    /// repository) that leaves a ticket's PR out has not said it is gone:
    /// that one is read by itself. A list with room to spare has.
    #[test]
    fn a_pr_a_full_list_cut_off_is_read_by_itself() {
        let held = [pr(3, PrState::Open, Pipeline::Passed), pr(4, PrState::Merged, Pipeline::None)];
        let listed =
            [pr(4, PrState::Merged, Pipeline::None), pr(900, PrState::Open, Pipeline::None)];
        let full = HashSet::from(["o/r".to_string()]);
        let cut: Vec<u64> = unlisted(&held, &listed, &full).iter().map(|p| p.number).collect();
        assert_eq!(cut, [3]);
        assert!(unlisted(&held, &listed, &HashSet::new()).is_empty(), "room to spare: gone");
        let mut elsewhere = held.clone();
        elsewhere[0].repo = "o/s".into();
        assert!(unlisted(&elsewhere[..1], &listed, &full).is_empty(), "another repository's list");
    }

    /// T-1317: a held PR whose own reading is final is not read by itself
    /// again: merged with its merge commit known, or a GitLab MR closed
    /// (the list is by `updated_at`, so a reopen comes back listed). An
    /// open or draft one is, a merged one whose commit the list lagged is,
    /// and a GitHub PR closed is (its list is newest-created first).
    #[test]
    fn a_pr_whose_state_is_final_is_settled_and_an_open_one_is_not() {
        let mut merged = pr(1, PrState::Merged, Pipeline::Passed);
        assert!(!settled(&merged), "merged with no merge commit read yet");
        merged.merge_oid = "m1".into();
        assert!(settled(&merged));
        let closed = pr(2, PrState::Closed, Pipeline::None);
        assert!(!settled(&closed), "a GitHub PR closed may reopen outside the list");
        let mut mr = closed.clone();
        mr.forge = Forge::GitLab;
        assert!(settled(&mr));
        for state in [PrState::Open, PrState::Draft] {
            let mut open = pr(3, state, Pipeline::Running(String::new()));
            open.forge = Forge::GitLab;
            assert!(!settled(&open), "{state:?}");
        }
    }

    /// T-1317, measured on simbly's shape: an account's GitLab list full at
    /// a hundred newer MRs, and two tickets holding the same 150 merged
    /// MRs, a closed one and a draft. A pass read every held MR the list
    /// cut by itself, per ticket (2 × 152 calls, about 0.5 s each, then the
    /// draft twice more for its head): 70 to 120 s on the board. Now the
    /// settled ones keep their reading, and the draft is read once for both
    /// tickets and both reasons: three calls in all.
    #[test]
    fn a_settled_mr_a_full_list_cut_is_not_read_again_and_an_open_one_is_read_once() {
        let dir = std::env::temp_dir().join(format!("msmn-forge-settled-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mr = |iid: u64, state: &str| {
            format!(
                r#"{{"iid":{iid},"state":"{state}","draft":{draft},"title":"t","sha":"h{iid}","source_branch":"b{iid}","target_branch":"main","merge_commit_sha":"m{iid}","web_url":"https://gitlab.com/g/r/-/merge_requests/{iid}","updated_at":"2026-11-19T12:00:00Z"}}"#,
                draft = state == "opened"
            )
        };
        let list: Vec<String> = (1000..1100).map(|i| mr(i, "merged")).collect();
        std::fs::write(dir.join("list.json"), format!("[{}]", list.join(","))).unwrap();
        std::fs::write(dir.join("mr7.json"), mr(7, "opened")).unwrap();
        let log = dir.join("glab.log");
        let bin = dir.join("glab");
        std::fs::write(
            &bin,
            format!(
                "#!/bin/sh\necho \"$*\" >> '{log}'\ncase \"$*\" in\n  *'merge_requests?'*) cat \
                 '{list}' ;;\n  *merge_requests/7) cat '{mr7}' ;;\n  *pipelines*) echo '[]' ;;\n  \
                 *) echo '{{}}' ;;\nesac\n",
                log = log.display(),
                list = dir.join("list.json").display(),
                mr7 = dir.join("mr7.json").display(),
            ),
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let remote = Remote { host: "gitlab.com".into(), path: "g/r".into() };
        let gitlab = |mut p: Pr| {
            p.forge = Forge::GitLab;
            p.repo = "g/r".into();
            p.url = format!("https://gitlab.com/g/r/-/merge_requests/{}", p.number);
            p.merged_ms = 1;
            p
        };
        let mut held: Vec<Pr> = (1..=150)
            .map(|n| {
                let mut p = gitlab(pr(100 + n, PrState::Merged, Pipeline::Passed));
                p.merge_oid = format!("m{}", 100 + n);
                p
            })
            .collect();
        held.push(gitlab(pr(5, PrState::Closed, Pipeline::None)));
        held.push(gitlab(pr(7, PrState::Draft, Pipeline::Running(String::new()))));
        let commit_pipelines = held
            .iter()
            .filter(|p| p.state == PrState::Merged)
            .map(|p| ((p.repo.clone(), p.merge_oid.clone()), (Pipeline::Passed, 0)))
            .collect();
        let ticket = |held: &[Pr]| TicketQuery {
            ticket: ulid::Ulid::new(),
            branch: String::new(),
            multi_repo: false,
            legs: Vec::new(),
            created: Vec::new(),
            theirs: Vec::new(),
            repos: vec![remote.clone()],
            held: held.to_vec(),
            aside: Vec::new(),
        };
        let q = Query {
            repos: vec![RepoQuery {
                remote: remote.clone(),
                cli: Cli { forge: Forge::GitLab, bin: bin.clone() },
                viewer: Some("me".into()),
                dir: dir.clone(),
            }],
            tickets: vec![ticket(&held), ticket(&held)],
            commit_pipelines,
            ..Default::default()
        };
        let out = sample(prepare(q, 10 * SUPERSEDED_READ_MS), 10 * SUPERSEDED_READ_MS);
        let calls = std::fs::read_to_string(&log).unwrap_or_default();
        let reads: Vec<&str> = calls.lines().filter(|l| l.contains("merge_requests/")).collect();
        assert_eq!(reads, ["api --hostname gitlab.com projects/g%2Fr/merge_requests/7"], "{calls}");
        assert_eq!(out.calls as usize, calls.lines().count(), "the pass counts its own calls");
        assert_eq!(out.calls, 3, "the list, the draft, its head's pipelines: {calls}");
        for set in out.sets.values() {
            assert_eq!(set.len(), 152, "every held MR stays the ticket's");
            assert!(set.iter().any(|p| p.number == 5 && p.state == PrState::Closed));
            assert!(set.iter().any(|p| p.number == 7 && p.state == PrState::Draft));
        }
        assert!(slow_read("minute", &out).is_none(), "a quick read says nothing");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// T-1317: a read off the minute leaves a failed repository out, and
    /// that one holds none of the others; one asked inside the floor still
    /// holds the read. A failure says itself with its retry, and an answer
    /// after it says so; a slow read says how long and how many calls.
    #[test]
    fn a_failed_repository_holds_no_other_busy_read_and_says_when_it_is_read_again() {
        let mut s = State::default();
        let (ok, down) = ("gitlab.com/g/ok".to_string(), "gitlab.com/g/down".to_string());
        s.errors.push((down.clone(), "glab: 429 Too Many Requests (HTTP 429)".into()));
        s.asked.insert(down.clone(), Instant::now());
        s.asked.insert(ok.clone(), Instant::now() - BUSY_EVERY);
        assert!(s.failed(&down) && !s.failed(&ok));
        assert!(
            !s.burst_held(&[ok.clone(), down.clone()], BUSY_EVERY),
            "the failed one holds none"
        );
        assert!(!s.due_for(&down, BUSY_EVERY), "and is the minute's backoff's");
        s.asked.insert(ok.clone(), Instant::now());
        assert!(s.burst_held(&[ok.clone(), down.clone()], BUSY_EVERY), "inside the floor");

        let report = |key: &str, error: Option<&str>| RepoReport {
            key: key.into(),
            path: key.trim_start_matches("gitlab.com/").into(),
            error: error.map(str::to_string),
        };
        let lines = read_lines(
            &s.errors,
            &[report(&ok, Some("glab did not finish within 20s")), report(&down, None)],
        );
        assert_eq!(
            lines,
            [
                format!("forge: {ok} failed: glab did not finish within 20s ∙ read again in 5 min"),
                format!("forge: {down} answers again"),
            ]
        );
        let limited = read_lines(&[], &[report(&down, Some("glab: 429 Too Many Requests"))]);
        assert_eq!(
            limited,
            [format!("forge: {down} failed: rate limited by the forge ∙ read again in 5 min")]
        );
        assert!(read_lines(&[], &[report(&ok, None)]).is_empty(), "an answer as before is quiet");

        let mut slow = Sample { took: SLOW_READ, calls: 216, ..Default::default() };
        slow.repos = vec![report(&ok, None), report(&down, None)];
        assert_eq!(
            slow_read("minute", &slow).as_deref(),
            Some("forge: the minute read took 20.0 s, 216 calls over 2 repositories and 0 tickets")
        );
    }

    /// T-800: a fork's checkout reads its `origin` and names its upstream
    /// beside it, so a PR opened against the upstream is the leg's; a
    /// remote on another host is not; `insteadOf` is git's own spelling.
    #[test]
    fn a_forks_remotes_name_the_upstream_beside_origin() {
        let dir = std::env::temp_dir().join(format!("msmn-forge-fork-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let st = Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(args)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .unwrap();
            assert!(st.success(), "git {args:?}");
        };
        assert_eq!(remotes_of(&dir, "main"), Err(RemoteMissing::Unresolved));
        git(&["init", "-q", "-b", "main"]);
        assert_eq!(remotes_of(&dir, "main"), Err(RemoteMissing::NoRemotes));
        git(&["remote", "add", "backup", "/local/mirror"]);
        assert_eq!(remotes_of(&dir, "main"), Err(RemoteMissing::Unresolved));
        git(&["remote", "add", "origin", "https://github.com/me/r.git"]);
        git(&["remote", "add", "upstream", "gh:o/r.git"]);
        git(&["config", "url.https://github.com/.insteadOf", "gh:"]);
        git(&["remote", "add", "mirror", "https://gitlab.com/o/r.git"]);
        let r = remotes_of(&dir, "main").unwrap();
        assert_eq!(r.remote.key(), "github.com/me/r", "origin, the base branch tracking none");
        assert_eq!(r.paths, ["me/r", "o/r"], "the upstream beside it, the other host's not");
        assert_eq!(remote_of(&dir, "main"), Some(r.remote.clone()));
        let mut s = State::default();
        s.remember_remote(dir.clone(), Ok(r));
        assert_eq!(s.remotes[&dir].as_ref().map(Remote::key).as_deref(), Some("github.com/me/r"));
        assert_eq!(s.repo_paths(&dir), ["me/r", "o/r"]);
        assert!(s.repo_paths(&dir.join("nope")).is_empty());
        let t = ulid::Ulid::new();
        let mut upstream = pr(7, PrState::Merged, Pipeline::Passed);
        upstream.repo = "o/r".into();
        upstream.head_oid = "tip".into();
        s.sets.insert(t, vec![upstream]);
        assert!(s.merged_at(t, &dir, "tip").is_some(), "the upstream's PR lands the fork's leg");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// T-800: an `~/.ssh/config` alias names the host it reaches.
    #[test]
    fn an_ssh_alias_resolves_through_ssh_config() {
        if Command::new("ssh").arg("-V").output().is_err() {
            eprintln!("skipped: no ssh");
            return;
        }
        let dir = std::env::temp_dir().join(format!("msmn-forge-ssh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config = dir.join("config");
        std::fs::write(&config, "Host github-work\n  HostName ssh.github.com\n  Port 443\n")
            .unwrap();
        let host = ssh_hostname("github-work", Some(&config));
        assert_eq!(host.as_deref(), Some("ssh.github.com"));
        assert_eq!(forge::canonical_host(&host.unwrap()), "github.com");
        assert_eq!(ssh_hostname("plain.example", Some(&config)).as_deref(), Some("plain.example"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// T-799: #42 merged with its head one past the worktree's tip (a
    /// reviewer's commit). Where the head is here, git says it carries the
    /// tip and the forge is not asked; where it is not, the forge's commits
    /// say, once — the next pass stands on the answer. A head the tip has
    /// moved past, a failed call, a leg still at its cut and a side branch
    /// land nothing.
    #[test]
    fn a_merged_head_past_the_tip_is_asked_of_git_then_once_of_the_forge() {
        let dir = std::env::temp_dir().join(format!("msmn-forge-landed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(args)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@t")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@t")
                .stderr(Stdio::null())
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}");
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        let branch = "msmn/T-9-x";
        git(&["init", "-q", "-b", "main"]);
        git(&["commit", "-q", "--allow-empty", "-m", "base"]);
        let base = git(&["rev-parse", "HEAD"]);
        git(&["checkout", "-qb", branch]);
        git(&["commit", "-q", "--allow-empty", "-m", "work"]);
        let tip = git(&["rev-parse", "HEAD"]);
        // The reviewer's commit, fetched: on the remote-tracking ref only.
        let fetched =
            git(&["commit-tree", "-p", &tip, "-m", "suggestion", &format!("{tip}^{{tree}}")]);
        git(&["update-ref", &format!("refs/remotes/origin/{branch}"), &fetched]);
        let remote_only = "e".repeat(40);
        let t = TicketQuery {
            ticket: ulid::Ulid(9),
            branch: branch.into(),
            multi_repo: false,
            legs: vec![LegQuery {
                repo: dir.clone(),
                reflog: Default::default(),
                remote: Remote::parse("https://github.com/o/r").unwrap(),
                repo_paths: vec!["o/r".into()],
                dir: dir.clone(),
                base_oid: base.clone(),
            }],
            created: Vec::new(),
            theirs: Vec::new(),
            repos: Vec::new(),
            held: Vec::new(),
            aside: Vec::new(),
        };
        let merged = |head: &str| {
            let mut p = pr(42, PrState::Merged, Pipeline::Passed);
            p.head_oid = head.into();
            p.head_ref = branch.into();
            p.merge_oid = "f".repeat(40);
            p
        };
        let here = ["o/r".to_string()];
        let mut asked = 0;

        // Fetched: git answers, the forge is never asked.
        let mut set = [merged(&fetched)];
        let known = landed_reads(&mut set, &t, None, |_, _| {
            asked += 1;
            None
        });
        assert_eq!(set[0].landed_tips, std::slice::from_ref(&tip));
        assert_eq!(known.get(&("o/r".into(), fetched.clone(), tip.clone())), Some(&true));
        assert_eq!(forge::merged_at(&set, &here, &tip).map(|p| p.number), Some(42));
        assert_eq!(asked, 0, "a head here is git's to answer");

        // Never fetched: the forge's commits answer, and the next pass
        // stands on that answer without a call.
        let mut set = [merged(&remote_only)];
        let known = landed_reads(&mut set, &t, None, |p, at| {
            asked += 1;
            Some(p.number == 42 && at == tip)
        });
        assert_eq!((asked, set[0].landed_tips.clone()), (1, vec![tip.clone()]));
        let mut again = [merged(&remote_only)];
        let kept = landed_reads(&mut again, &t, Some(&known), |_, _| {
            asked += 1;
            Some(false)
        });
        assert_eq!((asked, again[0].landed_tips.clone()), (1, vec![tip.clone()]), "asked once");
        assert_eq!(kept, known, "the answers the pass stood on, for the next");

        // A forge that does not answer lands nothing and keeps no answer.
        let mut set = [merged(&remote_only)];
        assert!(landed_reads(&mut set, &t, None, |_, _| None).is_empty());
        assert!(set[0].landed_tips.is_empty());

        // The worker committed after the merge: the head is behind the tip,
        // which git says without the forge.
        git(&["commit", "-q", "--allow-empty", "-m", "after"]);
        let after = git(&["rev-parse", "HEAD"]);
        let mut set = [merged(&tip)];
        let known = landed_reads(&mut set, &t, None, |_, _| {
            asked += 1;
            Some(true)
        });
        assert!(set[0].landed_tips.is_empty());
        assert_eq!(known.get(&("o/r".into(), tip.clone(), after.clone())), Some(&false));
        assert_eq!(forge::merged_at(&set, &here, &after), None, "a commit after is unlanded");

        // A side branch's PR lands only at its head, and a leg still at the
        // commit it was cut at is not asked.
        let mut side = merged(&remote_only);
        side.head_ref = "fix/a".into();
        let mut set = [side];
        assert!(landed_reads(&mut set, &t, None, |_, _| Some(true)).is_empty());
        git(&["reset", "-q", "--hard", &base]);
        let mut set = [merged(&remote_only)];
        assert!(landed_reads(&mut set, &t, None, |_, _| Some(true)).is_empty());
        assert!(set[0].landed_tips.is_empty());
        assert_eq!(asked, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A carried tip survives a restart on its PR (T-799), and seeds the
    /// answers so the first pass asks nothing again.
    #[test]
    fn a_carried_tip_round_trips_and_is_not_asked_again() {
        let t = ulid::Ulid(3);
        let mut s = State::default();
        let mut p = pr(42, PrState::Merged, Pipeline::Passed);
        p.landed_tips = vec!["a".repeat(40)];
        s.sets.insert(t, vec![p.clone()]);
        let text = serde_json::to_string(&ForgeFile::of(&s)).unwrap();
        assert!(text.contains("landed_tips"), "{text}");
        let mut back = State::default();
        back.restore(crate::store::parse_versioned(&text, FORGE_SCHEMA).unwrap(), |_| true);
        assert_eq!(back.sets[&t], vec![p]);
        let key = ("o/r".to_string(), "h".to_string(), "a".repeat(40));
        assert_eq!(back.landed[&t].get(&key), Some(&true));
        let landed = forge::merged_at(&back.sets[&t], &["o/r".into()], &"a".repeat(40));
        assert_eq!(landed.map(|p| p.number), Some(42));
        let plain = serde_json::to_string(&ForgeFile::of(&{
            let mut q = State::default();
            q.sets.insert(t, vec![pr(1, PrState::Open, Pipeline::None)]);
            q
        }))
        .unwrap();
        assert!(!plain.contains("landed_tips"), "written only where there is one: {plain}");
    }

    #[test]
    fn a_reflog_is_read_off_a_worktree_and_nothing_off_a_missing_one() {
        let dir = std::env::temp_dir().join(format!("msmn-forge-reflog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let st = Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(args)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@t")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@t")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .unwrap();
            assert!(st.success(), "git {args:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("a"), "a").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "one"]);
        std::fs::write(dir.join("a"), "b").unwrap();
        git(&["commit", "-qam", "two"]);
        let log = read_reflog(&dir).unwrap();
        assert_eq!(log.len(), 2, "{log:?}");
        assert!(log.iter().all(|m| m.oid.len() == 40 && m.wrote));
        assert!(ReflogCache::default().read(&dir.join("nope")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// T-796: a worktree cut at the base's tip, which a fast-forward merged
    /// MR named as its head, wrote none of the commits it was cut at or
    /// rebased onto; the ones it committed and the rebase's picks it did.
    #[test]
    fn a_worktree_wrote_its_commits_and_never_its_cut_or_its_rebases_base() {
        let root = std::env::temp_dir().join(format!("msmn-forge-wrote-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let git = |dir: &Path, args: &[&str]| -> String {
            let out = Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(args)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@t")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@t")
                .stderr(Stdio::null())
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}");
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        let repo = root.join("repo");
        let wt = root.join("wt");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "base"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "their merged MR"]);
        let cut = git(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["worktree", "add", "-q", "-b", "msmn/T-1-x", wt.to_str().unwrap(), &cut]);
        let cache = ReflogCache::default();
        let written = |dir: &Path| -> Vec<String> {
            cache.read(dir).unwrap().iter().filter(|m| m.wrote).map(|m| m.oid.clone()).collect()
        };
        let cut_log = cache.read(&wt).unwrap();
        assert!(!cut_log.is_empty(), "the cut is in the reflog");
        assert!(
            Arc::ptr_eq(&cut_log, &cache.read(&wt).unwrap()),
            "an unchanged linked worktree reuses its log"
        );
        assert_eq!(written(&wt), Vec::<String>::new(), "a fresh worktree wrote nothing");
        git(&wt, &["commit", "-q", "--allow-empty", "-m", "mine"]);
        let mine = git(&wt, &["rev-parse", "HEAD"]);
        assert_eq!(written(&wt), std::slice::from_ref(&mine));
        // Another merge lands on the base and the worktree rebases onto it:
        // the base's tip is the rebase's start, and its pick is new work.
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "their next MR"]);
        let next = git(&repo, &["rev-parse", "main"]);
        git(&wt, &["rebase", "-q", "--keep-empty", "main"]);
        let picked = git(&wt, &["rev-parse", "HEAD"]);
        let got = written(&wt);
        assert!(got.contains(&mine) && got.contains(&picked), "{got:?}");
        assert!(!got.contains(&cut) && !got.contains(&next), "{got:?}");
        // A reset to the base and a fast-forward pull of it write nothing.
        git(&wt, &["reset", "-q", "--hard", "main"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "their third MR"]);
        let third = git(&repo, &["rev-parse", "main"]);
        git(&wt, &["merge", "-q", "--ff-only", "main"]);
        assert_eq!(git(&wt, &["rev-parse", "HEAD"]), third);
        assert!(!written(&wt).contains(&third));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_state_is_due_on_its_cadence_and_backs_off_after_trouble() {
        let mut s = State::default();
        assert!(s.due(), "never read is due");
        s.last = Some(Instant::now());
        assert!(!s.due());
        s.inflight = true;
        s.last = None;
        assert!(!s.due(), "one pass at a time");
        s.inflight = false;
        s.errors.push(("github.com/o/r".into(), "gh: not logged in".into()));
        assert_eq!(s.trouble().as_deref(), Some("github.com/o/r: gh: not logged in"));
        assert!(!s.present());
        // One failing repository backs off alone (T-800): the pass is due
        // on its minute, and leaves that one out until `BACKOFF` passed.
        s.last = Some(Instant::now() - EVERY);
        assert!(s.due(), "an error does not hold the whole board's pass");
        s.asked.insert("github.com/o/r".into(), Instant::now() - EVERY);
        assert!(s.backing_off("github.com/o/r"));
        assert!(!s.backing_off("github.com/o/s"), "the others are read");
        s.asked.insert("github.com/o/r".into(), Instant::now() - BACKOFF);
        assert!(!s.backing_off("github.com/o/r"), "and it again after the backoff");
    }

    #[test]
    fn a_missing_cli_is_none_and_a_present_one_is_found_on_the_captured_path() {
        let dir = std::env::temp_dir().join(format!("msmn-forge-cli-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("glab"), "#!/bin/sh\n").unwrap();
        let path = dir.to_string_lossy().into_owned();
        assert_eq!(find_cli(Forge::GitLab, Some(&path)).map(|c| c.bin), Some(dir.join("glab")));
        assert_eq!(
            find_cli(Forge::GitHub, Some(&path)).map(|c| c.forge),
            find_cli(Forge::GitHub, None).map(|c| c.forge),
            "falls through to the daemon's own PATH"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A fresh daemon has no probe (T-752): the hosts it probes on its
    /// first pass are listed on that same pass once a CLI answers, and a
    /// host whose probe found none is not.
    #[test]
    fn a_fresh_state_lists_the_probed_hosts_on_the_same_pass() {
        let remote = |host: &str, path: &str| Remote { host: host.into(), path: path.into() };
        let mut q = Query {
            pending: vec![
                PendingRepo { remote: remote("gitlab.lab", "g/a"), dir: "/r".into() },
                PendingRepo { remote: remote("gitlab.lab", "g/b"), dir: "/r/b".into() },
                PendingRepo { remote: remote("github.com", "o/r"), dir: "/r/c".into() },
            ],
            ..Default::default()
        };
        assert!(q.repos.is_empty(), "nothing to list before the probe");
        let glab = Cli { forge: Forge::GitLab, bin: "/bin/glab".into() };
        let answered = vec![
            (
                "gitlab.lab".to_string(),
                HostProbe {
                    cli: Some(glab.clone()),
                    at: Instant::now(),
                    viewer: Some("me".into()),
                    lost: None,
                },
            ),
            (
                "github.com".to_string(),
                HostProbe { cli: None, at: Instant::now(), viewer: None, lost: None },
            ),
        ];
        list_probed(&mut q, &answered);
        let keys: Vec<String> = q.repos.iter().map(RepoQuery::key).collect();
        assert_eq!(keys, vec!["gitlab.lab/g/a", "gitlab.lab/g/b"]);
        assert!(q.repos.iter().all(|r| r.cli == glab && r.viewer.as_deref() == Some("me")));
        assert_eq!(q.repos[1].dir, PathBuf::from("/r/b"));
        assert!(q.pending.is_empty());
    }

    /// A repository that did not answer keeps the previous read's PRs; one
    /// that answered says what it says now (T-752, T-795).
    #[test]
    fn a_repository_that_did_not_answer_carries_its_prs_over() {
        let mut other = pr(9, PrState::Open, Pipeline::Running(String::new()));
        other.repo = "o/other".into();
        let old = vec![pr(1, PrState::Open, Pipeline::Running(String::new())), other.clone()];
        let new = vec![pr(1, PrState::Merged, Pipeline::Passed)];
        let only_r = HashSet::from(["o/r"]);
        let set = carry(Some(&old), new.clone(), &only_r);
        assert_eq!(set.len(), 2);
        assert!(set.iter().any(|p| p.number == 1 && p.state == PrState::Merged));
        assert!(set.contains(&other), "o/other did not answer: failed, unlisted or no CLI");
        let both = HashSet::from(["o/r", "o/other"]);
        assert_eq!(carry(Some(&old), new.clone(), &both), new, "every repository answered");
        assert_eq!(carry(None, new.clone(), &only_r), new, "a first read carries nothing");
        // An open PR's pipeline read that failed keeps the last one at the
        // same head, and only there.
        let was = pr(1, PrState::Open, Pipeline::Passed);
        let unread = pr(1, PrState::Open, Pipeline::Unknown);
        let set = carry(Some(std::slice::from_ref(&was)), vec![unread.clone()], &only_r);
        assert_eq!(set[0].pipeline, Pipeline::Passed);
        let mut pushed = unread.clone();
        pushed.head_oid = "moved".into();
        let set = carry(Some(std::slice::from_ref(&was)), vec![pushed], &only_r);
        assert_eq!(set[0].pipeline, Pipeline::Unknown, "a new head's pipeline is its own");
    }

    /// An open PR's failure names the open PRs failing, never a merged
    /// one whose settled failure is older news (T-795).
    #[test]
    fn a_failure_names_the_open_prs_that_fail() {
        let merged = pr(1, PrState::Merged, Pipeline::Failed("deploy".into()));
        let green = pr(2, PrState::Open, Pipeline::Passed);
        let red = pr(2, PrState::Open, Pipeline::Failed("test".into()));
        let old = vec![green, merged.clone()];
        let new = vec![red, merged];
        assert_eq!(edge(&old, &new).news(&new), ["pipeline failed #2: test"]);
    }

    /// A path segment or a query value is percent-encoded whole (T-795).
    #[test]
    fn an_api_word_is_percent_encoded() {
        assert_eq!(query_word("g/sub/p"), "g%2Fsub%2Fp");
        assert_eq!(query_word("Production EU+1#x"), "Production%20EU%2B1%23x");
        assert_eq!(query_word("a-b_c.d~e"), "a-b_c.d~e");
    }

    /// A ticket is read only where every repository it comes from answered,
    /// or nothing reads its host (T-795).
    #[test]
    fn a_ticket_is_read_only_where_every_repository_answered() {
        let remote = |host: &str, path: &str| Remote { host: host.into(), path: path.into() };
        let report = |key: &str, error: Option<&str>| RepoReport {
            key: key.into(),
            path: key.split_once('/').unwrap().1.into(),
            error: error.map(str::to_string),
        };
        let repos = vec![remote("github.com", "o/a"), remote("gitlab.com", "g/b")];
        let ok = [report("github.com/o/a", None), report("gitlab.com/g/b", None)];
        assert!(read_whole(Some(&repos), &ok, |_| false));
        let failed = [report("github.com/o/a", None), report("gitlab.com/g/b", Some("502"))];
        assert!(!read_whole(Some(&repos), &failed, |_| false), "a failed call reads nothing");
        let unlisted = [report("github.com/o/a", None)];
        assert!(!read_whole(Some(&repos), &unlisted, |_| false), "nor a repository not listed");
        assert!(
            read_whole(Some(&repos), &unlisted, |h| h == "gitlab.com"),
            "a host no CLI reads is no repository to wait for"
        );
        assert!(read_whole(None, &[], |_| false), "a ticket with no remote");
    }

    /// `forge.json` round-trips the sets, the conflicts said (T-785) and
    /// the settled commits (T-752),
    /// leaves `at_ms` empty (no live read yet), drops a ticket the board no
    /// longer has, and a newer build's file is refused.
    #[test]
    fn the_forge_file_round_trips_and_a_newer_one_is_refused() {
        let (a, gone) = (ulid::Ulid(1), ulid::Ulid(2));
        let mut s = State::default();
        let mut merged = pr(3, PrState::Merged, Pipeline::Failed("deploy:prod".into()));
        merged.merge_oid = "m".into();
        merged.deployed = vec!["staging".into()];
        merged.conflict = true;
        merged.review = Review::Approved;
        let set = forge::ticket_set(vec![
            merged,
            pr(4, PrState::Draft, Pipeline::Waiting(String::new())),
        ]);
        s.sets.insert(a, set.clone());
        s.sets.insert(gone, vec![pr(5, PrState::Open, Pipeline::None)]);
        s.at_ms.insert(a, 7);
        // The conflicts said (T-785): a PR the set no longer holds is not
        // written, nor a ticket the board no longer has.
        s.conflicted.insert(a, vec![("o/r".into(), 4), ("o/r".into(), 99)]);
        s.conflicted.insert(gone, vec![("o/r".into(), 5)]);
        s.commit_pipelines.insert(("o/r".into(), "m".into()), (Pipeline::Passed, 0));
        s.deployed.insert(("o/r".into(), "m".into()), vec!["staging".into()]);
        s.deployed.insert(("o/r".into(), "n".into()), vec!["prod".into()]);
        let text = serde_json::to_string_pretty(&ForgeFile::of(&s)).unwrap();
        assert!(!text.contains("at_ms"), "no time in the file: {text}");
        let back: ForgeFile = crate::store::parse_versioned(&text, FORGE_SCHEMA).unwrap();
        let mut restored = State::default();
        restored.restore(back, |t| t == a);
        assert_eq!(restored.sets.get(&a), Some(&set));
        assert!(!restored.sets.contains_key(&gone));
        assert!(restored.at_ms.is_empty());
        assert_eq!(restored.commit_pipelines, s.commit_pipelines);
        assert_eq!(restored.deployed, s.deployed);
        assert_eq!(restored.conflicted, HashMap::from([(a, vec![("o/r".to_string(), 4)])]));
        assert_eq!(
            text,
            serde_json::to_string_pretty(&ForgeFile::of(&{
                let mut r = State::default();
                r.restore(crate::store::parse_versioned(&text, FORGE_SCHEMA).unwrap(), |_| true);
                r
            }))
            .unwrap(),
            "a load and a save write the same bytes"
        );
        let empty = serde_json::to_string(&ForgeFile::default_of_schema()).unwrap();
        assert_eq!(empty, format!("{{\"schema_version\":{FORGE_SCHEMA}}}"));
        let newer = format!("{{\"schema_version\": {}}}", FORGE_SCHEMA + 1);
        assert!(matches!(
            crate::store::parse_versioned::<ForgeFile>(&newer, FORGE_SCHEMA),
            Err((Some(_), _))
        ));
        assert!(matches!(
            crate::store::parse_versioned::<ForgeFile>("{", FORGE_SCHEMA),
            Err((None, _))
        ));
    }

    /// The back-compat fixture (T-752): schema 1 as this build first wrote
    /// it, missing optional fields, and a word a later build may add. The
    /// PR with an unknown state is dropped; the file is not.
    #[test]
    fn a_schema_one_forge_file_reads() {
        let t = ulid::Ulid(1);
        let text = format!(
            r#"{{
  "schema_version": 1,
  "sets": {{
    "{t}": [
      {{"forge": "gitlab", "repo": "g/p", "number": 1, "url": "https://gitlab.lab/g/p/-/merge_requests/1",
        "state": "merged", "head_oid": "h", "head_ref": "msmn/T-3-x", "merge_oid": "m",
        "review": "none", "pipeline": "passed", "updated_ms": 5, "deployed": ["production"]}},
      {{"forge": "gitlab", "repo": "g/p", "number": 2, "state": "queued"}}
    ]
  }},
  "commits": [{{"repo": "g/p", "oid": "m", "pipeline": "passed"}}],
  "later_field": true
}}"#
        );
        let file: ForgeFile = crate::store::parse_versioned(&text, FORGE_SCHEMA).unwrap();
        let mut s = State::default();
        s.restore(file, |_| true);
        let set = &s.sets[&t];
        assert_eq!(set.len(), 1);
        assert_eq!(
            (set[0].label(), set[0].state, set[0].pipeline.clone()),
            ("!1".into(), PrState::Merged, Pipeline::Passed)
        );
        assert_eq!(set[0].deployed, vec!["production".to_string()]);
        assert_eq!(s.commit_pipelines[&("g/p".to_string(), "m".to_string())].0, Pipeline::Passed);
        let dir = PathBuf::from("/repo");
        s.remotes.insert(dir.clone(), Remote::parse("https://gitlab.com/g/p"));
        assert!(s.merged_at(t, &dir, "h").is_some());
        assert_eq!(set[0].merged_ms, 0, "an older file names no merge time");
    }
}
