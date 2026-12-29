//! Pull requests, as the board reads them off a forge (T-739).
//!
//! The board already answers "is it merged?" from git (T-267); what git
//! cannot say is the PR itself, its pipeline and where it was deployed. The
//! daemon asks the forge CLI the person already signed in to — `gh` on a
//! github.com remote, `glab` on a GitLab host — reads only, one list call
//! per repository per sample, and this module is the pure half of that
//! road: the common `Pr` the two CLIs' JSON is read into, the one
//! `pipeline` word for GitHub's checks and GitLab's pipelines, the remote
//! URL parser that says which forge a repository is on, the rule that binds
//! a PR to a ticket, and the transcript detector that finds the URL a
//! `gh pr create` printed. No I/O here; the daemon's `forge.rs` runs the
//! commands and feeds the answers in.
//!
//! **A ticket's PRs are the PRs its work made**, never the ones its agent
//! mentioned: a PR binds by a fact — its head a commit the worktree wrote
//! (`wrote_commit` over its HEAD reflog), the ticket's own `msmn/` branch
//! as its head, or its URL in the result of a `pr create` a session of the
//! ticket ran — and only among the PRs the signed-in account authored, so a
//! URL a script prints or a commit an agent fetched from a stranger's PR
//! binds nothing.

use std::cmp::Ordering;
use std::hash::{Hash, Hasher};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Which forge a repository lives on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Forge {
    #[serde(rename = "github")]
    GitHub,
    #[serde(rename = "gitlab")]
    GitLab,
}

impl Forge {
    /// The wire and feed word.
    pub fn word(self) -> &'static str {
        match self {
            Forge::GitHub => "github",
            Forge::GitLab => "gitlab",
        }
    }

    pub fn from_word(w: &str) -> Option<Forge> {
        match w {
            "github" => Some(Forge::GitHub),
            "gitlab" => Some(Forge::GitLab),
            _ => None,
        }
    }

    /// The forge's own name, for a sentence: `GitHub`, `GitLab`.
    pub fn name(self) -> &'static str {
        match self {
            Forge::GitHub => "GitHub",
            Forge::GitLab => "GitLab",
        }
    }

    /// The CLI that reads it: `gh` or `glab`.
    pub fn cli(self) -> &'static str {
        match self {
            Forge::GitHub => "gh",
            Forge::GitLab => "glab",
        }
    }

    /// What the forge calls one: `PR` or `MR`.
    pub fn noun(self) -> &'static str {
        match self {
            Forge::GitHub => "PR",
            Forge::GitLab => "MR",
        }
    }

    /// The forge's own spelling of a number: `#42` or `!7`. The sign alone
    /// says which forge, so the card needs no word.
    pub fn label(self, number: u64) -> String {
        match self {
            Forge::GitHub => format!("#{number}"),
            Forge::GitLab => format!("!{number}"),
        }
    }
}

/// A PR's state, as the board reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrState {
    Open,
    Draft,
    Merged,
    /// Closed without merging: the team set the work aside. It stays in a
    /// ticket's set (T-797), so the board still knows the work went through
    /// a pull request, and judges no pipeline of it.
    Closed,
}

impl PrState {
    pub fn word(self) -> &'static str {
        match self {
            PrState::Open => "open",
            PrState::Draft => "draft",
            PrState::Merged => "merged",
            PrState::Closed => "closed",
        }
    }

    pub fn from_word(w: &str) -> Option<PrState> {
        match w {
            "open" => Some(PrState::Open),
            "draft" => Some(PrState::Draft),
            "merged" => Some(PrState::Merged),
            "closed" => Some(PrState::Closed),
            _ => None,
        }
    }

    pub fn is_open(self) -> bool {
        matches!(self, PrState::Open | PrState::Draft)
    }
}

/// The pipeline of a commit — GitHub's checks and GitLab's pipelines under
/// one word. Ordered by how loud it is: a failure outranks a wait, a wait a
/// run, a run a cancelled one, and that a pass, so the worst of several is
/// the fold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pipeline {
    /// Not asked yet, or the forge did not answer: never read as green.
    Unknown,
    /// The forge ran nothing for this commit.
    None,
    Passed,
    /// Ended with no verdict (T-800): cancelled — GitLab's auto-cancel of a
    /// redundant pipeline, a workflow's `cancel-in-progress` — or GitHub's
    /// `stale`. Quiet, never green: nothing failed, and nothing passed.
    Cancelled(String),
    /// The word names the job the forge says is running, where it said
    /// (T-794): a queued one where none has started yet.
    Running(String),
    /// Stopped on a person: a manual job, an environment waiting for its
    /// reviewer. The word names the job where the forge said.
    Waiting(String),
    /// The word names the failing job where the forge said.
    Failed(String),
}

impl Pipeline {
    pub fn word(&self) -> &'static str {
        match self {
            Pipeline::Unknown => "unknown",
            Pipeline::None => "none",
            Pipeline::Passed => "passed",
            Pipeline::Cancelled(_) => "cancelled",
            Pipeline::Running(_) => "running",
            Pipeline::Waiting(_) => "waiting",
            Pipeline::Failed(_) => "failed",
        }
    }

    /// The job the word is about, where there is one.
    pub fn job(&self) -> Option<&str> {
        match self {
            Pipeline::Cancelled(j)
            | Pipeline::Running(j)
            | Pipeline::Waiting(j)
            | Pipeline::Failed(j)
                if !j.is_empty() =>
            {
                Some(j)
            }
            _ => None,
        }
    }

    pub fn from_words(word: &str, job: &str) -> Pipeline {
        let job = job.to_string();
        match word {
            "none" => Pipeline::None,
            "passed" => Pipeline::Passed,
            "cancelled" => Pipeline::Cancelled(job),
            "running" => Pipeline::Running(job),
            "waiting" => Pipeline::Waiting(job),
            "failed" => Pipeline::Failed(job),
            _ => Pipeline::Unknown,
        }
    }

    fn rank(&self) -> u8 {
        match self {
            Pipeline::Unknown => 0,
            Pipeline::None => 1,
            Pipeline::Passed => 2,
            Pipeline::Cancelled(_) => 3,
            Pipeline::Running(_) => 4,
            Pipeline::Waiting(_) => 5,
            Pipeline::Failed(_) => 6,
        }
    }

    /// The louder of two.
    pub fn worst(self, other: Pipeline) -> Pipeline {
        if other.rank() > self.rank() {
            other
        } else {
            self
        }
    }
}

/// A reviewer's verdict on an open PR.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Review {
    #[default]
    None,
    Required,
    Approved,
    ChangesRequested,
}

impl Review {
    pub fn word(self) -> &'static str {
        match self {
            Review::None => "none",
            Review::Required => "required",
            Review::Approved => "approved",
            Review::ChangesRequested => "changes_requested",
        }
    }

    pub fn from_word(w: &str) -> Review {
        match w {
            "required" => Review::Required,
            "approved" => Review::Approved,
            "changes_requested" => Review::ChangesRequested,
            _ => Review::None,
        }
    }
}

/// One failed run of a job (T-1960): its name, and when that run ended, in
/// Unix ms. The end is what tells a retry's failure from the one already
/// said, on both forges: re-running GitHub's failed jobs gives every job of
/// the run a new id, those that did not run again too, and a GitLab job a
/// retry reached later keeps the lower id it was created with.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct JobRun {
    pub job: String,
    /// Zero only in a raw read, for a job that has not ended in a verdict
    /// (in flight, waiting, cancelled): whether it failed before is the last
    /// read's to say (`mesimon-daemon`'s `forge::carry`).
    pub ended_ms: u64,
}

/// One commit's pipeline as a read found it: its word, the forge's id of the
/// run (T-1065, zero where it gave none) and its jobs' failed runs (T-1960).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitRead {
    pub pipeline: Pipeline,
    pub run: u64,
    pub failed_runs: Vec<JobRun>,
}

impl From<(Pipeline, u64)> for CommitRead {
    fn from((pipeline, run): (Pipeline, u64)) -> Self {
        CommitRead { pipeline, run, failed_runs: Vec::new() }
    }
}

/// One pull request as both CLIs' JSON reads into it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pr {
    pub forge: Forge,
    /// `owner/repo` or `group/sub/project`, as the remote spells it.
    pub repo: String,
    pub number: u64,
    /// The PR's title as the forge spells it, scrubbed (T-805); what the
    /// pull requests dialog names a row by.
    pub title: String,
    pub url: String,
    pub state: PrState,
    /// The head commit, what `made here` matches against the commits the
    /// worktree wrote.
    pub head_oid: String,
    pub head_ref: String,
    /// The branch the PR targets, as the forge names it (T-1130): what
    /// the merge commit's pipeline is read on. Empty in an older build's
    /// file, where the read then judges by source alone.
    pub target_ref: String,
    /// The commit the merge landed as, once merged: a squash's, a merge
    /// commit's, or the head itself under a fast-forward.
    pub merge_oid: String,
    pub conflict: bool,
    pub review: Review,
    pub pipeline: Pipeline,
    /// The forge's id of the run `pipeline` was read from (T-1065): a
    /// GitLab pipeline's, zero where the forge gave none (GitHub, a read
    /// that failed, an older build's file). What says a later read whose
    /// job lookup came back empty is still the same wait.
    pub pipeline_run: u64,
    /// The failed run of each blocking job of that pipeline, as the last read
    /// that found it failed had them (T-1960): what says a job retried has
    /// failed again where the word stays `Failed`.
    /// News alone: no gate and no arrival reads it.
    pub failed_runs: Vec<JobRun>,
    /// Unix ms the forge last touched it; what orders a ticket's set.
    pub updated_ms: u64,
    /// Unix ms it merged, zero where it has not or the forge did not say
    /// (T-800): what "the newest merged" means, since `updated_ms` moves on
    /// any comment or bot post.
    pub merged_ms: u64,
    /// The environments the merge commit is deployed to, as the forge names
    /// them (T-801): where the latest successful deployment is that commit
    /// or carries it (`deployed_after`). Read only where a column asks for
    /// one, and only once merged.
    pub deployed: Vec<String>,
    /// The ticket's branch tips this merged PR's head carries though it is
    /// not one of them (T-799): a reviewer's commit on the forge put the
    /// head past the worktree's tip, and the merge landed the tip all the
    /// same. Read by ancestry on the daemon's worker (`merged_past`), never
    /// off the forge's list.
    pub landed_tips: Vec<String>,
    /// The environments this merged PR's repository was proven not to have
    /// at this merge commit (T-2052): nothing there will ever deploy it, so
    /// the ticket's arrival does not wait on it. Set by the daemon's proof
    /// alone (`forge/lacks.rs`), where any doubt sets nothing.
    pub lacks: Vec<String>,
    /// Someone else's PR the ticket's agent reviewed (T-859): named by a
    /// `gh pr` / `glab mr` act the agent ran or by a note's `Summary`, and
    /// found by no list of the account's own. Shown and followed, never
    /// judged: it holds no merge, no DONE and no pipeline gate (`own`).
    pub reviewed: bool,
    /// The person set it aside (T-2055, `Ticket::prs_aside`): nothing waits
    /// for it (`counted`), and its merge still lands its leg (`merged_at`).
    /// Laid on from the ticket (`mark_aside`), never off the forge.
    pub aside: bool,
}

/// The set less the PRs a person set aside (T-2055): what an arrival, a gate
/// or the crown's news waits for. Never what asks whether work landed.
pub fn counted(set: &[Pr]) -> impl Iterator<Item = &Pr> {
    set.iter().filter(|p| !p.aside)
}

/// `counted` as a set of its own, for the rules that read one whole.
pub fn counted_set(set: &[Pr]) -> std::borrow::Cow<'_, [Pr]> {
    if set.iter().any(|p| p.aside) {
        counted(set).cloned().collect::<Vec<_>>().into()
    } else {
        set.into()
    }
}

/// Marks in `set` the PRs whose addresses the ticket holds aside.
pub fn mark_aside(set: &mut [Pr], aside: &[String]) {
    for p in set {
        p.aside = !p.url.is_empty() && aside.iter().any(|u| same_address(u, &p.url));
    }
}

/// The set's own PRs (T-859): the ones the ticket's work made, every
/// reviewed one left out. What the merge, the landing and the pipeline
/// gate judge; a reviewed PR is another ticket's work, so an open one
/// holds nothing and a merged one lands nothing here.
pub fn own(set: &[Pr]) -> impl Iterator<Item = &Pr> {
    set.iter().filter(|p| !p.reviewed)
}

impl Pr {
    /// Its pipeline, as a read of its commit found it.
    pub fn take_pipeline(&mut self, read: CommitRead) {
        self.pipeline = read.pipeline;
        self.pipeline_run = read.run;
        self.failed_runs = read.failed_runs;
    }

    pub fn label(&self) -> String {
        self.forge.label(self.number)
    }

    /// When it merged, for ordering merged PRs (T-800): the forge's merge
    /// time, else its last touch where the forge gave none (a record from
    /// an older build).
    pub fn merged_order(&self) -> u64 {
        if self.merged_ms > 0 {
            self.merged_ms
        } else {
            self.updated_ms
        }
    }

    /// Whether this PR's head is `tip` or carries it (T-799).
    pub fn lands(&self, tip: &str) -> bool {
        !tip.is_empty() && (self.head_oid == tip || self.landed_tips.iter().any(|t| t == tip))
    }
}

/// Each repository's newest merged PR in a set, by when it merged (T-800),
/// never by `updated_ms`, which a comment on an older PR moves. In the
/// order the set first names each repository.
///
/// A repository is its host and path (T-2052): one host's newer merge
/// supersedes nothing on another that serves the same path.
pub fn newest_merged(set: &[Pr]) -> Vec<&Pr> {
    newest_of(set.iter())
}

/// The merges an arrival waits on (T-2055): each repository's newest, and
/// its newest that counts, where the person set the first aside. The proof
/// and the wait judge the second, which is no older merge to them.
pub fn current_merges(set: &[Pr]) -> Vec<&Pr> {
    with_newest(newest_merged(set), counted(set))
}

/// The merges a pass reads the pipeline of, however old (T-2055): the
/// current ones, and each repository's newest the pipeline gate judges
/// (`entry_refusal`), the ticket's own that count: a newer reviewed one
/// supersedes none of those there.
pub fn read_merges(set: &[Pr]) -> Vec<&Pr> {
    with_newest(current_merges(set), own(set).filter(|p| !p.aside))
}

fn with_newest<'a>(mut out: Vec<&'a Pr>, of: impl Iterator<Item = &'a Pr>) -> Vec<&'a Pr> {
    for p in newest_of(of) {
        if !out.iter().any(|n| std::ptr::eq(*n, p)) {
            out.push(p);
        }
    }
    out
}

fn newest_of<'a>(set: impl Iterator<Item = &'a Pr>) -> Vec<&'a Pr> {
    let host = |p: &Pr| repo_of_url(&p.url).map(|r| r.host);
    let mut out: Vec<&Pr> = Vec::new();
    for p in set.filter(|p| p.state == PrState::Merged) {
        match out.iter_mut().find(|n| n.repo == p.repo && host(n) == host(p)) {
            Some(n) => {
                if (p.merged_order(), p.number) > (n.merged_order(), n.number) {
                    *n = p;
                }
            }
            None => out.push(p),
        }
    }
    out
}

/// Read `gh pr list --json …`'s array, or `gh pr view --json …`'s one
/// object (T-800). A line that is not that shape reads as no PRs, never as
/// an error: a forge's words are untrusted text and a surprise in them must
/// not take the sample down.
pub fn parse_gh(repo: &str, json: &str) -> Vec<Pr> {
    let items = match serde_json::from_str::<Value>(json) {
        Ok(Value::Array(items)) => items,
        Ok(one @ Value::Object(_)) => vec![one],
        _ => return Vec::new(),
    };
    items
        .iter()
        .filter_map(|v| {
            let number = v.get("number")?.as_u64()?;
            let state = match v.get("state").and_then(Value::as_str)? {
                "MERGED" => PrState::Merged,
                "CLOSED" => PrState::Closed,
                _ if v.get("isDraft").and_then(Value::as_bool) == Some(true) => PrState::Draft,
                _ => PrState::Open,
            };
            let merge_oid = v
                .get("mergeCommit")
                .and_then(|m| m.get("oid"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let review = match v.get("reviewDecision").and_then(Value::as_str) {
                Some("APPROVED") => Review::Approved,
                Some("CHANGES_REQUESTED") => Review::ChangesRequested,
                Some("REVIEW_REQUIRED") => Review::Required,
                _ => Review::None,
            };
            Some(Pr {
                forge: Forge::GitHub,
                repo: repo.to_string(),
                number,
                title: str_of(v, "title"),
                url: web_url(v, "url"),
                state,
                head_oid: str_of(v, "headRefOid"),
                head_ref: str_of(v, "headRefName"),
                target_ref: str_of(v, "baseRefName"),
                merge_oid,
                conflict: v.get("mergeable").and_then(Value::as_str) == Some("CONFLICTING"),
                review,
                pipeline: gh_rollup(v.get("statusCheckRollup")),
                pipeline_run: 0,
                failed_runs: gh_failed_runs(v.get("statusCheckRollup")),
                updated_ms: iso_ms(v.get("updatedAt")),
                merged_ms: iso_ms(v.get("mergedAt")),
                deployed: Vec::new(),
                landed_tips: Vec::new(),
                lacks: Vec::new(),
                reviewed: false,
                aside: false,
            })
        })
        .collect()
}

/// The one `pipeline` word for a PR's `statusCheckRollup`: the worst of its
/// check runs and status contexts, a failing one named, and a running one
/// named by the first check in progress, else the first queued (T-794).
pub fn gh_rollup(rollup: Option<&Value>) -> Pipeline {
    let Some(Value::Array(entries)) = rollup else { return Pipeline::None };
    let mut fold = Pipeline::None;
    // Whether the running word's job is one in progress, not one queued.
    let mut started = false;
    for e in entries {
        let one = gh_entry(e);
        if let Pipeline::Running(_) = one {
            let now = str_word(e, "status") == "IN_PROGRESS";
            if now && !started && matches!(fold, Pipeline::Running(_)) {
                fold = one;
                started = true;
                continue;
            }
            started |= now;
        }
        fold = fold.worst(one);
    }
    fold
}

/// A field of a check in capitals: GraphQL (`gh pr list`) spells these so,
/// REST (`commits/{sha}/check-runs`) in lower case.
fn str_word(e: &Value, key: &str) -> String {
    e.get(key).and_then(Value::as_str).unwrap_or_default().to_ascii_uppercase()
}

/// One check run or status context as a `Pipeline` word.
fn gh_entry(e: &Value) -> Pipeline {
    let name = job_word(
        e.get("name").or_else(|| e.get("context")).and_then(Value::as_str).unwrap_or_default(),
    );
    let (status, conclusion, state) =
        (str_word(e, "status"), str_word(e, "conclusion"), str_word(e, "state"));
    // A commit status (`StatusContext`) says `state` alone.
    match (status.as_str(), conclusion.as_str(), state.as_str()) {
        (_, "FAILURE" | "TIMED_OUT" | "STARTUP_FAILURE", _) | (_, _, "FAILURE" | "ERROR") => {
            Pipeline::Failed(name)
        }
        (_, "ACTION_REQUIRED", _) | ("WAITING", _, _) => Pipeline::Waiting(name),
        (_, "SUCCESS" | "NEUTRAL" | "SKIPPED", _) | (_, _, "SUCCESS") => Pipeline::Passed,
        // Cancelled, GitHub's `stale` (a run left incomplete for two
        // weeks), or a verdict this build does not know: ended, and
        // never a pass (T-800).
        ("COMPLETED", _, _) | (_, "CANCELLED" | "STALE", _) => Pipeline::Cancelled(name),
        // In progress, queued, pending, requested, expected.
        _ => Pipeline::Running(name),
    }
}

/// The failed runs of a rollup's, a check-runs list's or a status list's
/// entries (T-1960). A check run ended at `completedAt`; a commit status is
/// one post, ended when it was made. A failure with no time is left out.
pub fn gh_failed_runs(entries: Option<&Value>) -> Vec<JobRun> {
    let Some(Value::Array(entries)) = entries else { return Vec::new() };
    let ended = |e: &Value| {
        let keys: &[&str] = if e.get("context").is_some() {
            &["startedAt", "created_at"]
        } else {
            &["completedAt", "completed_at"]
        };
        keys.iter().map(|k| iso_ms(e.get(*k))).find(|ms| *ms != 0)
    };
    entries
        .iter()
        .filter_map(|e| match gh_entry(e) {
            Pipeline::Failed(job) => Some(JobRun { job, ended_ms: ended(e)? }),
            Pipeline::Running(job) | Pipeline::Waiting(job) | Pipeline::Cancelled(job) => {
                Some(JobRun { job, ended_ms: 0 })
            }
            _ => None,
        })
        .collect()
}

/// `gh_failed_runs` of a merge commit: its check runs' answer and its commit
/// statuses' together.
pub fn parse_gh_commit_failures(check_runs: &str, statuses: &str) -> Vec<JobRun> {
    let of = |json: &str, key: &str| {
        let v = serde_json::from_str::<Value>(json).unwrap_or_default();
        gh_failed_runs(v.get(key))
    };
    let mut out = of(check_runs, "check_runs");
    out.extend(of(statuses, "statuses"));
    out
}

/// Read a GitLab MR list's array (`projects/:id/merge_requests`). The list
/// carries no pipeline: that is read by sha afterwards
/// (`parse_gitlab_pipelines`) and stays `Unknown` here.
pub fn parse_glab(repo: &str, json: &str) -> Vec<Pr> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(json) else { return Vec::new() };
    items.iter().filter_map(|v| glab_mr(repo, v)).collect()
}

/// Read GitLab's account-wide list (`merge_requests?scope=all`, T-1243):
/// the MRs of the projects in `paths`, each `repo` spelled as `paths`
/// spells it; another project's are dropped. With the count of MRs the
/// answer held, so a cut list is known as one whatever it kept.
pub fn parse_glab_host(paths: &[String], json: &str) -> (Vec<Pr>, usize) {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(json) else {
        return (Vec::new(), 0);
    };
    let prs = items
        .iter()
        .filter_map(|v| {
            let project = glab_project(v)?;
            let path = paths.iter().find(|p| p.eq_ignore_ascii_case(&project))?;
            glab_mr(path, v)
        })
        .collect();
    (prs, items.len())
}

/// The project an MR object belongs to: `references.full` up to its `!`,
/// else its `web_url`'s path.
fn glab_project(v: &Value) -> Option<String> {
    let full = v.pointer("/references/full").and_then(Value::as_str).unwrap_or_default();
    match full.rsplit_once('!') {
        Some((path, _)) if !path.is_empty() => Some(path.to_string()),
        _ => repo_of_url(v.get("web_url")?.as_str()?).map(|r| r.path),
    }
}

/// GitLab's read of one MR (`projects/:id/merge_requests/:iid`, T-784): the
/// MR as the list spells it, and its head pipeline's word and id where it
/// names one for that head. GitLab's list serves a head minutes old after a
/// push; this read does not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MrRead {
    pub pr: Pr,
    pub pipeline: Option<(Pipeline, u64)>,
}

pub fn parse_glab_mr(repo: &str, json: &str) -> Option<MrRead> {
    let v = serde_json::from_str::<Value>(json).ok()?;
    let pr = glab_mr(repo, &v)?;
    let pipeline = v.get("head_pipeline").filter(|h| h.is_object()).and_then(|h| {
        // A pipeline of another commit says nothing of this head.
        let sha = h.get("sha").and_then(Value::as_str).unwrap_or_default();
        if !sha.is_empty() && sha != pr.head_oid {
            return None;
        }
        let word = gitlab_status(h.get("status").and_then(Value::as_str).unwrap_or_default());
        (word != Pipeline::Unknown).then_some((word, h.get("id")?.as_u64()?))
    });
    Some(MrRead { pr, pipeline })
}

impl Pr {
    /// What a single read says of an open MR over its list row (T-784,
    /// T-787): the state, the head, the conflict, the merge status's review
    /// word and the commit a merge landed as. The list lags both a push and
    /// a merge. Its time where it is the later one, so a set ordered by it
    /// still puts the MR the forge touched last first. A read of another MR
    /// changes nothing.
    pub fn take_read(&mut self, read: &Pr) {
        if read.repo != self.repo || read.number != self.number || read.head_oid.is_empty() {
            return;
        }
        self.state = read.state;
        self.head_oid = read.head_oid.clone();
        if !read.target_ref.is_empty() {
            self.target_ref = read.target_ref.clone();
        }
        self.conflict = read.conflict;
        self.review = read.review;
        self.merge_oid = read.merge_oid.clone();
        self.updated_ms = self.updated_ms.max(read.updated_ms);
        self.merged_ms = read.merged_ms;
    }
}

/// One MR object, as the list and the single read both spell it.
fn glab_mr(repo: &str, v: &Value) -> Option<Pr> {
    let number = v.get("iid")?.as_u64()?;
    let state = match v.get("state").and_then(Value::as_str)? {
        "merged" => PrState::Merged,
        "closed" => PrState::Closed,
        _ if v.get("draft").and_then(Value::as_bool) == Some(true) => PrState::Draft,
        _ => PrState::Open,
    };
    // What is on the target branch (T-754). Under GitLab's default
    // "merge commit" method a squash still lands as a merge commit
    // whose second parent is the squash commit, and the MR carries
    // both shas: the pipeline and the deployments are the merge
    // commit's. A fast-forward or semi-linear squash has no merge
    // commit, and the squash sha is then what landed.
    // A fast-forward merge without a squash has neither (T-795): the head
    // itself is what landed.
    let merged_keys: &[&str] = if state == PrState::Merged {
        &["merge_commit_sha", "squash_commit_sha", "sha"]
    } else {
        &["merge_commit_sha", "squash_commit_sha"]
    };
    let merge_oid = merged_keys
        .iter()
        .filter_map(|k| v.get(*k).and_then(Value::as_str))
        .find(|s| !s.is_empty())
        .unwrap_or_default()
        .to_string();
    let status = v.get("detailed_merge_status").and_then(Value::as_str).unwrap_or_default();
    let conflict =
        v.get("has_conflicts").and_then(Value::as_bool) == Some(true) || status == "conflict";
    let review = match status {
        "not_approved" => Review::Required,
        "requested_changes" => Review::ChangesRequested,
        _ => Review::None,
    };
    Some(Pr {
        forge: Forge::GitLab,
        repo: repo.to_string(),
        number,
        title: str_of(v, "title"),
        url: web_url(v, "web_url"),
        state,
        head_oid: str_of(v, "sha"),
        head_ref: str_of(v, "source_branch"),
        target_ref: str_of(v, "target_branch"),
        merge_oid,
        conflict,
        review,
        pipeline: Pipeline::Unknown,
        pipeline_run: 0,
        failed_runs: Vec::new(),
        updated_ms: iso_ms(v.get("updated_at")),
        merged_ms: iso_ms(v.get("merged_at")),
        deployed: Vec::new(),
        landed_tips: Vec::new(),
        lacks: Vec::new(),
        reviewed: false,
        aside: false,
    })
}

/// The one `pipeline` word for GitLab's `pipelines?sha=` answer: the newest
/// pipeline of the commit itself, and its id for the read of its jobs
/// (T-772). GitLab names no job on this road: a wait or a failure reads
/// bare until the pipeline's jobs are read (`parse_gitlab_job`).
///
/// The commit's own pipeline is the one its push (or its merge request
/// event) ran on `target` (T-1130): a downstream project's trigger, a
/// schedule or a run from the web at the same sha is another thing's
/// pipeline, and one on another ref (a `deploy` branch kept at main's
/// head) is another branch's, however new. Either outranked the MR's own
/// merge pipeline on the card. A pipeline that names no `source` or no
/// `ref` (an older GitLab) is taken as the commit's. An empty `target`
/// judges by source alone.
pub fn parse_gitlab_pipelines(json: &str, target: &str) -> (Pipeline, Option<u64>) {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(json) else {
        return (Pipeline::Unknown, None);
    };
    let own = |p: &&Value| {
        let source = p.get("source").and_then(Value::as_str);
        let on_ref = p.get("ref").and_then(Value::as_str);
        source.is_none_or(|s| matches!(s, "push" | "merge_request_event"))
            && (target.is_empty() || on_ref.is_none_or(|r| r == target))
    };
    let Some(first) = items.iter().find(own) else { return (Pipeline::None, None) };
    let status = gitlab_status(first.get("status").and_then(Value::as_str).unwrap_or_default());
    (status, first.get("id").and_then(Value::as_u64))
}

/// The job a GitLab pipeline stopped on, out of its `pipelines/:id/jobs`
/// answer (T-772): the first job at `status` — `manual` for a waiting
/// pipeline, `failed` for a failed one, `running` for one in flight
/// (T-794) — a job allowed to fail only where
/// no other did. Empty where none is.
pub fn parse_gitlab_job(json: &str, status: &str) -> String {
    let Ok(Value::Array(jobs)) = serde_json::from_str::<Value>(json) else { return String::new() };
    let at: Vec<&Value> =
        jobs.iter().filter(|j| j.get("status").and_then(Value::as_str) == Some(status)).collect();
    let allowed = |j: &&&Value| j.get("allow_failure").and_then(Value::as_bool) == Some(true);
    at.iter()
        .find(|j| !allowed(j))
        .or_else(|| at.first())
        .and_then(|j| j.get("name").and_then(Value::as_str))
        .map(job_word)
        .unwrap_or_default()
}

/// The failed runs in a GitLab pipeline's `pipelines/:id/jobs` answer
/// (T-1960), which leaves out a job's retried runs. A job allowed to fail
/// fails no pipeline, and one with no `finished_at` is left out.
pub fn parse_gitlab_failures(json: &str) -> Vec<JobRun> {
    let Ok(Value::Array(jobs)) = serde_json::from_str::<Value>(json) else { return Vec::new() };
    jobs.iter()
        .filter(|j| j.get("allow_failure").and_then(Value::as_bool) != Some(true))
        .filter_map(|j| {
            let job = job_word(j.get("name").and_then(Value::as_str)?);
            match j.get("status").and_then(Value::as_str)? {
                "failed" => Some(iso_ms(j.get("finished_at"))).filter(|ms| *ms != 0),
                "success" | "skipped" => None,
                _ => Some(0),
            }
            .map(|ended_ms| JobRun { job, ended_ms })
        })
        .collect()
}

impl Pipeline {
    /// The GitLab job status that names this word's job: `running` for a
    /// run (T-794), `manual` for a wait, `failed` for a failure, `None` for
    /// a word with no job or one already named. A cancelled pipeline's jobs
    /// are all cancelled with it, and none is the one (T-800).
    pub fn gitlab_job_status(&self) -> Option<&'static str> {
        match self {
            Pipeline::Running(j) if j.is_empty() => Some("running"),
            Pipeline::Waiting(j) if j.is_empty() => Some("manual"),
            Pipeline::Failed(j) if j.is_empty() => Some("failed"),
            _ => None,
        }
    }

    /// The same word, about `job`.
    pub fn with_job(self, job: String) -> Pipeline {
        match self {
            Pipeline::Running(_) => Pipeline::Running(job),
            Pipeline::Waiting(_) => Pipeline::Waiting(job),
            Pipeline::Failed(_) => Pipeline::Failed(job),
            Pipeline::Cancelled(_) => Pipeline::Cancelled(job),
            other => other,
        }
    }
}

/// A GitLab pipeline status word as the board's.
pub fn gitlab_status(status: &str) -> Pipeline {
    match status {
        "success" => Pipeline::Passed,
        "failed" => Pipeline::Failed(String::new()),
        // Auto-cancelled as redundant, or by a person (T-800).
        "canceled" | "cancelled" | "canceling" => Pipeline::Cancelled(String::new()),
        "manual" => Pipeline::Waiting(String::new()),
        "skipped" => Pipeline::None,
        "created" | "waiting_for_resource" | "preparing" | "pending" | "running" | "scheduled" => {
            Pipeline::Running(String::new())
        }
        _ => Pipeline::Unknown,
    }
}

/// The one `pipeline` word for GitHub's `commits/{sha}/check-runs` answer
/// (`{"check_runs": [...]}`): the merge commit's pipeline after the merge.
pub fn parse_gh_check_runs(json: &str) -> Pipeline {
    let Ok(v) = serde_json::from_str::<Value>(json) else { return Pipeline::Unknown };
    match v.get("check_runs") {
        Some(Value::Array(a)) if a.is_empty() => Pipeline::None,
        Some(runs @ Value::Array(_)) => gh_rollup(Some(runs)),
        _ => Pipeline::Unknown,
    }
}

/// The one `pipeline` word for GitHub's `commits/{sha}/status` answer
/// (`{"state": …, "statuses": [...]}`): the commit statuses a CI that
/// predates check runs reports (Jenkins, older CircleCI), folded as the
/// rollup folds a `StatusContext` (T-800).
pub fn parse_gh_commit_status(json: &str) -> Pipeline {
    let Ok(v) = serde_json::from_str::<Value>(json) else { return Pipeline::Unknown };
    match v.get("statuses") {
        Some(Value::Array(a)) if a.is_empty() => Pipeline::None,
        Some(statuses @ Value::Array(_)) => gh_rollup(Some(statuses)),
        _ => Pipeline::Unknown,
    }
}

/// A GitHub merge commit's pipeline: the worse of its check runs and its
/// commit statuses (T-800), since a repository's CI may report either. One
/// read that did not answer leaves the whole unknown: the other's pass is
/// not the commit's.
pub fn gh_commit_pipeline(check_runs: Pipeline, statuses: Pipeline) -> Pipeline {
    if check_runs == Pipeline::Unknown || statuses == Pipeline::Unknown {
        return Pipeline::Unknown;
    }
    check_runs.worst(statuses)
}

/// A string field, scrubbed: the forge's words are untrusted text and this
/// is the boundary they cross (`text::scrub_text`).
fn str_of(v: &Value, key: &str) -> String {
    crate::text::scrub_text(v.get(key).and_then(Value::as_str).unwrap_or_default())
}

/// A PR's page, kept only as an `http(s)://` address (T-795): the board
/// hands it to the opener, and a forge's answer is no more trusted than a
/// note's link, which `links` admits on the same rule. Empty otherwise.
fn web_url(v: &Value, key: &str) -> String {
    let url = str_of(v, key);
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        url
    } else {
        String::new()
    }
}

/// How many bytes of a job's or an environment's name the board keeps: a
/// name is a word on a card and a clause in the crown's wake, never a
/// paragraph a CI config could write there.
pub const NAME_MAX_BYTES: usize = 80;

/// A job's or an environment's name as the board keeps it: scrubbed, one
/// line, capped at `NAME_MAX_BYTES`.
pub fn job_word(raw: &str) -> String {
    // One line first — a control character is a space here, not nothing —
    // then the scrub, then the cap.
    let one: String = raw.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let flat = crate::text::scrub_text(&one).split_whitespace().collect::<Vec<_>>().join(" ");
    crate::text::cap_bytes(&flat, NAME_MAX_BYTES).to_string()
}

/// GitHub's `deployments?environment=` answer, newest first: each
/// deployment's id, environment and commit (T-801). `None` for an answer
/// that is not a list (T-2052), as `parse_gitlab_env` reads one: an error
/// page is never "nothing was deployed there".
pub fn parse_gh_deployments(json: &str) -> Option<Vec<(u64, String, String)>> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(json) else { return None };
    let rows = items
        .iter()
        .filter_map(|d| {
            let id = d.get("id")?.as_u64()?;
            let env = d.get("environment").and_then(Value::as_str)?;
            Some((id, job_word(env), str_of(d, "sha")))
        })
        .collect();
    Some(rows)
}

/// Whether a forge's answer is the empty list itself (T-2052): the only
/// answer that says no deployment. A list whose rows this build could not
/// use, and an answer that is no list, are not it.
pub fn is_empty_list(json: &str) -> bool {
    matches!(serde_json::from_str::<Value>(json), Ok(Value::Array(items)) if items.is_empty())
}

/// One page of GitHub's `environments` answer (T-2052): how many the
/// repository has in all, and this page's names as the forge spells them.
/// `None` for another shape, a row with no name included: a list not read
/// whole proves nothing absent.
pub fn parse_gh_environments(json: &str) -> Option<(u64, Vec<String>)> {
    let v = serde_json::from_str::<Value>(json).ok()?;
    Some((v.get("total_count")?.as_u64()?, env_names(v.get("environments")?)?))
}

/// One page of GitLab's `environments` answer (T-2052), read as
/// `parse_gh_environments` reads GitHub's.
pub fn parse_gitlab_environments(json: &str) -> Option<Vec<String>> {
    env_names(&serde_json::from_str::<Value>(json).ok()?)
}

fn env_names(v: &Value) -> Option<Vec<String>> {
    v.as_array()?.iter().map(|e| Some(e.get("name")?.as_str()?.to_string())).collect()
}

/// Whether the environment a repository calls `name` may be the one a
/// column calls `env` (T-2052): the same word in any case, or `env` as a
/// folder or a leaf of it (`staging/eu`, `eu/staging`).
pub fn near_env(name: &str, env: &str) -> bool {
    let slashed = |s: &str| format!("/{}/", s.trim().to_lowercase());
    slashed(name).contains(&slashed(env))
}

/// GitHub's `deployments/{id}/statuses` answer, newest first: when the
/// deployment turned success, unix ms (zero where it names no time), or
/// `Some(None)` where it never did. `None` for an answer that is not a list
/// of statuses (T-2053), which says neither. Any success counts, not only the newest
/// status (T-800): GitHub's `auto_inactive` marks a successful deployment
/// `inactive` once a newer one succeeds, and it was deployed all the same.
pub fn parse_gh_deployment_success(json: &str) -> Option<Option<u64>> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(json) else { return None };
    let state = |s: &Value| s.get("state").and_then(Value::as_str).map(str::to_string);
    match items.iter().find(|s| state(s).as_deref() == Some("success")) {
        Some(success) => Some(Some(iso_ms(success.get("created_at")))),
        None => items.iter().all(|s| state(s).is_some()).then_some(None),
    }
}

/// One environment as one read found it (T-801): the commit its latest
/// successful deployment deployed, which is what runs there, and when (unix
/// ms, zero where the forge named no time); and every commit the read saw
/// deployed there with success, the latest among them. `latest` is empty
/// where the read found no successful deployment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnvRead {
    pub env: String,
    pub latest: String,
    pub at_ms: u64,
    pub seen: Vec<String>,
    /// The forge's answer was the empty list (`is_empty_list`, T-2052):
    /// never inferred from an empty `latest`, which a list of failed
    /// deployments leaves too, and one whose statuses could not be read.
    pub empty: bool,
}

/// GitLab's `deployments?environment=&status=success` answer for `env`
/// (T-801): its latest successful deployment is the one that finished last,
/// never the newest created, since a manual job created with an older
/// pipeline can run after a newer one's. Where no time is named, the first
/// listed, which the read asks newest first. `None` for an answer that is
/// not a list, so an error page is never read as "nothing runs there".
pub fn parse_gitlab_env(env: &str, json: &str) -> Option<EnvRead> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(json) else { return None };
    let mut read = EnvRead { env: env.to_string(), empty: items.is_empty(), ..EnvRead::default() };
    let mut best: Option<(u64, usize)> = None;
    for (i, d) in items.iter().enumerate() {
        if d.get("status").and_then(Value::as_str).is_some_and(|s| s != "success") {
            continue;
        }
        let sha = d
            .get("sha")
            .and_then(Value::as_str)
            .or_else(|| d.get("deployable")?.get("commit")?.get("id")?.as_str())
            .unwrap_or_default();
        if sha.is_empty() {
            continue;
        }
        let at = ["finished_at", "updated_at", "created_at"]
            .iter()
            .map(|k| iso_ms(d.get(*k)))
            .find(|ms| *ms > 0)
            .unwrap_or(0);
        if best.is_none_or(|(t, _)| at > t) {
            best = Some((at, i));
            read.latest = sha.to_string();
            read.at_ms = at;
        }
        if !read.seen.iter().any(|s| s == sha) {
            read.seen.push(sha.to_string());
        }
    }
    Some(read)
}

/// Where a merge commit is deployed after a pass (T-801). An environment
/// holds it where its latest successful deployment is the commit itself, or
/// one whose history holds it: `carries(latest)`, asked of git here, `None`
/// where either commit is not here. Where git cannot say, a commit the read
/// saw deployed there, or one held there before, stays: a board that
/// fetches nothing keeps a PR's own deployment, as before. Where git says
/// no, the environment runs code without it — a rollback, or a deploy of
/// another branch — and it is dropped. `was` is what the PR held, in the
/// order it reached each: an environment `reads` does not name (its read
/// failed, or no column asks for it now) keeps its place, and one newly
/// reached follows in the order its deployment happened (`deploy_order`,
/// `reads` being in the board's column order).
pub fn deployed_after(
    merge: &str,
    was: &[String],
    reads: &[EnvRead],
    mut carries: impl FnMut(&str) -> Option<bool>,
) -> Vec<String> {
    let mut holds = |r: &EnvRead| {
        if merge.is_empty() {
            return false;
        }
        if r.latest == merge {
            return true;
        }
        let known = if r.latest.is_empty() { None } else { carries(&r.latest) };
        known.unwrap_or_else(|| r.seen.iter().any(|s| s == merge) || was.contains(&r.env))
    };
    let mut out: Vec<String> = Vec::new();
    for e in was {
        match reads.iter().find(|r| r.env == *e) {
            Some(r) if !holds(r) => {}
            _ => out.push(e.clone()),
        }
    }
    let fresh: Vec<(String, u64)> = reads
        .iter()
        .filter(|r| !was.contains(&r.env) && holds(r))
        .map(|r| (r.env.clone(), r.at_ms))
        .collect();
    let order: Vec<String> = reads.iter().map(|r| r.env.clone()).collect();
    out.extend(deploy_order(fresh, &order));
    out
}

/// The environments one read found a commit deployed to, in the order they
/// happened (T-784): by the deployment's time where the forge gave every
/// one, else by `envs`, the board's column order — never by name.
pub fn deploy_order(mut found: Vec<(String, u64)>, envs: &[String]) -> Vec<String> {
    let rank = |e: &str| envs.iter().position(|x| x == e).unwrap_or(usize::MAX);
    if found.iter().all(|(_, at)| *at > 0) {
        found.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| rank(&a.0).cmp(&rank(&b.0))));
    } else {
        found.sort_by_key(|(e, _)| rank(e));
    }
    found.into_iter().map(|(e, _)| e).collect()
}

/// An ISO-8601 stamp (`2026-10-13T05:56:17Z`, or with an offset) as unix
/// ms, to the whole second (`usage::rfc3339_ms`); zero where it is not one.
/// Whole seconds are what both forges send.
pub fn iso_ms(v: Option<&Value>) -> u64 {
    v.and_then(Value::as_str).and_then(crate::usage::rfc3339_ms).map_or(0, |ms| ms - ms % 1000)
}

/// The identity used by the link preview. URL fragments and queries belong
/// to the browser destination, while metadata is about the base object.
/// Keep the project's spelling for display and URLs. Identity comparisons
/// and cache keys use ASCII case folding for the project path.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrIdentity {
    pub forge: Forge,
    pub host: String,
    pub path: String,
    pub number: u64,
}

impl PartialEq for PrIdentity {
    fn eq(&self, other: &Self) -> bool {
        self.forge == other.forge
            && self.host == other.host
            && self.number == other.number
            && self.path.eq_ignore_ascii_case(&other.path)
    }
}

impl Eq for PrIdentity {}

impl PartialOrd for PrIdentity {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for PrIdentity {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.forge, &self.host, self.number)
            .cmp(&(other.forge, &other.host, other.number))
            .then_with(|| {
                self.path
                    .bytes()
                    .map(|byte| byte.to_ascii_lowercase())
                    .cmp(other.path.bytes().map(|byte| byte.to_ascii_lowercase()))
            })
    }
}

impl Hash for PrIdentity {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (self.forge, &self.host, self.number, self.path.len()).hash(state);
        for byte in self.path.bytes() {
            byte.to_ascii_lowercase().hash(state);
        }
    }
}

impl PrIdentity {
    pub fn from_url(url: &str) -> Option<Self> {
        let (scheme, address) = url.split_once("://")?;
        if !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http") {
            return None;
        }
        let base = address.split(['?', '#']).next()?.trim_end_matches('/');
        let (host, route) = base.split_once('/')?;
        // Check the authority before any canonicalization strips information.
        if !valid_preview_host(host) {
            return None;
        }
        let (forge, path, number) = if let Some((path, n)) = route.rsplit_once("/-/merge_requests/")
        {
            (Forge::GitLab, path, n)
        } else if let Some((path, n)) = route.rsplit_once("/pull/") {
            (Forge::GitHub, path, n)
        } else {
            return None;
        };
        let id = Self {
            forge,
            host: canonical_host(host),
            path: path.to_owned(),
            number: preview_number(number)?,
        };
        id.valid().then_some(id)
    }

    pub fn valid(&self) -> bool {
        self.number > 0
            && valid_preview_host(&self.host)
            && canonical_host(&self.host) == self.host
            && valid_preview_path(&self.path)
            && match self.forge {
                Forge::GitHub => self.path.split('/').count() == 2,
                Forge::GitLab => self.path.contains('/'),
            }
    }

    pub fn url(&self) -> String {
        let route = match self.forge {
            Forge::GitHub => "pull",
            Forge::GitLab => "-/merge_requests",
        };
        format!("https://{}/{}/{route}/{}", self.host, self.path, self.number)
    }
}

fn valid_preview_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|part| {
            !part.is_empty()
                && part.len() <= 63
                && part.as_bytes()[0].is_ascii_alphanumeric()
                && part.as_bytes()[part.len() - 1].is_ascii_alphanumeric()
                && part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
}

pub(crate) fn preview_number(word: &str) -> Option<u64> {
    if !word.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    word.parse().ok().filter(|&n| n > 0)
}

pub(crate) fn valid_preview_path(path: &str) -> bool {
    path.len() <= 512
        && !path.contains("..")
        && path.split('/').all(|segment| {
            segment.len() <= 128
                && segment
                    .as_bytes()
                    .first()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
                && segment.bytes().all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
        })
}

/// A git remote, parsed: the host and the repository path the forge CLI
/// names it by.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Remote {
    pub host: String,
    /// `owner/repo`, or `group/sub/project`; never a leading slash or a
    /// `.git`.
    pub path: String,
}

impl Remote {
    /// `https://github.com/o/r.git`, `git@github.com:o/r.git`,
    /// `ssh://git@gitlab.example.com:2222/g/s/p.git`, `https://gitlab.com/g/p`.
    pub fn parse(url: &str) -> Option<Remote> {
        let url = url.trim();
        let (host, path) = if let Some((_, scheme_less)) = url.split_once("://") {
            let (hostport, path) = scheme_less.split_once('/')?;
            let host = hostport.rsplit('@').next()?.split(':').next()?;
            (host, path)
        } else if let Some((userhost, path)) = url.split_once(':') {
            // scp-like: `git@host:path`. A slash before the colon is a
            // local path with a colon in it, never a host (the rule
            // `ssh_alias` already kept, T-838).
            if path.starts_with("//") || userhost.contains('/') {
                return None;
            }
            let host = userhost.rsplit('@').next()?;
            (host, path)
        } else {
            return None;
        };
        let path = path.trim_matches('/').trim_end_matches(".git").trim_matches('/');
        if host.is_empty() || path.is_empty() || !path.contains('/') {
            return None;
        }
        Some(Remote { host: canonical_host(host), path: path.to_string() })
    }

    /// The forge the host is known to be, before any CLI is asked:
    /// github.com is GitHub; any other host is asked of both CLIs.
    /// `host/path`: the repository's one name across the board's reads.
    pub fn key(&self) -> String {
        format!("{}/{}", self.host, self.path)
    }

    pub fn known_forge(&self) -> Option<Forge> {
        (self.host == "github.com").then_some(Forge::GitHub)
    }

    /// The forges whose CLI is asked of the host, in order: GitHub's alone
    /// for github.com, any other host GitLab's and then GitHub's.
    pub fn candidates(&self) -> &'static [Forge] {
        match self.known_forge() {
            Some(Forge::GitHub) => &[Forge::GitHub],
            _ => &[Forge::GitLab, Forge::GitHub],
        }
    }
}

/// A host as the forge CLIs name it: lower case, and a forge's SSH-over-443
/// host as the forge itself (T-800) — `ssh.github.com` is github.com,
/// `altssh.gitlab.com` gitlab.com.
pub fn canonical_host(host: &str) -> String {
    let host = host.to_ascii_lowercase();
    match host.as_str() {
        "ssh.github.com" => "github.com".into(),
        "altssh.gitlab.com" => "gitlab.com".into(),
        _ => host,
    }
}

/// The SSH host a remote URL reaches its forge through, where git would
/// speak SSH: an scp-like `git@github-work:o/r.git` or an `ssh://` URL
/// (T-800). The name may be an `~/.ssh/config` alias, which `ssh -G`
/// resolves. `None` for any other URL, and for a name that is not a plain
/// host name, so nothing a remote spells reaches `ssh` as an option.
pub fn ssh_alias(url: &str) -> Option<String> {
    let url = url.trim();
    let hostpart = match url.split_once("://") {
        Some((scheme, rest)) => {
            if !matches!(scheme.to_ascii_lowercase().as_str(), "ssh" | "git+ssh" | "ssh+git") {
                return None;
            }
            let authority = rest.split('/').next()?;
            let host = authority.rsplit('@').next()?;
            // `[::1]:22` is no alias; `host:2222` is the host.
            host.split(':').next()?
        }
        None => {
            let (userhost, path) = url.split_once(':')?;
            if path.starts_with("//") || userhost.contains('/') {
                return None;
            }
            userhost.rsplit('@').next()?
        }
    };
    let plain = !hostpart.is_empty()
        && !hostpart.starts_with('-')
        && hostpart.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    plain.then(|| hostpart.to_string())
}

/// The `hostname` an `ssh -G <alias>` answer resolves to, where it says one.
pub fn ssh_config_hostname(out: &str) -> Option<String> {
    out.lines().find_map(|l| {
        let (key, value) = l.trim().split_once(' ')?;
        let value = value.trim();
        (key.eq_ignore_ascii_case("hostname") && !value.is_empty()).then(|| value.to_string())
    })
}

/// The facts a ticket offers for binding: what its worktree legs hold and
/// what its sessions printed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    /// The ticket's own `msmn/` branch.
    pub branch: String,
    /// Every commit a worktree leg wrote (the entries of its HEAD reflog
    /// `wrote_commit` admits, T-796), beside every path a PR of the leg's
    /// repository may name, as the remotes spell them: a fork's own and its
    /// upstream's (T-800).
    pub made: Vec<(Vec<String>, Vec<String>)>,
    /// URLs a `pr create` the ticket's sessions ran printed.
    pub opened: Vec<String>,
}

/// Does this PR belong to the ticket? A fact, never a mention: its head is
/// a commit the ticket's worktree wrote for that repository, its head is
/// the ticket's own branch, or a session of the ticket opened it and the
/// forge printed this URL back.
pub fn binds(pr: &Pr, facts: &Facts) -> bool {
    if facts.opened.iter().any(|u| same_url(u, &pr.url)) {
        return true;
    }
    if !facts.branch.is_empty() && pr.head_ref == facts.branch {
        return true;
    }
    !pr.head_oid.is_empty()
        && facts
            .made
            .iter()
            .any(|(repos, oids)| repos.contains(&pr.repo) && oids.contains(&pr.head_oid))
}

/// Did the HEAD move a reflog entry records write the commit it moved to
/// (T-796)? `subject` is the entry's `%gs`, `<action>[ (<step>)]: <words>`.
///
/// A commit of any kind did (`commit`, `commit (amend)`, `commit (merge)`),
/// and so did a merge commit, a cherry-pick, a revert, an `am` and a
/// rebase's pick, reword, squash, fixup or edit. A move to a commit that
/// already was did not: the cut (`git worktree add` records no words, then
/// `reset: moving to HEAD`), a checkout or switch, a reset, a fast-forward
/// (a merge's or a pull's `Fast-forward`, a rebase's or a cherry-pick's
/// `fast-forward`), and a rebase's start, finish, abort and reset. Those
/// commits are the base's, or the branch's already: under GitLab's
/// fast-forward merge method a merged MR's head is the base's new tip, and
/// a ticket cut there, or rebased onto it, wrote none of it. An action not
/// named here reads as a commit, as every entry did before.
pub fn wrote_commit(subject: &str) -> bool {
    let (action, words) = match subject.split_once(": ") {
        Some(pair) => pair,
        None => (subject.trim_end().trim_end_matches(':'), ""),
    };
    let action = action.trim();
    let verb = action.split_whitespace().next().unwrap_or_default();
    if verb == "commit" {
        return true;
    }
    if matches!(verb, "" | "checkout" | "reset") {
        return false;
    }
    if let Some((_, step)) = action.strip_suffix(')').and_then(|a| a.rsplit_once(" (")) {
        return !matches!(step, "start" | "finish" | "abort" | "reset");
    }
    let words = words.trim();
    !(words.eq_ignore_ascii_case("fast-forward") || words.starts_with("Fast-forward ("))
}

/// One branch-reflog step that moves the branch without making a commit
/// (T-1311, T-1321): a reset, a branch reset or creation, a rebase, or a
/// fast-forward pull or merge. `wrote_commit` reads HEAD's reflog for the
/// forge; this reads a branch's for `came_to_base`, and the two differ on
/// a rebase's pick and a `branch:` step.
pub fn moves_only(step: &str) -> bool {
    let ff = |s: &str| s.ends_with(": Fast-forward");
    step.starts_with("reset: moving to ")
        || step.starts_with("branch: Reset to ")
        || step.starts_with("branch: Created from ")
        || step.starts_with("rebase")
        || (step.starts_with("pull") && (ff(step) || step.contains("(finish)")))
        || (step.starts_with("merge ") && ff(step))
}

/// Two URLs naming the same PR, a trailing slash or `.diff` aside.
pub fn same_url(a: &str, b: &str) -> bool {
    bare_url(a) == bare_url(b)
}

fn bare_url(u: &str) -> &str {
    u.trim().trim_end_matches('/').trim_end_matches(".diff").trim_end_matches(".patch")
}

/// Two addresses of one PR as the forges route them (T-2055): the forge's
/// shape, the host, the repository's path in any case, and the number. What
/// a person set aside is kept by, since a forge may spell a repository
/// another way from one read to the next. One that is no PR's address is
/// held to its letters (`same_url`).
pub fn same_address(a: &str, b: &str) -> bool {
    let parts = |u: &str| {
        let u = bare_url(u);
        let at = repo_of_url(u)?;
        Some((pr_number_of(u)?, at.host.to_ascii_lowercase(), at.path.to_ascii_lowercase()))
    };
    match (parts(a), parts(b)) {
        (Some(a), Some(b)) => a == b,
        _ => same_url(a, b),
    }
}

/// Whether a URL a session printed names this PR (T-797): the same URL, or
/// its number and repository path, the path in any case, as both forges
/// route it. A remote spelled `Owner/Repo` names the PR the CLI printed as
/// `owner/repo`.
pub fn url_names(url: &str, repo: &str, number: u64) -> bool {
    pr_number_of(url).is_some_and(|(_, n)| n == number)
        && repo_of_url(url).is_some_and(|r| r.path.eq_ignore_ascii_case(repo))
}

/// A ticket's set out of the bound PRs, newest first, a closed one included
/// (T-797): the merge stays the forge's for a ticket whose PRs are all
/// closed, as for one whose PRs merged (T-778). A closed PR's pipeline,
/// conflict and review were about work the team set aside, and read as
/// none, so no fold, edge or mark reads them.
pub fn ticket_set(mut prs: Vec<Pr>) -> Vec<Pr> {
    for p in prs.iter_mut().filter(|p| p.state == PrState::Closed) {
        p.pipeline = Pipeline::None;
        p.conflict = false;
        p.review = Review::None;
    }
    // One record per PR, its newest reading (T-838): `dedup_by` drops
    // adjacent twins only, so the pairs are made adjacent first, newest
    // reading first, and the set is ordered after.
    prs.sort_by(|a, b| {
        (a.repo.as_str(), a.number, b.updated_ms).cmp(&(b.repo.as_str(), b.number, a.updated_ms))
    });
    prs.dedup_by(|a, b| a.repo == b.repo && a.number == b.number);
    prs.sort_by(|a, b| b.updated_ms.cmp(&a.updated_ms).then(b.number.cmp(&a.number)));
    prs
}

/// Whether a set holds a PR with a pipeline to judge: an open or a merged
/// one of the ticket's own. A set of closed PRs alone has none (T-797),
/// and so has one of reviewed PRs alone (T-859): the pipeline gate reads
/// either as no PR bound.
///
/// One set aside (T-2055) has none to judge either.
pub fn pipelined(set: &[Pr]) -> bool {
    own(set).any(|p| !p.aside && p.state != PrState::Closed)
}

/// The set's merged PR for one repository at one tip: the newest merged PR
/// there whose head is that tip, or carries it (`Pr::lands`, T-799). A
/// commit after the merge is work that has not landed, as the git road
/// reads it, since no merged head is or carries the tip then. A later PR
/// from another branch, merged or open, leaves the landing the one that
/// names it (T-786): the lab's !11 from `fix/a` merged after !9 had, and
/// the leg's words fell back to `origin/main`. An open one holds the
/// ticket's merge on its own (`holding`, T-774). `repos` is every path
/// the repository's PRs may name (T-800): a PR opened from a fork against
/// its upstream names the upstream's.
pub fn merged_at<'a>(set: &'a [Pr], repos: &[String], tip: &str) -> Option<&'a Pr> {
    // A reviewed PR merged at this tip is another ticket's merge (T-859):
    // the leg's commit reached it through that PR's branch, not this one.
    own(set).find(|p| repos.contains(&p.repo) && p.state == PrState::Merged && p.lands(tip))
}

/// The set's PR for one repository closed without merging at exactly the
/// leg's tip (T-1301): the team gave that work up on the forge, which keeps
/// the head (its PR ref outlives the branch), so the DONE gate lets the leg
/// pass. A tip past the head is work no PR names and still holds; a
/// reopened PR is open again and holds as any open one (`holding`). Never
/// a reviewed PR: it is another ticket's work.
pub fn closed_at<'a>(set: &'a [Pr], repos: &[String], tip: &str) -> Option<&'a Pr> {
    if !is_oid(tip) {
        return None;
    }
    own(set).find(|p| repos.contains(&p.repo) && p.state == PrState::Closed && p.head_oid == tip)
}

/// A merged PR whose head may carry the leg's tip without being it
/// (T-799), which only ancestry says: one from the ticket's own branch, its
/// head and the tip both known and different. A reviewer's commit on the
/// forge puts the head past the tip, and a squash of it is the ticket's
/// merge all the same. A PR from another branch lands only at its head: its
/// commits are not the ticket's branch, and a head that carries the tip
/// there is a later branch cut from it.
pub fn merged_past(pr: &Pr, branch: &str, tip: &str) -> bool {
    pr.state == PrState::Merged
        && !branch.is_empty()
        && pr.head_ref == branch
        && is_oid(&pr.head_oid)
        && is_oid(tip)
        && pr.head_oid != tip
}

/// A full commit id: 40 or 64 hex digits. A forge's head is untrusted text
/// and reaches git's argv, where anything else could read as an option.
pub fn is_oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The commit ids of a PR's commits page (T-799): GitHub's
/// `pulls/:n/commits` (`sha`) and GitLab's merge request `commits` (`id`).
/// `None` for an answer that is not a list, so an error page is never read
/// as "the tip is not there".
pub fn parse_pr_commits(json: &str) -> Option<Vec<String>> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(json) else { return None };
    Some(
        items
            .iter()
            .filter_map(|c| c.get("sha").or_else(|| c.get("id")).and_then(Value::as_str))
            .map(str::to_string)
            .collect(),
    )
}

/// The PR a ticket's merge waits on (T-774): the newest open one, on any
/// repository and any branch. While one is open the ticket's work has not
/// landed, whatever its branch reads: a follow-up MR after the branch merged
/// holds the merge gate as it holds the train.
pub fn holding(set: &[Pr]) -> Option<&Pr> {
    // Never a reviewed one (T-859): its merge is someone else's to make. Nor
    // one the person set aside (T-2055).
    own(set).find(|p| !p.aside && p.state.is_open())
}

/// Why the merge is the forge's (T-739), in the one sentence `m`, the crown,
/// the train and the merge gate say: `MR !2 open — merge it on GitLab`.
pub fn open_refusal(pr: &Pr) -> String {
    format!("{} {} open — merge it on {}", pr.forge.noun(), pr.label(), pr.forge.name())
}

/// Why a ticket's branch is not landed here (T-778), or `None`: the open
/// PR's sentence while one is open (`open_refusal`), else, with a PR
/// merged, that the forge carries the merge. Its PRs merged at heads other
/// than the branch's tip leave the branch reading ahead of a local base the
/// forge never moved, and a fast-forward there lands the work twice. With
/// every PR closed unmerged (T-797) the team set the work aside on the
/// forge, and reopening the newest is the road back to a merge.
pub fn merge_refusal(set: &[Pr]) -> Option<String> {
    if let Some(open) = holding(set) {
        return Some(open_refusal(open));
    }
    if let Some(merged) = own(set).find(|p| p.state == PrState::Merged) {
        return Some(format!(
            "its pull requests carry the merge — merge on {}",
            merged.forge.name()
        ));
    }
    // A set of reviewed PRs alone (T-859) refuses nothing: no PR of the
    // ticket's own is bound.
    let Some(closed) = own(set).find(|p| p.state == PrState::Closed) else {
        // Open and set aside (T-2055) it holds nothing, but the board still
        // lands no branch a PR carries.
        return own(set).next().map(|p| {
            format!("{} {} set aside — merge it on {}", p.forge.noun(), p.label(), p.forge.name())
        });
    };
    Some(format!(
        "{} {} closed unmerged — reopen it on {}",
        closed.forge.noun(),
        closed.label(),
        closed.forge.name()
    ))
}

/// Why a worktree branch with no PR bound is not landed here on a board
/// that merges through pull requests (T-810): one is opened from it, and
/// merged on the forge. `forge` is the one its repository's host was
/// probed to be, where that is known.
pub fn open_one_refusal(forge: Option<Forge>) -> String {
    match forge {
        Some(f) => format!(
            "this board merges through pull requests — open {} from its branch and merge it on {}",
            match f {
                Forge::GitHub => "a PR",
                Forge::GitLab => "an MR",
            },
            f.name()
        ),
        None => "this board merges through pull requests — open one from its branch and merge it \
                 on GitHub or GitLab"
            .into(),
    }
}

/// The advisory row's and `doctor`'s line for a host whose CLI did not
/// confirm a sign-in (T-798, T-810): the CLI's own words, then its fix. The
/// words cannot tell a host never signed in from one offline, so the fix
/// is offered either way.
pub fn sign_in_trouble(forge: Forge, host: &str, why: &str) -> String {
    let cli = forge.cli();
    let why = crate::text::scrub_text(why);
    format!("{host} sign-in: {} ({cli} auth login --hostname {host})", why.trim())
}

/// The advisory row's line for a GitLab host signed in whose account
/// `glab api user` did not name (T-1067): its MRs are listed by that
/// account alone, so none are read until it answers. The sign-in held, so
/// no sign-in fix is offered: the account is asked again in `minutes`
/// (the minute's pass since T-1115).
pub fn account_trouble(host: &str, why: &str, minutes: u64) -> String {
    let why = crate::text::scrub_text(why);
    format!("{host} account unknown: glab api user: {} ∙ asked again in {minutes} min", why.trim())
}

/// The line for a host no CLI on PATH can read (T-810): on a board that
/// merges through pull requests that is trouble, never "no forge".
/// `candidates` in the order the probe asks them (`Remote::candidates`).
pub fn missing_trouble(host: &str, candidates: &[Forge]) -> String {
    let names: Vec<&str> = candidates.iter().map(|f| f.cli()).collect();
    let first = candidates.first().map_or("gh", |f| f.cli());
    format!(
        "{host}: no {} on PATH (install {first}, then {first} auth login --hostname {host})",
        names.join(" or ")
    )
}

/// Which of the three a lost host's line is (T-2177), as the warnings
/// table's reason: `sign_in`, `account`, `no_cli`. Read off the line the
/// functions above made, which is all a probe keeps; one none of them made
/// is the kind's own row.
pub fn trouble_reason(line: &str) -> &'static str {
    if line.contains(" sign-in: ") {
        "sign_in"
    } else if line.contains(" account unknown: ") {
        "account"
    } else if line.contains(": no ") && line.contains(" on PATH") {
        "no_cli"
    } else {
        ""
    }
}

/// The shell line a lost host's line offers as its fix (T-2177), for the
/// dialog to show and copy: the `auth login` in its closing brackets.
pub fn trouble_command(line: &str) -> Option<String> {
    let inner = line.strip_suffix(')')?;
    let inner = &inner[inner.rfind('(')? + 1..];
    let command = inner.rsplit(", then ").next()?;
    command.contains(" auth login ").then(|| command.to_string())
}

/// Why the forge is who merges a ticket with a PR bound (T-778), in
/// `get_ticket`'s `merge.why`, or `None` with none bound: its PRs closed
/// unmerged, every one (T-797), else its work goes through them.
pub fn merge_why(set: &[Pr]) -> Option<&'static str> {
    if own(set).next().is_none() {
        None
    } else if own(set).any(|p| p.state != PrState::Closed) {
        Some("its work goes through pull requests")
    } else {
        Some("its pull requests were closed unmerged on the forge")
    }
}

/// The worst pipeline over the set's open PRs; the merged commit's once
/// nothing is open and one is merged (the caller has read it onto the PR);
/// `Unknown` with no PR. An open PR whose pipeline was not read makes a
/// fold that would read green or none `Unknown` (T-795): unknown is never
/// green, and a run, a wait or a failure beside it still says itself.
pub fn pipeline_of(set: &[Pr]) -> Pipeline {
    let open: Vec<&Pr> = set.iter().filter(|p| p.state.is_open()).collect();
    if !open.is_empty() {
        let worst = open.iter().fold(Pipeline::None, |acc, p| acc.worst(p.pipeline.clone()));
        let unread = open.iter().any(|p| p.pipeline == Pipeline::Unknown);
        return match worst {
            Pipeline::None | Pipeline::Passed if unread => Pipeline::Unknown,
            worst => worst,
        };
    }
    // Each repository's newest merged PR (T-838): the set is in
    // `updated_ms` order, which a comment on an older PR moves, and the
    // daemon reads a live pipeline onto the newest merged alone
    // (`merged_reads`), so the first merged in set order could be a
    // superseded PR at its settled word. A ticket with legs in two
    // repositories folds both.
    let merged = newest_merged(set);
    if merged.is_empty() {
        return Pipeline::Unknown;
    }
    let worst = merged.iter().fold(Pipeline::None, |acc, p| acc.worst(p.pipeline.clone()));
    let unread = merged.iter().any(|p| p.pipeline == Pipeline::Unknown);
    match worst {
        Pipeline::None | Pipeline::Passed if unread => Pipeline::Unknown,
        worst => worst,
    }
}

/// Why a column that needs a passed pipeline refuses a ticket (T-739), or
/// `None` when it may enter. `set` is the forge's last reading of the
/// ticket's PRs; `unread` whether its transcripts opened one a forge read
/// still owes, `None` when they could not be read. A ticket with no PR
/// bound and none unread has no pipeline to pass and enters, as a ticket
/// with no branch passes the merge rule (T-750); one opened here and not
/// yet read by the forge waits for it, so a turn's end seconds after a `pr
/// create` is not waved through. A set of closed PRs alone is none bound
/// (T-797): a closed PR has no pipeline to pass. Unknown is never green.
pub fn entry_refusal(set: Option<&[Pr]>, unread: Option<bool>) -> Option<String> {
    // The ticket's own PRs alone (T-859), open and merged both: a reviewed
    // PR's pipeline is another ticket's to pass. `pipeline_of` folds the
    // whole set for the card's and the feed's word, so the cut is here.
    let set: Option<Vec<Pr>> =
        set.filter(|s| pipelined(s)).map(|s| own(s).filter(|p| !p.aside).cloned().collect());
    if set.is_none() && unread == Some(false) {
        return None;
    }
    match set.as_deref().map(pipeline_of).unwrap_or(Pipeline::Unknown) {
        Pipeline::Passed => None,
        Pipeline::Unknown => Some("pipeline not read".into()),
        Pipeline::None => Some("no pipeline ran".into()),
        Pipeline::Running(_) => Some("pipeline running".into()),
        Pipeline::Waiting(job) if job.is_empty() => Some("pipeline waiting".into()),
        Pipeline::Waiting(job) => Some(format!("pipeline waiting: {job}")),
        Pipeline::Failed(job) if job.is_empty() => Some("pipeline failed".into()),
        Pipeline::Failed(job) => Some(format!("pipeline failed: {job}")),
        Pipeline::Cancelled(job) if job.is_empty() => Some("pipeline cancelled".into()),
        Pipeline::Cancelled(job) => Some(format!("pipeline cancelled: {job}")),
    }
}

/// An open PR from the ticket's branch whose head is not its leg's tip now
/// (T-780): the forge read the commit before a push, or the tip was never
/// pushed, so its pipeline says nothing of the branch as it stands and
/// reads as not read. `tips` is each leg's repository, as a `Pr`'s `repo`
/// spells it, with its branch's tip. A PR from another branch, one on a
/// repository with no leg, and an empty head or tip are not judged.
pub fn head_unread(set: &[Pr], branch: &str, tips: &[(String, String)]) -> bool {
    own(set)
        .filter(|p| !p.aside && p.state.is_open() && !p.head_oid.is_empty())
        .filter(|p| p.head_ref.is_empty() || p.head_ref == branch)
        .any(|p| {
            tips.iter().any(|(repo, tip)| *repo == p.repo && !tip.is_empty() && *tip != p.head_oid)
        })
}

/// What one transcript line named (T-739, T-859): the PR URLs a `pr
/// create`'s result printed (`opened`), and the entries of the PRs an act
/// the agent ran was about (`acted`, as `pr_act` spells them, or the URL
/// the act's result printed where it printed one).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Named {
    pub opened: Vec<String>,
    pub acted: Vec<String>,
}

/// The transcript detector: the `opened here` fact and the `acted on here`
/// fact (T-859). A pass keeps the ids of `pr create` tool calls whose
/// result has not come yet in `pending`, and of acts in `pending_act` as
/// `<id> <entry>`; a result answers its call. An act's result that is an
/// error (Claude's `is_error`, Codex's non-zero `exit_code`) names nothing:
/// a review refused by the forge was no review. Claude's JSONL (`tool_use`
/// / `tool_result` blocks) and Codex's rollout (`function_call` /
/// `function_call_output`) both read; anything else is a line that says
/// nothing.
pub fn pr_line(line: &str, pending: &mut Vec<String>, pending_act: &mut Vec<String>) -> Named {
    let Ok(v) = serde_json::from_str::<Value>(line) else { return Named::default() };
    let mut out = Named::default();
    // Claude: the message's content blocks.
    if let Some(Value::Array(blocks)) = v.get("message").and_then(|m| m.get("content")) {
        for b in blocks {
            match b.get("type").and_then(Value::as_str) {
                Some("tool_use") => {
                    let command = b
                        .get("input")
                        .and_then(|i| i.get("command"))
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if let Some(id) = b.get("id").and_then(Value::as_str) {
                        pr_call(id, command, pending, pending_act);
                    }
                }
                Some("tool_result") => {
                    let Some(id) = b.get("tool_use_id").and_then(Value::as_str) else { continue };
                    let failed = b.get("is_error").and_then(Value::as_bool) == Some(true);
                    let text = flatten(b.get("content"));
                    pr_result(id, &text, failed, pending, pending_act, &mut out);
                }
                _ => {}
            }
        }
    }
    // Codex: `response_item` payloads.
    if let Some(p) = v.get("payload") {
        match p.get("type").and_then(Value::as_str) {
            Some("function_call") => {
                let args = p.get("arguments").and_then(Value::as_str).unwrap_or_default();
                if let Some(id) = p.get("call_id").and_then(Value::as_str) {
                    pr_call(id, &codex_command(args), pending, pending_act);
                }
            }
            Some("function_call_output") => {
                if let Some(id) = p.get("call_id").and_then(Value::as_str) {
                    let text = flatten(p.get("output"));
                    pr_result(id, &text, codex_failed(&text), pending, pending_act, &mut out);
                }
            }
            _ => {}
        }
    }
    out
}

/// The shell line a Codex call runs, out of its `arguments` JSON
/// (`{"command":["bash","-lc","gh pr review 42"],…}`): the script under a
/// `-c`/`-lc`, else the words joined. The raw text where it is not that
/// shape, which `is_pr_create` read before and still reads.
fn codex_command(args: &str) -> String {
    let words: Option<Vec<String>> = serde_json::from_str::<Value>(args)
        .ok()
        .and_then(|v| v.get("command")?.as_array().cloned())
        .map(|a| a.iter().filter_map(|w| w.as_str().map(str::to_string)).collect());
    match words.as_deref() {
        Some([_, flag, script, ..]) if matches!(flag.as_str(), "-c" | "-lc") => script.clone(),
        Some(words) if !words.is_empty() => words.join(" "),
        _ => args.to_string(),
    }
}

/// A tool call: a `pr create` joins `pending`, an act `pending_act` with
/// its entry.
fn pr_call(id: &str, command: &str, pending: &mut Vec<String>, pending_act: &mut Vec<String>) {
    if is_pr_create(command) {
        remember(pending, id);
    } else if let Some(entry) = pr_act(command) {
        remember(pending_act, &format!("{id} {entry}"));
    }
}

/// A tool result: the URLs a `pr create` printed, and what an act named.
fn pr_result(
    id: &str,
    text: &str,
    failed: bool,
    pending: &mut Vec<String>,
    pending_act: &mut Vec<String>,
    out: &mut Named,
) {
    if let Some(at) = pending.iter().position(|p| p == id) {
        pending.remove(at);
        out.opened.extend(pr_urls(text));
    }
    if let Some(at) = pending_act.iter().position(|p| act_id(p) == id) {
        let entry = pending_act.remove(at);
        let entry = act_entry(&entry).to_string();
        if failed || entry.is_empty() {
            return;
        }
        // The result's own address is the surer name: a comment's is the
        // PR's with a fragment, whatever the command said.
        let printed = pr_urls(text);
        if printed.is_empty() {
            out.acted.push(entry);
        } else {
            out.acted.extend(printed);
        }
    }
}

/// A pending act is kept as `"<call id> <entry>"` (`pr_call`), in
/// `costs.json` too: its call id, and its entry.
pub fn act_id(pending: &str) -> &str {
    pending.split(' ').next().unwrap_or_default()
}

pub fn act_entry(pending: &str) -> &str {
    pending.split_once(' ').map(|(_, e)| e).unwrap_or_default()
}

/// The `opened here` fact alone, as T-739 read it.
#[cfg(test)]
fn pr_create_line(line: &str, pending: &mut Vec<String>) -> Vec<String> {
    pr_line(line, pending, &mut Vec::new()).opened
}

/// Whether a Codex shell call's output says it failed: its JSON's
/// `metadata.exit_code`, where the output is that shape. A plain text
/// output said nothing of it, and is taken as a success.
fn codex_failed(output: &str) -> bool {
    serde_json::from_str::<Value>(output)
        .ok()
        .and_then(|v| v.get("metadata")?.get("exit_code")?.as_i64())
        .is_some_and(|code| code != 0)
}

/// How many unanswered `pr create` ids a cursor keeps: a result that never
/// comes (an interrupted turn) must not grow the file.
const PENDING_CAP: usize = 8;

fn remember(pending: &mut Vec<String>, id: &str) {
    if pending.iter().any(|p| p == id) {
        return;
    }
    if pending.len() >= PENDING_CAP {
        pending.remove(0);
    }
    pending.push(id.to_string());
}

/// The `gh pr` verbs that write to a PR someone may have opened (T-859):
/// a review, a comment, a checkout, a merge, a close, a reopen, an edit.
/// Never a read (`view`, `diff`, `checks`, `list`, `status`), which is no
/// act on it, and never `create`, which is `is_pr_create`'s.
const GH_ACTS: &[&str] = &[
    "review",
    "comment",
    "checkout",
    "merge",
    "close",
    "reopen",
    "ready",
    "edit",
    "lock",
    "unlock",
    "update-branch",
];

/// The `glab mr` verbs that write to an MR, on the same rule.
const GLAB_ACTS: &[&str] = &[
    "approve",
    "revoke",
    "note",
    "checkout",
    "merge",
    "close",
    "reopen",
    "rebase",
    "update",
    "subscribe",
    "unsubscribe",
    "todo",
];

/// Flags of those verbs that take no value, so a number right after one is
/// the subject (`gh pr review --approve 42`). The short forms that mean a
/// value under one verb and a switch under another (`-m`, `-s`, `-r`,
/// `-c`, `-t`) are left out: a number after one of them is not read.
const SWITCH_FLAGS: &[&str] = &[
    "--approve",
    "-a",
    "--comment",
    "--request-changes",
    "--squash",
    "--merge",
    "--rebase",
    "--auto",
    "--disable-auto",
    "--delete-branch",
    "-d",
    "--admin",
    "--detach",
    "--force",
    "-f",
    "--undo",
    "--web",
    "-w",
    "--yes",
    "-y",
    "--skip-ci",
    "--when-pipeline-succeeds",
    "--remove-source-branch",
    "--unique",
    "--edit-last",
    "--create-if-none",
    "--track",
    "--recurse-submodules",
];

/// `w` names the binary `name`, bare or by a path (`/opt/bin/gh`).
fn is_bin(w: &str, name: &str) -> bool {
    w.strip_suffix(name).is_some_and(|p| p.is_empty() || p.ends_with('/'))
}

/// A shell command that acts on a PR (T-859): `gh pr <verb> …` or `glab mr
/// <verb> …` with a verb of `GH_ACTS` / `GLAB_ACTS`, anywhere in the line,
/// and the PR it is about as the ledger keeps it: the URL the command
/// names, else its number — `#42` for gh, `!42` for glab — after the
/// `-R` / `--repo` the command names (`o/r#42`, `host/o/r#42`) or alone. A
/// number is read as the subject only where it stands right after the
/// verb, after a word that is no flag, or after a flag that takes no value
/// (`SWITCH_FLAGS`, or a `--flag=value`), never after any other flag; a bare
/// one names the working directory's repository, so it is dropped where
/// the command changes directory before the call (`cd …&&`): that
/// repository is not the ticket's. `None` for any other command.
pub fn pr_act(command: &str) -> Option<String> {
    let words = shell_words(command);
    let at = words.windows(3).position(|w| {
        (is_bin(&w[0], "gh") && w[1] == "pr" && GH_ACTS.contains(&w[2].as_str()))
            || (is_bin(&w[0], "glab") && w[1] == "mr" && GLAB_ACTS.contains(&w[2].as_str()))
    })?;
    let glyph = if words[at + 1] == "pr" { '#' } else { '!' };
    let tail: Vec<&str> = words[at + 3..]
        .iter()
        .map(String::as_str)
        .take_while(|w| !matches!(*w, "&&" | "||" | ";" | "|" | ">" | ">>" | "2>" | "<"))
        .collect();
    if let Some(url) = tail.iter().find_map(|w| pr_urls(w).into_iter().next()) {
        return Some(url);
    }
    let number = |w: &str| {
        let digits = w.trim_start_matches(['#', '!']);
        (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
            .then(|| digits.to_string())
    };
    let mut repo: Option<String> = None;
    let mut subject: Option<String> = None;
    for (i, w) in tail.iter().enumerate() {
        if let Some(r) = w.strip_prefix("--repo=").or_else(|| w.strip_prefix("-R=")) {
            repo = Some(r.to_string());
            continue;
        }
        if matches!(*w, "-R" | "--repo") {
            repo = tail.get(i + 1).map(|r| r.to_string());
            continue;
        }
        if subject.is_some() {
            continue;
        }
        let Some(n) = number(w) else { continue };
        // A number is the subject where it stands first, or after a word
        // that is no flag (a body, a title), a switch, or a `--flag=value`
        // that took its value with it. After any other flag it is that
        // flag's value, whether or not this build knows the flag.
        let before = i.checked_sub(1).and_then(|j| tail.get(j)).copied();
        let placed = match before {
            None => true,
            Some(f) if !f.starts_with('-') => true,
            Some(f) => SWITCH_FLAGS.contains(&f) || f.contains('='),
        };
        if placed {
            subject = Some(n);
        }
    }
    let n = subject?;
    match repo {
        Some(r) => Some(format!("{}{glyph}{n}", r.trim_end_matches('/').trim_end_matches(".git"))),
        None => {
            // A `cd` before the call: the number is some other repository's.
            if words[..at].iter().any(|w| w == "cd") {
                return None;
            }
            Some(format!("{glyph}{n}"))
        }
    }
}

/// The number of the PR a `gh pr merge` / `glab mr merge` in the command
/// merges (T-1278), read as `pr_act` reads a subject from that call on: a
/// URL's, else `#42` / `!42` / `42` alone or after `-R`. `None` where no
/// merge call names one (`gh pr merge` on the current branch).
pub fn pr_merge_number(command: &str) -> Option<u64> {
    let words = shell_words(command);
    let at = words.windows(3).position(|w| {
        ((is_bin(&w[0], "gh") && w[1] == "pr") || (is_bin(&w[0], "glab") && w[1] == "mr"))
            && w[2] == "merge"
    })?;
    let entry = pr_act(&words[at..].join(" "))?;
    if let Some((_, n)) = pr_number_of(&entry) {
        return Some(n);
    }
    entry.rsplit(['#', '!']).next()?.parse().ok()
}

/// A command line as the shell would split it: blanks separate, single
/// quotes keep everything, double quotes keep everything but a
/// backslash-escaped character, a bare backslash escapes the next.
/// Enough to read `gh pr comment 42 -b "fixed 3 places"` as four words
/// and a body.
pub fn shell_words(command: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some('\'') => {
                if c == '\'' {
                    quote = None;
                } else {
                    word.push(c);
                }
            }
            Some(_) => match c {
                '"' => quote = None,
                '\\' => {
                    if let Some(n) = chars.next() {
                        word.push(n);
                    }
                }
                _ => word.push(c),
            },
            None => match c {
                '\'' | '"' => {
                    quote = Some(c);
                    in_word = true;
                }
                '\\' => {
                    if let Some(n) = chars.next() {
                        word.push(n);
                        in_word = true;
                    }
                }
                c if c.is_whitespace() => {
                    if in_word {
                        words.push(std::mem::take(&mut word));
                        in_word = false;
                    }
                }
                _ => {
                    word.push(c);
                    in_word = true;
                }
            },
        }
    }
    if in_word {
        words.push(word);
    }
    words
}

/// The URL an act's entry names (T-859), on the repository the act ran in:
/// a URL as it is; a number with the repository the command named, on
/// that repository's host where it spelled one (`host/o/r#42`, or a full
/// address) and else on `repo`'s; a bare number on `repo` itself. The
/// glyph says which CLI ran, and so which shape the forge routes.
pub fn acted_url(entry: &str, repo: &Remote) -> Option<String> {
    if pr_number_of(entry).is_some() {
        return Some(entry.to_string());
    }
    let at = entry.rfind(['#', '!'])?;
    let (path, rest) = entry.split_at(at);
    let glyph = rest.chars().next()?;
    let n: u64 = rest[1..].parse().ok()?;
    let target = if path.is_empty() {
        repo.clone()
    } else if path.contains("://") {
        Remote::parse(path)?
    } else {
        let (first, _) = path.split_once('/')?;
        if first.contains('.') {
            Remote::parse(&format!("https://{path}"))?
        } else {
            Remote { host: repo.host.clone(), path: path.trim_matches('/').to_string() }
        }
    };
    if !target.path.contains('/') {
        return None;
    }
    Some(match glyph {
        '#' => format!("https://{}/{}/pull/{n}", target.host, target.path),
        _ => format!("https://{}/{}/-/merge_requests/{n}", target.host, target.path),
    })
}

/// A shell command that opens a PR: `gh pr create …` or `glab mr create …`,
/// anywhere in the line (after a `cd`, under `&&`), never `pr view` or a
/// mention in prose, since this is the tool's own input. Read as the
/// shell does (`shell_words`, T-895): the words inside a quoted string —
/// an `echo`, a commit message — are one word and open nothing, and a
/// `create` whose own segment carries `--help`, `-h` or `--dry-run` opens
/// nothing either.
pub fn is_pr_create(command: &str) -> bool {
    let words = shell_words(command);
    words.windows(3).enumerate().any(|(at, w)| {
        let create = (is_bin(&w[0], "gh") && w[1] == "pr" && w[2] == "create")
            || (is_bin(&w[0], "glab") && w[1] == "mr" && w[2] == "create");
        create
            && !words[at + 3..]
                .iter()
                .take_while(|w| !matches!(w.as_str(), "&&" | "||" | ";" | "|"))
                .any(|w| matches!(w.as_str(), "--help" | "-h" | "--dry-run"))
    })
}

/// A tool result's text: a string, or the text blocks of an array.
fn flatten(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|b| b.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// Every PR URL in a text: `https://<host>/<path>/pull/<n>` or
/// `…/-/merge_requests/<n>`, as the two CLIs print them.
pub fn pr_urls(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in
        text.split(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == '<' || c == '>')
    {
        let Some(at) = word.find("https://") else { continue };
        // A JSON-encoded tool result spells its newline `\n` (T-795). A
        // comment's address is the PR's with a fragment (T-859):
        // `…/pull/42#issuecomment-7`, `…/merge_requests/42#note_7`.
        let url = word[at..].split(['\\', '#', '?']).next().unwrap_or_default();
        let url = url.trim_end_matches(['.', ',', ';', ':', ')', ']']);
        if pr_number_of(url).is_some() && !out.iter().any(|u| same_url(u, url)) {
            out.push(url.to_string());
        }
    }
    out
}

/// The repository a PR URL names: its host and path, the PR's own segments
/// cut off.
pub fn repo_of_url(url: &str) -> Option<Remote> {
    let (forge, _) = pr_number_of(url)?;
    let cut = match forge {
        Forge::GitHub => "/pull/",
        Forge::GitLab => "/-/merge_requests/",
    };
    let head = url.split_once("://")?.1;
    let (repo, _) = head.rsplit_once(cut)?;
    // GitLab's `-/` is cut with the segment; a path that spelled
    // `/merge_requests/` without it is read the same way.
    let repo = repo.trim_end_matches("/-");
    Remote::parse(&format!("https://{repo}"))
}

/// The PR number a URL names, and which forge's shape it has.
pub fn pr_number_of(url: &str) -> Option<(Forge, u64)> {
    let path = url.split_once("://")?.1;
    let segs: Vec<&str> = path.split('/').collect();
    let n = segs.len();
    if n >= 4 && segs[n - 2] == "pull" {
        return segs[n - 1].parse().ok().map(|k| (Forge::GitHub, k));
    }
    if n >= 4 && segs[n - 2] == "merge_requests" {
        return segs[n - 1].parse().ok().map(|k| (Forge::GitLab, k));
    }
    None
}

#[cfg(test)]
mod tests {
    /// T-2177: the warnings table's reason and fix are read off the very
    /// lines the three producers write, so a reworded line turns this red.
    #[test]
    fn a_lost_hosts_line_names_its_reason_and_its_fix() {
        let sign_in = sign_in_trouble(Forge::GitLab, "gitlab.com", "token (expired)");
        assert_eq!(trouble_reason(&sign_in), "sign_in");
        assert_eq!(
            trouble_command(&sign_in).as_deref(),
            Some("glab auth login --hostname gitlab.com")
        );
        let account = account_trouble("gitlab.com", "timed out", 1);
        assert_eq!(trouble_reason(&account), "account");
        assert_eq!(trouble_command(&account), None);
        let missing = missing_trouble("git.corp", &[Forge::GitHub, Forge::GitLab]);
        assert_eq!(trouble_reason(&missing), "no_cli");
        assert_eq!(trouble_command(&missing).as_deref(), Some("gh auth login --hostname git.corp"));
        assert_eq!(trouble_reason("o/r: HTTP 502"), "");
        assert_eq!(trouble_command("o/r: HTTP 502 (bad gateway)"), None);
    }

    use super::*;

    fn pr(repo: &str, number: u64, state: PrState, head: &str, updated: u64) -> Pr {
        Pr {
            forge: Forge::GitHub,
            repo: repo.into(),
            number,
            title: String::new(),
            url: format!("https://github.com/{repo}/pull/{number}"),
            state,
            head_oid: head.into(),
            head_ref: "fix/x".into(),
            target_ref: "main".into(),
            merge_oid: String::new(),
            conflict: false,
            review: Review::None,
            pipeline: Pipeline::None,
            pipeline_run: 0,
            failed_runs: Vec::new(),
            updated_ms: updated,
            merged_ms: 0,
            deployed: Vec::new(),
            landed_tips: Vec::new(),
            lacks: Vec::new(),
            reviewed: false,
            aside: false,
        }
    }

    /// T-1960: the failed runs both forges' answers name, each by when it
    /// ended; a job with no verdict yet at zero, one allowed to fail or with
    /// no end time not at all.
    #[test]
    fn a_failed_jobs_run_is_when_it_ended() {
        let run = |job: &str, ended_ms: u64| JobRun { job: job.into(), ended_ms };
        let at = |s: &str| iso_ms(Some(&Value::from(s)));
        let nine = at("2026-12-19T10:09:00Z");
        assert_ne!(nine, 0);
        let rollup = serde_json::json!([
            {"__typename":"CheckRun","name":"test","status":"COMPLETED","conclusion":"FAILURE","completedAt":"2026-12-19T10:09:00Z"},
            {"__typename":"CheckRun","name":"slow","status":"IN_PROGRESS","conclusion":"","completedAt":"0001-01-01T00:00:00Z"},
            {"__typename":"CheckRun","name":"ok","status":"COMPLETED","conclusion":"SUCCESS","completedAt":"2026-12-19T10:09:00Z"},
            {"__typename":"CheckRun","name":"untimed","status":"COMPLETED","conclusion":"FAILURE"},
            {"__typename":"StatusContext","context":"jenkins","state":"FAILURE","startedAt":"2026-12-19T10:09:00Z"},
        ]);
        let want = [run("test", nine), run("slow", 0), run("jenkins", nine)];
        assert_eq!(gh_failed_runs(Some(&rollup)), want);
        let checks = r#"{"check_runs":[{"id":1,"name":"test","status":"completed","conclusion":"timed_out","completed_at":"2026-12-19T10:09:00Z"}]}"#;
        let statuses = r#"{"state":"failure","statuses":[{"context":"jenkins","state":"error","created_at":"2026-12-19T10:09:00Z","updated_at":"2026-12-19T10:10:00Z"}]}"#;
        let want = [run("test", nine), run("jenkins", nine)];
        assert_eq!(parse_gh_commit_failures(checks, statuses), want);
        assert!(parse_gh_commit_failures("not json", "").is_empty());
        let jobs = r#"[
            {"id":19144915821,"name":"test","status":"failed","finished_at":"2026-12-19T10:09:00.500Z"},
            {"id":4,"name":"flaky","status":"failed","allow_failure":true,"finished_at":"2026-12-19T10:09:00Z"},
            {"id":3,"name":"untimed","status":"failed","finished_at":null},
            {"id":2,"name":"deploy","status":"created","finished_at":null},
            {"id":1,"name":"build","status":"success","finished_at":"2026-12-19T10:01:00Z"}]"#;
        assert_eq!(parse_gitlab_failures(jobs), [run("test", nine), run("deploy", 0)]);
        assert!(parse_gitlab_failures("{}").is_empty());
    }

    /// T-859: a `gh pr` / `glab mr` act names the PR it is about — a URL,
    /// a number with the repository the command names, or a bare number
    /// — and a read, a `create` or a number after a value flag names none.
    #[test]
    fn an_act_names_its_pr_and_a_read_names_none() {
        let act = pr_act;
        assert_eq!(act("gh pr review 42 --approve").as_deref(), Some("#42"));
        assert_eq!(act("gh pr review --approve 42").as_deref(), Some("#42"));
        assert_eq!(act("gh pr review --approve -b \"LGTM, 3 nits\" 42").as_deref(), Some("#42"));
        assert_eq!(act("gh pr comment 42 -b \"fixed 3 places\"").as_deref(), Some("#42"));
        assert_eq!(act("gh pr checkout 42 && git log -1").as_deref(), Some("#42"));
        assert_eq!(act("glab mr note 7 -m 'see !9 first'").as_deref(), Some("!7"));
        assert_eq!(act("glab mr approve !7").as_deref(), Some("!7"));
        assert_eq!(act("/opt/homebrew/bin/gh pr merge --squash 42").as_deref(), Some("#42"));
        assert_eq!(
            act("gh pr review https://github.com/o/r/pull/42 -a").as_deref(),
            Some("https://github.com/o/r/pull/42")
        );
        assert_eq!(act("gh pr review 42 --approve -R o/other").as_deref(), Some("o/other#42"));
        assert_eq!(
            act("gh pr comment --repo=ghe.corp/o/r 5 -b x").as_deref(),
            Some("ghe.corp/o/r#5")
        );
        assert_eq!(act("glab mr approve 7 -R g/s/p").as_deref(), Some("g/s/p!7"));
        // A bare number after a `cd` is some other repository's.
        assert_eq!(act("cd ../other && gh pr review 42 --approve"), None);
        assert_eq!(act("cd ../other && gh pr review 42 -R o/other").as_deref(), Some("o/other#42"));
        // Reads, creates and prose name nothing.
        for command in [
            "gh pr view 42",
            "gh pr diff 42",
            "gh pr checks 42",
            "gh pr list --author @me",
            "gh pr create --fill",
            "glab mr view 7",
            "echo review 42",
            "gh pr review --body-file 42",
            "gh pr edit --milestone 3",
        ] {
            assert_eq!(act(command), None, "{command}");
        }
        // The number is read only where it stands as the subject.
        assert_eq!(act("gh pr comment -b \"3 nits\" 42").as_deref(), Some("#42"), "last");
        assert_eq!(act("gh pr comment -b 3 --edit-last"), None, "a flag's value");
        // Shell words: quotes keep a body whole.
        assert_eq!(shell_words(r#"a "b c" 'd e' f\ g"#), ["a", "b c", "d e", "f g"]);
    }

    /// T-859: an entry becomes an address on the ticket's repository, or on
    /// the one the command named.
    #[test]
    fn an_acted_entry_is_an_address_on_the_tickets_repository() {
        let here = Remote { host: "gitlab.corp".into(), path: "g/p".into() };
        let at = |e: &str| acted_url(e, &here);
        assert_eq!(at("!7").as_deref(), Some("https://gitlab.corp/g/p/-/merge_requests/7"));
        assert_eq!(at("#7").as_deref(), Some("https://gitlab.corp/g/p/pull/7"));
        assert_eq!(at("g/s/q!7").as_deref(), Some("https://gitlab.corp/g/s/q/-/merge_requests/7"));
        assert_eq!(at("github.com/o/r#42").as_deref(), Some("https://github.com/o/r/pull/42"));
        assert_eq!(
            at("https://github.com/o/r#42").as_deref(),
            Some("https://github.com/o/r/pull/42")
        );
        assert_eq!(
            at("https://github.com/o/r/pull/42").as_deref(),
            Some("https://github.com/o/r/pull/42")
        );
        assert_eq!(at("nonsense"), None);
        assert_eq!(at("r#42"), None, "a path with no owner");
    }

    /// T-859: a comment's address is the PR's with a fragment; the detector
    /// reads an act's result, and an error names nothing.
    #[test]
    fn an_act_and_its_result_name_the_pr_and_a_failed_act_names_none() {
        let (mut create, mut act) = (Vec::new(), Vec::new());
        let call = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"gh pr comment 42 -b ok"}}]}}"#;
        assert_eq!(pr_line(call, &mut create, &mut act), Named::default());
        assert_eq!(act, ["t1 #42"]);
        let done = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"https://github.com/o/r/pull/42#issuecomment-9\n"}]}}"#;
        let named = pr_line(done, &mut create, &mut act);
        assert_eq!(named.acted, ["https://github.com/o/r/pull/42"], "the fragment is cut");
        assert!(act.is_empty() && named.opened.is_empty());
        // A review prints nothing off a tty: the entry stands.
        let call = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t2","name":"Bash","input":{"command":"gh pr review 42 --approve"}}]}}"#;
        pr_line(call, &mut create, &mut act);
        let done = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t2","content":""}]}}"#;
        assert_eq!(pr_line(done, &mut create, &mut act).acted, ["#42"]);
        // One the forge refused was no act.
        let call = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t3","name":"Bash","input":{"command":"glab mr approve 7"}}]}}"#;
        pr_line(call, &mut create, &mut act);
        let failed = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t3","is_error":true,"content":"403 Forbidden"}]}}"#;
        assert_eq!(pr_line(failed, &mut create, &mut act), Named::default());
        assert!(act.is_empty());
        // Codex: the call's arguments and its output's exit code.
        let call = r#"{"type":"response_item","payload":{"type":"function_call","call_id":"c1","arguments":"{\"command\":[\"bash\",\"-lc\",\"glab mr note 7 -m fine\"]}"}}"#;
        pr_line(call, &mut create, &mut act);
        assert_eq!(act, ["c1 !7"]);
        let out = r#"{"type":"response_item","payload":{"type":"function_call_output","call_id":"c1","output":"{\"output\":\"https://gitlab.com/g/p/-/merge_requests/7#note_3\",\"metadata\":{\"exit_code\":0}}"}}"#;
        assert_eq!(
            pr_line(out, &mut create, &mut act).acted,
            ["https://gitlab.com/g/p/-/merge_requests/7"]
        );
        let call = r#"{"type":"response_item","payload":{"type":"function_call","call_id":"c2","arguments":"{\"command\":[\"bash\",\"-lc\",\"glab mr approve 8\"]}"}}"#;
        pr_line(call, &mut create, &mut act);
        let out = r#"{"type":"response_item","payload":{"type":"function_call_output","call_id":"c2","output":"{\"output\":\"denied\",\"metadata\":{\"exit_code\":1}}"}}"#;
        assert!(pr_line(out, &mut create, &mut act).acted.is_empty());
    }

    /// T-859: a reviewed PR is shown and followed, never judged: it holds
    /// no merge, lands nothing, passes no gate and refuses no column.
    #[test]
    fn a_reviewed_pr_holds_no_merge_and_no_gate() {
        let mut theirs = pr("o/r", 7, PrState::Open, "h7", 9);
        theirs.reviewed = true;
        theirs.pipeline = Pipeline::Failed("test".into());
        let set = ticket_set(vec![theirs.clone()]);
        assert!(holding(&set).is_none());
        assert_eq!(merge_refusal(&set), None);
        assert_eq!(merge_why(&set), None);
        assert!(!pipelined(&set));
        assert_eq!(entry_refusal(Some(&set), Some(false)), None, "no PR of its own to judge");
        assert_eq!(merged_at(&set, &["o/r".into()], "h7"), None);
        assert!(!head_unread(&set, "fix/x", &[("o/r".into(), "tip".into())]));
        // Beside the ticket's own PR, the own one alone is judged.
        let mut mine = pr("o/r", 42, PrState::Open, "h42", 8);
        mine.pipeline = Pipeline::Passed;
        let set = ticket_set(vec![theirs, mine]);
        assert_eq!(holding(&set).map(|p| p.number), Some(42));
        assert_eq!(entry_refusal(Some(&set), Some(false)), None, "the own pipeline passed");
        assert_eq!(own(&set).count(), 1);
        // And once merged: a reviewed merge's passed pipeline does not stand
        // in for the own merge's failed one (the merged fold is cut too).
        let mut theirs = pr("o/r", 7, PrState::Merged, "h7", 9);
        theirs.reviewed = true;
        theirs.merged_ms = 20;
        theirs.pipeline = Pipeline::Passed;
        let mut mine = pr("o/r", 42, PrState::Merged, "h42", 8);
        mine.merged_ms = 10;
        mine.pipeline = Pipeline::Failed("deploy".into());
        let set = ticket_set(vec![theirs, mine]);
        assert_eq!(
            entry_refusal(Some(&set), Some(false)).as_deref(),
            Some("pipeline failed: deploy"),
            "the own merge alone is judged"
        );
    }

    #[test]
    fn gh_json_reads_into_a_pr_with_its_pipeline_folded() {
        let json = r#"[{"number":14651,"title":"Fix \u001b]52;c;eA==\u0007 the pager","url":"https://github.com/cli/cli/pull/14651","state":"OPEN","isDraft":false,
          "headRefName":"fix/issue-9789","headRefOid":"5d74d92f","mergeCommit":null,"mergedAt":null,
          "mergeable":"CONFLICTING","reviewDecision":"CHANGES_REQUESTED","updatedAt":"2026-10-13T05:56:17Z",
          "statusCheckRollup":[
            {"__typename":"CheckRun","name":"lint","status":"COMPLETED","conclusion":"SUCCESS"},
            {"__typename":"CheckRun","name":"test-linux","status":"COMPLETED","conclusion":"FAILURE"},
            {"__typename":"CheckRun","name":"build","status":"IN_PROGRESS","conclusion":null},
            {"__typename":"StatusContext","context":"ci/circle","state":"SUCCESS"}]},
          {"number":14650,"url":"https://github.com/cli/cli/pull/14650","state":"MERGED","isDraft":false,
          "headRefName":"b","headRefOid":"94c5a6fa","mergeCommit":{"oid":"abc123"},"mergedAt":"2026-10-12T23:12:40Z",
          "mergeable":"UNKNOWN","reviewDecision":"APPROVED","updatedAt":"2026-10-12T23:12:40Z","statusCheckRollup":[]},
          {"number":1,"url":"u","state":"OPEN","isDraft":true,"headRefName":"d","headRefOid":"x","updatedAt":"bad"}]"#;
        let prs = parse_gh("cli/cli", json);
        assert_eq!(prs.len(), 3);
        assert_eq!(prs[0].state, PrState::Open);
        assert!(prs[0].conflict);
        assert_eq!(prs[0].review, Review::ChangesRequested);
        assert_eq!(
            prs[0].pipeline,
            Pipeline::Failed("test-linux".into()),
            "a failure outranks a run"
        );
        assert_eq!(prs[0].updated_ms, 1_791_870_977_000);
        assert_eq!(prs[1].state, PrState::Merged);
        assert_eq!(prs[1].merge_oid, "abc123");
        assert_eq!(prs[1].pipeline, Pipeline::None, "an empty rollup ran nothing");
        assert_eq!(prs[2].state, PrState::Draft);
        assert_eq!(prs[2].updated_ms, 0);
        assert_eq!(prs[0].label(), "#14651");
        assert!(prs[0].title.starts_with("Fix ") && prs[0].title.ends_with(" the pager"));
        assert!(!prs[0].title.contains('\u{1b}'), "a title is scrubbed: {:?}", prs[0].title);
        assert_eq!(prs[1].title, "", "no title reads as none");
        assert!(parse_gh("x", "not json").is_empty());
        assert!(parse_gh("x", "{}").is_empty());
        let one = r#"{"number":7,"url":"https://github.com/o/r/pull/7","state":"MERGED","headRefName":"b",
          "headRefOid":"h","mergeCommit":{"oid":"m"},"mergedAt":"2026-10-12T23:12:40Z"}"#;
        let view = parse_gh("o/r", one);
        assert_eq!(view.len(), 1, "`pr view`'s one object");
        assert_eq!((view[0].number, view[0].state), (7, PrState::Merged));
    }

    #[test]
    fn the_rollup_folds_to_the_loudest_word() {
        let v = |s: &str| serde_json::from_str::<Value>(s).unwrap();
        let running = v(
            r#"[{"name":"a","status":"QUEUED"},{"name":"b","status":"COMPLETED","conclusion":"SUCCESS"}]"#,
        );
        assert_eq!(gh_rollup(Some(&running)), Pipeline::Running("a".into()));
        let started = v(
            r#"[{"name":"lint","status":"QUEUED"},{"name":"build","status":"IN_PROGRESS"},{"name":"test","status":"IN_PROGRESS"}]"#,
        );
        assert_eq!(
            gh_rollup(Some(&started)),
            Pipeline::Running("build".into()),
            "the first check in progress names a running pipeline over a queued one"
        );
        let waiting =
            v(r#"[{"name":"deploy-prod","status":"WAITING"},{"name":"b","status":"IN_PROGRESS"}]"#);
        assert_eq!(gh_rollup(Some(&waiting)), Pipeline::Waiting("deploy-prod".into()));
        let required =
            v(r#"[{"name":"deploy","status":"COMPLETED","conclusion":"ACTION_REQUIRED"}]"#);
        assert_eq!(gh_rollup(Some(&required)), Pipeline::Waiting("deploy".into()));
        let passed = v(
            r#"[{"name":"a","status":"COMPLETED","conclusion":"SKIPPED"},{"context":"x","state":"SUCCESS"}]"#,
        );
        assert_eq!(gh_rollup(Some(&passed)), Pipeline::Passed);
        assert_eq!(gh_rollup(None), Pipeline::None);
        assert_eq!(parse_gh_check_runs(r#"{"check_runs":[]}"#), Pipeline::None);
        assert_eq!(
            parse_gh_check_runs(
                r#"{"check_runs":[{"name":"release","status":"completed","conclusion":"FAILURE"}]}"#
            ),
            Pipeline::Failed("release".into())
        );
        assert_eq!(parse_gh_check_runs("nope"), Pipeline::Unknown);
        assert_eq!(
            parse_gh_check_runs(
                r#"{"check_runs":[{"name":"release","status":"completed","conclusion":"success"}]}"#
            ),
            Pipeline::Passed,
            "REST spells its words in lower case"
        );
    }

    /// T-800: the newest merged PR of a repository is the one that merged
    /// last, whatever was commented on since; both CLIs' merge time reads.
    #[test]
    fn the_newest_merged_pr_is_the_last_to_merge_not_the_last_touched() {
        let gh = r#"[{"number":5,"url":"https://github.com/o/r/pull/5","state":"MERGED","headRefName":"a","headRefOid":"h5",
          "mergeCommit":{"oid":"m5"},"mergedAt":"2026-10-13T06:00:00Z","updatedAt":"2026-10-13T06:00:00Z"},
          {"number":4,"url":"https://github.com/o/r/pull/4","state":"MERGED","headRefName":"b","headRefOid":"h4",
          "mergeCommit":{"oid":"m4"},"mergedAt":"2026-10-12T06:00:00Z","updatedAt":"2026-10-14T06:00:00Z"}]"#;
        let set = ticket_set(parse_gh("o/r", gh));
        assert_eq!(set[0].number, 4, "a bot's comment on #4 moved it first in the set");
        assert_eq!(set[1].merged_ms, 1_791_871_200_000);
        let newest: Vec<u64> = newest_merged(&set).iter().map(|p| p.number).collect();
        assert_eq!(newest, [5], "but #5 merged last");
        let glab = r#"[{"iid":3,"web_url":"https://gitlab.com/g/p/-/merge_requests/3","state":"merged","source_branch":"x",
          "sha":"s","merge_commit_sha":"m","merged_at":"2026-10-13T04:00:00Z","updated_at":"2026-10-14T04:00:00Z"}]"#;
        assert_eq!(parse_glab("g/p", glab)[0].merged_ms, 1_791_864_000_000);
        let mut old = set[0].clone();
        old.merged_ms = 0;
        assert_eq!(old.merged_order(), old.updated_ms, "an older record's time stands in");
        let mut other = set[1].clone();
        other.repo = "o/s".into();
        let two = [set[0].clone(), set[1].clone(), other];
        let newest: Vec<(&str, u64)> =
            newest_merged(&two).iter().map(|p| (p.repo.as_str(), p.number)).collect();
        assert_eq!(newest, [("o/r", 5), ("o/s", 5)], "one per repository");
    }

    /// T-800: a cancelled run is its own quiet word, never green and never
    /// a failure; GitHub's `stale` is no pass; and a merge commit's commit
    /// statuses count beside its check runs.
    #[test]
    fn a_cancelled_or_stale_run_is_neither_green_nor_failed() {
        let v = |s: &str| serde_json::from_str::<Value>(s).unwrap();
        let cancelled = v(
            r#"[{"name":"deploy","status":"COMPLETED","conclusion":"CANCELLED"},{"name":"lint","status":"COMPLETED","conclusion":"SUCCESS"}]"#,
        );
        assert_eq!(gh_rollup(Some(&cancelled)), Pipeline::Cancelled("deploy".into()));
        let stale = v(r#"[{"name":"e2e","status":"COMPLETED","conclusion":"STALE"}]"#);
        assert_eq!(gh_rollup(Some(&stale)), Pipeline::Cancelled("e2e".into()), "stale is no pass");
        let unknown = v(r#"[{"name":"x","status":"COMPLETED","conclusion":"SOMETHING_NEW"}]"#);
        assert_ne!(gh_rollup(Some(&unknown)), Pipeline::Passed, "an unknown verdict is no pass");
        let neutral = v(r#"[{"name":"x","status":"COMPLETED","conclusion":"NEUTRAL"}]"#);
        assert_eq!(gh_rollup(Some(&neutral)), Pipeline::Passed);
        let mixed = v(
            r#"[{"name":"a","status":"COMPLETED","conclusion":"CANCELLED"},{"name":"b","status":"IN_PROGRESS"}]"#,
        );
        assert_eq!(gh_rollup(Some(&mixed)), Pipeline::Running("b".into()), "a run is louder");
        let failed = v(
            r#"[{"name":"a","status":"COMPLETED","conclusion":"CANCELLED"},{"name":"b","status":"COMPLETED","conclusion":"FAILURE"}]"#,
        );
        assert_eq!(gh_rollup(Some(&failed)), Pipeline::Failed("b".into()));
        assert_eq!(
            parse_gh_check_runs(
                r#"{"check_runs":[{"name":"deploy","status":"completed","conclusion":"cancelled"}]}"#
            ),
            Pipeline::Cancelled("deploy".into())
        );
        let c = Pipeline::Cancelled(String::new());
        assert_eq!(Pipeline::from_words(c.word(), "deploy"), Pipeline::Cancelled("deploy".into()));
        assert_eq!(Pipeline::Cancelled("deploy".into()).job(), Some("deploy"));
        assert_eq!(c.gitlab_job_status(), None, "every job of a cancelled pipeline is cancelled");
        let merged = |p: Pipeline| {
            let mut m = pr("o/r", 1, PrState::Merged, "h", 1);
            m.pipeline = p;
            vec![m]
        };
        assert_eq!(
            entry_refusal(Some(&merged(Pipeline::Cancelled(String::new()))), None).as_deref(),
            Some("pipeline cancelled")
        );
        assert_eq!(
            entry_refusal(Some(&merged(Pipeline::Cancelled("deploy".into()))), None).as_deref(),
            Some("pipeline cancelled: deploy")
        );

        // Commit statuses: Jenkins reports these, not check runs.
        let jenkins = r#"{"state":"success","statuses":[{"context":"continuous-integration/jenkins","state":"success"}],"total_count":1}"#;
        assert_eq!(parse_gh_commit_status(jenkins), Pipeline::Passed);
        let pending = r#"{"state":"pending","statuses":[{"context":"ci/circleci: build","state":"pending"}]}"#;
        assert_eq!(parse_gh_commit_status(pending), Pipeline::Running("ci/circleci: build".into()));
        let errored = r#"{"state":"failure","statuses":[{"context":"jenkins","state":"error"}]}"#;
        assert_eq!(parse_gh_commit_status(errored), Pipeline::Failed("jenkins".into()));
        assert_eq!(parse_gh_commit_status(r#"{"state":"pending","statuses":[]}"#), Pipeline::None);
        assert_eq!(parse_gh_commit_status("{}"), Pipeline::Unknown);
        let none = parse_gh_check_runs(r#"{"check_runs":[]}"#);
        assert_eq!(
            gh_commit_pipeline(none.clone(), parse_gh_commit_status(jenkins)),
            Pipeline::Passed,
            "a commit whose CI reports statuses alone has a pipeline"
        );
        assert_eq!(gh_commit_pipeline(none.clone(), Pipeline::None), Pipeline::None);
        assert_eq!(
            gh_commit_pipeline(Pipeline::Passed, parse_gh_commit_status(errored)),
            Pipeline::Failed("jenkins".into()),
            "the worse of the two"
        );
        assert_eq!(gh_commit_pipeline(Pipeline::Passed, Pipeline::Unknown), Pipeline::Unknown);
        assert_eq!(gh_commit_pipeline(Pipeline::Unknown, Pipeline::Passed), Pipeline::Unknown);
    }

    /// T-1243: one account-wide list serves every project of the host. An
    /// MR is the project's that `references.full` names (its `web_url`
    /// where that is absent), spelled as the board spells the project; an
    /// MR of a project the board does not read is dropped and still counted.
    #[test]
    fn an_account_wide_glab_list_sorts_its_mrs_by_project() {
        let json = r#"[
          {"iid":16,"references":{"full":"Simbly/App-V2!16"},"web_url":"https://gitlab.com/Simbly/App-V2/-/merge_requests/16",
           "state":"opened","source_branch":"a","sha":"h16","updated_at":"2026-11-14T10:00:00Z"},
          {"iid":3,"web_url":"https://gitlab.com/simbly/backend/-/merge_requests/3",
           "state":"merged","source_branch":"b","sha":"h3","updated_at":"2026-11-14T09:00:00Z"},
          {"iid":5,"references":{"full":"group/sub/deep!5"},
           "state":"opened","source_branch":"c","sha":"h5","updated_at":"2026-11-14T08:00:00Z"},
          {"iid":9,"references":{"full":"someone/else!9"},
           "state":"opened","source_branch":"d","sha":"h9","updated_at":"2026-11-14T07:00:00Z"}]"#;
        let paths: Vec<String> =
            ["simbly/app-v2", "simbly/backend", "group/sub/deep"].map(String::from).into();
        let (prs, held) = parse_glab_host(&paths, json);
        assert_eq!(held, 4, "the answer's own count, the dropped MR in it");
        let got: Vec<(&str, u64)> = prs.iter().map(|p| (p.repo.as_str(), p.number)).collect();
        assert_eq!(
            got,
            [("simbly/app-v2", 16), ("simbly/backend", 3), ("group/sub/deep", 5)],
            "each by its project as the board spells it; someone/else's dropped"
        );
        assert_eq!(parse_glab_host(&paths, "not json"), (Vec::new(), 0));
    }

    #[test]
    fn glab_json_reads_into_a_pr_and_its_pipeline_comes_by_sha() {
        let json = r#"[{"iid":4096,"title":"Draft: mr view reads the pipeline","web_url":"https://gitlab.com/gitlab-org/cli/-/merge_requests/4096","state":"opened",
          "source_branch":"fix/x","sha":"deadbeef","merge_commit_sha":null,"squash_commit_sha":null,"draft":false,
          "has_conflicts":true,"detailed_merge_status":"conflict","updated_at":"2026-10-13T06:00:00.000+02:00"},
          {"iid":7,"web_url":"https://gitlab.com/g/p/-/merge_requests/7","state":"merged","source_branch":"y","sha":"s",
          "merge_commit_sha":"m1","squash_commit_sha":"sq1","updated_at":"2026-10-13T04:00:00Z"}]"#;
        let prs = parse_glab("gitlab-org/cli", json);
        assert_eq!(prs.len(), 2);
        assert!(prs[0].conflict);
        assert_eq!(prs[0].pipeline, Pipeline::Unknown, "the list says nothing of the pipeline");
        assert_eq!(prs[0].label(), "!4096");
        assert_eq!(prs[0].title, "Draft: mr view reads the pipeline");
        assert_eq!(prs[0].updated_ms, 1_791_864_000_000, "+02:00 is two hours earlier in UTC");
        assert_eq!(
            prs[1].merge_oid, "m1",
            "the merge commit before the squash commit: under GitLab's default merge method \
             a squash lands as a merge commit, and that is what is on main (T-754)"
        );
        let ff = r#"[{"iid":8,"web_url":"https://gitlab.com/g/p/-/merge_requests/8","state":"merged","source_branch":"z","sha":"s",
          "merge_commit_sha":null,"squash_commit_sha":"sq2","updated_at":"2026-10-13T04:00:00Z"}]"#;
        assert_eq!(
            parse_glab("g/p", ff)[0].merge_oid,
            "sq2",
            "a fast-forward or semi-linear squash has no merge commit: the squash sha landed"
        );
        // A fast-forward merge without a squash has neither: the head landed
        // (T-795). An open MR's empty shas stay empty.
        let plain_ff = r#"[{"iid":9,"web_url":"https://gitlab.com/g/p/-/merge_requests/9","state":"merged","source_branch":"z","sha":"h9",
          "merge_commit_sha":null,"squash_commit_sha":null,"detailed_merge_status":"requested_changes","updated_at":"2026-10-13T04:00:00Z"},
          {"iid":10,"web_url":"javascript:alert(1)","state":"opened","source_branch":"w","sha":"h10",
          "merge_commit_sha":null,"squash_commit_sha":null,"updated_at":"2026-10-13T04:00:00Z"}]"#;
        let read = parse_glab("g/p", plain_ff);
        assert_eq!(read[0].merge_oid, "h9");
        assert_eq!(read[0].review, Review::ChangesRequested, "GitLab's request for changes");
        assert_eq!(read[1].merge_oid, "");
        assert_eq!(read[1].url, "", "only a web page is handed to the opener");
        assert_eq!(gitlab_status("canceling"), Pipeline::Cancelled(String::new()));
        assert_eq!(gitlab_status("canceled"), Pipeline::Cancelled(String::new()));
        assert_eq!(
            parse_gitlab_pipelines(r#"[{"status":"manual"}]"#, "").0,
            Pipeline::Waiting(String::new())
        );
        assert_eq!(
            parse_gitlab_pipelines(r#"[{"status":"success"},{"status":"failed"}]"#, "").0,
            Pipeline::Passed
        );
        assert_eq!(parse_gitlab_pipelines("[]", ""), (Pipeline::None, None));
        assert_eq!(gitlab_status("running"), Pipeline::Running(String::new()));
        assert_eq!(gitlab_status("failed"), Pipeline::Failed(String::new()));
    }

    /// T-784, lab run 3: five minutes after a push GitLab's list still
    /// served !9 at the failed commit; the single read named the pushed
    /// head and its passed pipeline. The read's head, conflict and pipeline
    /// win over the list row.
    #[test]
    fn a_single_mr_read_overrides_the_lists_stale_head() {
        let list = r#"[{"iid":9,"web_url":"https://gitlab.com/o/api/-/merge_requests/9","state":"opened",
          "source_branch":"msmn/T-13-x","sha":"dc82695","draft":false,"has_conflicts":true,
          "detailed_merge_status":"conflict","updated_at":"2026-10-14T21:31:22Z"}]"#;
        let mut pr = parse_glab("o/api", list).remove(0);
        assert_eq!(pr.head_oid, "dc82695");
        let one = r#"{"iid":9,"web_url":"https://gitlab.com/o/api/-/merge_requests/9","state":"opened",
          "source_branch":"msmn/T-13-x","sha":"ebf3084","draft":false,"has_conflicts":false,
          "detailed_merge_status":"mergeable","updated_at":"2026-10-14T21:34:00Z",
          "head_pipeline":{"id":2101,"sha":"ebf3084","status":"success"}}"#;
        let read = parse_glab_mr("o/api", one).unwrap();
        assert_eq!(read.pipeline, Some((Pipeline::Passed, 2101)));
        pr.take_read(&read.pr);
        assert_eq!(pr.head_oid, "ebf3084", "the single read's head");
        assert!(!pr.conflict, "and its conflict");
        assert_eq!(pr.updated_ms, read.pr.updated_ms, "and its later time");
        let mut stale = read.pr.clone();
        stale.updated_ms = 0;
        pr.take_read(&stale);
        assert_eq!(pr.updated_ms, read.pr.updated_ms, "never an earlier one");
        assert_eq!(pr.url, parse_glab("o/api", list)[0].url, "the rest is the list's");

        // A head pipeline of another commit, or none, leaves the pipeline to
        // the read by sha; a read of another MR changes nothing.
        let other = one.replace(r#""sha":"ebf3084","status""#, r#""sha":"dc82695","status""#);
        assert_eq!(parse_glab_mr("o/api", &other).unwrap().pipeline, None);
        let bare = one.replace(
            r#""head_pipeline":{"id":2101,"sha":"ebf3084","status":"success"}"#,
            r#""head_pipeline":null"#,
        );
        assert_eq!(parse_glab_mr("o/api", &bare).unwrap().pipeline, None);
        let failed = one.replace("success", "failed");
        assert_eq!(
            parse_glab_mr("o/api", &failed).unwrap().pipeline,
            Some((Pipeline::Failed(String::new()), 2101))
        );
        let mut eight = parse_glab("o/api", &list.replace(r#""iid":9"#, r#""iid":8"#)).remove(0);
        eight.take_read(&read.pr);
        assert_eq!(eight.head_oid, "dc82695");
        assert_eq!(parse_glab_mr("o/api", "[]"), None);
    }

    /// T-787, lab run 3: !11 merged on GitLab at 00:59:27, and a minute
    /// later the list still served it `opened` at a current head, so
    /// REVIEW's `pipeline passes` took the ticket back from PROD. The single
    /// read's state wins, and with it the commit the merge landed as.
    #[test]
    fn a_single_mr_read_overrides_the_lists_stale_state() {
        let list = r#"[{"iid":11,"web_url":"https://gitlab.com/o/api/-/merge_requests/11","state":"opened",
          "source_branch":"fix/a","sha":"a11","draft":false,"has_conflicts":false,
          "detailed_merge_status":"mergeable","updated_at":"2026-10-14T21:58:00Z"}]"#;
        let mut pr = parse_glab("o/api", list).remove(0);
        assert_eq!(pr.state, PrState::Open);
        let one = r#"{"iid":11,"web_url":"https://gitlab.com/o/api/-/merge_requests/11","state":"merged",
          "source_branch":"fix/a","sha":"a11","draft":false,"has_conflicts":false,
          "detailed_merge_status":"not_open","updated_at":"2026-10-14T21:59:27Z",
          "merge_commit_sha":"m11","squash_commit_sha":null,
          "head_pipeline":{"id":2201,"sha":"a11","status":"success"}}"#;
        pr.take_read(&parse_glab_mr("o/api", one).unwrap().pr);
        assert_eq!(pr.state, PrState::Merged, "the single read's state");
        assert_eq!(pr.merge_oid, "m11", "and the commit it landed as");
        assert_eq!(holding(&[pr.clone()]), None, "no open MR holds the ticket");
        let draft = one
            .replace(r#""state":"merged""#, r#""state":"opened""#)
            .replace(r#""draft":false"#, r#""draft":true"#);
        pr.take_read(&parse_glab_mr("o/api", &draft).unwrap().pr);
        assert_eq!(pr.state, PrState::Draft, "a read says draft as the list does");
    }

    /// T-1301: a PR closed unmerged gives up the work at its head, exactly:
    /// a commit past it, an open or reopened PR, another repository or a
    /// reviewed PR gives nothing up.
    #[test]
    fn a_closed_pr_gives_up_its_head_alone() {
        let head = "a".repeat(40);
        let past = "b".repeat(40);
        let here = vec!["o/r".to_string()];
        let closed = pr("o/r", 4, PrState::Closed, &head, 10);
        assert_eq!(
            closed_at(std::slice::from_ref(&closed), &here, &head).map(|p| p.number),
            Some(4)
        );
        assert_eq!(
            closed_at(std::slice::from_ref(&closed), &here, &past),
            None,
            "a commit past the head"
        );
        assert_eq!(
            closed_at(std::slice::from_ref(&closed), &["o/x".into()], &head),
            None,
            "another repo"
        );
        assert_eq!(
            closed_at(std::slice::from_ref(&closed), &here, ""),
            None,
            "no tip gives up nothing"
        );
        let reopened = pr("o/r", 4, PrState::Open, &head, 20);
        assert_eq!(closed_at(&[reopened], &here, &head), None, "reopened holds again");
        let mut reviewed = closed.clone();
        reviewed.reviewed = true;
        assert_eq!(closed_at(&[reviewed], &here, &head), None, "another ticket's PR");
        let merged = pr("o/r", 3, PrState::Merged, &head, 5);
        assert_eq!(
            closed_at(&[merged, closed], &here, &head).map(|p| p.number),
            Some(4),
            "a merged PR beside it is merged_at's to answer"
        );
    }

    /// T-784, C2: staging deployed 5 s before production, and the wake said
    /// production first. The forge's times order the words; with a time
    /// missing the board's column order does, never the names.
    #[test]
    fn deployments_are_said_in_the_order_they_happened() {
        let envs = vec!["staging".to_string(), "production".to_string()];
        let found = vec![("production".to_string(), 2_000), ("staging".to_string(), 1_000)];
        assert_eq!(deploy_order(found, &envs), ["staging", "production"]);
        let late = vec![("staging".to_string(), 9_000), ("production".to_string(), 2_000)];
        assert_eq!(deploy_order(late, &envs), ["production", "staging"], "time beats the columns");
        let untimed = vec![("production".to_string(), 2_000), ("staging".to_string(), 0)];
        assert_eq!(deploy_order(untimed, &envs), ["staging", "production"], "the columns' order");
    }

    /// T-1130: !216 merged on main with its push pipeline running
    /// `apply:dev`; a definitions repository's trigger then ran on `deploy`,
    /// a branch kept at main's head, and the card named its job. The
    /// commit's own pipeline is the push on the target branch, whatever
    /// is newer at the sha.
    #[test]
    fn a_merge_commits_pipeline_is_its_own_push_on_the_target_branch() {
        let at_sha = r#"[{"id":3027095594,"status":"running","ref":"deploy","source":"trigger"},
            {"id":3027095000,"status":"failed","ref":"main","source":"schedule"},
            {"id":3027094000,"status":"failed","ref":"main","source":"web"},
            {"id":3027070361,"status":"success","ref":"main","source":"push"},
            {"id":3027070000,"status":"failed","ref":"main","source":"push"}]"#;
        assert_eq!(
            parse_gitlab_pipelines(at_sha, "main"),
            (Pipeline::Passed, Some(3027070361)),
            "the push on main, past the trigger on deploy and the schedule"
        );
        assert_eq!(
            parse_gitlab_pipelines(at_sha, ""),
            (Pipeline::Passed, Some(3027070361)),
            "an older file's record has no target: by source alone"
        );
        let triggers_only = r#"[{"id":9,"status":"running","ref":"deploy","source":"trigger"},
            {"id":8,"status":"success","ref":"main","source":"pipeline"}]"#;
        assert_eq!(
            parse_gitlab_pipelines(triggers_only, "main"),
            (Pipeline::None, None),
            "a commit no push ran on has no pipeline, never a trigger's"
        );
        let mr_event = r#"[{"id":7,"status":"running","ref":"refs/merge-requests/4/head","source":"merge_request_event"}]"#;
        assert_eq!(
            parse_gitlab_pipelines(mr_event, ""),
            (Pipeline::Running(String::new()), Some(7)),
            "an open head's merge request pipeline, on its own ref"
        );
        assert_eq!(
            parse_gitlab_pipelines(r#"[{"id":6,"status":"success"}]"#, "main"),
            (Pipeline::Passed, Some(6)),
            "an older GitLab names neither: the commit's"
        );
        // The target branch, off the list and off the single read.
        let listed = r#"[{"iid":216,"web_url":"https://gitlab.example.com/g/p/-/merge_requests/216","state":"merged",
          "source_branch":"feat/x","target_branch":"main","sha":"h","merge_commit_sha":"54997247",
          "squash_commit_sha":null,"updated_at":"2026-11-04T12:00:00Z"}]"#;
        let mut pr = parse_glab("g/p", listed).remove(0);
        assert_eq!(pr.target_ref, "main");
        let retargeted = r#"{"iid":216,"web_url":"https://gitlab.example.com/g/p/-/merge_requests/216","state":"opened",
          "source_branch":"feat/x","target_branch":"release/1","sha":"h2","merge_commit_sha":null,
          "squash_commit_sha":null,"updated_at":"2026-11-04T12:00:00Z"}"#;
        pr.take_read(&parse_glab_mr("g/p", retargeted).unwrap().pr);
        assert_eq!(pr.target_ref, "release/1", "a read's target wins");
        let gh = r#"[{"number":1,"url":"https://github.com/o/r/pull/1","state":"OPEN","headRefName":"b","headRefOid":"h",
          "baseRefName":"main","mergeCommit":null,"updatedAt":"2026-11-04T12:00:00Z"}]"#;
        assert_eq!(parse_gh("o/r", gh)[0].target_ref, "main");
    }

    #[test]
    fn a_gitlab_pipeline_names_the_job_it_stopped_on() {
        assert_eq!(
            parse_gitlab_pipelines(r#"[{"id":44,"status":"manual"},{"id":43}]"#, "main"),
            (Pipeline::Waiting(String::new()), Some(44))
        );
        let jobs = r#"[{"name":"test","status":"success"},
            {"name":"lint","status":"failed","allow_failure":true},
            {"name":"deploy:production","status":"manual"},
            {"name":"build\nhere","status":"failed","allow_failure":false}]"#;
        assert_eq!(parse_gitlab_job(jobs, "manual"), "deploy:production");
        assert_eq!(
            parse_gitlab_job(jobs, "failed"),
            "build here",
            "a job allowed to fail is named only where no other failed, through job_word"
        );
        assert_eq!(parse_gitlab_job(r#"[{"name":"lint","status":"failed"}]"#, "manual"), "");
        assert_eq!(parse_gitlab_job("not json", "failed"), "");
        let waiting = Pipeline::Waiting(String::new());
        assert_eq!(waiting.gitlab_job_status(), Some("manual"));
        assert_eq!(Pipeline::Failed(String::new()).gitlab_job_status(), Some("failed"));
        assert_eq!(Pipeline::Failed("x".into()).gitlab_job_status(), None, "named already");
        assert_eq!(Pipeline::Running(String::new()).gitlab_job_status(), Some("running"));
        assert_eq!(Pipeline::Running("build".into()).gitlab_job_status(), None);
        assert_eq!(
            Pipeline::Running(String::new()).with_job("build".into()),
            Pipeline::Running("build".into())
        );
        assert_eq!(
            parse_gitlab_job(
                r#"[{"name":"lint","status":"success"},{"name":"test linux","status":"running"}]"#,
                "running"
            ),
            "test linux"
        );
        assert_eq!(waiting.with_job("deploy".into()), Pipeline::Waiting("deploy".into()));
    }

    #[test]
    fn a_remote_url_names_its_host_and_path() {
        let r = Remote::parse("https://github.com/amitozalvo/mesimon.git").unwrap();
        assert_eq!((r.host.as_str(), r.path.as_str()), ("github.com", "amitozalvo/mesimon"));
        assert_eq!(r.known_forge(), Some(Forge::GitHub));
        let r = Remote::parse("git@github.com:o/r.git").unwrap();
        assert_eq!((r.host.as_str(), r.path.as_str()), ("github.com", "o/r"));
        let r = Remote::parse("ssh://git@gitlab.example.com:2222/g/s/p.git").unwrap();
        assert_eq!((r.host.as_str(), r.path.as_str()), ("gitlab.example.com", "g/s/p"));
        assert_eq!(r.known_forge(), None, "a host that is not github.com is asked");
        let r = Remote::parse("https://user:tok@GitLab.com/g/p/").unwrap();
        assert_eq!((r.host.as_str(), r.path.as_str()), ("gitlab.com", "g/p"));
        assert_eq!(Remote::parse("/local/path/repo.git"), None);
        assert_eq!(Remote::parse("https://github.com/"), None);
        assert_eq!(Remote::parse("https://host/onlyone"), None);
    }

    /// T-800: GitHub's SSH-over-443 host is github.com, and an SSH remote's
    /// host is the name `ssh -G` resolves, never one that could be an option.
    #[test]
    fn an_ssh_remote_names_the_host_ssh_would_reach() {
        let r = Remote::parse("ssh://git@ssh.github.com:443/o/r.git").unwrap();
        assert_eq!(r.key(), "github.com/o/r");
        assert_eq!(r.known_forge(), Some(Forge::GitHub));
        assert_eq!(Remote::parse("git@altssh.gitlab.com:g/p.git").unwrap().host, "gitlab.com");
        assert_eq!(ssh_alias("git@github-work:o/r.git").as_deref(), Some("github-work"));
        assert_eq!(ssh_alias("github-work:o/r.git").as_deref(), Some("github-work"));
        assert_eq!(ssh_alias("ssh://git@gh_work:2222/o/r.git").as_deref(), Some("gh_work"));
        assert_eq!(ssh_alias("git+ssh://git@gh.work/o/r").as_deref(), Some("gh.work"));
        assert_eq!(ssh_alias("https://github.com/o/r.git"), None, "not SSH");
        assert_eq!(ssh_alias("/srv/git/r.git"), None);
        assert_eq!(ssh_alias("./a:b"), None, "a path with a colon");
        assert_eq!(ssh_alias("git@-oProxyCommand=x:o/r"), None, "never an option");
        assert_eq!(ssh_alias("git@a b:o/r"), None);
        let out = "user git\nhostname github.com\nport 22\n";
        assert_eq!(ssh_config_hostname(out).as_deref(), Some("github.com"));
        assert_eq!(ssh_config_hostname("port 22\n"), None);
    }

    #[test]
    fn a_pr_binds_by_a_fact_and_never_by_a_mention() {
        let facts = Facts {
            branch: "msmn/T-12-x".into(),
            made: vec![(vec!["o/r".into()], vec!["aaa".into(), "bbb".into()])],
            opened: vec!["https://gitlab.com/g/p/-/merge_requests/7/".into()],
        };
        assert!(binds(&pr("o/r", 1, PrState::Open, "bbb", 1), &facts), "made here");
        assert!(
            !binds(&pr("o/other", 1, PrState::Open, "bbb", 1), &facts),
            "another repo's commit"
        );
        let mut on_branch = pr("o/r", 2, PrState::Open, "zzz", 1);
        on_branch.head_ref = "msmn/T-12-x".into();
        assert!(binds(&on_branch, &facts), "the ticket's own branch");
        let mut opened = pr("g/p", 7, PrState::Open, "qqq", 1);
        opened.url = "https://gitlab.com/g/p/-/merge_requests/7".into();
        assert!(binds(&opened, &facts), "opened here, a trailing slash aside");
        assert!(!binds(&pr("o/r", 9, PrState::Open, "nope", 1), &facts), "a mention binds nothing");
    }

    /// The subjects git 2.54 wrote to a worktree's HEAD reflog, each move a
    /// worker makes there (T-796).
    #[test]
    fn a_reflog_entry_wrote_its_commit_only_where_git_made_one() {
        let wrote = [
            "commit (initial): root",
            "commit: mine 1",
            "commit: ",
            "commit: fast-forward the cache",
            "commit (amend): mine 1 amended",
            "commit (merge): Merge branch 'main' into side",
            "commit (cherry-pick): x",
            "cherry-pick: cp me",
            "revert: Revert \"cp me\"",
            "am: z",
            "merge origin/main: Merge made by the 'ort' strategy.",
            "pull origin main: Merge made by the 'ort' strategy.",
            "rebase (pick): mine 1 amended",
            "rebase (pick): Fast-forward the cache",
            "rebase (continue): side",
            "rebase (reword): mine 2",
            "rebase (squash): # This is a combination of 2 commits.",
            "rebase (fixup): fx1",
            "pull -q --rebase origin main (pick): mine 2",
            "rebase: mine 3",
        ];
        for s in wrote {
            assert!(wrote_commit(s), "{s}");
        }
        let moved = [
            "",
            "reset: moving to HEAD",
            "reset: moving to origin/main",
            "checkout: moving from msmn/T-1 to scratch",
            "rebase (start): checkout origin/main",
            "rebase -i (start): checkout HEAD~2",
            "pull -q --rebase origin main (start): checkout adefc44118aa70fb6967173efde083f09160a3b4",
            "rebase (finish): returning to refs/heads/msmn/T-1",
            "rebase (abort): returning to refs/heads/msmn/T-1",
            "rebase (reset): 'onto'",
            "rebase: fast-forward",
            "cherry-pick: fast-forward",
            "merge origin/main: Fast-forward",
            "merge origin/main: Fast-forward (no commit created; -m option ignored)",
            "pull -q --ff-only origin main: Fast-forward",
            "pull: Fast-forward",
        ];
        for s in moved {
            assert!(!wrote_commit(s), "{s}");
        }
    }

    #[test]
    fn a_step_the_board_does_not_know_is_work() {
        assert!(!moves_only("commit: x") && !moves_only("cherry-pick: x") && !moves_only(""));
        assert!(!moves_only("merge origin/main: Merge made by the 'ort' strategy."));
        assert!(moves_only("merge origin/main: Fast-forward") && moves_only("pull: Fast-forward"));
    }

    #[test]
    fn the_set_is_newest_first_closed_included() {
        let mut closed = pr("o/r", 2, PrState::Closed, "b", 20);
        closed.pipeline = Pipeline::Failed("test".into());
        closed.conflict = true;
        closed.review = Review::ChangesRequested;
        let set = ticket_set(vec![
            pr("o/r", 1, PrState::Merged, "a", 10),
            closed,
            pr("o/r", 3, PrState::Open, "c", 30),
            pr("o/r", 3, PrState::Open, "c", 30),
        ]);
        assert_eq!(set.iter().map(|p| p.number).collect::<Vec<_>>(), [3, 2, 1]);
        // T-797: a closed PR stays, its pipeline, conflict and review read
        // as none, and it lands nothing.
        let closed = &set[1];
        assert_eq!(
            (closed.pipeline.clone(), closed.conflict, closed.review),
            (Pipeline::None, false, Review::None)
        );
        assert!(pipelined(&set));
        assert!(!pipelined(&set[1..2]), "a closed PR alone has no pipeline");
        assert_eq!(merged_at(&set, &["o/r".into()], "b"), None);
        assert_eq!(holding(&set[1..2]), None);
        assert_eq!(merged_at(&set, &["o/r".into()], "c"), None, "the newest is open");
        let landed = ticket_set(vec![pr("o/r", 1, PrState::Merged, "a", 10)]);
        assert_eq!(merged_at(&landed, &["o/r".into()], "a").map(|p| p.number), Some(1));
        assert_eq!(
            merged_at(&landed, &["o/r".into()], "a2"),
            None,
            "a commit after the merge is unlanded"
        );
        assert_eq!(merged_at(&landed, &["o/r".into()], ""), None);
        // A later PR from another branch keeps the landing named (T-786),
        // merged or open, and on another repository it is not looked at.
        let mut later = pr("o/r", 11, PrState::Merged, "f", 60);
        later.head_ref = "fix/a".into();
        let both = ticket_set(vec![pr("o/r", 1, PrState::Merged, "a", 10), later.clone()]);
        assert_eq!(merged_at(&both, &["o/r".into()], "a").map(|p| p.number), Some(1));
        assert_eq!(merged_at(&both, &["o/r".into()], "f").map(|p| p.number), Some(11));
        later.state = PrState::Open;
        let open = ticket_set(vec![pr("o/r", 1, PrState::Merged, "a", 10), later]);
        assert_eq!(merged_at(&open, &["o/r".into()], "a").map(|p| p.number), Some(1));
        assert_eq!(merged_at(&open, &["o/x".into()], "a"), None);
        // A fork's leg (T-800): `origin` is me/r, the PR was opened against
        // the upstream o/r, and either path names the repository.
        let fork: Vec<String> = vec!["me/r".into(), "o/r".into()];
        assert_eq!(merged_at(&landed, &fork, "a").map(|p| p.number), Some(1));
        let facts = Facts { made: vec![(fork.clone(), vec!["a".into()])], ..Default::default() };
        assert!(binds(&landed[0], &facts), "a commit made in the fork binds the upstream's PR");
        let mine =
            Facts { made: vec![(vec!["me/r".into()], vec!["a".into()])], ..Default::default() };
        assert!(!binds(&landed[0], &mine), "and only a path the leg's remotes name");
        let mut running = pr("o/r", 4, PrState::Open, "d", 40);
        running.pipeline = Pipeline::Running(String::new());
        let mut failed = pr("o/r", 5, PrState::Draft, "e", 50);
        failed.pipeline = Pipeline::Failed("t".into());
        assert_eq!(pipeline_of(&[failed.clone(), running.clone()]), Pipeline::Failed("t".into()));
        let mut merged = pr("o/r", 6, PrState::Merged, "f", 60);
        merged.pipeline = Pipeline::Passed;
        assert_eq!(
            pipeline_of(&[merged]),
            Pipeline::Passed,
            "the merge commit's once nothing is open"
        );
        assert_eq!(pipeline_of(&[]), Pipeline::Unknown);
    }

    /// T-838: the merged word is each repository's newest merged PR's, by
    /// merge time, whatever a comment did to the set's order; two
    /// repositories' merges fold.
    #[test]
    fn the_merged_pipeline_is_the_newest_merge_per_repository() {
        let mut old = pr("o/r", 1, PrState::Merged, "a", 90);
        old.merged_ms = 10;
        old.pipeline = Pipeline::Failed("t".into());
        let mut new = pr("o/r", 2, PrState::Merged, "b", 20);
        new.merged_ms = 20;
        new.pipeline = Pipeline::Passed;
        // The set orders by `updated_ms`: a comment on #1 put it first.
        let set = ticket_set(vec![old.clone(), new.clone()]);
        assert_eq!(set[0].number, 1);
        assert_eq!(pipeline_of(&set), Pipeline::Passed, "the superseded failure is not read");
        let mut other = pr("o/x", 3, PrState::Merged, "c", 5);
        other.merged_ms = 30;
        other.pipeline = Pipeline::Failed("u".into());
        assert_eq!(
            pipeline_of(&ticket_set(vec![old, new, other])),
            Pipeline::Failed("u".into()),
            "another repository's failing merge counts"
        );
    }

    /// T-838: two readings of one PR survive `dedup_by` only when adjacent;
    /// the set keeps one record per PR, the newer reading, whatever sat
    /// between them.
    #[test]
    fn the_set_keeps_one_record_per_pr_however_the_readings_interleave() {
        let mut early = pr("o/r", 1, PrState::Open, "a", 10);
        early.pipeline = Pipeline::Running(String::new());
        let mut late = pr("o/r", 1, PrState::Open, "a", 30);
        late.pipeline = Pipeline::Passed;
        let between = pr("o/r", 2, PrState::Open, "b", 20);
        let set = ticket_set(vec![early, between, late]);
        assert_eq!(set.iter().map(|p| p.number).collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(set[0].pipeline, Pipeline::Passed, "the newer reading");
    }

    /// T-799: a reviewer's commit on the forge put #42's head one past the
    /// worktree's tip, and the squash landed. The head carries the tip, so
    /// the tip is merged; a commit after it is not, and nor is a tip the
    /// head does not carry.
    #[test]
    fn a_merged_head_past_the_tip_lands_the_tip_it_carries() {
        let (tip, head, after) = ("a".repeat(40), "b".repeat(40), "c".repeat(40));
        let mut p = pr("o/r", 42, PrState::Merged, &head, 10);
        p.head_ref = "msmn/T-9-x".into();
        assert!(merged_past(&p, "msmn/T-9-x", &tip), "its own branch, its head past the tip");
        let (here, there) = (["o/r".to_string()], ["o/x".to_string()]);
        assert_eq!(merged_at(std::slice::from_ref(&p), &here, &tip), None, "not read yet");
        p.landed_tips.push(tip.clone());
        assert!(p.lands(&tip) && p.lands(&head) && !p.lands(&after) && !p.lands(""));
        let set = [p.clone()];
        assert_eq!(merged_at(&set, &here, &tip).map(|p| p.number), Some(42));
        assert_eq!(merged_at(&set, &here, &after), None, "a commit after the merge");
        assert_eq!(merged_at(&set, &there, &tip), None, "another repository");

        // Only a merged PR of the ticket's own branch whose head is not the
        // tip is asked, and only on real commit ids.
        assert!(!merged_past(&p, "msmn/T-9-x", &head), "the head is the tip");
        assert!(!merged_past(&p, "msmn/T-1-y", &tip), "another ticket's branch");
        assert!(!merged_past(&p, "", &tip));
        assert!(!merged_past(&p, "msmn/T-9-x", "--output=/tmp/x"), "never an option");
        let mut open = p.clone();
        open.state = PrState::Open;
        assert!(!merged_past(&open, "msmn/T-9-x", &tip), "an open PR is T-780's");
        let mut side = p.clone();
        side.head_ref = "fix/a".into();
        assert!(!merged_past(&side, "msmn/T-9-x", &tip), "a side branch lands at its head");
        assert!(is_oid(&"0f".repeat(32)) && !is_oid("abc") && !is_oid(&"g".repeat(40)));
    }

    #[test]
    fn a_prs_commits_read_off_either_forge_and_an_error_page_is_none() {
        let gh = r#"[{"sha":"aaa","commit":{"message":"x"}},{"sha":"bbb"}]"#;
        assert_eq!(parse_pr_commits(gh), Some(vec!["aaa".to_string(), "bbb".to_string()]));
        let glab = r#"[{"id":"ccc","short_id":"ccc"}]"#;
        assert_eq!(parse_pr_commits(glab), Some(vec!["ccc".to_string()]));
        assert_eq!(parse_pr_commits("[]"), Some(Vec::new()));
        assert_eq!(parse_pr_commits(r#"{"message":"Not Found"}"#), None);
        assert_eq!(parse_pr_commits("<html>"), None);
    }

    #[test]
    fn the_transcript_detector_reads_a_create_and_its_result() {
        let mut pending = Vec::new();
        let call = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"opening"},
            {"type":"tool_use","id":"toolu_1","name":"Bash","input":{"command":"cd /x && gh pr create --fill"}}]}}"#;
        assert!(pr_create_line(call, &mut pending).is_empty());
        assert_eq!(pending, ["toolu_1"]);
        let view = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_2","name":"Bash",
            "input":{"command":"gh pr view 123 --json url"}}]}}"#;
        pr_create_line(view, &mut pending);
        assert_eq!(pending, ["toolu_1"], "a view is a mention");
        let other = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_2",
            "content":"https://github.com/o/r/pull/123"}]}}"#;
        assert!(pr_create_line(other, &mut pending).is_empty(), "a result of a view binds nothing");
        let result = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_1",
            "content":[{"type":"text","text":"Creating pull request for fix/x into main\n\nhttps://github.com/o/r/pull/42\n"}]}]}}"#;
        assert_eq!(pr_create_line(result, &mut pending), ["https://github.com/o/r/pull/42"]);
        assert!(pending.is_empty());
        // Codex's rollout.
        let fc = r#"{"type":"response_item","payload":{"type":"function_call","name":"shell","call_id":"c1",
            "arguments":"{\"command\":[\"bash\",\"-lc\",\"glab mr create --fill --yes\"]}"}}"#;
        pr_create_line(fc, &mut pending);
        assert_eq!(pending, ["c1"]);
        let fo = r#"{"type":"response_item","payload":{"type":"function_call_output","call_id":"c1",
            "output":"https://gitlab.example.com/g/p/-/merge_requests/9\n"}}"#;
        assert_eq!(
            pr_create_line(fo, &mut pending),
            ["https://gitlab.example.com/g/p/-/merge_requests/9"]
        );
        assert!(pr_create_line("not json", &mut pending).is_empty());
        assert!(is_pr_create("/usr/local/bin/gh pr create -t x"));
        // The PR a merge call merges (T-1278), and none for any other act.
        assert_eq!(pr_merge_number("gh pr merge 42 --squash"), Some(42));
        assert_eq!(pr_merge_number("gh pr merge -R o/r 42"), Some(42));
        assert_eq!(pr_merge_number("gh pr merge https://github.com/o/r/pull/7"), Some(7));
        assert_eq!(pr_merge_number("cd x && glab mr merge !9 --yes"), Some(9));
        assert_eq!(pr_merge_number("gh pr comment 41 -b hi && gh pr merge 42"), Some(42));
        assert_eq!(pr_merge_number("gh pr comment 41 -b merge"), None);
        assert_eq!(pr_merge_number("gh pr merge --squash"), None);
        assert!(!is_pr_create("gh pr list"));
        // T-895 review: the shell's words, never a quoted mention, and a
        // `create` that opens nothing.
        assert!(is_pr_create("cd /x && gh pr create --fill && gh pr view --help"));
        assert!(is_pr_create("glab mr create --fill --yes"));
        assert!(!is_pr_create("echo \"gh pr create\" >> notes.md"));
        assert!(!is_pr_create("git commit -m 'run gh pr create later'"));
        assert!(!is_pr_create("gh pr create --help"));
        assert!(!is_pr_create("gh pr create -h"));
        assert!(!is_pr_create("gh pr create --fill --dry-run"));
        assert!(!is_pr_create("ugh pr create"));
        for i in 0..20 {
            remember(&mut pending, &format!("id{i}"));
        }
        assert_eq!(
            pending.len(),
            PENDING_CAP,
            "a result that never comes does not grow the cursor"
        );
    }

    #[test]
    fn pr_urls_are_found_in_text_and_numbered() {
        let urls = pr_urls("done: <https://github.com/o/r/pull/42>, and https://gitlab.com/g/s/p/-/merge_requests/7. https://github.com/o/r/issues/3");
        assert_eq!(
            urls,
            ["https://github.com/o/r/pull/42", "https://gitlab.com/g/s/p/-/merge_requests/7"]
        );
        assert_eq!(pr_number_of("https://github.com/o/r/pull/42"), Some((Forge::GitHub, 42)));
        assert_eq!(
            pr_number_of("https://gitlab.com/g/s/p/-/merge_requests/7"),
            Some((Forge::GitLab, 7))
        );
        assert_eq!(pr_number_of("https://github.com/o/r/pull/x"), None);
        // A Codex result kept as a JSON string spells its newline (T-795).
        assert_eq!(
            pr_urls(r#"{"output":"https://github.com/o/r/pull/5\n","metadata":{}}"#),
            ["https://github.com/o/r/pull/5"]
        );
        assert!(same_url("https://a/b/pull/1/", "https://a/b/pull/1"));
        let r = repo_of_url("https://github.com/o/r/pull/42").unwrap();
        assert_eq!((r.host.as_str(), r.path.as_str()), ("github.com", "o/r"));
        let r = repo_of_url("https://gitlab.example.com/g/s/p/-/merge_requests/7").unwrap();
        assert_eq!((r.host.as_str(), r.path.as_str()), ("gitlab.example.com", "g/s/p"));
        assert_eq!(repo_of_url("https://github.com/o/r/issues/3"), None);
        assert_eq!(Forge::GitLab.name(), "GitLab");
    }

    #[test]
    fn deployments_read_by_environment_and_names_are_bounded() {
        let ds = parse_gh_deployments(
            r#"[{"id":7,"environment":"staging","sha":"m"},{"id":8,"environment":"production"}]"#,
        )
        .expect("a list");
        assert_eq!(parse_gh_deployments(r#"{"message":"Not Found"}"#), None, "no list (T-2052)");
        assert_eq!(
            ds,
            [
                (7, "staging".to_string(), "m".to_string()),
                (8, "production".to_string(), String::new())
            ]
        );
        assert_eq!(
            parse_gh_deployment_success(r#"[{"state":"success"},{"state":"pending"}]"#),
            Some(Some(0))
        );
        assert_eq!(
            parse_gh_deployment_success(
                r#"[{"state":"success","created_at":"2026-10-15T00:00:05Z"}]"#
            ),
            Some(Some(iso_ms(Some(&Value::from("2026-10-15T00:00:05Z")))))
        );
        assert_eq!(parse_gh_deployment_success(r#"[{"state":"in_progress"}]"#), Some(None));
        assert_eq!(
            parse_gh_deployment_success(
                r#"[{"state":"inactive","created_at":"2026-10-15T00:09:00Z"},
                    {"state":"success","created_at":"2026-10-15T00:00:05Z"},{"state":"in_progress"}]"#
            ),
            Some(Some(iso_ms(Some(&Value::from("2026-10-15T00:00:05Z"))))),
            "a deployment a newer one superseded was deployed, when it succeeded (T-800)"
        );
        assert_eq!(
            parse_gh_deployment_success(r#"[{"state":"inactive"},{"state":"failure"}]"#),
            Some(None),
            "inactive alone is no deployment"
        );
        assert_eq!(parse_gh_deployment_success("[]"), Some(None));
        for unread in [r#"{"message":"Server Error"}"#, "<html>", "", r#"[{"message":"x"}]"#] {
            assert_eq!(parse_gh_deployment_success(unread), None, "{unread} (T-2053)");
        }
        let long = "x".repeat(200);
        assert_eq!(job_word(&format!("  a\nb\t{long}")).len(), NAME_MAX_BYTES);
        assert_eq!(job_word("test\nlinux"), "test linux");
    }

    /// T-801, forge lab run 4: GitLab's environment read names what runs
    /// there by the deployment that finished last, a manual job created with
    /// an older pipeline included; every success it lists is seen; an error
    /// page is no read.
    #[test]
    fn an_environment_runs_the_deployment_that_finished_last() {
        let read = parse_gitlab_env(
            "production",
            r#"[{"sha":"ddc","status":"success","created_at":"2026-10-15T09:30:00Z",
                 "finished_at":"2026-10-15T09:31:00Z"},
                {"sha":"e1b","status":"success","created_at":"2026-10-15T09:00:00Z",
                 "finished_at":"2026-10-15T10:02:16Z"},
                {"sha":"4e1","status":"failed","finished_at":"2026-10-15T11:00:00Z"},
                {"deployable":{"commit":{"id":"8f5"}},"status":"success"}]"#,
        )
        .expect("a list");
        assert_eq!(read.env, "production");
        assert_eq!(read.latest, "e1b", "the manual job that ran last");
        assert_eq!(read.at_ms, iso_ms(Some(&Value::from("2026-10-15T10:02:16Z"))));
        assert_eq!(read.seen, ["ddc", "e1b", "8f5"], "a failed one is no deployment");
        let bare = parse_gitlab_env("staging", r#"[{"sha":"a"},{"sha":"b"}]"#).unwrap();
        assert_eq!((bare.latest.as_str(), bare.at_ms), ("a", 0), "no times: the first listed");
        assert_eq!(parse_gitlab_env("staging", "[]").unwrap().latest, "");
        assert_eq!(parse_gitlab_env("staging", r#"{"message":"404"}"#), None);
    }

    /// T-801: a merge commit is deployed where the environment's latest
    /// deployment is it or carries it; git's no drops it (a rollback), and
    /// where git cannot say, the PR's own deployment, seen now or held
    /// before, stands.
    #[test]
    fn a_merge_is_deployed_where_the_latest_deploy_is_it_or_carries_it() {
        let read = |env: &str, latest: &str, at: u64, seen: &[&str]| EnvRead {
            env: env.into(),
            latest: latest.into(),
            at_ms: at,
            seen: seen.iter().map(|s| s.to_string()).collect(),
            empty: false,
        };
        let none = |_: &str| -> Option<bool> { None };
        let yes = |_: &str| Some(true);
        let no = |_: &str| Some(false);
        let s = |v: &[&str]| v.iter().map(|e| e.to_string()).collect::<Vec<String>>();
        // Exact: the latest deployment is the merge commit, git or no git.
        let prod = [read("production", "m13", 5, &["m13"])];
        assert_eq!(deployed_after("m13", &[], &prod, none), ["production"]);
        // Ancestry: a later commit that carries it.
        let later = [read("production", "ddc", 5, &["ddc"])];
        assert_eq!(deployed_after("m13", &[], &later, yes), ["production"]);
        assert!(deployed_after("m13", &[], &later, no).is_empty(), "a deploy without it");
        // Not here: no ancestry, so only the exact match counts.
        assert!(deployed_after("m13", &[], &later, none).is_empty());
        let paged = [read("production", "ddc", 5, &["ddc", "m13"])];
        assert_eq!(deployed_after("m13", &[], &paged, none), ["production"], "seen deployed");
        assert_eq!(
            deployed_after("m13", &s(&["production"]), &later, none),
            ["production"],
            "held before, and git cannot say otherwise"
        );
        // Rollback: git says the latest no longer carries it.
        assert!(deployed_after("m13", &s(&["production"]), &later, no).is_empty());
        assert!(deployed_after("m13", &s(&["production"]), &paged, no).is_empty());
        // An environment with nothing deployed, or not read, keeps what was.
        let empty = [read("production", "", 0, &[])];
        assert_eq!(deployed_after("m13", &s(&["production"]), &empty, no), ["production"]);
        assert_eq!(deployed_after("m13", &s(&["staging"]), &later, yes), ["staging", "production"]);
        // Newly reached in the order the deployments happened; held ones
        // keep their place.
        let both = [read("staging", "a", 9, &["a"]), read("production", "b", 4, &["b"])];
        assert_eq!(deployed_after("m", &[], &both, yes), ["production", "staging"]);
        assert_eq!(deployed_after("m", &s(&["staging"]), &both, yes), ["staging", "production"]);
        assert!(deployed_after("", &[], &both, yes).is_empty(), "no merge commit, no deploy");
    }

    #[test]
    fn iso_stamps_read_as_unix_ms() {
        let v = |s: &str| Value::String(s.into());
        assert_eq!(iso_ms(Some(&v("1970-01-01T00:00:00Z"))), 0);
        assert_eq!(iso_ms(Some(&v("2026-10-13T05:56:17Z"))), 1_791_870_977_000);
        assert_eq!(iso_ms(Some(&v("2026-10-13T07:56:17+02:00"))), 1_791_870_977_000);
        assert_eq!(iso_ms(Some(&v("2026-10-13T05:56:17.123Z"))), 1_791_870_977_000);
        assert_eq!(iso_ms(Some(&v("nope"))), 0);
        assert_eq!(iso_ms(None), 0);
        assert_eq!(Pipeline::from_words("failed", "t"), Pipeline::Failed("t".into()));
        assert_eq!(Pipeline::from_words("later", ""), Pipeline::Unknown);
        assert_eq!(PrState::from_word("open"), Some(PrState::Open));
        assert_eq!(Review::from_word("approved"), Review::Approved);
        assert_eq!(Forge::from_word("gitlab"), Some(Forge::GitLab));
    }

    /// The entry rule (T-750): a bound PR is judged by its pipeline and
    /// unknown is never green; with none bound, a PR opened here waits for
    /// the forge and a ticket that opened none has nothing to pass.
    #[test]
    fn entry_needs_a_passed_pipeline_only_where_a_pr_is_or_was_opened() {
        let with = |pipeline: Pipeline| {
            let mut p = pr("o/r", 1, PrState::Open, "aa", 1);
            p.pipeline = pipeline;
            vec![p]
        };
        // Bound: today's judgement, whatever the transcript says.
        let failed = with(Pipeline::Failed("test".into()));
        assert_eq!(
            entry_refusal(Some(&failed), Some(false)).as_deref(),
            Some("pipeline failed: test")
        );
        assert_eq!(entry_refusal(Some(&with(Pipeline::Passed)), Some(true)), None);
        assert_eq!(
            entry_refusal(Some(&with(Pipeline::Running("build".into()))), None).as_deref(),
            Some("pipeline running")
        );
        // Bound and the forge unreachable: its reading is unknown, and a
        // ticket that opened nothing here is refused all the same.
        let mut merged = pr("o/r", 1, PrState::Merged, "aa", 1);
        merged.pipeline = Pipeline::Unknown;
        assert_eq!(
            entry_refusal(Some(&[merged]), Some(false)).as_deref(),
            Some("pipeline not read")
        );
        let open = with(Pipeline::Unknown);
        assert_eq!(
            entry_refusal(Some(&open), Some(false)).as_deref(),
            Some("pipeline not read"),
            "an open PR unread is never green"
        );
        // Nor beside one that passed (T-795): the fold does not drop it.
        let mut two = with(Pipeline::Passed);
        let mut web = pr("o/web", 1, PrState::Open, "bb", 1);
        web.pipeline = Pipeline::Unknown;
        two.push(web);
        assert_eq!(pipeline_of(&two), Pipeline::Unknown);
        assert_eq!(entry_refusal(Some(&two), Some(false)).as_deref(), Some("pipeline not read"));
        two[0].pipeline = Pipeline::Failed("test".into());
        assert_eq!(
            pipeline_of(&two),
            Pipeline::Failed("test".into()),
            "a failure still says itself"
        );
        // Unbound, a URL opened here: the forge has not read it yet.
        assert_eq!(entry_refusal(None, Some(true)).as_deref(), Some("pipeline not read"));
        assert_eq!(entry_refusal(Some(&[]), Some(true)).as_deref(), Some("pipeline not read"));
        // Unbound and the transcript unreadable: unknown, never green.
        assert_eq!(entry_refusal(None, None).as_deref(), Some("pipeline not read"));
        // Unbound and nothing opened here: nothing to pass.
        assert_eq!(entry_refusal(None, Some(false)), None);
        assert_eq!(entry_refusal(Some(&[]), Some(false)), None);
        // T-797: a closed PR alone is none bound. Nothing unread, it enters;
        // a URL a read still owes holds it, as with no PR at all.
        let closed = ticket_set(vec![pr("o/r", 1, PrState::Closed, "aa", 1)]);
        assert_eq!(entry_refusal(Some(&closed), Some(false)), None);
        assert_eq!(entry_refusal(Some(&closed), Some(true)).as_deref(), Some("pipeline not read"));
        // Beside an open one, the open one is judged.
        let mut both = with(Pipeline::Running(String::new()));
        both.extend(closed);
        assert_eq!(entry_refusal(Some(&both), Some(false)).as_deref(), Some("pipeline running"));
    }

    /// T-797: a URL names its PR by the same URL, or by its number and the
    /// repository's path in any case; another number, another repository or
    /// a URL that names no PR does not.
    #[test]
    fn a_printed_url_names_its_pr_by_number_and_path() {
        let gh = "https://github.com/Example/Forge/pull/42";
        assert!(url_names(gh, "example/forge", 42));
        assert!(url_names(gh, "Example/Forge", 42));
        assert!(!url_names(gh, "example/forge", 43));
        assert!(!url_names(gh, "example/other", 42));
        let gl = "https://gitlab.com/g/sub/p/-/merge_requests/3";
        assert!(url_names(gl, "g/sub/p", 3));
        assert!(!url_names("https://github.com/example/forge/issues/42", "example/forge", 42));
    }

    /// T-780: MR !5 passed at `a`, the worker pushed `b`, and the forge has
    /// not read it: the pass is the commit before's, so the head is unread.
    /// At the tip it is read; another branch's PR, a repository with no leg
    /// and a branch git no longer has are not judged.
    #[test]
    fn a_pr_whose_head_is_not_the_tip_is_unread() {
        let mut p = pr("g/r", 5, PrState::Open, "a", 1);
        p.head_ref = "msmn/T-9-x".into();
        p.pipeline = Pipeline::Passed;
        let tips = |t: &str| vec![("g/r".to_string(), t.to_string())];
        assert!(head_unread(std::slice::from_ref(&p), "msmn/T-9-x", &tips("b")));
        assert!(!head_unread(std::slice::from_ref(&p), "msmn/T-9-x", &tips("a")));
        assert!(!head_unread(std::slice::from_ref(&p), "msmn/T-9-x", &tips("")));
        assert!(!head_unread(std::slice::from_ref(&p), "msmn/T-9-x", &[]));
        assert!(!head_unread(std::slice::from_ref(&p), "msmn/T-1-y", &tips("b")));
        let mut merged = p.clone();
        merged.state = PrState::Merged;
        assert!(
            !head_unread(&[merged], "msmn/T-9-x", &tips("b")),
            "a merged PR's is not the gate's"
        );
    }

    /// T-774: a branch merged by its first MR, then a second MR opened from
    /// another branch on the same ticket. The open one holds the merge
    /// whichever repository or branch it is on, and says so in the merge
    /// refusal's words.
    #[test]
    fn an_open_pr_on_a_merged_ticket_holds_the_merge() {
        let gl = |mut p: Pr, head_ref: &str| {
            p.forge = Forge::GitLab;
            p.head_ref = head_ref.into();
            p
        };
        let first = gl(pr("g/app", 1, PrState::Merged, "tip1", 10), "msmn/A1-x");
        let second = gl(pr("g/app", 2, PrState::Open, "tip2", 20), "fix/greeting");
        let set = ticket_set(vec![first.clone(), second.clone()]);
        let held = holding(&set).expect("the open MR holds");
        assert_eq!(held.number, 2);
        assert_eq!(open_refusal(held), "MR !2 open — merge it on GitLab");

        // On another repository: the branch's own repo reads merged at its
        // tip, and the ticket is held all the same.
        let other = gl(pr("g/api", 3, PrState::Draft, "tip3", 30), "fix/api");
        let set = ticket_set(vec![first.clone(), other]);
        assert!(merged_at(&set, &["g/app".into()], "tip1").is_some());
        assert_eq!(holding(&set).map(|p| p.number), Some(3), "a draft is open");

        // Merged, the follow-up holds nothing.
        let mut merged = second;
        merged.state = PrState::Merged;
        let landed = ticket_set(vec![first, merged]);
        assert_eq!(holding(&landed), None);

        // T-778: nothing open, the merge is still the forge's.
        assert_eq!(
            merge_refusal(&landed).as_deref(),
            Some("its pull requests carry the merge — merge on GitLab")
        );
        assert_eq!(merge_refusal(&set).as_deref(), Some("MR !3 open — merge it on GitLab"));
        assert_eq!(merge_refusal(&[]), None, "no PR: the board's merge");
        // T-810: no PR on a board that merges through them asks for one.
        assert_eq!(
            open_one_refusal(Some(Forge::GitLab)),
            "this board merges through pull requests — open an MR from its branch and merge it on \
             GitLab"
        );
        assert!(open_one_refusal(None).ends_with("merge it on GitHub or GitLab"));
        assert_eq!(merge_why(&[]), None);
        assert_eq!(merge_why(&landed), Some("its work goes through pull requests"));

        // T-797: closed unmerged, every one, the newest is named and its
        // reopening is the road back; one merged beside it is the forge's
        // merge as before.
        let closed = |n: u64, at: u64| gl(pr("g/app", n, PrState::Closed, "tip", at), "fix/x");
        let abandoned = ticket_set(vec![closed(4, 40), closed(5, 50)]);
        assert_eq!(
            merge_refusal(&abandoned).as_deref(),
            Some("MR !5 closed unmerged — reopen it on GitLab")
        );
        assert_eq!(
            merge_why(&abandoned),
            Some("its pull requests were closed unmerged on the forge")
        );
        let mut both = landed.clone();
        both.push(closed(6, 60));
        let both = ticket_set(both);
        assert_eq!(
            merge_refusal(&both).as_deref(),
            Some("its pull requests carry the merge — merge on GitLab")
        );
        assert_eq!(merge_why(&both), Some("its work goes through pull requests"));
    }

    /// T-2055, both columns of the reader matrix: a PR the person set aside
    /// holds no merge and no pipeline gate, and is read as ever by what asks
    /// whether its work landed or whose the merge is.
    #[test]
    fn a_pr_set_aside_holds_nothing_and_stays_a_fact() {
        let head = "a".repeat(40);
        let here = ["o/r".to_string()];
        let with = |state: PrState, pipeline: Pipeline, aside: bool| Pr {
            pipeline,
            aside,
            head_ref: "msmn/T-9-x".into(),
            ..pr("o/r", 42, state, &head, 1)
        };
        let red = || Pipeline::Failed("t".into());
        let tips = [("o/r".to_string(), "b".repeat(40))];
        for aside in [false, true] {
            let open = [with(PrState::Open, red(), aside)];
            assert_eq!(holding(&open).is_none(), aside);
            assert_eq!(pipelined(&open), !aside);
            assert_eq!(entry_refusal(Some(&open), Some(false)).is_none(), aside);
            assert_eq!(head_unread(&open, "msmn/T-9-x", &tips), !aside);
            assert_eq!(counted_set(&open).is_empty(), aside);
            // Whose the merge is does not change, nor what the board says it
            // lands none of.
            assert_eq!(merge_why(&open), Some("its work goes through pull requests"));
            let word = if aside { "set aside" } else { "open" };
            let said = format!("PR #42 {word} — merge it on GitHub");
            assert_eq!(merge_refusal(&open), Some(said));

            let merged = [with(PrState::Merged, Pipeline::Passed, aside)];
            assert!(merged_at(&merged, &here, &head).is_some(), "a merge stays a fact");
            assert!(merge_refusal(&merged).unwrap().contains("carry the merge"));
            let closed = [with(PrState::Closed, Pipeline::None, aside)];
            assert!(closed_at(&closed, &here, &head).is_some());
            assert!(merge_refusal(&closed).unwrap().contains("closed unmerged"));
            assert!(merge_why(&closed).unwrap().contains("closed unmerged"));
        }
        // Beside one that counts, the gate reads that one alone.
        let mut set =
            [with(PrState::Open, red(), true), with(PrState::Open, Pipeline::Passed, false)];
        set[1].number = 43;
        assert_eq!(entry_refusal(Some(&set), Some(false)), None);
        assert_eq!(holding(&set).map(|p| p.number), Some(43));
        // The mark is the ticket's, by address, and goes with it.
        mark_aside(&mut set, &["https://github.com/o/r/pull/7/".into()]);
        assert!(set.iter().all(|p| !p.aside));
        mark_aside(&mut set, &["https://github.com/o/r/pull/42/".into()]);
        assert!(set.iter().all(|p| p.aside), "both name 42's address here");
        set[0].url.clear();
        mark_aside(&mut set, &[String::new()]);
        assert!(!set[0].aside, "no address names nothing");
    }

    /// T-2055: one PR's address in any spelling its forge routes, and no
    /// other PR's.
    #[test]
    fn one_address_however_the_forge_spells_it() {
        let gl = "https://gitlab.com/Group/Sub/web/-/merge_requests/2";
        for same in [
            "https://gitlab.com/group/sub/Web/-/merge_requests/2",
            "https://GitLab.com/Group/Sub/web/-/merge_requests/2/",
            " https://gitlab.com/group/sub/web/-/merge_requests/2.diff",
        ] {
            assert!(same_address(gl, same) && same_address(same, gl), "{same}");
        }
        for other in [
            "https://gitlab.com/Group/Sub/web/-/merge_requests/20",
            "https://gitlab.com/Group/web/-/merge_requests/2",
            "https://gitlab.example.com/Group/Sub/web/-/merge_requests/2",
            "https://gitlab.com/Group/Sub/web/pull/2",
            "",
        ] {
            assert!(!same_address(gl, other), "{other}");
        }
        // No PR's address is held to its letters.
        assert!(same_address("note/A/", "note/A") && !same_address("note/A", "note/a"));
    }

    /// T-2055: each repository's newest merge, and beside one set aside the
    /// newest that counts; with none aside, the newest alone.
    #[test]
    fn the_current_merges_are_the_newest_and_the_newest_that_counts() {
        let merged = |repo: &str, number: u64| pr(repo, number, PrState::Merged, "h", number);
        let mut set = [merged("o/a", 3), merged("o/a", 2), merged("o/a", 1), merged("o/b", 9)];
        let current =
            |set: &[Pr]| current_merges(set).iter().map(|p| p.number).collect::<Vec<u64>>();
        assert_eq!(current(&set), [3, 9]);
        set[0].aside = true;
        assert_eq!(current(&set), [3, 9, 2]);
        set[1].aside = true;
        assert_eq!(current(&set), [3, 9, 1]);
        set[3].aside = true;
        assert_eq!(current(&set), [3, 9, 1], "a repository with none that counts keeps its newest");
        // The gate judges the ticket's own: a pass reads its newest there.
        let mut set = [merged("o/a", 2), merged("o/a", 1)];
        set[0].reviewed = true;
        assert_eq!(current(&set), [2]);
        assert_eq!(read_merges(&set).iter().map(|p| p.number).collect::<Vec<u64>>(), [2, 1]);
    }
}
