//! Ticket worktrees (M4, doc 12 subset): provisioning stages 0/1/1b/2/5, the
//! ownership marker, locking + crash-safe sweep, the merge story, the teardown
//! transaction, and the duplicate-branch scan.
//!
//! Every git call is an argv array — never a shell string (a ticket titled
//! `fix; rm -rf ~` is command injection otherwise). Read-path calls carry
//! `--no-optional-locks`. mesimon never writes the shared `.git/config`
//! (12 §12.2.3) and never registers Claude Code's WorktreeCreate hook.

use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use mesimon_core::command::Notice;
use mesimon_core::workspace::{InitRun, INIT_SCRIPT};
use serde::{Deserialize, Serialize};

use crate::paths::Paths;

pub mod duplicate;
mod recut;
pub use recut::Recut;

/// Local-only binding record (12 §12.10.1: path/status/oids never travel with
/// the ticket). Persisted as `worktrees.json` in the state dir.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Binding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recut: Option<Recut>,
    pub path: PathBuf,
    pub branch: String,
    pub base_oid: String,
    pub branch_oid: String,
    pub status: BindingStatus,
    /// A `git worktree lock` we hold while sessions live in the tree.
    #[serde(default)]
    pub locked: bool,
    /// The legs of a WORKSPACE binding (T-368): one entry per repository the
    /// ticket's branch lives in, the root (meta) leg named `""` first when
    /// the root is a repository. Empty is a single-repo binding — today's
    /// shape, its story told by the top-level fields — and is left off the
    /// wire, so a single-repo `worktrees.json` reads as it always did.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repos: Vec<RepoBinding>,
    /// How the init script's last run ended (T-614), when this provisioning
    /// ran one: the worst leg's on a workspace. Cleared by the next
    /// provisioning, which makes a new binding; an older build's file has
    /// none and reads as no run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub init: Option<InitRun>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<mesimon_core::command::ProjectSetup>,
}

/// One leg of a workspace binding as persisted: which nested repo, and the
/// branch its checkout was on when the leg was cut — that leg's base.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoBinding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recut: Option<Recut>,
    /// `""` is the root repository; otherwise the census name (`api`).
    pub name: String,
    pub base: String,
    /// The repository default target, kept apart from the branch this ticket
    /// was cut from so a later settings change can resolve the new target.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub default_base: String,
    pub base_oid: String,
    pub branch_oid: String,
}

/// A leg resolved against the checkout: where git runs (`repo`) and where
/// the ticket's tree for that repo is (`path`). A single-repo binding is
/// exactly one root leg, so every consumer iterates legs and never asks
/// whether a binding is a workspace one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Leg {
    pub recut: Option<Recut>,
    /// `""` is the root.
    pub name: String,
    pub repo: PathBuf,
    pub path: PathBuf,
    pub base: String,
    pub base_oid: String,
    pub branch_oid: String,
}

impl Binding {
    /// A single-repo binding with nothing provisioned beyond its fields: not
    /// locked, no legs, no init run.
    pub fn new(
        path: PathBuf,
        branch: String,
        base_oid: String,
        branch_oid: String,
        status: BindingStatus,
    ) -> Binding {
        Binding {
            path,
            branch,
            base_oid,
            branch_oid,
            status,
            locked: false,
            repos: Vec::new(),
            recut: None,
            setup: None,
            init: None,
        }
    }

    pub fn is_workspace(&self) -> bool {
        !self.repos.is_empty()
    }

    /// Whether a root leg exists: a single-repo binding always has one; a
    /// workspace binding on a FOLDER root (no repository there) has none,
    /// and its container is a plain directory.
    pub fn has_root_leg(&self) -> bool {
        !self.is_workspace() || self.repos.iter().any(|r| r.name.is_empty())
    }

    /// Root leg first, then the children in `repos` order. A single-repo
    /// binding's base is not on the binding — it is the daemon's
    /// `base_branch`, re-resolved after every fetch — so the caller passes it.
    pub fn legs(&self, repo_root: &Path, single_base: &str) -> Vec<Leg> {
        self.legs_with_target(repo_root, single_base, None)
    }

    /// As `legs`, applying a board-selected named target to every workspace
    /// leg while keeping each leg's recorded default when the board uses the
    /// repository-default workflow.
    pub fn legs_with_target(
        &self,
        repo_root: &Path,
        single_base: &str,
        selected_target: Option<&str>,
    ) -> Vec<Leg> {
        if !self.is_workspace() {
            return vec![Leg {
                recut: self.recut.clone(),
                name: String::new(),
                repo: repo_root.to_path_buf(),
                path: self.path.clone(),
                base: single_base.to_string(),
                base_oid: self.base_oid.clone(),
                branch_oid: self.branch_oid.clone(),
            }];
        }
        self.repos
            .iter()
            .map(|r| Leg {
                recut: r.recut.clone(),
                name: r.name.clone(),
                repo: if r.name.is_empty() {
                    repo_root.to_path_buf()
                } else {
                    repo_root.join(&r.name)
                },
                path: if r.name.is_empty() { self.path.clone() } else { self.path.join(&r.name) },
                base: selected_target
                    .unwrap_or(if r.default_base.is_empty() { &r.base } else { &r.default_base })
                    .to_string(),
                base_oid: r.base_oid.clone(),
                branch_oid: r.branch_oid.clone(),
            })
            .collect()
    }
}

/// A leg's word on the ticket page and in a detail: `root` for the root
/// leg, else its name.
pub fn leg_word(name: &str) -> &str {
    if name.is_empty() {
        "root"
    } else {
        name
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum BindingStatus {
    /// Waiting for a provisioning slot ("waiting to provision", never a spinner).
    Queued,
    Provisioning,
    Attached,
    /// Directory removed, branch kept — diffs still render from the object store.
    Evicted,
    /// Fail closed (D26); `stage` names what failed, in mesimon's words.
    Error {
        stage: String,
        message: String,
    },
}

pub type Bindings = HashMap<ulid::Ulid, Binding>;

/// On-disk schema stamp for `worktrees.json` (16 §6.2). Its own counter: a
/// bindings change must not force a sessions or ticket migration.
///
/// 2 (T-368): a binding may carry `repos`, the legs of a workspace worktree.
/// A schema-1 file reads through the default (no legs); a build that reads 1
/// bars its writes on a 2, because dropping the list would forget which
/// repositories hold the branch.
pub const BINDINGS_SCHEMA: u32 = 2;

/// `worktrees.json`. The legacy shape is a bare ULID-keyed map, which is why
/// `load_or_recover` probes for the `schema_version` key instead of reaching
/// for `#[serde(untagged)]`.
#[derive(Serialize, Deserialize)]
pub struct BindingsFile {
    pub schema_version: u32,
    pub bindings: Bindings,
}

pub fn bindings_file(paths: &Paths) -> PathBuf {
    paths.state_dir.join("worktrees.json")
}

/// Both on-disk shapes, from one parser: the versioned wrapper this build
/// writes, and the bare ULID-keyed map every existing user still has.
/// Shape-probed rather than `#[serde(untagged)]`, which would erase the line
/// and column that make a parse failure actionable. `"schema_version"` is 14
/// characters and can never be a 26-character ULID key, so this is exact.
///
/// `Err(Some(v))` is a file from a NEWER mesimon: valid bytes this build must
/// refuse rather than guess at. `Err(None)` is genuinely unparseable.
fn parse_bindings(text: &str) -> std::result::Result<Bindings, (Option<u32>, String)> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| (None, e.to_string()))?;
    if v.get("schema_version").is_none() {
        return serde_json::from_value::<Bindings>(v).map_err(|e| (None, e.to_string()));
    }
    let found = v.get("schema_version").and_then(|s| s.as_u64()).unwrap_or(1) as u32;
    if found > BINDINGS_SCHEMA {
        return Err((Some(found), format!("schema {found}")));
    }
    serde_json::from_value::<BindingsFile>(v)
        .map(|bf| bf.bindings)
        .map_err(|e| (None, e.to_string()))
}

/// Read-only load, safe to call off the writer thread (`serve_diff` does).
/// Never quarantines: only the writer thread renames, so the two can never
/// race on the same path.
pub fn load_bindings(paths: &Paths) -> Result<Bindings> {
    let f = bindings_file(paths);
    if !f.is_file() {
        return Ok(Bindings::new());
    }
    let text = std::fs::read_to_string(&f)?;
    parse_bindings(&text).map_err(|(_, detail)| anyhow::anyhow!("parse {}: {detail}", f.display()))
}

pub fn save_bindings(paths: &Paths, b: &Bindings) -> Result<()> {
    // One durability implementation for every file mesimon authors — this
    // used to be a second, fsync-less copy of store::write_atomic.
    crate::store::write_atomic(&bindings_file(paths), &bindings_text(b)?, crate::store::PRIVATE)
}

/// What [`save_bindings`] writes.
pub(crate) fn bindings_text(b: &Bindings) -> Result<String> {
    let bf = BindingsFile { schema_version: BINDINGS_SCHEMA, bindings: b.clone() };
    Ok(serde_json::to_string_pretty(&bf)?)
}

/// Rebuild bindings from what git and our own ownership markers still know.
///
/// `git worktree list` gives path + branch; the marker inside each admin dir
/// gives the ticket ULID (it is written at provision time and dies with
/// `worktree remove`). Only rows whose marker names a ticket are adopted — a
/// worktree that is not ours is never claimed (D26, fail closed).
///
/// This exists because losing `worktrees.json` used to orphan every worktree
/// and `msmn/*` branch with nothing to reconstruct from.
///
/// A workspace binding (T-368) is found through its children: every census
/// repo's `worktree list` is read for `msmn/` rows under `worktrees_root`
/// whose marker names a ticket, and those legs are grouped under the ticket
/// with the container as the parent of the leg's path. A root row the meta
/// scan found for the same ticket becomes the root leg.
pub fn rebuild_from_disk(repo: &Path, worktrees_root: &Path) -> Bindings {
    let mut out = Bindings::new();
    let rows = list_worktrees(repo).unwrap_or_default();
    let base = default_branch(repo).unwrap_or_else(|_| "main".into());
    for row in rows {
        let Some(branch) = row.branch.clone() else { continue }; // detached: not ours
        if !branch.starts_with(mesimon_core::workspace::BRANCH_NS) {
            continue;
        }
        let Some(ticket) = marker_ticket(&row.path) else { continue };
        let branch_oid = branch_tip(repo, &branch);
        // The merge base is what the diff viewer wants (BASE...BRANCH), and
        // it is recoverable exactly — unlike the original base_oid, which
        // only the lost file knew.
        let base_oid = git_read(repo, &["merge-base", &base, &branch])
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| branch_oid.clone());
        let status =
            if row.path.is_dir() { BindingStatus::Attached } else { BindingStatus::Evicted };
        out.insert(
            ticket,
            Binding {
                path: row.path.canonicalize().unwrap_or(row.path),
                branch,
                base_oid,
                branch_oid,
                status,
                locked: row.locked_reason.is_some(),
                repos: Vec::new(),
                recut: None,
                setup: None,
                init: None,
            },
        );
    }
    // The children of a workspace: a leg is a row on our namespace, under
    // the worktrees root, carrying our marker.
    let wt_root = worktrees_root.canonicalize().unwrap_or_else(|_| worktrees_root.to_path_buf());
    let root_found: Vec<ulid::Ulid> = out.keys().copied().collect();
    for name in crate::gitstatus::census(repo) {
        let child = repo.join(&name);
        let Ok(rows) = list_worktrees(&child) else { continue };
        let child_base = checked_out(&child)
            .map(|(b, _)| b)
            .or_else(|_| default_branch(&child))
            .unwrap_or_else(|_| "main".into());
        for row in rows {
            let Some(branch) = row.branch.clone() else { continue };
            if !branch.starts_with(mesimon_core::workspace::BRANCH_NS) {
                continue;
            }
            let path = row.path.canonicalize().unwrap_or(row.path.clone());
            if !path.starts_with(&wt_root) {
                continue;
            }
            let Some(ticket) = marker_ticket(&path) else { continue };
            let Some(container) = path.parent().map(Path::to_path_buf) else { continue };
            let branch_oid = branch_tip(&child, &branch);
            let base_oid = git_read(&child, &["merge-base", &child_base, &branch])
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|_| branch_oid.clone());
            let b = out.entry(ticket).or_insert_with(|| Binding {
                path: container,
                branch: branch.clone(),
                base_oid: String::new(),
                branch_oid: String::new(),
                status: BindingStatus::Attached,
                locked: row.locked_reason.is_some(),
                repos: Vec::new(),
                recut: None,
                setup: None,
                init: None,
            });
            if b.repos.is_empty() && root_found.contains(&ticket) {
                // The meta's own row: the root leg, from what the scan above
                // recovered, judged against the branch the meta stands on.
                let root_base = checked_out(repo).map(|(b, _)| b).unwrap_or_else(|_| base.clone());
                b.repos.push(RepoBinding {
                    recut: None,
                    name: String::new(),
                    base: root_base,
                    default_base: base.clone(),
                    base_oid: b.base_oid.clone(),
                    branch_oid: b.branch_oid.clone(),
                });
            }
            b.repos.push(RepoBinding {
                recut: None,
                name: name.clone(),
                base: child_base.clone(),
                default_base: default_branch(&child).unwrap_or_else(|_| child_base.clone()),
                base_oid,
                branch_oid,
            });
        }
    }
    for b in out.values_mut().filter(|b| b.is_workspace()) {
        let all_present = b.legs(repo, "").iter().all(|l| l.path.is_dir());
        b.status = if all_present { BindingStatus::Attached } else { BindingStatus::Evicted };
    }
    out
}

/// Every leg's directory is on disk and carries our marker — the test a
/// recovered or interrupted binding must pass before anything trusts it. A
/// folder container (no root leg) has no marker of its own; its directory
/// is enough.
pub fn verify_on_disk(ticket: ulid::Ulid, b: &Binding, repo_root: &Path) -> bool {
    b.path.is_dir()
        && b.legs(repo_root, "")
            .iter()
            .all(|leg| leg.path.is_dir() && marker_ticket(&leg.path) == Some(ticket))
}

/// Startup loader for `worktrees.json`: parse, and on failure quarantine and
/// rebuild from disk. Returns the bindings, any notices, and whether writes
/// are barred — barred means a file we could not read is still on disk (or a
/// rebuild we could not verify), so overwriting it would destroy the only
/// record of real worktrees and branches.
///
/// Never called off the writer thread: `serve_diff` keeps using the pure
/// `load_bindings`, so two threads can never race on the rename.
pub fn load_or_recover(paths: &Paths) -> (Bindings, Vec<Notice>, bool) {
    let f = bindings_file(paths);
    let mut notices = Vec::new();
    if !f.is_file() {
        return (Bindings::new(), notices, false);
    }
    let text = match std::fs::read_to_string(&f) {
        Ok(t) => t,
        Err(e) => {
            notices.push(
                Notice::new("worktrees_barred", "worktree bindings could not be opened")
                    .with_path(f.display())
                    .with_detail(e.to_string()),
            );
            return (rebuild_from_disk(&paths.repo_root, &paths.worktrees_root()), notices, true);
        }
    };

    let fault = match parse_bindings(&text) {
        Ok(b) => return (b, notices, false),
        Err((Some(found), _)) => {
            // Valid bytes from a newer mesimon: leave them exactly where they
            // are and pause worktree work, or the next save downgrades them.
            notices.push(
                Notice::new(
                    "future_version",
                    format!(
                        "worktree bindings were written by a newer mesimon \
                         (schema {found}, this build reads {BINDINGS_SCHEMA}) — \
                         worktree actions are paused"
                    ),
                )
                .with_path(f.display()),
            );
            return (rebuild_from_disk(&paths.repo_root, &paths.worktrees_root()), notices, true);
        }
        Err((None, detail)) => detail,
    };

    let moved = crate::store::quarantine(&f);
    let rebuilt = rebuild_from_disk(&paths.repo_root, &paths.worktrees_root());
    // Unbar only when every rebuilt binding verifies against disk: the
    // directory is there and its marker still names the same ticket. Anything
    // less and we keep the bar, so nothing is torn down on a guess.
    let verified =
        moved.is_some() && rebuilt.iter().all(|(id, b)| verify_on_disk(*id, b, &paths.repo_root));
    notices.push(
        Notice::new(
            "worktrees_barred",
            format!(
                "worktree bindings could not be read — {} recovered from git{}",
                rebuilt.len(),
                if verified { "" } else { "; worktree actions are paused" }
            ),
        )
        .with_path(f.display())
        .with_detail(fault),
    );
    (rebuilt, notices, !verified)
}

/// `~/.local/state/mesimon/<proj16>/worktrees/` — created once, 0700, spotlight
/// and Time Machine excluded (best effort).
pub fn ensure_root(paths: &Paths) -> Result<PathBuf> {
    let root = paths.worktrees_root();
    if !root.is_dir() {
        std::fs::create_dir_all(&root)?;
        let perm = std::os::unix::fs::PermissionsExt::from_mode(0o700);
        std::fs::set_permissions(&root, perm)?;
        let _ = std::fs::write(root.join(".metadata_never_index"), "");
        // Time Machine exclusion, detached: tmutil can stall for 10+ s (TCC),
        // and ensure_root runs on the daemon's writer thread.
        // A test's root is a temp directory, and its own spawn could hang.
        #[cfg(all(target_os = "macos", not(test)))]
        {
            let r = root.clone();
            std::thread::spawn(move || {
                let _ = Command::new("tmutil").args(["addexclusion"]).arg(&r).output();
            });
        }
    }
    Ok(root)
}

#[derive(Debug)]
pub(crate) struct GitFailure {
    verb: String,
    pub(crate) stderr: String,
    directory: PathBuf,
}

impl std::fmt::Display for GitFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "git {} failed: {}", self.verb, self.stderr)
    }
}

impl std::error::Error for GitFailure {}

/// Run git with argv, capture stdout; non-zero exit becomes an error carrying
/// stderr (callers rewrap into mesimon-voiced messages before the UI).
fn git(repo: &Path, args: &[&str]) -> Result<String> {
    git_holding(repo, args, None)
}

/// `git` with `held` as its input: a lock on that file lives as long as this
/// git does, past the daemon that started it, and no hook of its inherits it.
fn git_holding(repo: &Path, args: &[&str], held: Option<&std::fs::File>) -> Result<String> {
    let mut cmd = crate::git::git(repo);
    if let Some(file) = held {
        cmd.stdin(file.try_clone().context("hand git the merge's record")?);
    }
    if matches!(args.first(), Some(&"merge" | &"push")) {
        // Git communicates a failed write's errno only through stderr.
        cmd.env("LC_ALL", "C");
    }
    let out = cmd.args(args).output().context("run git")?;
    if !out.status.success() {
        // Named by its verb, never by a leading flag (`--no-optional-locks`).
        return Err(GitFailure {
            verb: args.iter().copied().find(|a| !a.starts_with('-')).unwrap_or("").to_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_owned(),
            directory: repo.to_owned(),
        }
        .into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub(crate) fn git_read(repo: &Path, args: &[&str]) -> Result<String> {
    let mut v = vec!["--no-optional-locks"];
    v.extend_from_slice(args);
    git(repo, &v)
}

pub fn have_git() -> bool {
    Command::new("git").arg("--version").output().map(|o| o.status.success()).unwrap_or(false)
}

/// The remote's HEAD → {main, master, trunk} → current HEAD name.
///
/// The remote asked is the one the checkout's branch tracks
/// (`branch.<b>.remote`), then `origin`, then the only remote there is. It
/// was a literal `origin/HEAD` (T-225): the author's v2 repos name their one
/// remote `gitlab`, so the first rung never fired there and a stale `main`
/// on the second beat the real deploy branch the remote's HEAD names.
pub fn default_branch(repo: &Path) -> Result<String> {
    let head = git_read(repo, &["rev-parse", "--abbrev-ref", "HEAD"])
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let mut remotes: Vec<String> = Vec::new();
    let mut consider = |r: String| {
        if !r.is_empty() && !remotes.contains(&r) {
            remotes.push(r);
        }
    };
    if let Some(r) = crate::gitstatus::remote_of(repo, &head) {
        consider(r);
    }
    consider("origin".into());
    if let Ok(list) = git_read(repo, &["remote"]) {
        let all: Vec<&str> = list.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        if let [only] = all[..] {
            consider(only.to_string());
        }
    }
    for remote in &remotes {
        let refname = format!("refs/remotes/{remote}/HEAD");
        if let Ok(s) = git_read(repo, &["symbolic-ref", "--short", &refname]) {
            if let Some(b) = s.trim().strip_prefix(&format!("{remote}/")) {
                return Ok(b.to_string());
            }
        }
    }
    for cand in ["main", "master", "trunk"] {
        let refname = format!("refs/heads/{cand}");
        if git_read(repo, &["rev-parse", "--verify", "--quiet", &refname]).is_ok() {
            return Ok(cand.to_string());
        }
    }
    // The branch HEAD names, born or not (T-777): `rev-parse` refuses an
    // unborn HEAD in raw git words, where `symbolic-ref` names the branch
    // and the precheck can say it has no commits yet.
    if let Ok(s) = git_read(repo, &["symbolic-ref", "--quiet", "--short", "HEAD"]) {
        return Ok(s.trim().to_string());
    }
    Ok(git_read(repo, &["rev-parse", "--abbrev-ref", "HEAD"])?.trim().to_string())
}

/// Whether a ticket's worktree can be cut in a board's folder (T-2134).
/// Setup reads it to know whether to offer pull requests, and the daemon at
/// each start: where none can be cut, the agent runs on the shared checkout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Folder {
    /// A repository with commits, or a folder that holds repositories
    /// (T-368): a ticket can have a worktree.
    Worktrees,
    /// No repository here, and none in the folders under it.
    NoRepo,
    /// A repository whose first commit is still to come.
    NoCommits,
}

/// Whether `root` neither is a repository nor holds one. Runs no git.
pub fn no_repo(root: &Path) -> bool {
    !root.join(".git").exists() && crate::gitstatus::census(root).is_empty()
}

/// What `root` is. Reads only: nothing here initialises or commits. It runs
/// git, so never on the writer.
pub fn folder(root: &Path) -> Folder {
    if no_repo(root) {
        return Folder::NoRepo;
    }
    if !root.join(".git").exists() {
        return Folder::Worktrees;
    }
    // Unborn is said only where git says it: HEAD names a branch, and
    // neither HEAD nor the base a worktree is cut from has a commit. A git
    // that will not answer (an ownership refusal) reads as before.
    let on_branch = git_read(root, &["symbolic-ref", "--quiet", "HEAD"]).is_ok();
    let born = || git_read(root, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_ok();
    let base = || default_branch(root).is_ok_and(|b| !branch_tip(root, &b).is_empty());
    if on_branch && !born() && !base() {
        Folder::NoCommits
    } else {
        Folder::Worktrees
    }
}

pub fn valid_branch_name(repo: &Path, branch: &str) -> bool {
    !branch.is_empty()
        && !branch.starts_with('-')
        && git(repo, &["check-ref-format", &format!("refs/heads/{branch}")]).is_ok()
}

/// What a worktree cannot be cut from, in words a person acts on (T-777):
/// a base with no commits, or a checkout on no branch. The card and the
/// crown's wake show it whole, so it is short and ends on the fix.
pub fn no_commits_yet(branch: &str) -> String {
    format!("no commits on {branch} yet — make a first commit, then start again")
}

/// A failed provision as the card and the crown's wake say it (T-777): a
/// precheck's refusal is mesimon's own sentence and reads alone; a later
/// stage's carries git's words, which the stage places.
pub fn error_words(stage: &str, message: &str) -> String {
    if stage == "precheck" {
        message.to_string()
    } else {
        format!("{stage}: {message}")
    }
}

/// See `no_commits_yet`.
pub const DETACHED_HEAD: &str = "the checkout is on a detached HEAD — check out a branch first";

/// The remote-tracking ref the base branch is mirrored by — `origin/main` —
/// when git has one (T-267). A forge merges a PR THERE, and a fetch is the
/// only thing that moves it, so it is the ref an upstream merge lands on
/// while the user's own `main` stays where they left it.
///
/// The remote asked is the one the base branch tracks, then `origin`, then
/// the only remote there is: `default_branch`'s ladder, for its reasons.
pub fn upstream_base(repo: &Path, base: &str) -> Option<String> {
    let mut remotes: Vec<String> = Vec::new();
    let mut consider = |r: String| {
        if !r.is_empty() && !remotes.contains(&r) {
            remotes.push(r);
        }
    };
    if let Some(r) = crate::gitstatus::remote_of(repo, base) {
        consider(r);
    }
    consider("origin".into());
    if let Ok(list) = git_read(repo, &["remote"]) {
        let all: Vec<&str> = list.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        if let [only] = all[..] {
            consider(only.to_string());
        }
    }
    for remote in &remotes {
        let refname = format!("refs/remotes/{remote}/{base}");
        if git_read(repo, &["rev-parse", "--verify", "--quiet", &refname]).is_ok() {
            return Some(format!("{remote}/{base}"));
        }
    }
    None
}

/// Where a fresh branch starts (T-779): the commit, and, when that is not
/// the local base, the upstream it was taken from and how far the local base
/// is behind it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cut {
    /// The branch's first commit, recorded as the leg's `base_oid`.
    pub oid: String,
    pub from: Option<(String, u32)>,
}

/// The cut point of a fresh branch on `base` (whose local tip is `local`).
/// On a repository with a forge remote, a PR merges on the forge and a
/// fetch moves only `origin/main`: nothing moves the local base, so a branch
/// cut from it starts behind every merge since and its PR conflicts from
/// birth. There, when the upstream strictly descends from the local base,
/// the branch starts at the upstream's tip. A local base equal to, ahead of
/// or diverged from its upstream keeps today's cut: unpushed commits are the
/// person's. Reads only; the cut itself writes what provisioning always did.
/// Asked only on a board that merges through pull requests (T-810,
/// `provision`'s `upstream`): into main, the local base is where the branch
/// lands, so it is where it starts.
pub fn cut_point(repo: &Path, base: &str, local: &str) -> Cut {
    let stay = Cut { oid: local.to_string(), from: None };
    if crate::forge::remote_of(repo, base).is_none() {
        return stay;
    }
    let Some(up) = upstream_base(repo, base) else { return stay };
    let refname = format!("refs/remotes/{up}^{{commit}}");
    let Ok(up_oid) = git_read(repo, &["rev-parse", "--verify", "--quiet", &refname]) else {
        return stay;
    };
    let up_oid = up_oid.trim().to_string();
    if up_oid == local || !ff_possible(repo, &up_oid, local) {
        return stay;
    }
    let behind = ahead_count(repo, &up_oid, local);
    Cut { oid: up_oid, from: Some((up, behind)) }
}

/// The sentence a rebase ask begins with where it names an upstream
/// (`RepoFlags::against`, T-786): the fetch that makes `origin/main` current
/// (T-787), in the legs that need one (`leg_word`) on a workspace ticket.
/// `None` where every leg asked is counted against its local base.
pub fn fetch_words(workspace: bool, legs: &[&RepoFlags]) -> Option<String> {
    let up: Vec<&str> =
        legs.iter().filter(|l| !l.counted.is_empty()).map(|l| leg_word(&l.name)).collect();
    if up.is_empty() {
        return None;
    }
    Some(if workspace {
        format!("Run git fetch in {} first.", up.join(", "))
    } else {
        "Run git fetch first.".to_string()
    })
}

/// Doctor's words for a base a fresh worktree is not cut from (T-779).
pub fn cut_words(base: &str, cut: &Cut) -> Option<String> {
    let (up, behind) = cut.from.as_ref()?;
    Some(format!("local {base} is {behind} behind {up}; new worktrees start from {up}"))
}

/// Provisioning stages 0/1/1b/2/5. Runs OFF the writer thread (add is ~1.8 s of
/// filesystem work). Returns the ready binding, or the failing stage.
/// `upstream`: the board merges through pull requests (T-810), so a fresh
/// branch is cut where `cut_point` says; else at the local base.
/// `base_override`: the board's configured base branch, where it names one.
pub fn provision(
    repo: &Path,
    root: &Path,
    ticket_id: ulid::Ulid,
    short_key: &str,
    title: &str,
    upstream: bool,
    base_override: Option<&str>,
) -> std::result::Result<Binding, (String, String)> {
    let branch = mesimon_core::workspace::branch_name(short_key, title);
    let dir = root.join(mesimon_core::workspace::dir_name(short_key, title));

    // Stage 0 — precheck.
    let base = match base_override {
        Some(base) => base.to_string(),
        None => default_branch(repo).map_err(|e| ("precheck".into(), e.to_string()))?,
    };
    if base == "HEAD" {
        return Err(("precheck".into(), DETACHED_HEAD.into()));
    }
    let base_ref = format!("refs/heads/{base}");
    let base_oid = git_read(repo, &["rev-parse", "--verify", "--quiet", &base_ref])
        .map_err(|_| ("precheck".into(), no_commits_yet(&base)))?
        .trim()
        .to_string();
    let branch_ref = format!("refs/heads/{branch}");
    // A tree this same ticket's provision cut and never reported (T-793): the
    // daemon stopped while the init script ran, and the binding it had
    // persisted was blank, so the restart dropped it and the tree was left
    // with our marker. It is ours — adopt it rather than refuse every spawn.
    if let Some(b) = adopt_interrupted(repo, &dir, &branch, &base_ref, ticket_id) {
        return Ok(b);
    }
    // Branch collision: refuse in mesimon's words, never raw git text.
    if git_read(repo, &["rev-parse", "--verify", "--quiet", &branch_ref]).is_ok() {
        return Err(("precheck".into(), format!("branch {branch} already exists")));
    }
    if dir.exists() {
        return Err(("precheck".into(), format!("{} already exists", dir.display())));
    }

    let base_oid = if upstream { cut_point(repo, &base, &base_oid).oid } else { base_oid };

    // Stages 1/1b/2.
    add_leg(repo, &dir, &branch, Some(&base_oid), ticket_id)?;

    // Stage 5 — ready. Canonicalize so the path matches `worktree list` output
    // (macOS /var → /private/var); the abs path is the canonical key (12 §12.2).
    let dir = dir.canonicalize().unwrap_or(dir);
    Ok(Binding {
        path: dir,
        branch_oid: base_oid.clone(),
        base_oid,
        branch,
        status: BindingStatus::Attached,
        locked: false,
        repos: Vec::new(),
        recut: None,
        setup: None,
        init: None,
    })
}

/// The binding for a tree at `dir` that an interrupted provision of
/// `ticket_id` cut: our marker names this ticket and the tree stands on
/// `branch`. Anything else is not ours to take, and precheck refuses it.
fn adopt_interrupted(
    repo: &Path,
    dir: &Path,
    branch: &str,
    base_ref: &str,
    ticket_id: ulid::Ulid,
) -> Option<Binding> {
    if !dir.is_dir() || marker_ticket(dir) != Some(ticket_id) {
        return None;
    }
    let head = git_read(dir, &["symbolic-ref", "--quiet", "--short", "HEAD"]).ok()?;
    if head.trim() != branch {
        return None;
    }
    let tip = branch_tip(repo, branch);
    let base_oid = git_read(repo, &["merge-base", base_ref, &tip]).ok()?.trim().to_string();
    Some(Binding {
        path: dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf()),
        branch_oid: tip,
        base_oid,
        branch: branch.to_string(),
        status: BindingStatus::Attached,
        locked: false,
        repos: Vec::new(),
        recut: None,
        setup: None,
        init: None,
    })
}

/// Stages 1/1b/2 for ONE leg: `worktree add` (with `-b <branch> <start>`
/// when `start` is given — a fresh branch; without it the branch exists and
/// is checked out as is), the ownership marker, the `.worktreeinclude` copy.
/// The road every provision takes, single-repo or per leg.
fn add_leg(
    repo: &Path,
    wt: &Path,
    branch: &str,
    start: Option<&str>,
    ticket_id: ulid::Ulid,
) -> std::result::Result<(), (String, String)> {
    // Stage 1 — add. Never --force, never --relative-paths.
    let wt_s = wt.to_string_lossy().into_owned();
    match start {
        Some(oid) => git(repo, &["worktree", "add", "--quiet", &wt_s, "-b", branch, oid]),
        None => git(repo, &["--git-dir=.git", "worktree", "add", "--quiet", &wt_s, branch]),
    }
    .map_err(|e| ("add".into(), e.to_string()))?;

    let result = mark_and_include(repo, wt, ticket_id);
    if start.is_none() && result.is_err() {
        // The add succeeded in this attempt. Undo only that checkout so
        // the saved branch can be retried, even if writing its marker failed.
        let _ = remove(repo, wt);
    }
    result
}

fn mark_and_include(
    repo: &Path,
    wt: &Path,
    ticket_id: ulid::Ulid,
) -> std::result::Result<(), (String, String)> {
    // Stage 1b — ownership marker inside the admin dir (survives clean -xfd,
    // dies with worktree remove/prune, needs no shared-config write).
    marker_path(wt)
        .and_then(|p| Ok(std::fs::write(p, format!("{ticket_id}\n{}\n1\n", repo.display()))?))
        .map_err(|e| ("mark".into(), e.to_string()))?;

    // Stage 2 — .worktreeinclude copy (Claude Code semantics: pattern match AND
    // gitignored). Skip silently when the repo has no file.
    copy_worktreeinclude(repo, wt).map_err(|e| ("include".into(), e.to_string()))
}

/// The branch a checkout stands on and its tip. `Err` names a detached or
/// unborn HEAD — a leg's base is the branch its checkout is on, and a
/// checkout on no branch has no base to offer (fail closed, D26).
fn checked_out(repo: &Path) -> std::result::Result<(String, String), String> {
    let name = git_read(repo, &["symbolic-ref", "--quiet", "--short", "HEAD"])
        .map(|s| s.trim().to_string())
        .map_err(|_| "is on a detached HEAD — check out a branch there first".to_string())?;
    let refname = format!("refs/heads/{name}");
    let oid = git_read(repo, &["rev-parse", "--verify", "--quiet", &refname])
        .map(|s| s.trim().to_string())
        .map_err(|_| format!("has {}", no_commits_yet(&name)))?;
    Ok((name, oid))
}

/// A folder workspace has no root checkout to supply its instructions.
/// A partial replay may already have a locally edited copy.
fn prepare_folder(root: &Path, dir: &Path) -> std::result::Result<(), (String, String)> {
    std::fs::create_dir_all(dir).map_err(|e| ("add".into(), e.to_string()))?;
    let claude = root.join("CLAUDE.md");
    let dest = dir.join("CLAUDE.md");
    if claude.is_file() && !dest.exists() && !dest.is_symlink() {
        let _ = std::fs::copy(claude, dest);
    }
    Ok(())
}

/// Provision a WORKSPACE worktree (T-368): the container under
/// `worktrees_root` — a worktree of the meta on the ticket branch when the
/// root is a repository (`is_meta`), a plain directory holding the root's
/// `CLAUDE.md` otherwise — and inside it one worktree per census repo, each
/// on the same `msmn/` branch, based on the branch that repo's checkout is
/// on. Every repo is cut (author, 2026-09-22: no guessing which ones a
/// ticket will touch). Sequential, off the writer thread; `progress` is told
/// `(done, total)` after every leg.
///
/// Fail closed: the precheck writes nothing and refuses on the first repo
/// that is detached or already holds the branch; a leg that fails to add
/// takes every leg already added with it, branches included.
#[allow(clippy::too_many_arguments)]
pub fn provision_workspace(
    root: &Path,
    worktrees_root: &Path,
    census: &[String],
    is_meta: bool,
    ticket_id: ulid::Ulid,
    short_key: &str,
    title: &str,
    upstream: bool,
    base_override: Option<&str>,
    progress: &mut dyn FnMut(u32, u32),
) -> std::result::Result<Binding, (String, String)> {
    let branch = mesimon_core::workspace::branch_name(short_key, title);
    let dir = worktrees_root.join(mesimon_core::workspace::dir_name(short_key, title));

    // Stage 0 — precheck, every repo, nothing written.
    if dir.exists() {
        return Err(("precheck".into(), format!("{} already exists", dir.display())));
    }
    let branch_ref = format!("refs/heads/{branch}");
    let mut plan: Vec<(String, PathBuf, String, String, String)> = Vec::new();
    let names = std::iter::once(String::new()).filter(|_| is_meta).chain(census.iter().cloned());
    for name in names {
        let repo = if name.is_empty() { root.to_path_buf() } else { root.join(&name) };
        let (base, head) = match base_override {
            Some(base) => {
                let head = branch_tip(&repo, base);
                if head.is_empty() {
                    return Err((
                        "precheck".into(),
                        format!("{} has no branch {base}", leg_word(&name)),
                    ));
                }
                (base.to_string(), head)
            }
            None => checked_out(&repo)
                .map_err(|e| ("precheck".into(), format!("{} {e}", leg_word(&name))))?,
        };
        if git_read(&repo, &["rev-parse", "--verify", "--quiet", &branch_ref]).is_ok() {
            return Err((
                "precheck".into(),
                format!("branch {branch} already exists in {}", leg_word(&name)),
            ));
        }
        let head = if upstream { cut_point(&repo, &base, &head).oid } else { head };
        let default_base = if base_override.is_some() {
            default_branch(&repo).map_err(|e| ("precheck".into(), e.to_string()))?
        } else {
            // Preserve the existing workspace workflow: its checked-out
            // branch is each leg's base, even if another default exists.
            base.clone()
        };
        plan.push((name, repo, base, head, default_base));
    }
    if plan.is_empty() {
        return Err(("precheck".into(), "no repositories to cut a worktree of".into()));
    }

    let total = plan.len() as u32;
    let mut added: Vec<(PathBuf, PathBuf)> = Vec::new(); // (repo, wt), in add order
    let rollback = |added: &[(PathBuf, PathBuf)]| {
        for (repo, wt) in added.iter().rev() {
            let _ = remove(repo, wt);
            let _ = delete_branch(repo, &branch, true);
        }
        if !is_meta {
            std::fs::remove_dir_all(&dir).ok();
        }
    };

    // The container.
    if !is_meta {
        prepare_folder(root, &dir)?;
    }

    let mut repos = Vec::with_capacity(plan.len());
    for (i, (name, repo, base, head, default_base)) in plan.iter().enumerate() {
        let wt = if name.is_empty() { dir.clone() } else { dir.join(name) };
        if let Err((stage, message)) = add_leg(repo, &wt, &branch, Some(head), ticket_id) {
            // `add -b` mints the branch before it lays the tree, so a failed
            // add can leave the branch behind; the precheck saw none, so
            // one standing at `head` is ours to take back.
            if branch_tip(repo, &branch) == *head {
                let _ = delete_branch(repo, &branch, true);
            }
            rollback(&added);
            return Err((stage, format!("{}: {message}", leg_word(name))));
        }
        added.push((repo.clone(), wt));
        repos.push(RepoBinding {
            recut: None,
            name: name.clone(),
            base: base.clone(),
            default_base: default_base.clone(),
            base_oid: head.clone(),
            branch_oid: head.clone(),
        });
        progress(i as u32 + 1, total);
    }

    let dir = dir.canonicalize().unwrap_or(dir);
    let root_leg = repos.iter().find(|r| r.name.is_empty());
    Ok(Binding {
        path: dir,
        branch,
        base_oid: root_leg.map(|r| r.base_oid.clone()).unwrap_or_default(),
        branch_oid: root_leg.map(|r| r.branch_oid.clone()).unwrap_or_default(),
        status: BindingStatus::Attached,
        locked: false,
        repos,
        recut: None,
        setup: None,
        init: None,
    })
}

/// Where a worktree's ownership marker is. The gitdir is named: a child
/// missing its gitfile must never answer with the meta worktree's marker.
fn marker_path(dir: &Path) -> Result<PathBuf> {
    let path = git_read(dir, &["--git-dir=.git", "rev-parse", "--git-path", "mesimon-ticket"])?;
    Ok(dir.join(path.trim())) // an absolute path stands as it is
}

/// The ticket ULID a worktree's ownership marker names, if the marker exists
/// and parses: its first line.
pub fn marker_ticket(dir: &Path) -> Option<ulid::Ulid> {
    let body = std::fs::read_to_string(marker_path(dir).ok()?).ok()?;
    body.lines().next()?.parse().ok()
}

/// Startup settle for bindings a dead daemon left mid-provision. `Queued` and
/// `Provisioning` are thread-backed states; loaded from disk they have no
/// thread behind them, and `resolve_spawn_cwd` would park every future spawn
/// behind them forever ("session starts when ready" that never comes).
/// A fresh provision persists a blank placeholder. Drop it and let the
/// next provision adopt its marked tree (T-793). A replay already has its
/// branches, including any untouched workspace legs. Keep every cut and
/// leave completed legs in place for the next start to finish the set.
pub fn reconcile_interrupted(repo: &Path, bindings: &mut Bindings) -> bool {
    let mut changed = false;
    bindings.retain(|ticket, b| {
        if !matches!(b.status, BindingStatus::Queued | BindingStatus::Provisioning) {
            return true;
        }
        changed = true;
        if b.branch.is_empty() && b.path.as_os_str().is_empty() {
            return false;
        }
        let mut whole = true;
        for leg in b.legs(repo, "") {
            if !leg.path.exists() {
                whole = false;
            } else if !owns_checkout(&leg, *ticket, &b.branch) {
                b.status = BindingStatus::Error {
                    stage: "reconcile".into(),
                    message: format!(
                        "interrupted provision left {} — remove it, then retry",
                        leg.path.display()
                    ),
                };
                return true;
            }
        }
        b.status = if whole { BindingStatus::Attached } else { BindingStatus::Evicted };
        b.locked = false;
        true
    });
    changed
}

impl WtRow {
    /// Git's row is the checkout standing at `leg`'s path, marked `ticket`'s.
    fn is_checkout_of(&self, leg: &Leg, ticket: ulid::Ulid) -> bool {
        !self.prunable
            && leg.path.join(".git").is_file()
            && self.path.canonicalize().is_ok_and(|p| leg.path.canonicalize().is_ok_and(|l| l == p))
            && marker_ticket(&leg.path) == Some(ticket)
    }
}

/// A marker alone cannot identify the leg. Siblings share the ticket and
/// branch, and a checkout may have switched branches since the last attempt.
fn owns_checkout(leg: &Leg, ticket: ulid::Ulid, branch: &str) -> bool {
    !leg.path.is_symlink()
        && leg.repo.join(".git").exists()
        && list_worktrees(&leg.repo).is_ok_and(|rows| {
            rows.iter()
                .any(|row| row.branch.as_deref() == Some(branch) && row.is_checkout_of(leg, ticket))
        })
}

/// Recreate an evicted binding on its saved branches. A single repository
/// is one root leg. Keep already restored checkouts and roll back only the
/// ones added by this attempt. Never remove a branch during replay.
pub fn provision_existing(
    repo_root: &Path,
    ticket_id: ulid::Ulid,
    prior: &Binding,
) -> std::result::Result<Binding, (String, String)> {
    let legs = prior.legs(repo_root, "");
    if prior.path.is_symlink() {
        return Err(("precheck".into(), format!("{} already exists", prior.path.display())));
    }
    let branch_ref = format!("refs/heads/{}", prior.branch);
    let mut missing = Vec::new();
    for leg in &legs {
        if git_read(&leg.repo, &["--git-dir=.git", "rev-parse", "--verify", "--quiet", &branch_ref])
            .is_err()
        {
            let mut message = format!("branch {} no longer exists", prior.branch);
            if prior.is_workspace() {
                message.push_str(&format!(" in {}", leg_word(&leg.name)));
            }
            return Err(("precheck".into(), message));
        }
        if !leg.path.exists() {
            missing.push(leg);
        } else if !owns_checkout(leg, ticket_id, &prior.branch) {
            return Err(("precheck".into(), format!("{} already exists", leg.path.display())));
        }
    }
    if !prior.has_root_leg() {
        prepare_folder(repo_root, &prior.path)?;
    }
    for (i, leg) in missing.iter().enumerate() {
        if let Err((stage, message)) = add_leg(&leg.repo, &leg.path, &prior.branch, None, ticket_id)
        {
            for done in missing[..i].iter().rev() {
                let _ = remove(&done.repo, &done.path);
            }
            return Err((
                stage,
                if prior.is_workspace() {
                    format!("{}: {message}", leg_word(&leg.name))
                } else {
                    message
                },
            ));
        }
    }
    let mut b = prior.clone();
    b.path = b.path.canonicalize().unwrap_or(b.path);
    for (index, leg) in legs.iter().enumerate() {
        let tip = branch_tip(&leg.repo, &prior.branch);
        if let Some(r) = b.repos.get_mut(index) {
            r.branch_oid.clone_from(&tip);
        }
        if leg.name.is_empty() {
            b.branch_oid = tip;
        }
    }
    b.status = BindingStatus::Attached;
    b.locked = false;
    Ok(b)
}

/// Copy every gitignored file that matches a `.worktreeinclude` pattern into the
/// new worktree, preserving relative paths.
fn copy_worktreeinclude(repo: &Path, dest: &Path) -> Result<()> {
    let inc = repo.join(".worktreeinclude");
    let Ok(patterns) = std::fs::read_to_string(&inc) else { return Ok(()) };
    let patterns: Vec<&str> =
        patterns.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).collect();
    if patterns.is_empty() {
        return Ok(());
    }
    // The gitignored universe (files only, NUL-safe).
    let out = crate::git::git(repo)
        .args([
            "--no-optional-locks",
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-standard",
            "-z",
        ])
        .output()?;
    if !out.status.success() {
        bail!("ls-files failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    for raw in out.stdout.split(|b| *b == 0) {
        if raw.is_empty() {
            continue;
        }
        let rel = String::from_utf8_lossy(raw).into_owned();
        if patterns.iter().any(|p| pattern_matches(p, &rel)) {
            let from = repo.join(&rel);
            let to = dest.join(&rel);
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::copy(&from, &to).with_context(|| format!("copy {rel}"))?;
        }
    }
    Ok(())
}

/// Minimal gitignore-style matcher for `.worktreeinclude` lines: literal
/// segments, `*` within a segment, `**` spanning segments, trailing `/` matches
/// the whole subtree. Enough for `.env`, `dir/`, `*.local`, `**/secret.json`.
fn pattern_matches(pattern: &str, path: &str) -> bool {
    let pattern = pattern.trim_start_matches('/');
    if let Some(dir) = pattern.strip_suffix('/') {
        return path.starts_with(&format!("{dir}/")) || segments_match(dir, path_parent_all(path));
    }
    segments_match(pattern, path)
        // A bare name also matches at any depth when the pattern has no '/'
        // (gitignore rule for unanchored patterns).
        || (!pattern.contains('/')
            && path.rsplit('/').next().map(|base| glob_seg(pattern, base)).unwrap_or(false))
}

fn path_parent_all(path: &str) -> &str {
    path
}

fn segments_match(pattern: &str, path: &str) -> bool {
    fn rec(pat: &[&str], path: &[&str]) -> bool {
        match (pat.first(), path.first()) {
            (None, None) => true,
            (Some(&"**"), _) => rec(&pat[1..], path) || (!path.is_empty() && rec(pat, &path[1..])),
            (Some(p), Some(s)) => glob_seg(p, s) && rec(&pat[1..], &path[1..]),
            _ => false,
        }
    }
    let pat: Vec<&str> = pattern.split('/').collect();
    let segs: Vec<&str> = path.split('/').collect();
    rec(&pat, &segs)
}

/// `*` and `?` within one path segment.
fn glob_seg(pat: &str, s: &str) -> bool {
    fn rec(p: &[u8], s: &[u8]) -> bool {
        match (p.first(), s.first()) {
            (None, None) => true,
            (Some(b'*'), _) => rec(&p[1..], s) || (!s.is_empty() && rec(p, &s[1..])),
            (Some(b'?'), Some(_)) => rec(&p[1..], &s[1..]),
            (Some(a), Some(b)) if a == b => rec(&p[1..], &s[1..]),
            _ => false,
        }
    }
    rec(pat.as_bytes(), s.as_bytes())
}

// ---- locking ----------------------------------------------------------------

pub fn lock(repo: &Path, wt: &Path, key: &str, session: uuid::Uuid, pid: u32) -> Result<()> {
    let reason = format!("mesimon: ticket {key} session {session} pid {pid}");
    let wt_s = wt.to_string_lossy().into_owned();
    // A lock of this ticket's that stayed on (`Unlocked::Torn`) is its lock.
    let ours = format!("already locked, reason: mesimon: ticket {key} ");
    match git(repo, &["worktree", "lock", "--reason", &reason, &wt_s]) {
        Err(e) if !e.to_string().contains(&ours) => Err(e),
        _ => Ok(()),
    }
}

pub fn unlock(repo: &Path, wt: &Path) -> Result<()> {
    let wt_s = wt.to_string_lossy().into_owned();
    match git(repo, &["worktree", "unlock", &wt_s]) {
        Ok(_) => Ok(()),
        // "not locked" is fine — unlock is idempotent in the teardown order.
        Err(e) if e.to_string().contains("not locked") => Ok(()),
        Err(e) => Err(e),
    }
}

/// Every leg (T-368): a lock taken in each repository the branch is checked
/// out in; one refused releases the ones taken.
pub fn lock_legs(legs: &[Leg], key: &str, session: uuid::Uuid) -> bool {
    for (i, leg) in legs.iter().enumerate() {
        if lock(&leg.repo, &leg.path, key, session, std::process::id()).is_err() {
            for done in &legs[..i] {
                let _ = unlock(&done.repo, &done.path);
            }
            return false;
        }
    }
    true
}

/// What a tree's lock is once git was asked to let it go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unlocked {
    Whole,
    /// Git would not, and every leg is locked as before.
    Held,
    /// Git would not, and a leg let go before could not be locked again.
    Torn,
}

/// `lock_legs` undone: a leg git would not unlock has the ones before it
/// locked again, every one of them tried.
pub fn unlock_legs(legs: &[Leg], key: &str, session: uuid::Uuid) -> Unlocked {
    for (i, leg) in legs.iter().enumerate() {
        if unlock(&leg.repo, &leg.path).is_err() {
            let mut held = true;
            for done in &legs[..i] {
                held &= lock(&done.repo, &done.path, key, session, std::process::id()).is_ok();
            }
            return if held { Unlocked::Held } else { Unlocked::Torn };
        }
    }
    Unlocked::Whole
}

/// One parsed row of `git worktree list --porcelain -z`.
#[derive(Debug, Default, Clone)]
pub struct WtRow {
    pub path: PathBuf,
    pub branch: Option<String>,
    pub locked_reason: Option<String>,
    pub prunable: bool,
}

pub fn list_worktrees(repo: &Path) -> Result<Vec<WtRow>> {
    let out = crate::git::git(repo)
        .args(["--no-optional-locks", "worktree", "list", "--porcelain", "-z"])
        .output()
        .context("worktree list")?;
    if !out.status.success() {
        bail!("worktree list failed");
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut rows = Vec::new();
    let mut cur: Option<WtRow> = None;
    for rec in text.split('\0') {
        if rec.is_empty() {
            // Blank record = row separator in -z output.
            if let Some(r) = cur.take() {
                rows.push(r);
            }
            continue;
        }
        if let Some(p) = rec.strip_prefix("worktree ") {
            if let Some(r) = cur.take() {
                rows.push(r);
            }
            cur = Some(WtRow { path: PathBuf::from(p), ..Default::default() });
        } else if let Some(b) = rec.strip_prefix("branch refs/heads/") {
            if let Some(r) = cur.as_mut() {
                r.branch = Some(b.to_string());
            }
        } else if let Some(reason) = rec.strip_prefix("locked") {
            if let Some(r) = cur.as_mut() {
                r.locked_reason = Some(reason.trim().to_string());
            }
        } else if rec.starts_with("prunable") {
            if let Some(r) = cur.as_mut() {
                r.prunable = true;
            }
        }
    }
    if let Some(r) = cur.take() {
        rows.push(r);
    }
    Ok(rows)
}

/// Crash-safe sweep at daemon start: unlock every worktree whose lock reason is
/// ours (`mesimon: `) AND whose embedded pid is dead. Never touch a reason
/// mesimon does not own.
pub fn sweep_stale_locks(repo: &Path) -> Result<()> {
    for row in list_worktrees(repo)? {
        let Some(reason) = &row.locked_reason else { continue };
        if !reason.starts_with("mesimon: ") {
            continue;
        }
        let pid = reason.rsplit(' ').next().and_then(|p| p.parse::<i32>().ok());
        let dead = pid.map(|p| unsafe { libc::kill(p, 0) } != 0).unwrap_or(true);
        if dead {
            let _ = unlock(repo, &row.path);
        }
    }
    Ok(())
}

/// Duplicate-branch scan (12 §12.6.7): two worktrees on one branch silently
/// delete each other's commits. Returns the offending branch names.
pub fn branch_conflicts(rows: &[WtRow]) -> Vec<String> {
    let mut seen: HashMap<&str, u32> = HashMap::new();
    for r in rows {
        if let Some(b) = &r.branch {
            *seen.entry(b.as_str()).or_default() += 1;
        }
    }
    seen.into_iter().filter(|(_, n)| *n > 1).map(|(b, _)| b.to_string()).collect()
}

// ---- merge story ------------------------------------------------------------

/// Fast-forward possible: base's tip is an ancestor of the branch tip.
/// False = base moved since the branch was cut — the agent rebases first
/// (mesimon never mints merge commits; history stays linear).
pub fn ff_possible(repo: &Path, branch: &str, base: &str) -> bool {
    crate::git::git(repo)
        .args(["--no-optional-locks", "merge-base", "--is-ancestor", base, branch])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Current tip of a branch (empty when the ref is gone).
pub fn branch_tip(repo: &Path, branch: &str) -> String {
    let refname = format!("refs/heads/{branch}");
    git_read(repo, &["rev-parse", "--verify", "--quiet", &refname])
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

/// `branch_tip`, or `None` where git could not say: only its exit 1 is a
/// branch that is gone.
pub fn read_tip(repo: &Path, branch: &str) -> Option<String> {
    let refname = format!("refs/heads/{branch}");
    let out = crate::git::git(repo)
        .args(["--no-optional-locks", "rev-parse", "--verify", "--quiet", &refname])
        .output()
        .ok()?;
    match out.status.code() {
        Some(0) => Some(String::from_utf8_lossy(&out.stdout).trim().to_string()),
        Some(1) => Some(String::new()),
        _ => None,
    }
}

/// Commits on the branch not yet in base — "merge available" when > 0.
pub fn ahead_count(repo: &Path, branch: &str, base: &str) -> u32 {
    let range = format!("{base}..{branch}");
    git_read(repo, &["rev-list", "--count", &range])
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0)
}

/// The branch's commits its local `base` lacks, less what its cut `cut`
/// already held (T-1300): the ticket's own, never the upstream commits a
/// cut from a fetched remote base carries past a local base behind it. A
/// cut git cannot read (empty, or gone) counts against the base alone, as
/// before.
pub fn own_commits(repo: &Path, branch: &str, base: &str, cut: &str) -> u32 {
    let (branch, base) = (format!("refs/heads/{branch}"), format!("refs/heads/{base}"));
    (!cut.is_empty() && cut.bytes().all(|c| c.is_ascii_hexdigit()))
        .then(|| git_read(repo, &["rev-list", "--count", &branch, "--not", &base, cut]).ok())
        .flatten()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or_else(|| ahead_count(repo, &branch, &base))
}

pub fn is_merged(repo: &Path, branch: &str, base: &str) -> bool {
    ancestry(repo, branch, base).unwrap_or(false)
}

/// `is_merged`, or `None` where git could not say: only its exit 1 is a no.
pub fn ancestry(repo: &Path, branch: &str, base: &str) -> Option<bool> {
    let out = crate::git::git(repo)
        .args(["--no-optional-locks", "merge-base", "--is-ancestor", branch, base])
        .output()
        .ok()?;
    match out.status.code() {
        Some(0) => Some(true),
        Some(1) => Some(false),
        _ => None,
    }
}

/// `is_merged` over two local branch names, qualified so a tag or a remote
/// branch of the same name cannot answer for them.
pub fn branch_merged(repo: &Path, branch: &str, base: &str) -> bool {
    is_merged(repo, &format!("refs/heads/{branch}"), &format!("refs/heads/{base}"))
}

/// Git config a user could set that would move a patch-id on ONE side of the
/// comparison only, or break the read outright — pinned on the command line,
/// where nothing can reach them (T-267). `diff.orderFile` naming a file that
/// is gone is fatal to every diff; `log.follow` applies to `log` and never to
/// `diff-tree`; the rest change the patch text.
const GIT_PINS: [&str; 22] = [
    "-c",
    "diff.renames=false",
    "-c",
    "diff.noprefix=false",
    "-c",
    "diff.mnemonicPrefix=false",
    "-c",
    "diff.relative=false",
    "-c",
    "diff.context=3",
    "-c",
    "diff.interHunkContext=0",
    "-c",
    "diff.external=",
    "-c",
    "diff.orderFile=/dev/null",
    "-c",
    "core.abbrev=40",
    "-c",
    "log.follow=false",
    "-c",
    "log.showSignature=false",
];

/// The diff flags both sides of a patch-id comparison carry. `--no-renames`
/// is the load-bearing one: rename detection is on by default, it changes the
/// id, and its PAIRING depends on which paths are in the diff — so the path
/// filter on the target side would flip it there and nowhere else.
/// `--full-index` is for binaries, whose ids carry the abbreviated blob oids
/// and would otherwise drift as the repo grows; `--no-ext-diff`/`--no-textconv`
/// keep a user's own diff program from running on the daemon's worker thread.
///
/// `--unified=0` is what makes a squash on a busy base match at all (T-438).
/// A patch-id hashes every line of a hunk, context included, and the squash
/// commit's context is the target's text at merge time — so one commit on
/// the base within three lines of the branch's edit, landed before the PR
/// was, moved the id and the ticket read unmerged forever. With no context
/// only the changed lines are hashed, which is the same text on both sides
/// however the surroundings moved. `--diff-algorithm=myers` pins the other
/// thing a user's config could move: which lines a diff calls changed.
const DIFF_FLAGS: [&str; 11] = [
    "-r",
    "-p",
    "--no-color",
    "--no-renames",
    "--no-textconv",
    "--no-ext-diff",
    "--full-index",
    "--unified=0",
    "--diff-algorithm=myers",
    "--src-prefix=a/",
    "--dst-prefix=b/",
];

/// `log`'s own: one compact header line per commit, which is what carries the
/// commit id out through `patch-id`, and no signature or notes to be mistaken
/// for a patch.
const LOG_FLAGS: [&str; 5] = [
    "--no-merges",
    "--no-abbrev-commit",
    "--no-notes",
    "--no-show-signature",
    "--pretty=tformat:commit %H",
];

/// How far before the branch's own last commit the target's history is
/// walked. A squash lands AFTER the work it squashes, so the window only has
/// to reach back over clock skew and a rebase or two; a week is generous and
/// still turns hundreds of commits into a handful.
const SINCE_SLACK_SECS: u64 = 7 * 24 * 3600;

/// A hard stop on the walk, for a repository with a week of commits in it.
const CONTENT_SCAN_MAX: &str = "500";

/// Bindings that may run a fresh scan in one pass. A fetch moves the target
/// and stales every memo at once; without this, thirteen bindings would scan
/// together on the writer's own worker.
const CONTENT_SCANS_PER_PASS: u32 = 2;

/// `git` with the read-path options and the pinned config — the base of every
/// command whose output a patch-id is taken of. `--literal-pathspecs` because
/// the paths fed back as pathspecs are file names, and a file may be called
/// `x[1].txt`.
fn git_patch(repo: &Path) -> Command {
    let mut c = crate::git::git(repo);
    c.args(["--no-optional-locks", "--literal-pathspecs"]).args(GIT_PINS);
    c
}

/// `git <args> | git patch-id --stable`, as `(patch id, commit id)` pairs.
///
/// A `log` stream names the commit each patch came from; a `diff-tree` stream
/// has no header line and the second field is forty zeros, which the caller
/// that uses that form ignores. An empty patch produces no line at all.
/// Failure of either half is an empty answer: this decides a WORD on a card,
/// never a write.
fn patch_ids(repo: &Path, args: &[&str]) -> Vec<(String, String)> {
    let Ok(mut left) = git_patch(repo)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return Vec::new();
    };
    // The pipe's read end goes to the child, so nothing here has to drain it
    // and the two cannot deadlock on each other.
    let Some(out) = left.stdout.take() else {
        let _ = left.wait();
        return Vec::new();
    };
    let right = crate::git::git(repo)
        .args(["patch-id", "--stable"])
        .stdin(Stdio::from(out))
        .stderr(Stdio::null())
        .output();
    let _ = left.wait();
    let Ok(right) = right else { return Vec::new() };
    String::from_utf8_lossy(&right.stdout)
        .lines()
        .filter_map(|l| {
            let (id, commit) = l.split_once(' ')?;
            Some((id.to_string(), commit.trim().to_string()))
        })
        .collect()
}

/// The commit on `target` that already carries this branch's work, when there
/// is one (T-267) — the answer `merge-base --is-ancestor` cannot give.
///
/// A forge's "Squash and merge" lands ONE commit whose patch is the branch's
/// whole diff, and none of the branch's own commits are ancestors of anything
/// afterwards; a rebase-merge lands them rewritten. Either way the ahead
/// count `compute_flags` reads says "not merged" forever, and the ticket goes
/// on asking its agent to rebase work that is done.
///
/// Patch-ids are how git answers this itself (`git cherry`). The usual trick
/// writes a dangling squash commit with `commit-tree` and asks `cherry` about
/// it; mesimon writes NOTHING to the repository (README promise 1), so both
/// sides are computed and compared here instead:
///
/// - **ours** — the branch as ONE patch (`mb..branch` in a single diff), which
///   is what a squash lands
/// - **theirs** — the target's commits since the merge base, filtered to the
///   files the branch touched and to the week before the branch's last commit,
///   which is what keeps this cheap on a busy base
/// - **each** — the branch's commits one at a time, asked only when the first
///   comparison missed, which is what a rebase-merge lands
///
/// Restricting the target side to our paths is not a narrowing of the
/// comparison: `--stable` sums the file stanzas independently, so a squash
/// that also touched a lockfile still matches the branch that did not.
pub fn content_merged(repo: &Path, branch: &str, target: &str, tip_time: u64) -> Option<String> {
    let mb = git_read(repo, &["merge-base", target, branch]).ok()?.trim().to_string();
    if mb.is_empty() {
        return None;
    }
    // NUL-separated and never rename-detected: `--name-only` quotes a
    // non-ASCII path, and a rename would name only the destination, whose
    // stanza could then never match ours.
    let names = git_patch(repo)
        .args(["diff-tree", "-r", "--no-commit-id", "--no-renames", "--name-only", "-z"])
        .args([&mb, branch])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let paths: Vec<String> =
        names.split('\0').filter(|s| !s.is_empty()).map(String::from).collect();
    if paths.is_empty() {
        // A branch whose net change is nothing has no patch to look for.
        return None;
    }
    let mut ours_argv: Vec<&str> = vec!["diff-tree"];
    ours_argv.extend_from_slice(&DIFF_FLAGS);
    ours_argv.extend_from_slice(&[&mb, branch]);
    let ours = patch_ids(repo, &ours_argv).into_iter().next().map(|(id, _)| id);
    let range = format!("{mb}..{target}");
    let since = format!("--since=@{}", tip_time.saturating_sub(SINCE_SLACK_SECS));
    let mut theirs_argv: Vec<&str> = vec!["log"];
    theirs_argv.extend_from_slice(&DIFF_FLAGS);
    theirs_argv.extend_from_slice(&LOG_FLAGS);
    theirs_argv.extend_from_slice(&["--max-count", CONTENT_SCAN_MAX]);
    if tip_time > 0 {
        theirs_argv.push(&since);
    }
    theirs_argv.push(&range);
    theirs_argv.push("--");
    theirs_argv.extend(paths.iter().map(String::as_str));
    let theirs = patch_ids(repo, &theirs_argv);
    if theirs.is_empty() {
        return None;
    }
    if let Some(id) = &ours {
        if let Some((_, commit)) = theirs.iter().find(|(p, _)| p == id) {
            return Some(commit.clone());
        }
    }
    // Rebase-merge: every one of the branch's own patches is up there, and
    // the newest of them is the commit to name. Asked only now, because a
    // squash — the common case — has already answered above.
    let mine_range = format!("{mb}..{branch}");
    let mut mine_argv: Vec<&str> = vec!["log"];
    mine_argv.extend_from_slice(&DIFF_FLAGS);
    mine_argv.extend_from_slice(&LOG_FLAGS);
    mine_argv.push(&mine_range);
    let each: Vec<String> = patch_ids(repo, &mine_argv).into_iter().map(|(id, _)| id).collect();
    if !each.is_empty() && each.iter().all(|id| theirs.iter().any(|(p, _)| p == id)) {
        return theirs.iter().find(|(p, _)| *p == each[0]).map(|(_, c)| c.clone());
    }
    None
}

/// One binding's question for `compute_flags`: the branch, the base it was
/// cut from (`Binding::base_oid`), and the last content-merge verdict so the
/// patch scan runs only when a tip has actually moved (T-267).
#[derive(Debug, Clone)]
pub struct FlagInput {
    /// Provenance of the last sampled branch tip, cached across unchanged samples.
    pub landing_tip: Option<(String, bool)>,
    pub recut: Option<Recut>,
    pub ticket: ulid::Ulid,
    pub branch: String,
    pub base_oid: String,
    pub seen: Option<ContentSeen>,
    /// The leg's cut (`base_oid`) where its last sample read it unmerged and
    /// readable, else empty: if this sample reads it merged by ancestry or patch,
    /// the sampler asks the branch's reflog whether every step since the
    /// cut was a move (`Flags::moved_only`). Once per leg that newly reads
    /// merged, touched or not (T-1311, T-1321).
    pub since: String,
}

/// Whether a branch's work is on the ref a merge would land it in — asked
/// the expensive way, and remembered so it is not asked again. A verdict that
/// NAMED a commit is permanent: that commit never leaves the target's
/// history, so one `--is-ancestor` re-affirms it however far the target moves
/// afterwards, and the scan runs once in the life of the branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentSeen {
    pub branch_tip: String,
    /// The ref it was judged against — `main` or `origin/main`.
    pub target: String,
    pub target_tip: String,
    pub merged: bool,
    /// The commit carrying the patch when patch equality is what found it,
    /// empty when the branch is a plain ancestor of the target.
    pub oid: String,
}

/// One binding's answer — the three flags the card and the train read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flags {
    /// The tip records work on this branch, including when the forge supplies its merge verdict.
    pub contributed: bool,
    pub ticket: ulid::Ulid,
    pub merged: bool,
    pub ahead: u32,
    pub needs_rebase: bool,
    /// The branch's tip at the sample, so the snapshot road and the train
    /// can key a refusal on it without a fork of their own.
    pub tip: String,
    /// Where the work landed, when that is worth saying: `origin/main`, or
    /// `main` where a squash and not a fast-forward is what put it there
    /// (T-267). Empty for the ordinary ancestor merge, and while unmerged.
    pub merged_in: String,
    /// The commit on that ref carrying the branch's patch, when a squash or a
    /// rebase-merge is what put it there. Empty for a plain ancestor merge.
    pub merged_oid: String,
    /// The verdict to remember for the next pass.
    pub seen: Option<ContentSeen>,
    /// The content question was due and this pass did not answer it
    /// (T-1064): `merged` is false for want of a scan, not because the work
    /// is not up there. A squash merged before a restart reads so until the
    /// budget reaches it, and the first answer is no landing.
    pub unchecked: bool,
    /// Why this branch could not be read, when it could not (T-754): git's
    /// first line. A leg that failed to sample is never a clean leg; the
    /// ticket page says this beside the branch.
    pub trouble: Option<String>,
    /// Nothing the counted ref has is missing from the branch: a
    /// fast-forward of the branch onto it is possible.
    pub ff: bool,
    /// The leg newly reads merged and its branch reflog records only moves
    /// from the cut to the sampled tip. The landed work belongs elsewhere.
    pub moved_only: bool,
}

/// Every binding's flags, sampled together, plus the base branch they were
/// judged against and its tip, and the branches checked out twice.
#[derive(Debug, Clone, Default)]
pub struct WtFlags {
    pub base: String,
    /// The tip `ahead` and `needs_rebase` were counted against: the local
    /// base's, or `counted`'s where that is set.
    pub base_tip: String,
    /// The upstream the counts were taken against where it is not the local
    /// base (T-786): `origin/main` on a forge's repository whose local base
    /// is behind. Empty otherwise.
    pub counted: String,
    pub flags: Vec<Flags>,
    pub conflicts: Vec<String>,
}

/// Every local branch's tip and last commit time in one fork:
/// `refs/heads/<name>` → `Tip`, and the upstream ref's own beside it when one
/// was asked for (T-267 adds the second pattern, and the date the content
/// scan's window hangs off, to the same fork). The full refname is asked for,
/// not `refname:short`, which git abbreviates differently when a
/// remote-tracking ref shares the name — and the upstream tip is returned
/// separately rather than under `origin/main` in the map, where a local
/// branch of that name would collide with it.
/// Every local branch's tip and the upstream's, in one read — and the
/// read's failure in one line where it failed (T-754): a repository git
/// cannot open answers with no tips at all, which read as a branch with
/// nothing ahead until the leg said so.
fn branch_tips(repo: &Path, upstream: Option<&str>) -> (HashMap<String, Tip>, Tip, Option<String>) {
    let up_ref = upstream.map(|u| format!("refs/remotes/{u}"));
    let mut args = vec![
        "for-each-ref",
        "--format=%(refname) %(objectname) %(committerdate:unix)",
        "refs/heads/",
    ];
    if let Some(r) = &up_ref {
        args.push(r);
    }
    let mut tips: HashMap<String, Tip> = HashMap::new();
    let mut up_tip = Tip::default();
    let mut trouble = None;
    match git_read(repo, &args) {
        Ok(out) => {
            for line in out.lines() {
                let mut parts = line.split(' ');
                let (Some(name), Some(oid)) = (parts.next(), parts.next()) else { continue };
                let tip = Tip {
                    oid: oid.to_string(),
                    time: parts.next().and_then(|t| t.trim().parse().ok()).unwrap_or(0),
                };
                if let Some(short) = name.strip_prefix("refs/heads/") {
                    tips.insert(short.to_string(), tip);
                } else if up_ref.as_deref() == Some(name) {
                    up_tip = tip;
                }
            }
        }
        Err(e) => trouble = Some(git_trouble(&e)),
    }
    (tips, up_tip, trouble)
}

/// A failed git read as one line for the ticket page: `git rev-list: not a
/// git repository (or any of the parent directories): .git`. The first
/// line of git's own words, its `fatal:` prefix dropped.
fn git_trouble(e: &anyhow::Error) -> String {
    let text = e.to_string();
    let line = text.lines().next().unwrap_or_default();
    line.replacen(" failed: fatal: ", ": ", 1).replacen(" failed: error: ", ": ", 1).replacen(
        " failed: ",
        ": ",
        1,
    )
}

/// A ref's tip and the commit time on it.
#[derive(Debug, Clone, Default)]
struct Tip {
    oid: String,
    time: u64,
}

/// One binding's content question, so the verdict below reads as a sentence
/// rather than as eight arguments. Git is asked of the captured OIDs
/// (`tip`, `target_tip`) alone; `target` is the label the verdict keeps
/// (T-937).
struct Scan<'a> {
    repo: &'a Path,
    tip: &'a Tip,
    target: &'a str,
    target_tip: &'a str,
    /// The target IS the local base, whose ancestry the counts have already
    /// answered — so the verdict below asks git that question only where it
    /// is a new one.
    target_is_base: bool,
}

/// Has the branch's work landed on the target — as an ancestor, or as a patch
/// a forge squashed or rebased on (T-267)? Three roads, cheapest first:
///
/// 1. a verdict that named a commit, re-affirmed with ONE `--is-ancestor`:
///    permanent, and what keeps a merged ticket merged as the base runs on
/// 2. a verdict whose three tips have not moved: free
/// 3. the scan, under the pass's budget — a fetch stales every memo at once,
///    and the sample must not turn into thirteen walks of the base's history
fn content_verdict(
    scan: &Scan,
    seen: Option<&ContentSeen>,
    budget: &mut u32,
) -> Option<ContentSeen> {
    let fresh = |merged: bool, oid: String| ContentSeen {
        branch_tip: scan.tip.oid.clone(),
        target: scan.target.to_string(),
        target_tip: scan.target_tip.to_string(),
        merged,
        oid,
    };
    // A target the sample did not read is no question to ask of it (T-937):
    // its live name would mix a second observation into this one.
    if scan.tip.oid.is_empty() || scan.target_tip.is_empty() {
        return None;
    }
    if let Some(s) = seen {
        // A branch that has moved has work that may not be up there, whatever
        // was true of the tip before it.
        if s.branch_tip == scan.tip.oid {
            if s.target == scan.target && s.target_tip == scan.target_tip {
                return Some(s.clone());
            }
            if s.merged && !s.oid.is_empty() && is_merged(scan.repo, &s.oid, scan.target_tip) {
                return Some(fresh(true, s.oid.clone()));
            }
        }
    }
    if *budget == 0 {
        // Not answered this pass: `None` leaves the old verdict standing —
        // stale, so the next pass asks — where writing a fresh "no" here
        // would look answered and never be asked again.
        return None;
    }
    *budget -= 1;
    if !scan.target_is_base && is_merged(scan.repo, &scan.tip.oid, scan.target_tip) {
        return Some(fresh(true, String::new()));
    }
    Some(match content_merged(scan.repo, &scan.tip.oid, scan.target_tip, scan.tip.time) {
        Some(oid) => fresh(true, oid),
        None => fresh(false, String::new()),
    })
}

/// The merged / ahead / needs-rebase flags for every binding, judged
/// against `base` — read-only, `--no-optional-locks`,
/// safe on any thread (T-216: the four-forks-per-binding form ran on the
/// writer thread, and thirteen bindings held every keypress ~0.5 s once
/// every 10 s).
///
/// `rev-list --left-right --count base...branch` answers three of the old
/// four questions at once: the left count is what base has that the branch
/// lacks (zero ⇔ `ff_possible`), the right is what the branch has that base
/// lacks (`ahead_count`; zero ⇔ `is_merged`). "Merged" additionally needs
/// the tip to have MOVED off the creation base — a fresh branch is trivially
/// an ancestor of base, and that is "no work yet" (dogfood 2026-08-30). A
/// branch git no longer has reads as the old helpers read it: not merged,
/// nothing ahead, and no fast-forward, so needs-rebase.
///
/// Ancestry is not the only way to be merged since T-267: a PR squashed or
/// rebased into `origin/main` leaves every one of the branch's own commits
/// behind, and the card would read "main moved" forever. `content_verdict`
/// asks the second question — patch equality — against ONE target ref for
/// the pass, and remembers the answer on `FlagInput::seen`, so the sample
/// skips the scan until a tip moves. `ahead` and `needs_rebase` are
/// about the LOCAL base, which is what a fast-forward here would move —
/// except on a repository whose remote a forge reads (`forge`, T-786),
/// where the forge merges and only the upstream moves: there, when the
/// upstream has moved past the local base, they are counted against the
/// upstream, the ref a fresh branch is cut from (T-779), and `counted`
/// names it. Identical captured tips need no count in either comparison.
pub fn compute_flags(
    repo: &Path,
    base: &str,
    upstream: Option<&str>,
    forge: bool,
    inputs: &[FlagInput],
) -> WtFlags {
    compute_flags_on(repo, base, upstream, forge, inputs, branch_tips(repo, upstream))
}

/// `compute_flags` on what one read of the refs captured (T-937): every
/// ancestry, count and content question below is asked of the captured
/// OIDs, the names only labelling the answers, and one the read did not
/// capture is trouble or unknown, never asked of the live name. So each
/// judgment is against the captured pair even when a ref moves while it
/// runs; the next sample reads the newer one. Not an atomic snapshot of
/// every ref: `for-each-ref` reads them one by one. Split from the read so
/// a test can move refs between the two.
fn compute_flags_on(
    repo: &Path,
    base: &str,
    upstream: Option<&str>,
    forge: bool,
    inputs: &[FlagInput],
    captured: (HashMap<String, Tip>, Tip, Option<String>),
) -> WtFlags {
    let (tips, upstream_tip, read_trouble) = captured;
    let base = base.to_string();
    let base_tip = tips.get(&base).cloned().unwrap_or_default();
    // ONE target for the pass (T-267): the ref a merged PR lands on where
    // there is one holding everything the local base holds, else the local
    // base itself. The condition answers the other case for free — a squash
    // merged HERE and not pushed leaves the base ahead of the upstream, and
    // the base is then what to look in.
    let (target, target_tip) = match upstream {
        Some(u)
            if !upstream_tip.oid.is_empty()
                && (base_tip.oid.is_empty()
                    || is_merged(repo, &base_tip.oid, &upstream_tip.oid)) =>
        {
            (u.to_string(), upstream_tip.oid.clone())
        }
        _ => (base.clone(), base_tip.oid.clone()),
    };
    let counted = count_against(forge, &base, &base_tip.oid, &target, &target_tip);
    let mut budget = CONTENT_SCANS_PER_PASS;
    let counts = Counts::of(repo);
    if read_trouble.is_none() {
        counts.keep(|branch| tips.contains_key(branch));
    }
    let flags = inputs
        .iter()
        .filter(|i| !i.branch.is_empty())
        .map(|i| {
            let tip = tips.get(&i.branch).cloned().unwrap_or_default();
            // The counts read the tips `branch_tips` captured (T-937): by
            // name, a merge landing between the two reads paired the base's
            // old tip with the new counts, and `came_to_base` re-cut the
            // merged branch on its own tip. A tip not captured is trouble.
            let read = match (base_tip.oid.as_str(), tip.oid.as_str()) {
                ("", _) => Err(anyhow::anyhow!("git rev-list: {base}: not read in this sample")),
                (_, "") => {
                    Err(anyhow::anyhow!("git rev-list: {}: not read in this sample", i.branch))
                }
                (from, to) => counts.ask(&i.branch, &base, from, to),
            };
            // A read that failed is the leg's word (T-754), never a clean
            // leg: the tips' failure first, else this count's.
            let trouble = read_trouble.clone().or_else(|| read.as_ref().err().map(git_trouble));
            let read = read.ok();
            // The branch holds work past its cut (or past a pending recut's target).
            let touched = !tip.oid.is_empty() && Recut::touched(&i.base_oid, &i.recut, &tip.oid);
            let (ancestor, mut ahead, mut ff) = match read {
                Some((behind, ahead)) => (touched && ahead == 0, ahead, behind == 0),
                None => (false, 0, false),
            };
            // Ancestry stays the local base's (the ordinary merge is still
            // `merged` with no words); the counts become the upstream's.
            let mut trouble = trouble;
            if !counted.is_empty() && trouble.is_none() {
                // `counted` is set only where `target_tip` was captured.
                match counts.ask(&i.branch, &target, &target_tip, &tip.oid) {
                    Ok((behind, up_ahead)) => (ahead, ff) = (up_ahead, behind == 0),
                    Err(e) => trouble = Some(git_trouble(&e)),
                }
            }
            // The work can be up there without the commits being: a squashed
            // or rebased PR. Asked only where ancestry said no and the branch
            // has work at all — and, in the steady state, answered with no
            // fork at all. `merged_in` stays empty for the ordinary merge,
            // an ancestor of the checkout's own default branch, which the
            // ticket page has always called just `merged`; it is filled only
            // where the ref or the commit is news.
            let mut merged_in = String::new();
            let mut merged_oid = String::new();
            let mut seen = None;
            let mut unchecked = false;
            if !ancestor && touched {
                let scan = Scan {
                    repo,
                    tip: &tip,
                    target: &target,
                    target_tip: &target_tip,
                    target_is_base: target == base,
                };
                match content_verdict(&scan, i.seen.as_ref(), &mut budget) {
                    Some(verdict) => {
                        if verdict.merged {
                            merged_in = verdict.target.clone();
                            merged_oid = verdict.oid.clone();
                        }
                        seen = Some(verdict);
                    }
                    // Out of budget: carry the old verdict, claim nothing.
                    None => {
                        seen = i.seen.clone();
                        unchecked = true;
                    }
                }
            }
            let merged = ancestor || !merged_in.is_empty();
            // A stacked tip can land by ancestry or patch equality. The
            // branch's reflog tells whose work landed in either case.
            let moved_only =
                merged && !i.since.is_empty() && only_moved(repo, &i.branch, &tip.oid, &i.since);
            let contributed = trouble.is_none()
                && touched
                && match &i.landing_tip {
                    Some((oid, credited)) if oid == &tip.oid => *credited,
                    _ => contributed_tip(repo, &i.branch, &tip.oid),
                };
            Flags {
                contributed,
                ticket: i.ticket,
                merged,
                ahead,
                needs_rebase: !merged && !ff,
                tip: tip.oid,
                merged_in,
                merged_oid,
                seen,
                unchecked,
                trouble,
                ff,
                moved_only,
            }
        })
        .collect();
    let conflicts = list_worktrees(repo).map(|rows| branch_conflicts(&rows)).unwrap_or_default();
    // The tip the counts were taken against: what the train's rebase asks
    // and refusals are keyed on, so a forge merge re-arms them.
    let base_tip = if counted.is_empty() { base_tip.oid } else { target_tip };
    WtFlags { base, base_tip, counted, flags, conflicts }
}

/// Attribute a sampled tip to the branch that produced it. Ancestry alone also
/// calls a reset to someone else's landed commit a merge. A rebase with local
/// patches produces a new tip beyond its onto commit.
fn contributed_tip(repo: &Path, branch: &str, tip: &str) -> bool {
    let Ok(log) = git_read(
        repo,
        &["reflog", "show", "-64", "--format=%H%x09%gs", &format!("refs/heads/{branch}")],
    ) else {
        return false;
    };
    log.lines().filter_map(|line| line.split_once('\t')).any(|(oid, step)| {
        oid == tip
            && (matches!(
                step.split([' ', ':']).next(),
                Some("commit" | "merge" | "pull" | "cherry-pick" | "revert" | "am")
            ) && mesimon_core::forge::wrote_commit(step)
                && !mesimon_core::forge::moves_only(step)
                || (step.starts_with("rebase (finish):")
                    && step.rsplit_once(" onto ").is_some_and(|(_, onto)| onto != tip)))
    })
}

/// The branch's reflog says it only moved since it stood at `cut` (T-1311,
/// T-1321): every entry newer than the one that put it there is a reset, a
/// branch reset, a rebase, or a fast-forward pull or merge, none of which
/// makes a commit of the branch's own, however many of them and onto
/// whatever commit. A commit, a cherry-pick, a merge commit or a step the
/// board does not know is work, and so is a reflog that does not reach
/// `cut` or cannot be read: those keep the reading as it was. The steps'
/// words are git's own, never translated.
fn only_moved(repo: &Path, branch: &str, tip: &str, cut: &str) -> bool {
    let Ok(out) = git_read(
        repo,
        &[
            "log",
            "-g",
            "--no-decorate",
            "-n",
            "64",
            "--format=%H%x09%gs",
            &format!("refs/heads/{branch}"),
        ],
    ) else {
        return false;
    };
    // A reset back to the cut after the sample captured the tip must not
    // hide a commit on the sampled branch. Start the proof at that tip.
    let entries = out.lines().map(|line| line.split_once('\t').unwrap_or((line, "")));
    for (oid, step) in entries.skip_while(|(oid, _)| *oid != tip) {
        if oid == cut {
            return true;
        }
        if !mesimon_core::forge::moves_only(step) {
            return false;
        }
    }
    false
}

/// The ref `ahead` and `needs_rebase` are counted against where it is not
/// the local base (T-786), else empty: on a forge's repository, the pass's
/// target when that is the upstream and the upstream has moved past the
/// local base (`compute_flags` picks the upstream as target only where it
/// holds everything the base does). Equal tips count the same either way,
/// and a diverged or ahead local base keeps its own counts: what is
/// unpushed is the person's.
fn count_against(
    forge: bool,
    base: &str,
    base_tip: &str,
    target: &str,
    target_tip: &str,
) -> String {
    if forge && target != base && !target_tip.is_empty() && target_tip != base_tip {
        target.to_string()
    } else {
        String::new()
    }
}

/// The counts the last passes read, by repository, then by branch and the
/// ref it was counted against: the captured pair and its (behind, ahead).
/// Two commits' count changes only where their ancestry is rewritten
/// (`fixed_history`), and a pass over a board of many repositories forked one
/// `rev-list` a leg every 10 s (T-2044).
type Counted = HashMap<(String, String), ((String, String), (u32, u32))>;
static COUNTED: Mutex<BTreeMap<PathBuf, Counted>> = Mutex::new(BTreeMap::new());

/// One repository's part of `COUNTED`. A moved tip takes its branch's slot
/// and a branch git no longer has loses it, so it stays as small as the
/// repository's branches. A failed count is never kept.
struct Counts<'a> {
    repo: &'a Path,
    /// Whether this pass may keep a count (`fixed_history`).
    kept: bool,
}

/// Whether two commits of `repo` count the same for good. A shallow history
/// can still grow. `git replace` and a grafts file give a commit other parents
/// while every tip stays, and taking one off gives the old ones back. Read off
/// the files, with no fork; a repository that cannot be told from here (`.git`
/// is a file, refs in a reftable, a file that does not read) is not fixed.
fn fixed_history(repo: &Path) -> bool {
    let git = repo.join(".git");
    let absent = |name: &str| matches!(git.join(name).try_exists(), Ok(false));
    let gone = |e: std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
    let replaced = b"refs/replace/";
    git.is_dir()
        && ["shallow", "info/grafts", "reftable"].into_iter().all(absent)
        && std::env::var_os("GIT_REPLACE_REF_BASE").is_none()
        && std::fs::read_dir(git.join("refs/replace")).map_or_else(gone, |mut d| d.next().is_none())
        && std::fs::read(git.join("packed-refs"))
            .map_or_else(gone, |refs| !refs.windows(replaced.len()).any(|w| w == replaced))
}

impl<'a> Counts<'a> {
    fn of(repo: &'a Path) -> Self {
        Self { repo, kept: fixed_history(repo) }
    }

    fn keep(&self, live: impl Fn(&str) -> bool) {
        let mut all = COUNTED.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(counted) = all.get_mut(self.repo) {
            counted.retain(|(branch, _), _| self.kept && live(branch));
        }
    }

    /// `left_right(from, to)`, `branch`'s tip against `against`'s.
    fn ask(&self, branch: &str, against: &str, from: &str, to: &str) -> Result<(u32, u32)> {
        if !self.kept || from == to {
            return left_right(self.repo, from, to);
        }
        let slot = (branch.to_owned(), against.to_owned());
        let lock = || COUNTED.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(((f, t), count)) = lock().get(self.repo).and_then(|c| c.get(&slot)) {
            if f == from && t == to {
                return Ok(*count);
            }
        }
        let count = left_right(self.repo, from, to)?;
        // Rewritten since the pass began: answered, and not kept.
        if !fixed_history(self.repo) {
            return Ok(count);
        }
        let pair = (from.to_owned(), to.to_owned());
        lock().entry(self.repo.to_owned()).or_default().insert(slot, (pair, count));
        Ok(count)
    }
}

/// `rev-list --left-right --count from...branch`: (behind, ahead).
fn left_right(repo: &Path, from: &str, branch: &str) -> Result<(u32, u32)> {
    if from == branch && !from.is_empty() {
        return Ok((0, 0));
    }
    let out =
        git_read(repo, &["rev-list", "--left-right", "--count", &format!("{from}...{branch}")])?;
    let mut it = out.split_whitespace().map(|n| n.parse::<u32>().ok());
    match (it.next().flatten(), it.next().flatten()) {
        (Some(behind), Some(ahead)) => Ok((behind, ahead)),
        _ => Err(anyhow::anyhow!("git rev-list: unreadable count {out:?}")),
    }
}

/// Fast-forward `base` to the branch tip — the ONLY merge mesimon performs
/// (callers verified `ff_possible`; non-ff goes through the agent-rebase
/// stage instead, so history stays linear and tests ran on the merged state).
///
/// - base checked out in the main checkout: `git merge --ff-only` (git itself
///   refuses when dirty files would be overwritten — surfaced as the reason).
/// - base in a linked worktree: require it clean, then merge there.
/// - base not checked out: ff-only local ref update, no checkout touched.
pub fn ff_merge(repo: &Path, branch: &str, base: &str) -> Result<()> {
    ff_merge_holding(repo, branch, base, None)
}

fn ff_merge_holding(
    repo: &Path,
    branch: &str,
    base: &str,
    held: Option<&std::fs::File>,
) -> Result<()> {
    let head = git_read(repo, &["rev-parse", "--abbrev-ref", "HEAD"])?.trim().to_string();
    if head == base {
        git_holding(repo, &["merge", "--ff-only", branch], held).map(|_| ())
    } else if let Some(checkout) = merge_destination(repo, base)? {
        git_holding(&checkout, &["merge", "--ff-only", branch], held).map(|_| ())
    } else {
        let refspec = format!("{branch}:refs/heads/{base}");
        git_holding(repo, &["push", "--quiet", ".", &refspec], held).map(|_| ())
    }
}

/// A Git diagnostic ends in strerror(errno). Inspect the raw lines before
/// flattening: a colliding filename listed by Git can itself name an errno.
fn storage_exhausted(stderr: &str) -> bool {
    stderr.lines().any(|line| {
        let diagnostic = line.strip_prefix("remote: ").unwrap_or(line);
        (diagnostic.starts_with("fatal: ") || diagnostic.starts_with("error: "))
            && (diagnostic.ends_with(": No space left on device")
                || diagnostic.ends_with(": Disk quota exceeded")
                || diagnostic.ends_with(": Disc quota exceeded"))
    })
}

/// A refusal reason fit for the status line: git's dirty-checkout refusal
/// (multi-line, one path per line) gains actionable advice, keeping git's
/// words and paths. Flattened to a single line — the wire must never carry text a
/// one-line footer cannot render. Never EMPTY, since T-289 hangs a standing
/// notice off it: a git that refused without a word still owes the user one.
pub fn merge_refusal_detail(err: &str, base: &str) -> String {
    let one_line = err.split_whitespace().collect::<Vec<_>>().join(" ");
    let one_line = mesimon_core::text::scrub_text(&one_line);
    if err.contains("local changes") || err.contains("would be overwritten") {
        return format!(
            "uncommitted changes in the {base} checkout — commit or stash them first: {one_line}"
        );
    }
    if one_line.is_empty() {
        return format!("the {base} checkout refused the fast-forward");
    }
    one_line
}

// ---- teardown ---------------------------------------------------------------

/// Detaching a whole binding is atomic; deleting its staged contents and Git
/// bookkeeping is not. A cleanup failure names the residue, never claims success.
pub struct Eviction {
    pub evicted: bool,
    pub trouble: Option<String>,
}

/// Free only a managed, clean binding. All legs are checked before any mutation;
/// one rename detaches the entire root, including every workspace leg together.
/// No branch is deleted. Callers hold daemon admission closed for the whole call.
pub fn evict(repo: &Path, root: &Path, ticket: ulid::Ulid, b: &Binding, legs: &[Leg]) -> Eviction {
    let preflight = (|| -> Result<()> {
        let root = root.canonicalize()?;
        let path = b.path.canonicalize()?;
        if b.status != BindingStatus::Attached
            || !b.branch.starts_with("msmn/")
            || b.path != path
            || path.parent() != Some(root.as_path())
            || legs.is_empty()
        {
            bail!("not a managed worktree under this board's state directory");
        }
        for leg in legs {
            if leg.path.canonicalize()? != leg.path
                || !leg.path.starts_with(&path)
                || marker_ticket(&leg.path) != Some(ticket)
            {
                bail!("{}: worktree ownership could not be verified", leg_word(&leg.name));
            }
            let common = |p: &Path| -> Result<PathBuf> {
                let value =
                    git_read(p, &["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
                Ok(PathBuf::from(value.trim()).canonicalize()?)
            };
            if common(&leg.path)? != common(&leg.repo)?
                || git_read(&leg.path, &["symbolic-ref", "--quiet", "HEAD"])?.trim()
                    != format!("refs/heads/{}", b.branch)
                || leg.branch_oid.is_empty()
                || branch_tip(&leg.repo, &b.branch) != leg.branch_oid
            {
                bail!("{}: branch changed since the merge check", leg_word(&leg.name));
            }
            if !git_read(
                &leg.path,
                &["status", "--porcelain=v1", "-uall", "--ignore-submodules=none", "-z"],
            )?
            .is_empty()
            {
                bail!("{}: uncommitted changes or untracked files", leg_word(&leg.name));
            }
        }
        if !b.has_root_leg() {
            // A folder workspace has no Git status for its container. Its copied
            // brief is disposable only while identical; all other stray files stay.
            for entry in std::fs::read_dir(&path)? {
                let entry = entry?;
                if legs.iter().any(|l| l.path == entry.path()) {
                    continue;
                }
                if entry.file_name() == "CLAUDE.md"
                    && entry.file_type()?.is_file()
                    && std::fs::read(entry.path())? == std::fs::read(repo.join("CLAUDE.md"))?
                {
                    continue;
                }
                if entry.file_name() == ".codex"
                    && entry.file_type()?.is_dir()
                    && std::fs::read_dir(entry.path())?.next().is_none()
                {
                    continue;
                }
                bail!(
                    "workspace container has an untracked or changed file: {}",
                    entry.file_name().to_string_lossy()
                );
            }
        }
        Ok(())
    })();
    if let Err(e) = preflight {
        return Eviction { evicted: false, trouble: Some(e.to_string()) };
    }
    let staged = root.join(format!(".evicted-{ticket}-{}", uuid::Uuid::new_v4()));
    if let Err(e) = std::fs::rename(&b.path, &staged) {
        return Eviction { evicted: false, trouble: Some(format!("cannot stage worktree: {e}")) };
    }
    // Each original path is now absent. Git unregisters it without touching the
    // staged files. If bookkeeping fails, retain the complete staged tree for
    // recovery rather than deleting the only directory it can help recover.
    for leg in legs.iter().rev() {
        let path = leg.path.to_string_lossy();
        let _ = unlock(&leg.repo, &leg.path);
        if let Err(e) = git(&leg.repo, &["worktree", "remove", "--force", &path]) {
            return Eviction {
                evicted: true,
                trouble: Some(format!(
                    "worktree cleanup failed; files retained at {}: {e}",
                    staged.display()
                )),
            };
        }
    }
    let trouble = std::fs::remove_dir_all(&staged)
        .err()
        .map(|e| format!("worktree freed; incomplete cleanup at {}: {e}", staged.display()));
    Eviction { evicted: true, trouble }
}

/// Step 3 of the teardown order: OUR audit, never git's inverted refusal.
/// Returns (modified+untracked count, human summary) — empty = clean.
pub fn audit(wt: &Path) -> Result<(usize, String)> {
    let out = git_read(wt, &["status", "--porcelain=v2", "-unormal", "-z"])?;
    let mut modified = 0usize;
    let mut untracked = 0usize;
    for line in out.split('\0').filter(|s| !s.is_empty()) {
        match line.as_bytes().first() {
            Some(b'?') => untracked += 1,
            Some(b'1') | Some(b'2') | Some(b'u') => modified += 1,
            _ => {}
        }
    }
    let n = modified + untracked;
    let summary = format!("{modified} modified, {untracked} untracked will be lost");
    Ok((n, summary))
}

/// Steps 1/2/4 of the teardown order (callers kill sessions first — step 0):
/// unlock → remove --force (single force defeats only the stale-lock refusal;
/// NEVER -f -f) → fallback rm -rf + prune.
pub fn remove(repo: &Path, wt: &Path) -> Result<()> {
    let _ = unlock(repo, wt);
    let wt_s = wt.to_string_lossy().into_owned();
    if git(repo, &["worktree", "remove", "--force", &wt_s]).is_err() {
        std::fs::remove_dir_all(wt).ok();
        git(repo, &["worktree", "prune"])?;
    }
    Ok(())
}

/// The archive's reclaim gate (T-278): does an archived ticket's worktree go?
/// Only a tree that exists to reclaim (`Attached`, or `Evicted` with the
/// branch still to delete — a provision in flight or failed is nobody's to
/// remove), only with a branch, only when its work has LANDED (`merged` is
/// `ticket_merged`'s answer, the card's and the DONE gate's), only with
/// nothing on the ticket holding a pane (the archive gate already refuses
/// an awake session; said again here so the rule reads whole), and never
/// while the bindings file is barred (D26: an unreadable file is no ground
/// for an irreversible move). Unmerged work keeps its worktree.
pub fn reclaim_on_archive(b: &Binding, merged: bool, awake: usize, barred: bool) -> bool {
    matches!(b.status, BindingStatus::Attached | BindingStatus::Evicted)
        && !b.branch.is_empty()
        && merged
        && awake == 0
        && !barred
}

/// Step 5: `-d` (if-merged); the `-D` escalation is a separate explicit call.
pub fn delete_branch(repo: &Path, branch: &str, force: bool) -> Result<()> {
    let flag = if force { "-D" } else { "-d" };
    git(repo, &["branch", flag, branch]).map(|_| ())
}

/// Steps 1/2/4/5 for every leg, then the container: the tree removed where
/// it stands, the branch deleted per `delete` (`Some(false)` is `-d`,
/// `Some(true)` the `-D` a discard confirmed, `None` keeps it). Children go
/// before the root leg — removing the meta's worktree first would take the
/// children's gitfiles with it and leave every child repo a prunable row —
/// and a folder container is a plain directory removed last. Returns
/// whether any leg's branch survived. Callers kill the sessions first
/// (step 0) and never call this while a live process has a leg as cwd.
pub fn teardown(
    ticket: ulid::Ulid,
    b: &Binding,
    legs: &[Leg],
    delete: &dyn Fn(&Leg) -> Option<bool>,
) -> bool {
    // Before first start the binding reserves a path but owns only refs.
    // An interrupted replay can also have some marked checkouts already.
    // Check all of them before removing a parent that contains its children.
    let attached = b.status == BindingStatus::Attached;
    let remove_trees = attached
        || (!b.path.is_symlink()
            && legs.iter().all(|leg| !leg.path.exists() || owns_checkout(leg, ticket, &b.branch)));
    let mut kept = false;
    for leg in legs.iter().rev() {
        if remove_trees && leg.path.is_dir() {
            let _ = remove(&leg.repo, &leg.path);
        }
        if !b.branch.is_empty() {
            if let Some(force) = delete(leg) {
                let _ = delete_branch(&leg.repo, &b.branch, force);
            }
            kept |= !branch_tip(&leg.repo, &b.branch).is_empty();
        }
    }
    if attached && !b.has_root_leg() && b.path.is_dir() {
        std::fs::remove_dir_all(&b.path).ok();
    }
    kept
}

// ---- legs: flags per repo, one answer per ticket ------------------------------

/// One repository's question for a flags pass: the base and upstream it is
/// judged against, and the legs of every ticket that has one there.
#[derive(Debug, Clone)]
pub struct RepoQuery {
    /// `""` is the root.
    pub name: String,
    pub repo: PathBuf,
    pub base: String,
    pub upstream: Option<String>,
    /// The repository's remote is a forge's (T-786): the counts follow the
    /// upstream where it moved past the base.
    pub forge: bool,
    pub inputs: Vec<FlagInput>,
}

/// That repository's answer: `compute_flags` as it was, tagged with the
/// query it answers.
#[derive(Debug, Clone)]
pub struct RepoSample {
    pub name: String,
    pub base: String,
    pub upstream: Option<String>,
    pub flags: WtFlags,
}

/// Sample each repository against the refs in its query.
pub fn compute_repo_flags(queries: &[RepoQuery]) -> Vec<RepoSample> {
    queries
        .iter()
        .map(|q| RepoSample {
            name: q.name.clone(),
            base: q.base.clone(),
            upstream: q.upstream.clone(),
            flags: compute_flags(&q.repo, &q.base, q.upstream.as_deref(), q.forge, &q.inputs),
        })
        .collect()
}

/// One leg's flags as the daemon keeps them between passes: the snapshot's
/// per-repo row, `ticket_merged`'s content memo, and `aggregate`'s input.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepoFlags {
    pub contributed: bool,
    pub recut: Option<Recut>,
    pub name: String,
    pub base: String,
    pub base_tip: String,
    /// The upstream `ahead` and `needs_rebase` were counted against where
    /// it is not `base` (T-786), else empty.
    pub counted: String,
    pub base_oid: String,
    pub tip: String,
    pub ahead: u32,
    pub merged: bool,
    pub needs_rebase: bool,
    pub conflict: bool,
    pub merged_in: String,
    pub merged_oid: String,
    pub content: Option<ContentSeen>,
    /// `Flags::unchecked`: unmerged for want of an answer, not by one
    /// (T-1064). A leg no query reached is unchecked too.
    pub unchecked: bool,
    /// Why the leg's last sample failed, when it did (T-754): git's words,
    /// or `not sampled` for a leg no query reached. Never a clean leg.
    pub trouble: Option<String>,
    /// `Flags::ff`: the branch holds everything the counted ref has.
    pub ff: bool,
    /// `Flags::moved_only`: the reflog says the tip only moved (T-1311).
    pub moved_only: bool,
}

impl RepoFlags {
    /// The branch has moved off the leg's creation base — there is work here
    /// to judge. A branch git no longer has is treated as touched too, so a
    /// lost branch keeps reading as it always did.
    pub fn touched(&self) -> bool {
        Recut::touched(&self.base_oid, &self.recut, &self.tip)
    }

    /// The ref the counts are against: the upstream where the leg was
    /// counted against one (T-786), else its base.
    pub fn against(&self) -> &str {
        if self.counted.is_empty() {
            &self.base
        } else {
            &self.counted
        }
    }

    /// One leg's answer out of a sample: the leg, the repository's sample
    /// it was asked in, and the ticket's row there. `content` is the
    /// sampler's memo, carried for the next pass.
    pub fn of(leg: &Leg, sample: &RepoSample, f: &Flags, branch: &str) -> Self {
        RepoFlags {
            name: leg.name.clone(),
            base: leg.base.clone(),
            base_tip: sample.flags.base_tip.clone(),
            counted: sample.flags.counted.clone(),
            base_oid: leg.base_oid.clone(),
            recut: leg.recut.clone(),
            tip: f.tip.clone(),
            ahead: f.ahead,
            merged: f.merged,
            needs_rebase: f.needs_rebase,
            conflict: sample.flags.conflicts.iter().any(|c| c == branch),
            merged_in: f.merged_in.clone(),
            merged_oid: f.merged_oid.clone(),
            content: f.seen.clone(),
            unchecked: f.unchecked,
            trouble: f.trouble.clone(),
            ff: f.ff,
            moved_only: f.moved_only,
            contributed: f.contributed,
        }
    }

    /// The branch came to its base with nothing of its own (T-740): a
    /// worker's `git rebase main` or `git pull` on a branch with no commits.
    /// Ancestry reads that as merged, since the tip left the creation base,
    /// and the crown heard a delivery from a worker still in its first turn.
    /// Between two samples the leg was unmerged and now reads merged.
    /// Either of two proofs identifies a move:
    ///
    /// - the reflog's (T-1311, T-1321): every step since the cut was a move
    ///   (`moved_only`), whatever the base or its upstream did in the
    ///   window, and however many samples read the leg touched before. One
    ///   form is `git fetch && git reset --hard origin/main` on an
    ///   untouched branch, whose fetch moves the upstream in the same
    ///   window; another a branch reset onto another ticket's unmerged
    ///   commit, which reads merged the sample its ancestry or patch lands,
    ///   its own tip standing still.
    /// - T-740's, for a repository whose reflog says nothing: an untouched
    ///   leg whose tip moved into the local base, which stood still, with
    ///   nothing of its own ahead. A merge moves the base, this moves the
    ///   branch; a base that moved in the same window is a merge this
    ///   cannot tell apart, and stays one.
    pub fn came_to_base(old: &RepoFlags, new: &RepoFlags) -> bool {
        let landed = !old.merged && !new.tip.is_empty() && new.merged;
        let local = !old.touched()
            && new.tip != old.tip
            && old.ahead == 0
            && new.merged_in.is_empty()
            && new.ahead == 0
            && !old.base_tip.is_empty()
            && new.base_tip == old.base_tip;
        landed && (new.moved_only || local)
    }

    /// Take the tip as the leg's creation base: untouched again, its flags
    /// what a branch freshly cut there reads, the ref it was merged in
    /// forgotten with the verdict that named it.
    pub fn rebase_on_tip(&mut self) {
        self.base_oid = self.tip.clone();
        self.merged = false;
        self.unchecked = false;
        self.needs_rebase = !self.ff;
        self.merged_in.clear();
        self.merged_oid.clear();
        self.content = None;
        self.moved_only = false;
    }

    /// The leg landed as `pr`, merged at its tip (T-739): merged, in the
    /// forge's words and at its merge commit, whichever road read the merge
    /// first (T-780) — a patch-id against `origin/main` is the same landing
    /// the PR names. True when the leg changed.
    ///
    /// A leg with no work of its own lands nothing (T-796): its tip is the
    /// commit it was cut at, which a fast-forward merged PR may name as its
    /// head, and the git road reads such a branch unmerged too.
    pub fn fold_forge_merge(&mut self, pr: &mesimon_core::forge::Pr) -> bool {
        if !self.touched() {
            return false;
        }
        let merged_in = format!("{} ({} {})", self.base, pr.forge.noun(), pr.label());
        let merged_oid =
            if pr.merge_oid.is_empty() { pr.head_oid.clone() } else { pr.merge_oid.clone() };
        if self.merged
            && !self.needs_rebase
            && self.merged_in == merged_in
            && self.merged_oid == merged_oid
        {
            return false;
        }
        self.merged = true;
        self.unchecked = false;
        self.needs_rebase = false;
        self.merged_in = merged_in;
        self.merged_oid = merged_oid;
        true
    }
}

/// The merge state as the agent tools spell it — `get_ticket`'s
/// `merge_state` and the crown's wake (T-469) — in precedence order: a
/// merged branch is merged whatever else is true of it.
pub fn merge_word(merged: bool, needs_rebase: bool, ahead: u32) -> &'static str {
    if merged {
        "merged"
    } else if needs_rebase {
        "needs_rebase"
    } else if ahead > 0 {
        "ahead"
    } else {
        "clean"
    }
}

/// The ticket's one answer over its legs — what the card, the DONE gate and
/// the train read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Aggregate {
    pub merged: bool,
    pub ahead: u32,
    pub needs_rebase: bool,
    pub conflict: bool,
    pub tip: String,
    pub base_tip: String,
    /// The upstream every leg was counted against (T-786), when they all
    /// were against the same one; empty otherwise.
    pub counted: String,
    pub merged_in: String,
    pub merged_oid: String,
    /// Unmerged only for want of an answer (T-1064): every judged leg that
    /// does not read merged is `unchecked`. No baseline for a landing.
    pub unchecked: bool,
}

/// Fold a ticket's legs into one answer. The legs that were TOUCHED judge
/// it: `merged` is every touched leg merged, `needs_rebase` any touched leg
/// behind its base. An untouched leg is silent — on a workspace most legs
/// never see a commit, and one whose base moved on has nothing to rebase.
/// With no leg touched every leg judges, which is exactly the single-leg
/// answer (`compute_flags` calls a fresh branch not merged: no work yet).
/// `ahead` sums the touched legs (T-1300): an untouched leg's count is
/// commits its cut carried past a base checkout behind it, never the
/// ticket's, and a ticket with no commits reads `clean`, not `ahead`, as the
/// DONE gate holds nothing for it. `tip` and `base_tip` join the legs' with `+`, so
/// a change in any leg is a change in the key the train and the refusal
/// memo hang off.
pub fn aggregate(legs: &[RepoFlags]) -> Aggregate {
    let touched: Vec<&RepoFlags> = legs.iter().filter(|l| l.touched()).collect();
    let judged: Vec<&RepoFlags> = if touched.is_empty() { legs.iter().collect() } else { touched };
    let merged = !judged.is_empty() && judged.iter().all(|l| l.merged);
    let landed = judged
        .iter()
        .find(|l| l.name.is_empty() && !l.merged_in.is_empty())
        .or_else(|| judged.iter().find(|l| !l.merged_in.is_empty()));
    Aggregate {
        merged,
        ahead: legs.iter().filter(|l| l.touched()).map(|l| l.ahead).sum(),
        needs_rebase: judged.iter().any(|l| l.needs_rebase),
        conflict: legs.iter().any(|l| l.conflict),
        tip: legs.iter().map(|l| l.tip.as_str()).collect::<Vec<_>>().join("+"),
        base_tip: legs.iter().map(|l| l.base_tip.as_str()).collect::<Vec<_>>().join("+"),
        counted: match legs.first() {
            Some(first) if legs.iter().all(|l| l.counted == first.counted) => first.counted.clone(),
            _ => String::new(),
        },
        merged_in: landed.map(|l| l.merged_in.clone()).unwrap_or_default(),
        merged_oid: landed.map(|l| l.merged_oid.clone()).unwrap_or_default(),
        unchecked: !merged
            && !judged.is_empty()
            && judged.iter().filter(|l| !l.merged).all(|l| l.unchecked),
    }
}

/// What merging the branch across its legs did, or why it could not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LegMerge {
    /// No leg's tip has left its creation base: nothing to merge yet.
    Nothing,
    /// Every touched leg is already an ancestor of its base.
    Already,
    /// Legs whose base moved past them, `(name, base)` each — judged before
    /// anything was written, so nothing was.
    NeedsRebase(Vec<(String, String)>),
    /// Fast-forwarded these legs, `(name, base)` each.
    Merged(Vec<(String, String)>),
    /// Landed `landed`, then `leg` refused with git's words; the legs before
    /// it stay merged and the next call continues from here.
    Refused {
        landed: Vec<(String, String)>,
        leg: String,
        base: String,
        error: String,
        full_disk: Option<PathBuf>,
    },
}

/// The branch's tip in each leg, for `merge_legs`.
pub fn leg_tips(legs: &[Leg], branch: &str) -> Vec<String> {
    legs.iter().map(|leg| branch_tip(&leg.repo, branch)).collect()
}

/// Merge `tips`, one a leg, ff-only, in leg order: every touched,
/// unmerged leg is judged ff-able first (or the answer is `NeedsRebase` and
/// nothing moves), then each is fast-forwarded into its own base. Not
/// atomic across repositories — git has no such thing — so a refusal
/// midway leaves the ticket half landed, and says so. Each git that can move
/// a base has `held` (`git_holding`). The branch is never read here: a base
/// goes to the tip its caller has on record, whatever was committed since.
pub fn merge_legs(legs: &[Leg], tips: &[String], held: Option<&std::fs::File>) -> LegMerge {
    let mut any_touched = false;
    let mut moved = Vec::new();
    let mut pending = Vec::new();
    for (leg, tip) in legs.iter().zip(tips) {
        if tip.is_empty() || !leg.touched(tip) {
            continue;
        }
        any_touched = true;
        let before = branch_tip(&leg.repo, &leg.base);
        // Whether the tip is in, and else whether the base can go to it.
        let within = ancestry(&leg.repo, tip, &before);
        let ahead = || ancestry(&leg.repo, &before, tip);
        match within.and_then(|within| if within { Some(None) } else { ahead().map(Some) }) {
            Some(None) => {}
            Some(Some(true)) => pending.push((leg, tip, before)),
            Some(Some(false)) => moved.push((leg.name.clone(), leg.base.clone())),
            None => {
                return LegMerge::Refused {
                    landed: Vec::new(),
                    leg: leg.name.clone(),
                    base: leg.base.clone(),
                    error: format!("git could not compare the branch with {}", leg.base),
                    full_disk: None,
                }
            }
        }
    }
    if !any_touched {
        return LegMerge::Nothing;
    }
    if !moved.is_empty() {
        return LegMerge::NeedsRebase(moved);
    }
    if pending.is_empty() {
        return LegMerge::Already;
    }
    let mut landed = Vec::new();
    for (leg, tip, before) in pending {
        let advance = (|| -> Result<()> {
            if branch_tip(&leg.repo, &leg.base) != before {
                bail!("{} moved after preflight; retry the fast-forward merge", leg.base);
            }
            ff_merge_holding(&leg.repo, tip, &leg.base, held)
        })();
        match advance {
            Ok(()) => landed.push((leg.name.clone(), leg.base.clone())),
            Err(e) => {
                return LegMerge::Refused {
                    landed,
                    leg: leg.name.clone(),
                    base: leg.base.clone(),
                    full_disk: e
                        .downcast_ref::<GitFailure>()
                        .filter(|g| storage_exhausted(&g.stderr))
                        .map(|g| g.directory.clone()),
                    error: e.to_string(),
                }
            }
        }
    }
    LegMerge::Merged(landed)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromotionResult {
    pub promoted: Vec<String>,
    pub refusal: Option<String>,
}

/// Promote a named integration ref in each repository to its own default
/// branch. Every leg is preflighted before writes; later I/O races can still
/// leave a reported partial promotion because Git has no multi-repository
/// transaction.
pub fn promote_to_main(repos: &[PathBuf], target: &str) -> PromotionResult {
    promote_to_main_with(repos, target, |_, _| {})
}

fn promote_to_main_with(
    repos: &[PathBuf],
    target: &str,
    mut before_leg: impl FnMut(usize, &Path),
) -> PromotionResult {
    let mut plan = Vec::new();
    for repo in repos {
        let label = repo.file_name().and_then(|n| n.to_str()).unwrap_or("root");
        let preflight = (|| -> Result<_> {
            if !valid_branch_name(repo, target) {
                bail!("invalid integration branch {target}");
            }
            let base = default_branch(repo)?;
            if base == target {
                bail!("integration branch is already the default branch");
            }
            let tip = branch_tip(repo, target);
            let before = branch_tip(repo, &base);
            if tip.is_empty() {
                bail!("integration branch {target} is missing");
            }
            if before.is_empty() {
                bail!("default branch {base} is missing");
            }
            if !ff_possible(repo, &tip, &before) {
                bail!("{base} has commits not in {target}; promotion must fast-forward");
            }
            merge_destination(repo, &base)?;
            Ok((repo.clone(), label.to_string(), base, before, tip))
        })();
        match preflight {
            Ok(leg) => plan.push(leg),
            Err(e) => {
                return PromotionResult {
                    promoted: Vec::new(),
                    refusal: Some(format!("{label}: {e}")),
                };
            }
        }
    }
    let mut promoted = Vec::new();
    for (index, (repo, label, base, before, tip)) in plan.into_iter().enumerate() {
        before_leg(index, &repo);
        let advance = (|| -> Result<()> {
            if branch_tip(&repo, &base) != before {
                bail!("{base} moved after preflight; retry the fast-forward promotion");
            }
            // Recheck cleanliness and locate the destination again, including
            // a default branch checked out in another linked worktree. Merge
            // the captured commit, not an integration ref that may have moved.
            let checkout = merge_destination(&repo, &base)?;
            ff_merge(&checkout.unwrap_or(repo.clone()), &tip, &base)
        })();
        match advance {
            Ok(()) => promoted.push(format!("{label}/{base}@{tip}")),
            Err(e) => {
                return PromotionResult {
                    promoted,
                    refusal: Some(format!(
                        "{label}/{base}: {}",
                        merge_refusal_detail(&e.to_string(), &base)
                    )),
                };
            }
        }
    }
    PromotionResult { promoted, refusal: None }
}

/// Validate every checkout of the destination, using the existing NUL-safe
/// worktree parser. Return its checkout so the fast-forward updates its index
/// and files too; an un-checked-out destination needs only a local ref update.
fn merge_destination(repo: &Path, branch: &str) -> Result<Option<PathBuf>> {
    let mut destination = None;
    for row in list_worktrees(repo)? {
        if row.branch.as_deref() != Some(branch) {
            continue;
        }
        if !git_read(&row.path, &["status", "--porcelain=v2", "-uall"])?.trim().is_empty() {
            bail!("uncommitted changes in the {branch} checkout — commit or stash them first");
        }
        if destination.replace(row.path).is_some() {
            bail!("{branch} is checked out more than once; leave one destination checkout");
        }
    }
    Ok(destination)
}

/// `(name, base)` pairs as a detail names them: the root's base bare, a
/// child's as `api/main`.
pub fn landed_words(pairs: &[(String, String)]) -> String {
    pairs
        .iter()
        .map(|(n, b)| if n.is_empty() { b.clone() } else { format!("{n}/{b}") })
        .collect::<Vec<_>>()
        .join(", ")
}

// ------------------------------------------------------------ init script

/// The checkout's init script (T-614), when the repository has one: a
/// regular file named `INIT_SCRIPT` at its root. Read from the CHECKOUT,
/// not the worktree, so a script a person is still trying out runs before
/// it is committed, and `doctor`'s "present" and the run agree; a worktree
/// cut from the default branch would hold the committed copy only.
pub fn init_script(repo: &Path) -> Option<PathBuf> {
    let p = repo.join(INIT_SCRIPT);
    p.is_file().then_some(p)
}

/// How long the init script may run before it is killed: ten minutes, a
/// cold `cargo build`'s worth, or the `MESIMON_WORKTREE_INIT_MS` seam.
pub fn init_timeout() -> Duration {
    std::env::var("MESIMON_WORKTREE_INIT_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .map(Duration::from_millis)
        .unwrap_or(Duration::from_secs(600))
}

/// What the journal keeps of a script's output: the LAST bytes of each
/// stream, where a failure says why.
const INIT_OUTPUT_CAP: usize = 32 * 1024;

/// One leg's run of the init script (T-614): which leg (`""` the root),
/// how it ended, and what it printed on both streams, for the journal.
#[derive(Debug, Clone)]
pub struct InitReport {
    pub leg: String,
    pub run: InitRun,
    pub output: String,
}

/// Drain one stream to its end off the polling loop, keeping the tail.
fn drain<R: Read + Send + 'static>(stream: Option<R>) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let Some(mut r) = stream else { return buf };
        let mut chunk = [0u8; 8192];
        loop {
            match r.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    buf.extend_from_slice(&chunk[..n]);
                    if buf.len() > INIT_OUTPUT_CAP {
                        let cut = buf.len() - INIT_OUTPUT_CAP;
                        buf.drain(..cut);
                    }
                }
            }
        }
        buf
    })
}

/// Run the checkout's init script in one leg of a fresh worktree (T-614),
/// or nothing when the checkout has none.
///
/// `launcher` is the pane's own prefix (`mesimon exec --env <file>`), so
/// the script gets the person's shell environment exactly as the agent
/// will, with `vars` — mesimon's own — applied last through `--set`;
/// empty, the script runs bare with `vars` in its environment (the unit
/// tests). `MESIMON_CHECKOUT` and `MESIMON_WORKTREE` are set here, per leg.
/// An executable file runs as it is, its shebang deciding; one without
/// the bit runs under `sh`, so a first try needs no `chmod`. The cwd is the
/// leg's worktree and stdin is closed. The script runs in a process group
/// of its own, and past `timeout` the whole group is killed — a `cargo
/// build` it started goes with it — and the run reads timed out.
pub fn run_init(
    launcher: &[String],
    leg: &Leg,
    vars: &[(String, String)],
    timeout: Duration,
) -> Option<InitReport> {
    let script = init_script(&leg.repo)?;
    let executable = std::fs::metadata(&script)
        .map(|m| std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o111 != 0)
        .unwrap_or(false);
    let mut env: Vec<(String, String)> = vars.to_vec();
    env.push(("MESIMON_CHECKOUT".into(), leg.repo.display().to_string()));
    env.push(("MESIMON_WORKTREE".into(), leg.path.display().to_string()));
    let script_s = script.display().to_string();
    let mut argv: Vec<String> = Vec::new();
    if !executable {
        argv.push("sh".into());
    }
    argv.push(script_s);
    let mut cmd = match launcher.split_first() {
        Some((exe, rest)) => {
            let mut c = Command::new(exe);
            c.args(rest);
            for (k, v) in &env {
                c.arg("--set").arg(format!("{k}={v}"));
            }
            c.arg("--");
            c.args(&argv);
            c
        }
        None => {
            let mut c = Command::new(&argv[0]);
            c.args(&argv[1..]);
            c.envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
            c
        }
    };
    cmd.current_dir(&leg.path).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let started = Instant::now();
    let report =
        |run: InitRun, output: String| Some(InitReport { leg: leg.name.clone(), run, output });
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let ms = started.elapsed().as_millis() as u64;
            eprintln!("could not start {}: {e}", script.display());
            return report(
                InitRun { exit: None, timed_out: false, ms },
                "The setup script couldn’t start.".into(),
            );
        }
    };
    let out = drain(child.stdout.take());
    let err = drain(child.stderr.take());
    let (status, timed_out) = loop {
        match child.try_wait() {
            Ok(Some(st)) => break (Some(st), false),
            Ok(None) => {}
            Err(_) => break (None, false),
        }
        if started.elapsed() >= timeout {
            // The group, not the pid: `mesimon exec` execs the script, so
            // the pid is the script's, but what it spawned is its own.
            // SAFETY: a plain signal to a process group this process
            // created; no memory is touched.
            unsafe {
                libc::kill(-(child.id() as i32), libc::SIGKILL);
            }
            let _ = child.kill();
            let _ = child.wait();
            break (None, true);
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let ms = started.elapsed().as_millis() as u64;
    let mut output = String::from_utf8_lossy(&out.join().unwrap_or_default()).into_owned();
    let errs = String::from_utf8_lossy(&err.join().unwrap_or_default()).into_owned();
    if !errs.is_empty() {
        if !output.is_empty() && !output.ends_with('\n') {
            output.push('\n');
        }
        output.push_str(&errs);
    }
    let exit = status.and_then(|st| st.code());
    report(InitRun { exit, timed_out, ms }, output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding(status: BindingStatus, branch: &str) -> Binding {
        Binding {
            path: PathBuf::from("/nowhere"),
            branch: branch.into(),
            base_oid: String::new(),
            branch_oid: String::new(),
            status,
            locked: false,
            repos: Vec::new(),
            recut: None,
            setup: None,
            init: None,
        }
    }

    #[test]
    fn archive_reclaims_only_a_landed_quiet_tree() {
        let attached = binding(BindingStatus::Attached, "msmn/T-1-x");
        assert!(reclaim_on_archive(&attached, true, 0, false), "merged, quiet: goes");
        assert!(!reclaim_on_archive(&attached, false, 0, false), "unmerged work stays");
        assert!(!reclaim_on_archive(&attached, true, 1, false), "a pane holds it");
        assert!(!reclaim_on_archive(&attached, true, 0, true), "barred bindings: nothing moves");
        // Evicted (dir already gone) still has a merged branch to delete.
        assert!(reclaim_on_archive(&binding(BindingStatus::Evicted, "msmn/T-1-x"), true, 0, false));
        // Nothing to reclaim: no branch, or a provision that is not a tree yet.
        assert!(!reclaim_on_archive(&binding(BindingStatus::Attached, ""), true, 0, false));
        for status in [
            BindingStatus::Queued,
            BindingStatus::Provisioning,
            BindingStatus::Error { stage: "add".into(), message: "x".into() },
        ] {
            assert!(!reclaim_on_archive(&binding(status, "msmn/T-1-x"), true, 0, false));
        }
    }

    fn scratch_repo(name: &str) -> Option<PathBuf> {
        if !have_git() {
            return None;
        }
        let dir = std::env::temp_dir().join(format!("msmn-wt-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        let run = |args: &[&str]| {
            let ok = Command::new("git").arg("-C").arg(&dir).args(args).output().unwrap();
            assert!(ok.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&ok.stderr));
        };
        run(&["init", "-q", "-b", "main"]);
        run(&["config", "user.email", "t@t"]);
        run(&["config", "user.name", "t"]);
        std::fs::write(dir.join("a.txt"), "hello\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-qm", "init"]);
        Some(dir)
    }

    /// A `staging` branch one commit ahead of `main`, `main` checked out.
    fn staged(repo: &Path) {
        testrepo::run(repo, &["branch", "staging"]);
        testrepo::run(repo, &["checkout", "-q", "staging"]);
        testrepo::commit(repo, "stage.txt", "staged\n", "staging change");
        testrepo::run(repo, &["checkout", "-q", "main"]);
    }

    #[test]
    fn promotion_fast_forwards_default_and_refuses_dirty_or_diverged_destinations() {
        let Some(repo) = scratch_repo("promote") else { return };
        staged(&repo);
        let result = promote_to_main(std::slice::from_ref(&repo), "staging");
        assert!(result.refusal.is_none(), "{result:?}");
        assert_eq!(result.promoted.len(), 1);
        assert!(result.promoted[0].contains("main@"));
        assert!(repo.join("stage.txt").exists());

        // A dirty checked-out destination is refused before any ref changes.
        std::fs::write(repo.join("a.txt"), "dirty\n").unwrap();
        let before = branch_tip(&repo, "main");
        let result = promote_to_main(std::slice::from_ref(&repo), "staging");
        assert!(result.refusal.as_deref().unwrap().contains("uncommitted changes"));
        assert_eq!(branch_tip(&repo, "main"), before);
        std::fs::remove_file(repo.join("a.txt")).unwrap();

        // A moved destination that is not an ancestor of staging is refused.
        testrepo::run(&repo, &["add", "a.txt"]);
        testrepo::run(&repo, &["commit", "-qm", "main only"]);
        let result = promote_to_main(std::slice::from_ref(&repo), "staging");
        assert!(result.refusal.as_deref().unwrap().contains("must fast-forward"));
        std::fs::remove_dir_all(&repo).ok();
    }

    #[test]
    fn promotion_preflights_all_repository_legs_before_writing_any() {
        let Some(first) = scratch_repo("promote-first") else { return };
        let Some(second) = scratch_repo("promote-second") else { return };
        staged(&first);
        staged(&second);
        std::fs::write(second.join("a.txt"), "dirty\n").unwrap();
        let before = branch_tip(&first, "main");
        let result = promote_to_main(&[first.clone(), second.clone()], "staging");
        assert!(result.promoted.is_empty());
        assert!(result.refusal.as_deref().unwrap().contains("uncommitted changes"));
        assert_eq!(branch_tip(&first, "main"), before, "first leg must not advance");
        std::fs::remove_dir_all(first).ok();
        std::fs::remove_dir_all(second).ok();
    }

    #[test]
    fn ticket_merge_updates_linked_staging_and_refuses_its_dirty_checkout() {
        let Some(repo) = scratch_repo("merge-linked-staging") else { return };
        let main = branch_tip(&repo, "main");
        testrepo::run(&repo, &["branch", "staging"]);
        testrepo::run(&repo, &["tag", "staging"]);
        testrepo::run(&repo, &["tag", "topic"]);
        let dir = tempfile::tempdir().unwrap();
        let staging = dir.path().join("staging\ncheckout");
        let topic = dir.path().join("topic");
        testrepo::run(&repo, &["worktree", "add", staging.to_str().unwrap(), "staging"]);
        testrepo::run(&repo, &["worktree", "add", "-b", "topic", topic.to_str().unwrap(), "main"]);
        testrepo::commit(&topic, "batch.txt", "batch\n", "ticket work");
        let tip = branch_tip(&repo, "topic");
        let legs = [Leg {
            recut: None,
            name: String::new(),
            repo: repo.clone(),
            path: topic,
            base: "staging".into(),
            base_oid: main.clone(),
            branch_oid: main.clone(),
        }];
        std::fs::write(staging.join("dirty.txt"), "keep\n").unwrap();
        assert!(
            matches!(merge_legs(&legs, &leg_tips(&legs, "topic"), None), LegMerge::Refused { landed, error, .. }
            if landed.is_empty() && error.contains("uncommitted changes"))
        );
        assert_eq!(branch_tip(&repo, "staging"), main);
        assert_eq!(std::fs::read_to_string(staging.join("dirty.txt")).unwrap(), "keep\n");
        std::fs::remove_file(staging.join("dirty.txt")).unwrap();
        assert!(matches!(merge_legs(&legs, &leg_tips(&legs, "topic"), None), LegMerge::Merged(_)));
        assert_eq!(branch_tip(&repo, "staging"), tip);
        assert_eq!(std::fs::read_to_string(staging.join("batch.txt")).unwrap(), "batch\n");
        assert_eq!(branch_tip(&repo, "main"), main, "board checkout stays on main");
        assert!(!repo.join("batch.txt").exists());
        assert!(matches!(merge_legs(&legs, &leg_tips(&legs, "topic"), None), LegMerge::Already));
        std::fs::remove_dir_all(repo).ok();
    }

    #[test]
    fn promotion_updates_a_linked_destination_using_the_preflighted_commit() {
        let Some(repo) = scratch_repo("promote-linked") else { return };
        testrepo::run(&repo, &["tag", "staging"]); // Same-named tag must not win.
        testrepo::run(&repo, &["checkout", "-qb", "staging"]);
        testrepo::commit(&repo, "batch.txt", "batch\n", "batch");
        let tip = branch_tip(&repo, "staging");
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("main\ncheckout");
        testrepo::run(&repo, &["worktree", "add", destination.to_str().unwrap(), "main"]);
        std::fs::write(destination.join("dirty.txt"), "keep\n").unwrap();
        let result = promote_to_main(std::slice::from_ref(&repo), "staging");
        assert!(result.refusal.as_deref().unwrap().contains("uncommitted"));
        std::fs::remove_file(destination.join("dirty.txt")).unwrap();
        let result = promote_to_main_with(std::slice::from_ref(&repo), "staging", |_, repo| {
            testrepo::commit(repo, "later.txt", "later\n", "after preflight");
        });
        assert!(result.refusal.is_none(), "{result:?}");
        assert_eq!(branch_tip(&repo, "main"), tip);
        assert!(result.promoted[0].ends_with(&tip));
        assert!(destination.join("batch.txt").exists());
        assert!(!destination.join("later.txt").exists());
        std::fs::remove_dir_all(&repo).ok();
    }

    #[test]
    fn promotion_reports_a_later_leg_race_after_an_earlier_leg_landed() {
        let Some(first) = scratch_repo("promote-race-first") else { return };
        let Some(second) = scratch_repo("promote-race-second") else { return };
        staged(&first);
        staged(&second);
        let result =
            promote_to_main_with(&[first.clone(), second.clone()], "staging", |index, repo| {
                if index == 1 {
                    std::fs::write(repo.join("raced.txt"), "main moved after preflight\n").unwrap();
                    testrepo::run(repo, &["add", "."]);
                    testrepo::run(repo, &["commit", "-qm", "concurrent main change"]);
                }
            });
        assert_eq!(
            result.promoted.len(),
            1,
            "the first leg landed before the later race: {result:?}"
        );
        assert!(
            result.refusal.as_deref().is_some_and(|why| why.contains("fast-forward")),
            "{result:?}"
        );
        assert!(first.join("stage.txt").exists());
        assert!(!second.join("stage.txt").exists());
        std::fs::remove_dir_all(first).ok();
        std::fs::remove_dir_all(second).ok();
    }

    /// The recovery that makes a lost worktrees.json survivable: git still
    /// knows the path and branch, and our marker still names the ticket.
    #[test]
    fn rebuild_from_disk_recovers_bindings_from_markers() {
        let Some(repo) = scratch_repo("rebuild") else { return };
        let root = repo.join("_wtroot");
        std::fs::create_dir_all(&root).unwrap();
        let b = provision(&repo, &root, ulid::Ulid(1), "T-1", "Fix thing", false, None).unwrap();

        let rebuilt = rebuild_from_disk(&repo, &repo.join("_wtroot"));
        let got = rebuilt.get(&ulid::Ulid(1)).expect("ticket recovered from its marker");
        assert_eq!(got.branch, b.branch);
        assert_eq!(got.path, b.path);
        assert_eq!(got.status, BindingStatus::Attached);
        assert!(!got.base_oid.is_empty(), "merge-base recovers the diff base");
        std::fs::remove_dir_all(&repo).ok();
    }

    /// A worktree that is not ours is never claimed (D26, fail closed): no
    /// marker, no adoption, even inside our own repo.
    #[test]
    fn rebuild_ignores_worktrees_without_our_marker() {
        let Some(repo) = scratch_repo("rebuildforeign") else { return };
        let foreign = repo.join("_foreign");
        let ok = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["worktree", "add", "--quiet", foreign.to_str().unwrap(), "-b", "msmn/hand-made"])
            .output()
            .unwrap();
        assert!(ok.status.success(), "{}", String::from_utf8_lossy(&ok.stderr));
        assert!(rebuild_from_disk(&repo, &repo.join("_wtroot")).is_empty(), "no marker, no claim");
        std::fs::remove_dir_all(&repo).ok();
    }

    /// Every existing user's worktrees.json is a bare ULID-keyed map; it must
    /// keep loading, and what we write must load back.
    #[test]
    fn bindings_accept_legacy_and_versioned_shapes() {
        let legacy = r#"{"00000000000000000000000001":{"path":"/tmp/x","branch":"msmn/T-1-x",
            "base_oid":"a","branch_oid":"b","status":{"status":"attached"}}}"#;
        let b = parse_bindings(legacy).expect("legacy bare map still loads");
        assert_eq!(b.len(), 1);

        let versioned = serde_json::to_string(&BindingsFile {
            schema_version: BINDINGS_SCHEMA,
            bindings: b.clone(),
        })
        .unwrap();
        assert_eq!(parse_bindings(&versioned).unwrap().len(), 1);

        // A newer file is refused with its version, not treated as garbage.
        let future = versioned
            .replace(&format!("\"schema_version\":{BINDINGS_SCHEMA}"), "\"schema_version\":99");
        assert_eq!(parse_bindings(&future).unwrap_err().0, Some(99));
    }

    #[test]
    fn reconcile_interrupted_settles_stuck_statuses() {
        let Some(repo) = scratch_repo("reconcile") else { return };
        let root = repo.join("_wtroot");
        std::fs::create_dir_all(&root).unwrap();

        // Fully-landed provision, but the binding was persisted still
        // Provisioning (daemon died between the worktree add and the ack).
        let done = provision(&repo, &root, ulid::Ulid(1), "T-1", "Landed", false, None).unwrap();
        let mut bindings = Bindings::new();
        bindings
            .insert(ulid::Ulid(1), Binding { status: BindingStatus::Provisioning, ..done.clone() });
        // Branch exists, dir never landed → replay via the evicted path.
        let evicted = provision(&repo, &root, ulid::Ulid(2), "T-2", "Half", false, None).unwrap();
        remove(&repo, &evicted.path).unwrap();
        bindings
            .insert(ulid::Ulid(2), Binding { status: BindingStatus::Queued, ..evicted.clone() });
        // Nothing landed (queue_provision's placeholder) → binding drops.
        bindings.insert(
            ulid::Ulid(3),
            Binding {
                path: PathBuf::new(),
                branch: String::new(),
                base_oid: String::new(),
                branch_oid: String::new(),
                status: BindingStatus::Queued,
                locked: false,
                repos: Vec::new(),
                recut: None,
                setup: None,
                init: None,
            },
        );
        // Dir exists but is not ours (no marker) → fail closed.
        let foreign = root.join("foreign");
        std::fs::create_dir_all(&foreign).unwrap();
        bindings.insert(
            ulid::Ulid(4),
            Binding {
                path: foreign,
                branch: "msmn/T-4-x".into(),
                base_oid: String::new(),
                branch_oid: String::new(),
                status: BindingStatus::Provisioning,
                locked: false,
                repos: Vec::new(),
                recut: None,
                setup: None,
                init: None,
            },
        );
        // Attached stays untouched.
        let ok = provision(&repo, &root, ulid::Ulid(5), "T-5", "Fine", false, None).unwrap();
        bindings.insert(ulid::Ulid(5), ok.clone());

        assert!(reconcile_interrupted(&repo, &mut bindings));
        assert_eq!(bindings[&ulid::Ulid(1)].status, BindingStatus::Attached);
        assert_eq!(bindings[&ulid::Ulid(2)].status, BindingStatus::Evicted);
        assert!(!bindings.contains_key(&ulid::Ulid(3)));
        assert!(matches!(bindings[&ulid::Ulid(4)].status, BindingStatus::Error { .. }));
        assert_eq!(bindings[&ulid::Ulid(5)].status, BindingStatus::Attached);
        // Second pass is a no-op.
        assert!(!reconcile_interrupted(&repo, &mut bindings));

        std::fs::remove_dir_all(&repo).ok();
    }

    /// What Setup reads a folder as (T-2134): a plain folder and a
    /// repository with no commits give no worktree, a folder that holds
    /// repositories does, and looking makes no repository and no commit.
    #[test]
    fn a_folder_says_whether_a_worktree_can_be_cut_there() {
        let Some(repo) = scratch_repo("folder-kind") else { return };
        let run = |dir: &Path, args: &[&str]| {
            let ok = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
            assert!(ok.status.success(), "{}", String::from_utf8_lossy(&ok.stderr));
        };
        assert_eq!(folder(&repo), Folder::Worktrees);
        // An orphan branch beside a main that has commits is still cut there.
        run(&repo, &["checkout", "-q", "--orphan", "fresh"]);
        assert_eq!(folder(&repo), Folder::Worktrees);
        run(&repo, &["branch", "-q", "-D", "main"]);
        assert_eq!(folder(&repo), Folder::NoCommits);
        std::fs::remove_dir_all(&repo).ok();

        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("demo");
        std::fs::create_dir_all(plain.join("src")).unwrap();
        assert_eq!(folder(&plain), Folder::NoRepo);
        assert!(!plain.join(".git").exists(), "looking made no repository");
        // A folder workspace: one child repository is enough, born or not.
        std::fs::create_dir_all(plain.join("api")).unwrap();
        run(&plain.join("api"), &["init", "-q"]);
        assert_eq!(folder(&plain), Folder::Worktrees);
        assert_eq!(folder(&plain.join("api")), Folder::NoCommits);
    }

    /// A repository with no commits, or one on no branch, is refused in
    /// words that say the fix (T-777), never git's `ambiguous argument
    /// 'HEAD'`, and nothing is written.
    #[test]
    fn provision_refuses_an_unborn_or_detached_base_in_plain_words() {
        let Some(repo) = scratch_repo("unborn") else { return };
        let root = repo.join("_wtroot");
        std::fs::create_dir_all(&root).unwrap();
        let run = |args: &[&str]| {
            let ok = Command::new("git").arg("-C").arg(&repo).args(args).output().unwrap();
            assert!(ok.status.success(), "{}", String::from_utf8_lossy(&ok.stderr));
        };
        run(&["checkout", "-q", "--detach"]);
        run(&["branch", "-q", "-D", "main"]);
        let (stage, message) =
            provision(&repo, &root, ulid::Ulid(1), "T-1", "x", false, None).unwrap_err();
        assert_eq!((stage.as_str(), message.as_str()), ("precheck", DETACHED_HEAD));

        // Unborn: HEAD names a branch with no commits on it.
        run(&["checkout", "-q", "--orphan", "trunk"]);
        let (stage, message) =
            provision(&repo, &root, ulid::Ulid(1), "T-1", "x", false, None).unwrap_err();
        assert_eq!(stage, "precheck");
        assert_eq!(message, "no commits on trunk yet — make a first commit, then start again");
        assert!(std::fs::read_dir(&root).unwrap().next().is_none(), "nothing written");
        std::fs::remove_dir_all(&repo).ok();
    }

    #[test]
    fn provision_merge_teardown_roundtrip() {
        let Some(repo) = scratch_repo("round") else { return };
        let root = repo.join("_wtroot");
        std::fs::create_dir_all(&root).unwrap();

        let b = provision(&repo, &root, ulid::Ulid(1), "T-1", "Fix thing", false, None).unwrap();
        assert_eq!(b.branch, "msmn/T-1-fix-thing");
        assert!(b.path.join("a.txt").is_file());
        assert_eq!(b.status, BindingStatus::Attached);

        // Marker written and readable.
        let marker = git_read(&b.path, &["rev-parse", "--git-path", "mesimon-ticket"]).unwrap();
        let mp = PathBuf::from(marker.trim());
        let mp = if mp.is_absolute() { mp } else { b.path.join(mp) };
        assert!(std::fs::read_to_string(mp).unwrap().starts_with(&ulid::Ulid(1).to_string()));

        // Same branch again refuses at precheck.
        let e =
            provision(&repo, &root, ulid::Ulid(2), "T-1", "Fix thing", false, None).unwrap_err();
        assert_eq!(e.0, "precheck");

        // The same ticket again adopts its own tree (T-793): a daemon that
        // stopped mid-provision persisted a blank binding, the restart
        // dropped it, and the next spawn found the tree it had cut.
        let mut bindings = Bindings::new();
        let blank = Binding {
            path: PathBuf::new(),
            branch: String::new(),
            base_oid: String::new(),
            branch_oid: String::new(),
            status: BindingStatus::Provisioning,
            locked: false,
            repos: Vec::new(),
            recut: None,
            setup: None,
            init: None,
        };
        bindings.insert(ulid::Ulid(1), blank);
        reconcile_interrupted(&repo, &mut bindings);
        assert!(!bindings.contains_key(&ulid::Ulid(1)), "a blank binding is dropped");
        let again =
            provision(&repo, &root, ulid::Ulid(1), "T-1", "Fix thing", false, None).unwrap();
        assert_eq!(
            (&again.path, &again.branch, &again.base_oid, &again.branch_oid),
            (&b.path, &b.branch, &b.base_oid, &b.branch_oid)
        );
        assert_eq!(again.status, BindingStatus::Attached);

        // Commit in the worktree → merge check clean → merge into main.
        std::fs::write(b.path.join("b.txt"), "wt\n").unwrap();
        let run_wt = |args: &[&str]| {
            let ok = Command::new("git").arg("-C").arg(&b.path).args(args).output().unwrap();
            assert!(ok.status.success(), "{}", String::from_utf8_lossy(&ok.stderr));
        };
        run_wt(&["add", "."]);
        run_wt(&["commit", "-qm", "wt work"]);
        assert!(!is_merged(&repo, &b.branch, "main"));
        assert!(ff_possible(&repo, &b.branch, "main"));
        ff_merge(&repo, &b.branch, "main").unwrap();
        assert!(is_merged(&repo, &b.branch, "main"));
        assert!(repo.join("b.txt").is_file());

        // Clean teardown: audit clean → remove → branch -d succeeds (merged).
        let (n, _) = audit(&b.path).unwrap();
        assert_eq!(n, 0);
        remove(&repo, &b.path).unwrap();
        assert!(!b.path.exists());
        delete_branch(&repo, &b.branch, false).unwrap();

        std::fs::remove_dir_all(&repo).ok();
    }

    #[test]
    fn conflict_detected_and_dirty_audit_counts() {
        let Some(repo) = scratch_repo("conf") else { return };
        let root = repo.join("_wtroot");
        std::fs::create_dir_all(&root).unwrap();
        let b = provision(&repo, &root, ulid::Ulid(3), "T-3", "clash", false, None).unwrap();

        // Diverge: same file changed on main and on the branch.
        std::fs::write(repo.join("a.txt"), "main side\n").unwrap();
        let run = |d: &Path, args: &[&str]| {
            let ok = Command::new("git").arg("-C").arg(d).args(args).output().unwrap();
            assert!(ok.status.success(), "{}", String::from_utf8_lossy(&ok.stderr));
        };
        testrepo::run(&repo, &["commit", "-aqm", "main change"]);
        std::fs::write(b.path.join("a.txt"), "branch side\n").unwrap();
        run(&b.path, &["commit", "-aqm", "branch change"]);

        // Main moved → no fast-forward → the agent-rebase stage, never a
        // merge commit or an in-repo conflict.
        assert!(!ff_possible(&repo, &b.branch, "main"));
        assert!(ff_merge(&repo, &b.branch, "main").is_err());

        // Dirty worktree audit counts the stray file.
        std::fs::write(b.path.join("stray.txt"), "x").unwrap();
        let (n, summary) = audit(&b.path).unwrap();
        assert_eq!(n, 1, "{summary}");

        std::fs::remove_dir_all(&repo).ok();
    }

    #[test]
    fn git_storage_diagnostics_cover_linux_and_macos_quotas() {
        for reason in ["No space left on device", "Disk quota exceeded", "Disc quota exceeded"] {
            assert!(storage_exhausted(&format!(
                "fatal: unable to create 'ORIG_HEAD.lock': {reason}"
            )));
            assert!(storage_exhausted(&format!(
                "remote: error: cannot lock ref: {reason}\nerror: push failed"
            )));
            assert!(!storage_exhausted(&format!(
                "error: untracked files would be overwritten:\n\tfile: {reason}\nAborting"
            )));
        }
        assert!(!storage_exhausted("fatal: cannot lock 'ORIG_HEAD.lock': File exists"));
    }

    #[test]
    fn dirty_main_checkout_refusal_maps_to_one_line() {
        // Keep the actionable advice and Git's specific files/reason,
        // all on one line for the status line and train diagnostics.
        let raw = "git merge failed: error: Your local changes to the following files \
                   would be overwritten by merge:\n\ta.txt\nPlease commit your changes \
                   or stash them before you merge.\nAborting";
        let d = merge_refusal_detail(raw, "main");
        assert!(!d.contains('\n') && !d.contains('\t'));
        assert!(d.contains("uncommitted changes in the main checkout"));
        assert!(d.contains("would be overwritten by merge: a.txt"), "{d}");
        assert_eq!(merge_refusal_detail("boom\nline two", "main"), "boom line two");
        assert_eq!(
            merge_refusal_detail("  \n ", "main"),
            "the main checkout refused the fast-forward",
            "a wordless refusal still says something: the notice hangs off this"
        );

        // The real thing: ff-able branch, dirty base checkout on overlapping
        // files — git refuses the ff, and the mapped detail keeps its reason.
        let Some(repo) = scratch_repo("dirtymain") else { return };
        let root = repo.join("_wtroot");
        std::fs::create_dir_all(&root).unwrap();
        let b = provision(&repo, &root, ulid::Ulid(9), "T-9", "dirty", false, None).unwrap();
        let run = |d: &Path, args: &[&str]| {
            let ok = Command::new("git").arg("-C").arg(d).args(args).output().unwrap();
            assert!(ok.status.success(), "{}", String::from_utf8_lossy(&ok.stderr));
        };
        std::fs::write(b.path.join("a.txt"), "branch side\n").unwrap();
        run(&b.path, &["commit", "-aqm", "branch change"]);
        std::fs::write(repo.join("a.txt"), "uncommitted main edit\n").unwrap();
        assert!(ff_possible(&repo, &b.branch, "main"));
        let err = ff_merge(&repo, &b.branch, "main").unwrap_err();
        let mapped = merge_refusal_detail(&err.to_string(), "main");
        assert!(mapped.contains("uncommitted changes"), "unexpected: {mapped}");

        std::fs::remove_dir_all(&repo).ok();
    }

    #[test]
    fn lock_sweep_only_touches_dead_mesimon_locks() {
        let Some(repo) = scratch_repo("lock") else { return };
        let root = repo.join("_wtroot");
        std::fs::create_dir_all(&root).unwrap();
        let b = provision(&repo, &root, ulid::Ulid(4), "T-4", "locked", false, None).unwrap();

        // Foreign lock reason survives the sweep.
        let wt_s = b.path.to_string_lossy().into_owned();
        git(&repo, &["worktree", "lock", "--reason", "user: keep out", &wt_s]).unwrap();
        sweep_stale_locks(&repo).unwrap();
        let rows = list_worktrees(&repo).unwrap();
        let row = rows.iter().find(|r| r.path == b.path).unwrap();
        assert!(row.locked_reason.is_some(), "foreign lock must survive");
        unlock(&repo, &b.path).unwrap();

        // Dead-pid mesimon lock is swept.
        lock(&repo, &b.path, "T-4", uuid::Uuid::nil(), 9_999_999).unwrap();
        sweep_stale_locks(&repo).unwrap();
        let rows = list_worktrees(&repo).unwrap();
        let row = rows.iter().find(|r| r.path == b.path).unwrap();
        assert!(row.locked_reason.is_none(), "dead mesimon lock must sweep");

        std::fs::remove_dir_all(&repo).ok();
    }

    #[test]
    fn duplicate_branch_scan() {
        let rows = vec![
            WtRow { path: "/a".into(), branch: Some("msmn/T-1-x".into()), ..Default::default() },
            WtRow { path: "/b".into(), branch: Some("msmn/T-1-x".into()), ..Default::default() },
            WtRow { path: "/c".into(), branch: Some("msmn/T-2-y".into()), ..Default::default() },
        ];
        let dup = branch_conflicts(&rows);
        assert_eq!(dup, vec!["msmn/T-1-x".to_string()]);
    }

    #[test]
    fn worktreeinclude_patterns() {
        assert!(pattern_matches(".env", ".env"));
        assert!(pattern_matches(".env", "sub/.env")); // unanchored bare name
        assert!(pattern_matches("*.local", "conf.local"));
        assert!(pattern_matches("**/secret.json", "a/b/secret.json"));
        assert!(pattern_matches("vendor/", "vendor/pkg/x.go"));
        assert!(!pattern_matches("*.local", "conf.remote"));
        assert!(!pattern_matches("vendor/", "notvendor/x"));
    }

    #[test]
    fn include_copies_matching_ignored_files() {
        let Some(repo) = scratch_repo("inc") else { return };
        std::fs::write(repo.join(".gitignore"), ".env\nnode_modules/\n").unwrap();
        std::fs::write(repo.join(".worktreeinclude"), ".env\n").unwrap();
        std::fs::write(repo.join(".env"), "SECRET=1\n").unwrap();
        std::fs::create_dir_all(repo.join("node_modules")).unwrap();
        std::fs::write(repo.join("node_modules/big.js"), "x").unwrap();
        let run = |args: &[&str]| {
            let ok = Command::new("git").arg("-C").arg(&repo).args(args).output().unwrap();
            assert!(ok.status.success());
        };
        run(&["add", ".gitignore", ".worktreeinclude"]);
        run(&["commit", "-qm", "ignore"]);

        let root = repo.join("_wtroot");
        std::fs::create_dir_all(&root).unwrap();
        let b = provision(&repo, &root, ulid::Ulid(5), "T-5", "env", false, None).unwrap();
        assert_eq!(std::fs::read_to_string(b.path.join(".env")).unwrap(), "SECRET=1\n");
        // Not in .worktreeinclude → not copied.
        assert!(!b.path.join("node_modules/big.js").exists());

        std::fs::remove_dir_all(&repo).ok();
    }

    /// T-225: the remote's HEAD is read off the remote the branch tracks —
    /// or the only remote there is — not a literal `origin`. A clone with
    /// `-o gitlab` whose origin defaults to `trunk` while a local `main` also
    /// exists used to answer `main`.
    #[test]
    fn default_branch_reads_the_head_of_the_remote_the_checkout_uses() {
        let Some(bare_src) = scratch_repo("dfltsrc") else { return };
        let run = |d: &Path, args: &[&str]| {
            let out = Command::new("git").arg("-C").arg(d).args(args).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        // The source's default branch is `trunk`; `main` exists there too.
        run(&bare_src, &["branch", "-m", "main", "trunk"]);
        run(&bare_src, &["branch", "main"]);
        let clone = bare_src.with_file_name("msmn-wt-dfltclone");
        std::fs::remove_dir_all(&clone).ok();
        run(
            &bare_src,
            &["clone", "-q", "-o", "gitlab", bare_src.to_str().unwrap(), clone.to_str().unwrap()],
        );
        assert_eq!(default_branch(&clone).unwrap(), "trunk", "the remote's HEAD, via `gitlab`");
        // With no tracking on the checked-out branch, the sole remote is asked.
        run(&clone, &["checkout", "-q", "-b", "local-only"]);
        assert_eq!(default_branch(&clone).unwrap(), "trunk");
        // No remote HEAD anywhere: the ladder falls to a local `main`.
        run(&clone, &["branch", "main"]);
        run(&clone, &["remote", "rm", "gitlab"]);
        assert_eq!(default_branch(&clone).unwrap(), "main");
        std::fs::remove_dir_all(&clone).ok();
        std::fs::remove_dir_all(&bare_src).ok();
    }

    /// A shell over one scratch repo: run git, commit a file, ask the flags.
    struct Repo {
        dir: PathBuf,
    }

    impl Repo {
        fn new(name: &str) -> Option<Self> {
            scratch_repo(name).map(|dir| Repo { dir })
        }
        fn run(&self, args: &[&str]) {
            let out = Command::new("git").arg("-C").arg(&self.dir).args(args).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        }
        fn commit(&self, file: &str, body: &str, msg: &str) {
            std::fs::write(self.dir.join(file), body).unwrap();
            self.run(&["add", "."]);
            self.run(&["commit", "-qm", msg]);
        }
        /// The flags for one branch, judged against `main` (and an upstream
        /// where the test made one), starting from `seen`.
        fn flags(&self, branch: &str, upstream: Option<&str>, seen: Option<ContentSeen>) -> Flags {
            let base_oid = branch_tip(&self.dir, "main");
            let inputs = vec![FlagInput {
                landing_tip: None,
                recut: None,
                ticket: ulid::Ulid(1),
                branch: branch.to_string(),
                base_oid,
                seen,
                since: String::new(),
            }];
            let got = compute_flags(&self.dir, "main", upstream, false, &inputs);
            got.flags.into_iter().next().expect("one binding, one answer")
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.dir).ok();
        }
    }

    /// The ticket's case (T-267): the PR was squashed, so not one of the
    /// branch's commits is an ancestor of anything — and the work is still up
    /// there. `is_merged` says no and must; the flags say yes and name the
    /// commit that carries it.
    #[test]
    fn a_squash_merged_branch_reads_merged() {
        let Some(r) = Repo::new("squash") else { return };
        // Two commits on the branch, so the squash is a real one.
        r.run(&["checkout", "-q", "-b", "work"]);
        r.commit("b.txt", "one\n", "b");
        r.commit("c.txt", "two\n", "c");
        // A branch nobody merged, cut from the same place.
        r.run(&["checkout", "-q", "main"]);
        r.run(&["checkout", "-q", "-b", "other"]);
        r.commit("d.txt", "other\n", "d");
        r.run(&["checkout", "-q", "main"]);
        r.run(&["merge", "-q", "--squash", "work"]);
        r.run(&["commit", "-qm", "work (#12)"]);

        assert!(!is_merged(&r.dir, "work", "main"), "a squash leaves no ancestor behind");
        let landed = content_merged(&r.dir, "work", "main", 0).expect("the patch is on main");
        assert_eq!(landed, branch_tip(&r.dir, "main"), "the squash commit is what carries it");

        let f = r.flags("work", None, None);
        assert!(f.merged, "the branch reads merged");
        assert_eq!(f.merged_in, "main");
        assert_eq!(f.merged_oid, landed);
        assert!(!f.needs_rebase, "and stops asking for a rebase");
        assert!(f.ahead > 0, "its own commits are still ahead — that is the point");

        let other = r.flags("other", None, None);
        assert!(!other.merged && other.needs_rebase, "the branch nobody merged is untouched");
        assert!(content_merged(&r.dir, "other", "main", 0).is_none());
    }

    /// T-937: a sample judges the tips it captured, whatever moves while it
    /// runs, and the next sample reads the newer ones. Three moves between
    /// the read and the judgment, each one a by-name question answered from
    /// the moved ref and filed under the captured tips: the branch
    /// fast-forwarded into the base (the counts, `came_to_base`'s window),
    /// the branch moving on before the patch comparison, and the target
    /// taking the squash before it.
    #[test]
    fn a_sample_judges_the_tips_it_captured() {
        let Some(r) = Repo::new("captured") else { return };
        let tip = |b: &str| branch_tip(&r.dir, b);
        let input = |branch: &str, base_oid: &str, seen: Option<ContentSeen>| FlagInput {
            landing_tip: None,
            recut: None,
            ticket: ulid::Ulid(1),
            branch: branch.to_string(),
            base_oid: base_oid.to_string(),
            seen,
            since: String::new(),
        };
        let judge = |captured, i: &FlagInput| {
            compute_flags_on(&r.dir, "main", None, false, std::slice::from_ref(i), captured)
        };
        let sample =
            |i: &FlagInput| compute_flags(&r.dir, "main", None, false, std::slice::from_ref(i));
        let one = |w: WtFlags| w.flags.into_iter().next().expect("one binding, one answer");

        // The counts: captured before the branch is fast-forwarded into main.
        let a = tip("main");
        r.run(&["checkout", "-q", "-b", "ff"]);
        r.commit("ff.txt", "ff\n", "ff");
        let b = tip("ff");
        r.run(&["checkout", "-q", "main"]);
        let captured = branch_tips(&r.dir, None);
        r.run(&["merge", "-q", "--ff-only", "ff"]);
        let w = judge(captured, &input("ff", &a, None));
        assert_eq!(w.base_tip, a, "the base as captured");
        let f = one(w);
        assert_eq!((f.tip.as_str(), f.merged, f.ahead), (b.as_str(), false, 1), "{f:?}");
        let w = sample(&input("ff", &a, None));
        assert_eq!(w.base_tip, b, "the next sample reads the merge");
        let f = one(w);
        assert!(f.merged && f.ahead == 0, "{f:?}");

        // The patch comparison: the branch moves on after the read.
        r.run(&["checkout", "-q", "-b", "sq"]);
        r.commit("s.txt", "one\n", "s1");
        let s1 = tip("sq");
        r.run(&["checkout", "-q", "main"]);
        r.run(&["merge", "-q", "--squash", "sq"]);
        r.run(&["commit", "-qm", "sq (#1)"]);
        let m = tip("main");
        let captured = branch_tips(&r.dir, None);
        r.run(&["checkout", "-q", "sq"]);
        r.commit("s2.txt", "two\n", "s2");
        let s2 = tip("sq");
        r.run(&["checkout", "-q", "main"]);
        let f = one(judge(captured, &input("sq", &b, None)));
        assert_eq!(
            (f.tip.as_str(), f.merged, f.merged_oid.as_str()),
            (s1.as_str(), true, m.as_str())
        );
        let seen = f.seen.clone().expect("a verdict");
        assert_eq!((seen.branch_tip.as_str(), seen.target_tip.as_str()), (s1.as_str(), m.as_str()));
        assert!(seen.merged, "filed under the captured pair, and true of it");
        let f = one(sample(&input("sq", &b, Some(seen))));
        let seen = f.seen.clone().expect("a verdict");
        assert_eq!((f.tip.as_str(), f.merged), (s2.as_str(), false), "{f:?}");
        assert_eq!((seen.branch_tip.as_str(), seen.merged), (s2.as_str(), false));

        // The reflog: a reset to the cut after capture cannot hide the
        // branch's own (squashed) commit at the sampled tip.
        r.run(&["branch", "-f", "sq", &s1]);
        let captured = branch_tips(&r.dir, None);
        r.run(&["branch", "-f", "sq", &b]);
        let mut i = input("sq", &b, None);
        i.since = b.clone();
        let f = one(judge(captured, &i));
        assert!(f.merged && f.merged_oid == m && !f.moved_only, "{f:?}");

        // The patch comparison: the target takes the squash after the read.
        r.run(&["checkout", "-q", "-b", "late"]);
        r.commit("l.txt", "late\n", "l1");
        let l1 = tip("late");
        r.run(&["checkout", "-q", "main"]);
        let captured = branch_tips(&r.dir, None);
        r.run(&["merge", "-q", "--squash", "late"]);
        r.run(&["commit", "-qm", "late (#2)"]);
        let m2 = tip("main");
        let f = one(judge(captured, &input("late", &m, None)));
        let seen = f.seen.clone().expect("a verdict");
        assert_eq!((f.tip.as_str(), f.merged), (l1.as_str(), false), "{f:?}");
        assert_eq!((seen.target_tip.as_str(), seen.merged), (m.as_str(), false));
        let f = one(sample(&input("late", &m, Some(seen))));
        let seen = f.seen.clone().expect("a verdict");
        assert_eq!((f.merged, f.merged_oid.as_str()), (true, m2.as_str()), "{f:?}");
        assert_eq!((seen.target_tip.as_str(), seen.merged), (m2.as_str(), true));
    }

    /// The board's case (T-740): a worker rebased its branch before it had
    /// a commit, ancestry read it merged, and the crown heard a delivery
    /// from a worker still in its first turn. The base stood still between
    /// the two samples, so the branch came to it; a landing moves the base.
    #[test]
    fn a_branch_that_came_to_its_base_is_not_merged() {
        let Some(r) = Repo::new("came-to-base") else { return };
        let cut = branch_tip(&r.dir, "main");
        r.run(&["branch", "empty"]);
        r.run(&["branch", "work"]);
        let sample = |branch: &str, base_oid: &str| -> RepoFlags {
            let inputs = vec![FlagInput {
                landing_tip: None,
                recut: None,
                ticket: ulid::Ulid(1),
                branch: branch.into(),
                base_oid: base_oid.into(),
                seen: None,
                since: String::new(),
            }];
            root_flags(compute_flags(&r.dir, "main", None, false, &inputs), base_oid, branch)
        };
        // Another ticket lands; both branches are sampled behind it.
        r.commit("other.txt", "other\n", "another ticket");
        let before = sample("empty", &cut);
        assert!(!before.merged && before.needs_rebase);

        r.run(&["checkout", "-q", "empty"]);
        r.run(&["rebase", "-q", "main"]);
        r.run(&["checkout", "-q", "main"]);
        let mut after = sample("empty", &cut);
        assert!(after.merged, "ancestry alone reads the rebased branch merged");
        assert!(RepoFlags::came_to_base(&before, &after));
        after.rebase_on_tip();
        assert!(!after.merged && !after.needs_rebase && !after.touched());
        assert!(!sample("empty", &after.base_oid).merged, "and the next sample agrees");

        // A landing inside one sample window: rebase, commit, fast-forward.
        let before = sample("work", &cut);
        r.run(&["checkout", "-q", "work"]);
        r.run(&["rebase", "-q", "main"]);
        r.commit("w.txt", "work\n", "the work");
        r.run(&["checkout", "-q", "main"]);
        r.run(&["merge", "-q", "--ff-only", "work"]);
        let after = sample("work", &cut);
        assert!(after.merged);
        assert!(!RepoFlags::came_to_base(&before, &after), "the base moved: a merge");
        // And a merged branch that later follows its base stays merged.
        r.commit("next.txt", "next\n", "the next ticket");
        let moved_on = sample("work", &cut);
        r.run(&["checkout", "-q", "work"]);
        r.run(&["rebase", "-q", "main"]);
        r.run(&["checkout", "-q", "main"]);
        assert!(!RepoFlags::came_to_base(&moved_on, &sample("work", &cut)));
    }

    /// One leg's flags judged against `main` and `origin/main`, the way the
    /// fold keeps them, with the cut as `since` where the last sample read
    /// the leg unmerged (as `wt_queries` passes it).
    fn upstream_leg(
        r: &Repo,
        branch: &str,
        base_oid: &str,
        forge: bool,
        last: Option<&RepoFlags>,
    ) -> RepoFlags {
        let since = last.filter(|l| !l.merged).map(|_| base_oid.to_string()).unwrap_or_default();
        let inputs = vec![FlagInput {
            landing_tip: None,
            recut: None,
            ticket: ulid::Ulid(1),
            branch: branch.into(),
            base_oid: base_oid.into(),
            seen: None,
            since,
        }];
        root_flags(
            compute_flags(&r.dir, "main", Some("origin/main"), forge, &inputs),
            base_oid,
            branch,
        )
    }

    /// `RepoFlags::of` for the root leg of a one-input `compute_flags`
    /// answer against `main`, cut at `base_oid`.
    fn root_flags(got: WtFlags, base_oid: &str, branch: &str) -> RepoFlags {
        let leg = Leg {
            recut: None,
            name: String::new(),
            repo: PathBuf::new(),
            path: PathBuf::new(),
            base: "main".into(),
            base_oid: base_oid.into(),
            branch_oid: String::new(),
        };
        let sample =
            RepoSample { name: String::new(), base: "main".into(), upstream: None, flags: got };
        RepoFlags::of(&leg, &sample, &sample.flags.flags[0], branch)
    }

    /// The simbly board's case (T-1311): on a forge board whose local `main`
    /// is behind `origin/main`, a worker in its first turn fetched and moved
    /// its untouched branch onto the upstream, which the fetch moved in the
    /// same window. The upstream road read it merged into `origin/main`;
    /// the reflog says the branch only moved, so it is cut there again.
    /// Every way a worker moves a branch onto a ref: reset, rebase, and a
    /// fast-forward merge or pull; with the forge's counts and without.
    #[test]
    fn a_branch_moved_onto_its_upstream_is_cut_there_again() {
        let Some(r) = Repo::new("moved-to-upstream") else { return };
        let tip = |b: &str| branch_tip(&r.dir, b);
        let up_at = |oid: &str| r.run(&["update-ref", "refs/remotes/origin/main", oid]);
        // The forge has merged twice past the local `main`.
        r.run(&["checkout", "-q", "-b", "forge", "main"]);
        r.commit("f0.txt", "forge\n", "merged on the forge");
        r.commit("f1.txt", "forge\n", "merged on the forge");
        let up0 = tip("forge");
        up_at(&up0);
        r.run(&["checkout", "-q", "main"]);
        let forms: [(&str, &[&str]); 4] = [
            ("reset", &["reset", "-q", "--hard", "origin/main"]),
            ("rebase", &["rebase", "-q", "origin/main"]),
            ("merge", &["merge", "-q", "--ff-only", "origin/main"]),
            ("pull", &["pull", "-q", "--ff-only", ".", "forge"]),
        ];
        for (n, (form, step)) in forms.iter().enumerate() {
            for forge in [true, false] {
                let branch = format!("{form}-{forge}");
                // The worker's branch, cut from the upstream.
                r.run(&["branch", &branch, &up0]);
                let before = upstream_leg(&r, &branch, &up0, forge, None);
                assert!(!before.touched() && !before.merged, "{branch}: {before:?}");
                // In one window: the forge merges again, the worker's fetch
                // moves `origin/main`, and the branch is moved onto it.
                r.run(&["checkout", "-q", "forge"]);
                r.commit(&format!("g-{n}-{forge}.txt"), "forge\n", "another ticket's MR");
                up_at(&tip("forge"));
                r.run(&["checkout", "-q", &branch]);
                r.run(step);
                r.run(&["checkout", "-q", "main"]);
                assert_eq!(tip(&branch), tip("forge"), "{branch} moved onto the upstream");
                let mut after = upstream_leg(&r, &branch, &up0, forge, Some(&before));
                assert!(after.merged, "{branch}: the upstream road reads it merged: {after:?}");
                assert_eq!(after.merged_in, "origin/main", "{branch}");
                assert!(after.moved_only, "{branch}: the reflog says it only moved");
                if forge {
                    assert_ne!(after.base_tip, before.base_tip, "{branch}: the upstream moved too");
                }
                assert!(RepoFlags::came_to_base(&before, &after), "{branch}");
                after.rebase_on_tip();
                assert!(!after.merged && !after.touched(), "{branch}: {after:?}");
                assert!(after.merged_in.is_empty() && after.content.is_none());
                assert!(!after.needs_rebase, "{branch}: it holds the base and the upstream");
                let next = upstream_leg(&r, &branch, &after.base_oid, forge, Some(&after));
                assert!(
                    !next.merged && next.merged_in.is_empty(),
                    "{branch}: the next sample agrees"
                );
            }
        }
    }

    /// The other side of T-1311: a branch whose work really landed on the
    /// forge, inside one sample window that also moved the upstream, still
    /// reads merged. The reflog holds the worker's commit.
    #[test]
    fn work_merged_into_the_upstream_in_one_window_still_reads_merged() {
        let Some(r) = Repo::new("work-to-upstream") else { return };
        let tip = |b: &str| branch_tip(&r.dir, b);
        let up_at = |oid: &str| r.run(&["update-ref", "refs/remotes/origin/main", oid]);
        r.run(&["checkout", "-q", "-b", "forge", "main"]);
        r.commit("f0.txt", "forge\n", "merged on the forge");
        let up0 = tip("forge");
        up_at(&up0);
        for forge in [true, false] {
            let branch = format!("work-{forge}");
            r.run(&["checkout", "-q", "-b", &branch, &up0]);
            r.run(&["checkout", "-q", "main"]);
            let before = upstream_leg(&r, &branch, &up0, forge, None);
            assert!(!before.touched());
            // Commit, push, and the forge fast-forwards it; then the fetch.
            r.run(&["checkout", "-q", &branch]);
            r.commit(&format!("w-{forge}.txt"), "work\n", "the ticket's work");
            r.run(&["checkout", "-q", "main"]);
            up_at(&tip(&branch));
            let after = upstream_leg(&r, &branch, &up0, forge, Some(&before));
            assert!(after.merged && after.merged_in == "origin/main", "{branch}: {after:?}");
            assert!(!after.moved_only, "{branch}: a commit is no move");
            assert!(!RepoFlags::came_to_base(&before, &after), "{branch}: a landing");
            up_at(&up0);
        }
    }

    /// The simbly crown's case (T-1321): a worker reset its branch onto
    /// another ticket's unmerged commit and had committed nothing of its own
    /// when that commit landed. Two samples read the leg touched in between
    /// (ahead 1, unmerged); the sample after the landing reads its standing
    /// tip merged into the upstream, and the reflog since the cut says the
    /// branch only moved, so it is cut there again.
    #[test]
    fn a_branch_stacked_on_another_tickets_commit_is_cut_where_it_lands() {
        let Some(r) = Repo::new("stacked") else { return };
        let tip = |b: &str| branch_tip(&r.dir, b);
        let up_at = |oid: &str| r.run(&["update-ref", "refs/remotes/origin/main", oid]);
        r.run(&["checkout", "-q", "-b", "forge", "main"]);
        r.commit("f0.txt", "forge\n", "merged on the forge");
        let up0 = tip("forge");
        up_at(&up0);
        for forge in [true, false] {
            // The other ticket's branch and its commit, unmerged.
            let dep = format!("dep-{forge}");
            r.run(&["checkout", "-q", "-b", &dep, &up0]);
            r.commit(&format!("d-{forge}.txt"), "dep\n", "the other ticket's fix");
            let d = tip(&dep);
            // This ticket's branch, cut at the upstream, stacked on it.
            let branch = format!("stacked-{forge}");
            r.run(&["branch", &branch, &up0]);
            let cut = upstream_leg(&r, &branch, &up0, forge, None);
            r.run(&["checkout", "-q", &branch]);
            r.run(&["reset", "-q", "--hard", &dep]);
            r.run(&["checkout", "-q", "main"]);
            let one = upstream_leg(&r, &branch, &up0, forge, Some(&cut));
            // Counted against the upstream on a forge, else the local base
            // one behind it.
            let behind = u32::from(!forge);
            assert!(one.touched() && !one.merged && one.ahead == 1 + behind, "{branch}: {one:?}");
            assert!(!RepoFlags::came_to_base(&cut, &one));
            let before = upstream_leg(&r, &branch, &up0, forge, Some(&one));
            assert!(before.touched() && !before.merged, "{branch}: still touched");
            // The other ticket's MR lands; this branch's tip stands still.
            up_at(&d);
            let mut after = upstream_leg(&r, &branch, &up0, forge, Some(&before));
            assert_eq!(after.tip, before.tip, "{branch}: the tip did not move");
            assert!(after.merged && after.merged_in == "origin/main", "{branch}: {after:?}");
            assert!(after.moved_only, "{branch}: the reflog since the cut holds moves alone");
            assert!(RepoFlags::came_to_base(&before, &after), "{branch}");
            after.rebase_on_tip();
            assert!(!after.merged && !after.touched(), "{branch}: {after:?}");
            let next = upstream_leg(&r, &branch, &after.base_oid, forge, Some(&after));
            assert!(!next.merged, "{branch}: the next sample agrees");
            up_at(&up0);
        }
    }

    /// The other side of T-1321: a branch with a commit of its own over
    /// another ticket's is not merged when that ticket lands, and reads
    /// merged when its own commit does. Twice: the commit made on top of
    /// the dependency, and made at the cut and rebased onto it, where the
    /// commit is older in the reflog than the move.
    #[test]
    fn a_commit_of_its_own_over_another_tickets_reads_merged_when_it_lands() {
        let Some(r) = Repo::new("stacked-own") else { return };
        let tip = |b: &str| branch_tip(&r.dir, b);
        let up_at = |oid: &str| r.run(&["update-ref", "refs/remotes/origin/main", oid]);
        r.run(&["checkout", "-q", "-b", "forge", "main"]);
        r.commit("f0.txt", "forge\n", "merged on the forge");
        let up0 = tip("forge");
        up_at(&up0);
        for (n, rebased) in [false, true].into_iter().enumerate() {
            for forge in [true, false] {
                let dep = format!("dep-{n}-{forge}");
                r.run(&["checkout", "-q", "-b", &dep, &up0]);
                r.commit(&format!("d-{n}-{forge}.txt"), "dep\n", "the other ticket's fix");
                let d = tip(&dep);
                let branch = format!("own-{n}-{forge}");
                r.run(&["branch", &branch, &up0]);
                let cut = upstream_leg(&r, &branch, &up0, forge, None);
                r.run(&["checkout", "-q", &branch]);
                if rebased {
                    r.commit(&format!("o-{n}-{forge}.txt"), "own\n", "this ticket's work");
                    r.run(&["rebase", "-q", &dep]);
                } else {
                    r.run(&["reset", "-q", "--hard", &dep]);
                    r.commit(&format!("o-{n}-{forge}.txt"), "own\n", "this ticket's work");
                }
                r.run(&["checkout", "-q", "main"]);
                let before = upstream_leg(&r, &branch, &up0, forge, Some(&cut));
                let behind = u32::from(!forge);
                assert!(!before.merged && before.ahead == 2 + behind, "{branch}: {before:?}");
                // The dependency lands: this ticket's commit is still ahead.
                up_at(&d);
                let mid = upstream_leg(&r, &branch, &up0, forge, Some(&before));
                assert!(!mid.merged, "{branch}: {mid:?}");
                // The local base stood still, so only the forge's counts move.
                assert_eq!(mid.ahead, if forge { 1 } else { 2 + behind }, "{branch}");
                assert!(!RepoFlags::came_to_base(&before, &mid), "{branch}");
                // Its own commit lands.
                up_at(&tip(&branch));
                let after = upstream_leg(&r, &branch, &up0, forge, Some(&mid));
                assert!(after.merged && after.merged_in == "origin/main", "{branch}: {after:?}");
                assert!(!after.moved_only, "{branch}: the reflog holds its commit");
                assert!(!RepoFlags::came_to_base(&mid, &after), "{branch}: a landing");
                up_at(&up0);
            }
        }
    }

    /// The same patch and branch tip on two tickets. Only the dependency
    /// recorded commits since the cut, so only its ticket was delivered.
    #[test]
    fn a_stacked_branch_is_recut_when_its_dependency_lands_by_patch() {
        for squash in [true, false] {
            let Some(r) = Repo::new("stacked-patch") else { return };
            let cut = branch_tip(&r.dir, "main");
            r.run(&["branch", "stacked"]);
            r.run(&["checkout", "-qb", "dependency"]);
            r.commit("one.txt", "one\n", "first fix");
            r.commit("two.txt", "two\n", "second fix");
            let tip = branch_tip(&r.dir, "dependency");
            r.run(&["checkout", "-q", "stacked"]);
            r.run(&["reset", "-q", "--hard", "dependency"]);
            r.run(&["checkout", "-qb", "forge", "main"]);
            r.commit("other.txt", "other\n", "another merge");
            r.run(&["update-ref", "refs/remotes/origin/main", "forge"]);
            let sample = |branch, cut: &str, last: Option<&RepoFlags>| {
                upstream_leg(&r, branch, cut, true, last)
            };
            let before = sample("stacked", &cut, None);
            let own_before = sample("dependency", &cut, None);
            assert!(before.touched() && !before.merged && !own_before.merged);

            if squash {
                r.run(&["merge", "-q", "--squash", "dependency"]);
                r.run(&["commit", "-qm", "squashed fixes"]);
            } else {
                r.run(&["cherry-pick", "dependency~1", "dependency"]);
            }
            r.run(&["update-ref", "refs/remotes/origin/main", "forge"]);
            let landed = branch_tip(&r.dir, "forge");
            let own = sample("dependency", &cut, Some(&own_before));
            assert_eq!(own.merged_oid, landed);
            assert!(own.merged && !own.moved_only && !RepoFlags::came_to_base(&own_before, &own));

            let mut stacked = sample("stacked", &cut, Some(&before));
            assert_eq!(stacked.merged_oid, landed);
            assert!(RepoFlags::came_to_base(&before, &stacked));
            stacked.rebase_on_tip();
            assert_eq!(stacked.base_oid, tip);
            assert!(!stacked.touched() && !stacked.merged && stacked.needs_rebase);
            assert!(stacked.merged_oid.is_empty() && stacked.merged_in.is_empty());
            assert!(stacked.content.is_none());
            let next = sample("stacked", &stacked.base_oid, Some(&stacked));
            assert_eq!(next, stacked, "the next sample agrees with the persisted cut");
        }
    }

    /// The other forge button: every commit replayed on the base. The
    /// combined patch matches nothing there, so the per-commit road is what
    /// answers.
    #[test]
    fn a_rebase_merged_branch_reads_merged() {
        let Some(r) = Repo::new("rebase-merge") else { return };
        r.run(&["checkout", "-q", "-b", "work"]);
        r.commit("b.txt", "one\n", "b");
        r.commit("c.txt", "two\n", "c");
        let picks = [
            branch_tip(&r.dir, "work"),
            String::from_utf8_lossy(
                &Command::new("git")
                    .arg("-C")
                    .arg(&r.dir)
                    .args(["rev-parse", "work~1"])
                    .output()
                    .unwrap()
                    .stdout,
            )
            .trim()
            .to_string(),
        ];
        r.run(&["checkout", "-q", "main"]);
        // Main moves first, which is what makes the replayed commits new
        // objects rather than the very ones the branch holds.
        r.commit("z.txt", "elsewhere\n", "z");
        r.run(&["cherry-pick", &picks[1]]);
        r.run(&["cherry-pick", &picks[0]]);

        assert!(!is_merged(&r.dir, "work", "main"));
        assert!(content_merged(&r.dir, "work", "main", 0).is_some(), "each patch is up there");
        assert!(r.flags("work", None, None).merged);
    }

    /// The busy-base case (T-438): main edits a line within three of the
    /// branch's own before the PR lands. The squash commit's diff then carries
    /// main's text as context, and a patch-id taken WITH context is a
    /// different id — the ticket read unmerged forever. Only the changed
    /// lines may be hashed.
    #[test]
    fn a_squash_on_a_base_that_moved_nearby_reads_merged() {
        let Some(r) = Repo::new("squash-drift") else { return };
        let lines = |a: &str, b: &str, c: &str| {
            (1..=30)
                .map(|n| match n {
                    10 => a.to_string(),
                    12 => b.to_string(),
                    20 => c.to_string(),
                    n => n.to_string(),
                })
                .collect::<Vec<_>>()
                .join("\n")
                + "\n"
        };
        r.commit("f.txt", &lines("10", "12", "20"), "seed");
        r.run(&["checkout", "-q", "-b", "work"]);
        r.commit("f.txt", &lines("ten", "12", "20"), "ten");
        r.commit("f.txt", &lines("ten", "12", "twenty"), "twenty");
        r.run(&["checkout", "-q", "main"]);
        // Two lines from the branch's edit: inside its context, outside its hunk.
        r.commit("f.txt", &lines("10", "twelve", "20"), "main moved nearby");
        r.run(&["merge", "-q", "--squash", "work"]);
        r.run(&["commit", "-qm", "work (!7)"]);

        assert!(!is_merged(&r.dir, "work", "main"));
        let landed = content_merged(&r.dir, "work", "main", 0).expect("the patch is on main");
        assert_eq!(landed, branch_tip(&r.dir, "main"));
        let f = r.flags("work", None, None);
        assert!(f.merged && !f.needs_rebase, "the branch reads merged");

        // The same drift on the rebase-merge road: each commit replayed onto
        // the moved base, each carrying the base's context.
        r.run(&["checkout", "-q", "-b", "work2", "main~2"]);
        r.commit("f.txt", &lines("TEN", "12", "20"), "TEN");
        r.commit("f.txt", &lines("TEN", "12", "TWENTY"), "TWENTY");
        let tip = branch_tip(&r.dir, "work2");
        r.run(&["checkout", "-q", "main"]);
        r.run(&["reset", "-q", "--hard", "main~1"]);
        r.run(&["cherry-pick", "work2~1"]);
        r.run(&["cherry-pick", &tip]);
        assert!(!is_merged(&r.dir, "work2", "main"));
        assert!(content_merged(&r.dir, "work2", "main", 0).is_some(), "each patch is up there");
    }

    /// The durability the memo buys: the base runs on over the very files the
    /// branch touched, and the ticket stays merged. Cold (no memo) it is the
    /// window that must still hold it; warm it is one `--is-ancestor` on the
    /// commit already named, whatever the target's tip is now.
    #[test]
    fn a_squash_stays_merged_as_the_base_runs_on() {
        let Some(r) = Repo::new("durable") else { return };
        r.run(&["checkout", "-q", "-b", "work"]);
        r.commit("b.txt", "one\n", "b");
        r.run(&["checkout", "-q", "main"]);
        r.run(&["merge", "-q", "--squash", "work"]);
        r.run(&["commit", "-qm", "work (#12)"]);
        let first = r.flags("work", None, None);
        assert!(first.merged && !first.merged_oid.is_empty());

        for n in 0..3 {
            r.commit("b.txt", &format!("one\nand {n}\n"), &format!("after {n}"));
        }
        let cold = r.flags("work", None, None);
        assert!(cold.merged, "the squash is still in the base's history");
        let warm = r.flags("work", None, first.seen.clone());
        assert!(warm.merged, "and the verdict re-affirms without a scan");
        assert_eq!(warm.merged_oid, first.merged_oid);
    }

    /// A verdict is reused while nothing moved, and dropped the moment the
    /// branch does: work committed after the merge is work that has not
    /// landed.
    #[test]
    fn a_commit_after_the_merge_reads_unmerged_again() {
        let Some(r) = Repo::new("moved") else { return };
        r.run(&["checkout", "-q", "-b", "work"]);
        r.commit("b.txt", "one\n", "b");
        r.run(&["checkout", "-q", "main"]);
        r.run(&["merge", "-q", "--squash", "work"]);
        r.run(&["commit", "-qm", "work (#12)"]);
        let merged = r.flags("work", None, None);
        assert!(merged.merged);
        assert_eq!(
            r.flags("work", None, merged.seen.clone()).seen,
            merged.seen,
            "reused as it was"
        );

        r.run(&["checkout", "-q", "work"]);
        r.commit("e.txt", "more\n", "e");
        r.run(&["checkout", "-q", "main"]);
        let after = r.flags("work", None, merged.seen);
        assert!(!after.merged, "the branch has work the base does not");
    }

    /// T-779: on a forge remote, a fresh branch starts at the upstream when
    /// the upstream strictly descends from the local base, and at the local
    /// base in every other shape, or with no forge remote at all.
    #[test]
    fn a_fresh_branch_starts_at_an_upstream_that_moved_ahead() {
        let Some(r) = Repo::new("cut") else { return };
        let tip = |b: &str| branch_tip(&r.dir, b);
        let up_at = |oid: &str| r.run(&["update-ref", "refs/remotes/origin/main", oid]);
        // A commit made away from local `main`: the forge's merge.
        let forge_commit = |file: &str| {
            r.run(&["checkout", "-q", "-b", "forge", "main"]);
            r.commit(file, "forge\n", "merged on the forge");
            let oid = tip("forge");
            r.run(&["checkout", "-q", "main"]);
            r.run(&["branch", "-qD", "forge"]);
            oid
        };
        r.run(&["remote", "add", "origin", "https://gitlab.example.com/g/api.git"]);
        let a = tip("main");
        let local = |cut: Cut| (cut.oid, cut.from);

        up_at(&a);
        assert_eq!(local(cut_point(&r.dir, "main", &a)), (a.clone(), None), "equal: local");

        let b = forge_commit("b.txt");
        up_at(&b);
        let cut = cut_point(&r.dir, "main", &a);
        assert_eq!(cut.oid, b, "upstream ahead: the upstream's tip");
        assert_eq!(cut.from, Some(("origin/main".to_string(), 1)));
        assert_eq!(
            cut_words("main", &cut).as_deref(),
            Some("local main is 1 behind origin/main; new worktrees start from origin/main")
        );

        // The same shape with a remote no forge reads: today's cut.
        r.run(&["remote", "set-url", "origin", "/srv/git/api"]);
        assert_eq!(local(cut_point(&r.dir, "main", &a)), (a.clone(), None), "no forge: local");
        r.run(&["remote", "set-url", "origin", "git@gitlab.example.com:g/api.git"]);

        // Local ahead of its upstream: the person's unpushed commit stays.
        up_at(&a);
        r.commit("c.txt", "mine\n", "unpushed");
        let c = tip("main");
        assert_eq!(local(cut_point(&r.dir, "main", &c)), (c.clone(), None), "local ahead: local");

        // Diverged: the forge moved and so did the person.
        up_at(&b);
        assert_eq!(local(cut_point(&r.dir, "main", &c)), (c.clone(), None), "diverged: local");
        assert_eq!(cut_words("main", &cut_point(&r.dir, "main", &c)), None);

        // And provisioning takes the cut: the branch starts at the upstream.
        r.run(&["reset", "-q", "--hard", &a]);
        let root = r.dir.join("_wtroot");
        std::fs::create_dir_all(&root).unwrap();
        let bound = provision(&r.dir, &root, ulid::Ulid(1), "T-1", "Cut", true, None).unwrap();
        assert_eq!(bound.base_oid, b, "the cut point is the binding's base");
        assert_eq!(tip(&bound.branch), b);
        assert_eq!(tip("main"), a, "the local base never moves");
        // A board that merges into main cuts at its local base (T-810).
        let local_cut =
            provision(&r.dir, &root, ulid::Ulid(2), "T-2", "Main", false, None).unwrap();
        assert_eq!(local_cut.base_oid, a, "into main: where the branch lands");
        std::fs::remove_dir_all(&r.dir).ok();
    }

    /// T-786: on a forge's repository whose upstream moved past the local
    /// base, `ahead` and `needs_rebase` count against the upstream, the ref
    /// T-779 cuts from; with no forge, equal tips, or a local base of its
    /// own, against the local base as before.
    #[test]
    fn a_forge_repository_counts_against_the_upstream_that_moved_ahead() {
        let Some(r) = Repo::new("count") else { return };
        let tip = |b: &str| branch_tip(&r.dir, b);
        let up_at = |oid: &str| r.run(&["update-ref", "refs/remotes/origin/main", oid]);
        let a = tip("main");
        // Four merges on the forge, none of them in local `main`.
        r.run(&["checkout", "-q", "-b", "forge", "main"]);
        for n in 0..4 {
            r.commit(&format!("f{n}.txt"), "forge\n", "merged on the forge");
        }
        let up = tip("forge");
        up_at(&up);
        // The ticket's branch, cut from the upstream, one commit ahead.
        r.run(&["checkout", "-q", "-b", "work", &up]);
        r.commit("w.txt", "work\n", "the ticket's work");
        r.run(&["checkout", "-q", "main"]);
        let count = |forge: bool| {
            let inputs = vec![FlagInput {
                landing_tip: None,
                recut: None,
                ticket: ulid::Ulid(1),
                branch: "work".into(),
                base_oid: up.clone(),
                seen: None,
                since: String::new(),
            }];
            let got = compute_flags(&r.dir, "main", Some("origin/main"), forge, &inputs);
            let f = &got.flags[0];
            (f.ahead, f.needs_rebase, f.merged, got.counted.clone(), got.base_tip.clone())
        };
        assert_eq!(count(true), (1, false, false, "origin/main".into(), up.clone()), "forge");
        assert_eq!(count(false), (5, false, false, String::new(), a.clone()), "no forge");

        // The forge merges once more: behind the upstream, not the base.
        r.run(&["checkout", "-q", "forge"]);
        r.commit("f4.txt", "forge\n", "merged on the forge");
        r.run(&["checkout", "-q", "main"]);
        up_at(&tip("forge"));
        let (ahead, needs_rebase, ..) = count(true);
        assert_eq!((ahead, needs_rebase), (1, true), "behind origin/main");
        assert!(!count(false).1, "local main is still an ancestor");

        // Equal tips count the same either way, and name no upstream.
        up_at(&a);
        assert_eq!(count(true).3, "", "equal: the local base");
        assert_eq!(count(true).0, 5);

        // A local base with a commit of its own keeps its own counts.
        up_at(&tip("forge"));
        r.commit("mine.txt", "mine\n", "unpushed");
        let (_, _, _, counted, base_tip) = count(true);
        assert_eq!((counted.as_str(), base_tip), ("", tip("main")), "diverged: the local base");
    }

    /// T-787, lab run 3: D1's worker was asked to rebase `onto main (api)`
    /// on a board whose merges happen on GitLab. A leg counted against the
    /// upstream (T-786) is asked onto it with the fetch first; a local one
    /// keeps today's words.
    #[test]
    fn a_forge_legs_rebase_ask_begins_with_the_fetch() {
        use mesimon_core::prompts::{AgentPrompt, PromptSet};
        let leg = |name: &str, counted: &str| RepoFlags {
            name: name.into(),
            base: "main".into(),
            counted: counted.into(),
            ..Default::default()
        };
        let ask = |l: &RepoFlags| {
            let text = PromptSet::default()
                .render(AgentPrompt::Rebase, &[("branch", "msmn/T-17-d1"), ("base", l.against())]);
            match fetch_words(false, &[l]) {
                Some(fetch) => format!("{fetch} {text}"),
                None => text,
            }
        };
        assert_eq!(
            ask(&leg("", "")),
            "Rebase your current branch msmn/T-17-d1 onto main and resolve any conflicts before we merge."
        );
        assert_eq!(
            ask(&leg("", "origin/main")),
            "Run git fetch first. Rebase your current branch msmn/T-17-d1 onto origin/main \
             and resolve any conflicts before we merge."
        );
        let (api, web, docs) =
            (leg("api", "origin/main"), leg("web", ""), leg("docs", "origin/main"));
        assert_eq!(
            fetch_words(true, &[&api, &web, &docs]).as_deref(),
            Some("Run git fetch in api, docs first."),
            "only the legs onto an upstream"
        );
        assert_eq!(fetch_words(true, &[&web]), None);
    }

    /// The whole point of the upstream half: the PR is merged on the forge
    /// and the user only FETCHES. Local `main` never moves, and the ticket
    /// still reads merged — into `origin/main`, which is what the page says.
    #[test]
    fn an_upstream_squash_is_found_after_a_fetch() {
        let Some(r) = Repo::new("upstream") else { return };
        let bare =
            r.dir.parent().unwrap().join(format!("msmn-wt-upstream-{}.git", std::process::id()));
        std::fs::remove_dir_all(&bare).ok();
        let init = Command::new("git")
            .args(["init", "-q", "--bare", "-b", "main"])
            .arg(&bare)
            .output()
            .unwrap();
        assert!(init.status.success());
        r.run(&["remote", "add", "origin", &bare.display().to_string()]);
        r.run(&["push", "-q", "-u", "origin", "main"]);
        r.run(&["checkout", "-q", "-b", "work"]);
        r.commit("b.txt", "one\n", "b");
        // The forge's squash: made away from this checkout and pushed, so
        // local `main` is exactly where the user left it.
        r.run(&["checkout", "-q", "-b", "pr", "main"]);
        r.run(&["merge", "-q", "--squash", "work"]);
        r.run(&["commit", "-qm", "work (#12)"]);
        r.run(&["push", "-q", "origin", "pr:main"]);
        r.run(&["checkout", "-q", "main"]);
        r.run(&["branch", "-qD", "pr"]);
        r.run(&["fetch", "-q", "origin"]);

        assert_eq!(upstream_base(&r.dir, "main").as_deref(), Some("origin/main"));
        assert!(!is_merged(&r.dir, "work", "main"), "local main knows nothing about it");
        let f = r.flags("work", Some("origin/main"), None);
        assert!(f.merged, "but origin/main carries the patch");
        assert_eq!(f.merged_in, "origin/main");
        assert!(!f.merged_oid.is_empty());
        assert!(
            !r.flags("work", None, None).merged,
            "and without the upstream there is nothing to find: local main never moved"
        );
        std::fs::remove_dir_all(&bare).ok();
    }

    /// A fetch stales every memo at once, so a pass scans a couple of
    /// bindings and leaves the rest for the next one — and the ones it left
    /// keep NO verdict, or they would look answered and never be asked again.
    #[test]
    fn a_pass_scans_a_budget_of_bindings_and_the_rest_wait() {
        let Some(r) = Repo::new("budget") else { return };
        let branches = ["one", "two", "three"];
        for b in branches {
            r.run(&["checkout", "-q", "-b", b, "main"]);
            r.commit(&format!("{b}.txt"), b, b);
            r.run(&["checkout", "-q", "main"]);
            r.run(&["merge", "-q", "--squash", b]);
            r.run(&["commit", "-qm", &format!("{b} (#1)")]);
        }
        let base_oid = branch_tip(&r.dir, "main");
        let inputs: Vec<FlagInput> = branches
            .iter()
            .enumerate()
            .map(|(i, b)| FlagInput {
                landing_tip: None,
                recut: None,
                ticket: ulid::Ulid(i as u128 + 1),
                branch: b.to_string(),
                base_oid: base_oid.clone(),
                seen: None,
                since: String::new(),
            })
            .collect();
        let first = compute_flags(&r.dir, "main", None, false, &inputs);
        let merged = first.flags.iter().filter(|f| f.merged).count();
        assert_eq!(
            merged, CONTENT_SCANS_PER_PASS as usize,
            "the pass spends its budget and no more"
        );
        assert!(
            first.flags.iter().any(|f| !f.merged && f.seen.is_none()),
            "and the one it skipped remembers nothing"
        );
        // Unmerged for want of a scan, and saying so (T-1064): the board
        // reads no landing off its next pass.
        for f in &first.flags {
            assert_eq!(f.unchecked, !f.merged, "{f:?}");
        }
        // The next pass, carrying what the first learned, finishes the job.
        let inputs: Vec<FlagInput> = inputs
            .into_iter()
            .zip(&first.flags)
            .map(|(i, f)| FlagInput { seen: f.seen.clone(), ..i })
            .collect();
        let second = compute_flags(&r.dir, "main", None, false, &inputs);
        assert!(
            second.flags.iter().all(|f| f.merged),
            "every branch is merged: {:?}",
            second.flags
        );
    }

    /// Nothing to find, and nothing to crash on.
    #[test]
    fn content_merge_says_no_where_there_is_nothing_to_say_yes_to() {
        let Some(r) = Repo::new("nothing") else { return };
        r.run(&["checkout", "-q", "-b", "empty"]);
        assert!(content_merged(&r.dir, "empty", "main", 0).is_none(), "no work, no patch");
        assert!(content_merged(&r.dir, "work-that-is-not-there", "main", 0).is_none());
        assert!(content_merged(&r.dir, "main", "refs/remotes/origin/nope", 0).is_none());
    }

    #[test]
    fn equal_captured_tips_need_no_git_count() {
        let dir = tempfile::tempdir().unwrap();
        // No repository here: asking git to count would fail.
        let oid = "a".repeat(40);
        assert_eq!(left_right(dir.path(), &oid, &oid).unwrap(), (0, 0));
    }

    /// A second pass over unmoved tips counts nothing again: it answers the
    /// same with the repository's objects gone, where any `rev-list` fails. A
    /// moved tip is counted afresh, a failed count is not kept, and a branch
    /// that went, or a history that turns out shallow, keeps no count.
    #[test]
    fn a_pass_counts_a_pair_of_tips_once() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        testrepo::init(&repo, "a", "a");
        let cut = branch_tip(&repo, "main");
        for branch in ["work", "other"] {
            testrepo::run(&repo, &["checkout", "-qb", branch, "main"]);
            testrepo::commit(&repo, branch, "1", branch);
        }
        testrepo::run(&repo, &["checkout", "-q", "main"]);
        testrepo::commit(&repo, "b", "b", "main moves");
        let mut inputs = ["work", "other"].map(|branch| FlagInput {
            landing_tip: None,
            recut: None,
            ticket: ulid::Ulid(1),
            branch: branch.into(),
            base_oid: cut.clone(),
            seen: None,
            since: String::new(),
        });
        let pass = |inputs: &[FlagInput], captured| {
            compute_flags_on(&repo, "main", None, false, inputs, captured).flags
        };
        let counted = |f: &Flags| (f.ahead, f.ff, f.trouble.is_some());
        let kept = || COUNTED.lock().unwrap().get(&repo).map_or(0, |c| c.len());
        let first = pass(&inputs, branch_tips(&repo, None));
        assert_eq!(first.iter().map(counted).collect::<Vec<_>>(), [(1, false, false); 2]);
        assert_eq!(kept(), 2);
        for (input, f) in inputs.iter_mut().zip(&first) {
            input.seen = f.seen.clone();
            input.landing_tip = Some((f.tip.clone(), f.contributed));
        }

        let captured = branch_tips(&repo, None);
        testrepo::run(&repo, &["checkout", "-q", "work"]);
        testrepo::commit(&repo, "work", "2", "more");
        testrepo::run(&repo, &["checkout", "-q", "main"]);
        let moved = branch_tips(&repo, None);
        let (objects, aside) = (repo.join(".git/objects"), repo.join(".git/aside"));
        std::fs::rename(&objects, &aside).unwrap();
        assert_eq!(pass(&inputs, captured), first, "no count was asked again");
        let blind = pass(&inputs, moved.clone());
        assert!(blind[0].trouble.is_some(), "the moved tip is asked of git");
        assert_eq!(blind[1], first[1]);
        std::fs::rename(&aside, &objects).unwrap();
        assert_eq!(
            counted(&pass(&inputs, moved)[0]),
            (2, false, false),
            "the failure was not kept"
        );

        testrepo::run(&repo, &["branch", "-D", "other"]);
        pass(&inputs[..1], branch_tips(&repo, None));
        assert_eq!(kept(), 1);
        std::fs::write(repo.join(".git/shallow"), "").unwrap();
        pass(&inputs[..1], branch_tips(&repo, None));
        assert_eq!(kept(), 0);
    }

    /// `git replace --graft` makes the base hold the branch, and `-d` takes it
    /// back, with every tip where it was: each pass says what git says then,
    /// against the base and against an upstream that moved past it, with the
    /// replacement a loose ref or a packed one.
    #[test]
    fn a_replaced_ancestry_is_counted_again_and_so_is_its_removal() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        testrepo::init(&repo, "a", "a");
        let cut = branch_tip(&repo, "main");
        testrepo::run(&repo, &["checkout", "-qb", "work"]);
        testrepo::commit(&repo, "work", "1", "work");
        testrepo::run(&repo, &["checkout", "-q", "main"]);
        testrepo::commit(&repo, "b", "b", "main moves");
        testrepo::run(&repo, &["checkout", "-qb", "up"]);
        testrepo::commit(&repo, "c", "c", "the upstream moves on");
        testrepo::run(&repo, &["update-ref", "refs/remotes/origin/main", "up"]);
        testrepo::run(&repo, &["checkout", "-q", "main"]);
        let input = FlagInput {
            landing_tip: None,
            recut: None,
            ticket: ulid::Ulid(1),
            branch: "work".into(),
            base_oid: cut,
            seen: None,
            since: String::new(),
        };
        let read = |upstream: Option<&str>| {
            let inputs = std::slice::from_ref(&input);
            let f = compute_flags(&repo, "main", upstream, upstream.is_some(), inputs);
            assert!(f.flags[0].trouble.is_none(), "{:?}", f.flags[0].trouble);
            (f.flags[0].merged, f.flags[0].ahead)
        };
        let up = Some("origin/main");
        for packed in [false, true] {
            assert_eq!((read(None), read(up)), ((false, 1), (false, 1)));
            assert_eq!(read(None), (false, 1), "and from the kept count");
            testrepo::run(&repo, &["replace", "--graft", "main", "work"]);
            if packed {
                testrepo::run(&repo, &["pack-refs", "--all"]);
            }
            assert_eq!((read(None), read(up)), ((true, 0), (true, 0)), "packed: {packed}");
            let main = branch_tip(&repo, "main");
            testrepo::run(&repo, &["replace", "-d", &main]);
            assert_eq!((read(None), read(up)), ((false, 1), (false, 1)), "packed: {packed}");
        }
    }

    /// `compute_flags` says what the four single-question helpers said, per
    /// binding, in one sample: fresh is not merged, a commit is ahead, an
    /// ancestor that moved is merged, a base that moved past needs a
    /// rebase, and a branch git lost is nothing ahead and no fast-forward.
    #[test]
    fn compute_flags_agrees_with_the_single_question_helpers() {
        let Some(repo) = scratch_repo("flags") else { return };
        let run = |args: &[&str]| {
            let ok = Command::new("git").arg("-C").arg(&repo).args(args).output().unwrap();
            assert!(ok.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&ok.stderr));
        };
        let old_tip = branch_tip(&repo, "main");
        run(&["branch", "work"]);
        run(&["branch", "landed"]);
        run(&["branch", "stale"]);
        for b in ["work", "landed"] {
            run(&["checkout", "-q", b]);
            std::fs::write(repo.join(format!("{b}.txt")), b).unwrap();
            run(&["add", "."]);
            run(&["commit", "-qm", b]);
        }
        run(&["checkout", "-q", "main"]);
        run(&["merge", "-q", "--ff-only", "landed"]);
        // Cut from the tip main now stands on: no work, nothing to rebase.
        run(&["branch", "fresh"]);
        let new_tip = branch_tip(&repo, "main");
        let inputs: Vec<FlagInput> = ["fresh", "work", "landed", "stale", "gone"]
            .iter()
            .enumerate()
            .map(|(i, b)| FlagInput {
                landing_tip: None,
                recut: None,
                ticket: ulid::Ulid(i as u128 + 1),
                branch: b.to_string(),
                base_oid: if *b == "fresh" { new_tip.clone() } else { old_tip.clone() },
                seen: None,
                since: String::new(),
            })
            .collect();
        let got = compute_flags(&repo, "main", None, false, &inputs);
        assert_eq!(got.base_tip, branch_tip(&repo, "main"));
        assert!(!got.base_tip.is_empty());
        for (f, i) in got.flags.iter().zip(&inputs) {
            assert_eq!(f.ticket, i.ticket);
            let tip = branch_tip(&repo, &i.branch);
            // Ancestry is not the only way to be merged since T-267, so the
            // oracle is both questions — none of these five branches was
            // squashed, so the second one answers no throughout.
            let merged = !tip.is_empty()
                && tip != i.base_oid
                && (is_merged(&repo, &i.branch, "main")
                    || content_merged(&repo, &i.branch, "main", 0).is_some());
            assert_eq!(f.merged, merged, "{} merged", i.branch);
            assert_eq!(f.ahead, ahead_count(&repo, &i.branch, "main"), "{} ahead", i.branch);
            let needs = !merged && !ff_possible(&repo, &i.branch, "main");
            assert_eq!(f.needs_rebase, needs, "{} needs_rebase", i.branch);
        }
        let by =
            |name: &str| got.flags[inputs.iter().position(|i| i.branch == name).unwrap()].clone();
        assert!(!by("fresh").merged && by("fresh").ahead == 0 && !by("fresh").needs_rebase);
        assert!(!by("work").merged && by("work").ahead == 1 && by("work").needs_rebase);
        assert!(by("landed").merged && by("landed").ahead == 0);
        assert!(!by("stale").merged && by("stale").ahead == 0 && by("stale").needs_rebase);
        assert!(!by("gone").merged && by("gone").ahead == 0 && by("gone").needs_rebase);
        assert!(by("gone").trouble.is_some(), "a branch git cannot count says so");
        assert!(by("work").trouble.is_none());
        assert!(got.conflicts.is_empty());
        std::fs::remove_dir_all(&repo).ok();
    }

    /// A workspace whose root is a plain folder (T-754): two repositories
    /// nested under it and none at the root, so the queries are the legs'
    /// own, one per repository, each against its own base. A leg three
    /// commits ahead reads so with its tip filled, an untouched leg reads
    /// nothing ahead, and a directory git cannot open answers with its
    /// trouble — never as a clean leg.
    #[test]
    fn a_folder_workspaces_legs_sample_on_their_own_bases() {
        if !have_git() {
            return;
        }
        let root = std::env::temp_dir().join(format!("msmn-wt-folder-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        std::fs::create_dir_all(&root).unwrap();
        let run = |dir: &Path, args: &[&str]| {
            let ok = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
            assert!(ok.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&ok.stderr));
        };
        let init = |name: &str| -> PathBuf {
            let dir = root.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            run(&dir, &["init", "-q", "-b", "main"]);
            run(&dir, &["config", "user.email", "t@t"]);
            run(&dir, &["config", "user.name", "t"]);
            std::fs::write(dir.join("a.txt"), "hello\n").unwrap();
            run(&dir, &["add", "."]);
            run(&dir, &["commit", "-qm", "init"]);
            dir
        };
        let (api, web) = (init("api"), init("web"));
        assert!(!root.join(".git").exists(), "the root stays a folder");
        // A folder with no repository in it: the lab's shape for a leg
        // whose checkout is gone.
        std::fs::create_dir_all(root.join("gone")).unwrap();
        let branch = "msmn/T-1-fix-thing";
        let api_base = branch_tip(&api, "main");
        run(&api, &["checkout", "-q", "-b", branch]);
        for n in 1..=3 {
            std::fs::write(api.join(format!("work{n}.txt")), format!("work {n}\n")).unwrap();
            run(&api, &["add", "."]);
            run(&api, &["commit", "-qm", &format!("work {n}")]);
        }
        let web_base = branch_tip(&web, "main");
        run(&web, &["branch", branch]);
        let input = |base_oid: &str| {
            vec![FlagInput {
                landing_tip: None,
                recut: None,
                ticket: ulid::Ulid(1),
                branch: branch.into(),
                base_oid: base_oid.into(),
                seen: None,
                since: String::new(),
            }]
        };
        let query = |name: &str, repo: PathBuf, base_oid: &str| RepoQuery {
            name: name.into(),
            repo,
            base: "main".into(),
            upstream: None,
            forge: false,
            inputs: input(base_oid),
        };
        let queries = vec![
            query("api", api.clone(), &api_base),
            query("web", web.clone(), &web_base),
            query("gone", root.join("gone"), ""),
        ];
        let samples = compute_repo_flags(&queries);
        assert_eq!(samples.len(), 3);
        let api_f = &samples[0].flags.flags[0];
        assert_eq!(api_f.ahead, 3, "{api_f:?}");
        assert_eq!(api_f.tip, branch_tip(&api, branch));
        assert!(!api_f.tip.is_empty() && !api_f.merged && !api_f.needs_rebase);
        assert_eq!(api_f.trouble, None);
        assert_eq!(samples[0].flags.base_tip, api_base);
        let web_f = &samples[1].flags.flags[0];
        assert!(web_f.ahead == 0 && !web_f.merged && web_f.trouble.is_none(), "{web_f:?}");
        assert_eq!(web_f.tip, web_base);
        let gone_f = &samples[2].flags.flags[0];
        assert!(
            gone_f.trouble.as_deref().is_some_and(|t| t.contains("not a git repository")),
            "{:?}",
            gone_f.trouble
        );
        assert!(gone_f.tip.is_empty() && gone_f.ahead == 0, "{gone_f:?}");
        assert!(samples[2].flags.base_tip.is_empty());
        std::fs::remove_dir_all(&root).ok();
    }

    // ---- workspace worktrees: one leg per repo (T-368) ------------------------

    use crate::testrepo::{self, workspace_scratch};

    fn ws_binding(name: &str) -> Binding {
        Binding {
            path: PathBuf::from("/wt/T-1-x"),
            branch: "msmn/T-1-x".into(),
            base_oid: "r0".into(),
            branch_oid: "r0".into(),
            status: BindingStatus::Attached,
            locked: false,
            repos: vec![
                RepoBinding {
                    recut: None,
                    name: String::new(),
                    base: "master".into(),
                    default_base: "trunk".into(),
                    base_oid: "r0".into(),
                    branch_oid: "r0".into(),
                },
                RepoBinding {
                    recut: None,
                    name: name.into(),
                    base: "main".into(),
                    default_base: "main".into(),
                    base_oid: "a0".into(),
                    branch_oid: "a1".into(),
                },
            ],
            recut: None,
            setup: None,
            init: None,
        }
    }

    #[test]
    fn legs_of_a_single_binding_is_one_root_leg() {
        let b = binding(BindingStatus::Attached, "msmn/T-1-x");
        let legs = b.legs(Path::new("/repo"), "main");
        assert_eq!(legs.len(), 1);
        assert_eq!(legs[0].name, "");
        assert_eq!(legs[0].repo, Path::new("/repo"));
        assert_eq!(legs[0].path, Path::new("/nowhere"));
        assert_eq!(legs[0].base, "main", "the daemon's base, not the binding's");
        assert!(!b.is_workspace() && b.has_root_leg());
        assert_eq!(leg_word(""), "root");
        assert_eq!(leg_word("api"), "api");
    }

    #[test]
    fn legs_of_a_workspace_binding_map_root_and_children() {
        let b = ws_binding("api");
        let legs = b.legs(Path::new("/repo"), "ignored");
        assert_eq!(legs.len(), 2);
        assert_eq!(legs[0].name, "");
        assert_eq!(legs[0].repo, Path::new("/repo"));
        assert_eq!(legs[0].path, Path::new("/wt/T-1-x"));
        assert_eq!(legs[0].base, "trunk");
        assert_eq!(legs[1].name, "api");
        assert_eq!(legs[1].repo, Path::new("/repo/api"));
        assert_eq!(legs[1].path, Path::new("/wt/T-1-x/api"));
        assert_eq!((legs[1].base.as_str(), legs[1].base_oid.as_str()), ("main", "a0"));
        let selected = b.legs_with_target(Path::new("/repo"), "ignored", Some("staging"));
        assert_eq!(
            selected.iter().map(|leg| leg.base.as_str()).collect::<Vec<_>>(),
            ["staging", "staging"]
        );
        let defaults = b.legs_with_target(Path::new("/repo"), "ignored", None);
        assert_eq!(
            defaults.iter().map(|leg| leg.base.as_str()).collect::<Vec<_>>(),
            ["trunk", "main"]
        );
        assert!(b.is_workspace() && b.has_root_leg());
        let mut folder = b.clone();
        folder.repos.remove(0);
        assert!(!folder.has_root_leg());
    }

    /// Schema 2 round-trips its legs; a single-repo binding is written
    /// without a `repos` key at all, so the file reads as it always did.
    #[test]
    fn schema_two_carries_legs_and_leaves_them_off_a_single_binding() {
        let single = binding(BindingStatus::Attached, "msmn/T-1-x");
        let text = serde_json::to_string(&single).unwrap();
        assert!(!text.contains("repos"), "{text}");
        let ws = ws_binding("api");
        let mut bindings = Bindings::new();
        bindings.insert(ulid::Ulid(1), ws.clone());
        let file =
            serde_json::to_string(&BindingsFile { schema_version: BINDINGS_SCHEMA, bindings })
                .unwrap();
        assert!(file.contains("\"schema_version\":2"));
        let back = parse_bindings(&file).unwrap();
        assert_eq!(back[&ulid::Ulid(1)].repos, ws.repos);
        // A schema-1 wrapper still loads, legless.
        let one = file
            .replace("\"schema_version\":2", "\"schema_version\":1")
            .replace(&serde_json::to_string(&ws.repos).unwrap(), "[]");
        assert!(parse_bindings(&one).unwrap()[&ulid::Ulid(1)].repos.is_empty());
    }

    fn ws_provision(
        root: &Path,
        is_meta: bool,
        progress: &mut dyn FnMut(u32, u32),
    ) -> std::result::Result<Binding, (String, String)> {
        let wtroot = root.join("_wtroot");
        std::fs::create_dir_all(&wtroot).unwrap();
        let census = crate::gitstatus::census(root);
        provision_workspace(
            root,
            &wtroot,
            &census,
            is_meta,
            ulid::Ulid(1),
            "T-1",
            "Fix",
            false,
            None,
            progress,
        )
    }

    #[test]
    fn workspace_provision_cuts_every_census_repo() {
        let Some(root) = workspace_scratch("wsprov") else { return };
        let mut seen = Vec::new();
        let b = ws_provision(&root, true, &mut |d, t| seen.push((d, t))).unwrap();
        assert_eq!(seen, vec![(1, 3), (2, 3), (3, 3)]);
        assert_eq!(b.branch, "msmn/T-1-fix");
        assert_eq!(b.status, BindingStatus::Attached);
        let names: Vec<&str> = b.repos.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["", "api", "web"], "root first, then census order");
        for leg in b.legs(&root, "") {
            assert!(leg.path.is_dir(), "{}", leg.path.display());
            assert_eq!(marker_ticket(&leg.path), Some(ulid::Ulid(1)), "{}", leg.name);
            assert_eq!(leg.base, "main");
            assert_eq!(leg.base_oid, branch_tip(&leg.repo, "main"));
            assert_eq!(
                testrepo::read(&leg.path, &["rev-parse", "--abbrev-ref", "HEAD"]).trim(),
                "msmn/T-1-fix"
            );
        }
        assert!(b.path.join("CLAUDE.md").is_file(), "the meta's files are in the container");
        assert!(b.path.join("api/server.ts").is_file());
        assert!(b.path.join("web/page.tsx").is_file());
        // The gitfile child (a worktree of `web`, sharing its refs) stays on
        // its own branch, and the declared submodule was never touched.
        assert_eq!(
            testrepo::read(&root.join(".wt-web"), &["rev-parse", "--abbrev-ref", "HEAD"]).trim(),
            "feedback"
        );
        assert!(branch_tip(&root.join("vendored"), "msmn/T-1-fix").is_empty());
        assert!(verify_on_disk(ulid::Ulid(1), &b, &root));
        assert!(!verify_on_disk(ulid::Ulid(2), &b, &root));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn workspace_provision_on_a_folder_has_no_root_leg() {
        let Some(root) = workspace_scratch("wsfolder") else { return };
        std::fs::remove_dir_all(root.join(".git")).unwrap();
        let b = ws_provision(&root, false, &mut |_, _| {}).unwrap();
        let names: Vec<&str> = b.repos.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["api", "web"]);
        assert!(!b.has_root_leg());
        assert!(b.base_oid.is_empty() && b.branch_oid.is_empty());
        assert!(b.path.join("CLAUDE.md").is_file(), "the root's CLAUDE.md is copied in");
        assert!(!b.path.join(".git").exists(), "a plain directory, not a worktree");
        assert!(verify_on_disk(ulid::Ulid(1), &b, &root));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn workspace_provision_fails_closed_on_a_detached_child() {
        let Some(root) = workspace_scratch("wsdetached") else { return };
        testrepo::run(&root.join("web"), &["checkout", "-q", "--detach"]);
        let (stage, message) = ws_provision(&root, true, &mut |_, _| {}).unwrap_err();
        assert_eq!(stage, "precheck");
        assert!(message.starts_with("web "), "{message}");
        assert!(message.contains("detached"), "{message}");
        assert!(
            std::fs::read_dir(root.join("_wtroot")).unwrap().next().is_none(),
            "nothing written"
        );
        for leg in ["", "api", "web"] {
            assert!(branch_tip(&root.join(leg), "msmn/T-1-fix").is_empty(), "{leg}");
        }
        // A branch already held in one child is refused the same way.
        testrepo::run(&root.join("web"), &["checkout", "-q", "main"]);
        testrepo::run(&root.join("api"), &["branch", "msmn/T-1-fix"]);
        let (stage, message) = ws_provision(&root, true, &mut |_, _| {}).unwrap_err();
        assert_eq!(stage, "precheck");
        assert!(message.ends_with("already exists in api"), "{message}");
        std::fs::remove_dir_all(&root).ok();
    }

    /// A child that fails to add takes the legs already added with it.
    #[test]
    fn workspace_provision_rolls_back_a_failed_child() {
        let Some(root) = workspace_scratch("wsrollback") else { return };
        // The precheck reads `web` fine; its add fails because git cannot
        // write the admin entry under a read-only `worktrees/` dir.
        let admin = root.join("web/.git/worktrees");
        let perm = |mode: u32| {
            std::fs::set_permissions(&admin, std::os::unix::fs::PermissionsExt::from_mode(mode))
                .unwrap()
        };
        perm(0o555);
        let mut seen = Vec::new();
        let err = ws_provision(&root, true, &mut |d, t| seen.push((d, t))).unwrap_err();
        perm(0o755);
        assert_eq!(err.0, "add");
        assert!(err.1.starts_with("web: "), "{}", err.1);
        assert_eq!(seen, vec![(1, 3), (2, 3)], "root and api landed before web failed");
        assert!(
            std::fs::read_dir(root.join("_wtroot")).unwrap().next().is_none(),
            "the container and every leg are gone"
        );
        for leg in ["", "api", "web"] {
            assert!(branch_tip(&root.join(leg), "msmn/T-1-fix").is_empty(), "{leg} branch gone");
            assert!(
                !testrepo::read(&root.join(leg), &["worktree", "list", "--porcelain"])
                    .contains("T-1-fix"),
                "{leg} still lists the tree"
            );
        }
        // And the next attempt succeeds outright.
        assert!(ws_provision(&root, true, &mut |_, _| {}).is_ok());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn rebuild_from_disk_recovers_a_workspace_binding() {
        let Some(root) = workspace_scratch("wsrebuild") else { return };
        let b = ws_provision(&root, true, &mut |_, _| {}).unwrap();
        let rebuilt = rebuild_from_disk(&root, &root.join("_wtroot"));
        let got = rebuilt.get(&ulid::Ulid(1)).expect("the workspace binding is recovered");
        assert_eq!(got.path, b.path);
        assert_eq!(got.branch, b.branch);
        assert_eq!(got.status, BindingStatus::Attached);
        let names: Vec<&str> = got.repos.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["", "api", "web"]);
        for r in &got.repos {
            assert_eq!(r.base, "main");
            assert!(!r.base_oid.is_empty() && !r.branch_oid.is_empty());
        }
        // A folder root: found through the children alone.
        std::fs::remove_dir_all(root.join(".git")).unwrap();
        let rebuilt = rebuild_from_disk(&root, &root.join("_wtroot"));
        let got = rebuilt.get(&ulid::Ulid(1)).unwrap();
        let names: Vec<&str> = got.repos.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["api", "web"]);
        assert_eq!(got.path, b.path);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn reconcile_settles_a_partial_workspace() {
        let Some(root) = workspace_scratch("wsreconcile") else { return };
        let b = ws_provision(&root, true, &mut |_, _| {}).unwrap();
        // Whole on disk, persisted mid-provision → Attached.
        let mut bindings = Bindings::new();
        bindings
            .insert(ulid::Ulid(1), Binding { status: BindingStatus::Provisioning, ..b.clone() });
        assert!(reconcile_interrupted(&root, &mut bindings));
        assert_eq!(bindings[&ulid::Ulid(1)].status, BindingStatus::Attached);

        // Even a leg at its cut is part of a saved workspace. Losing one
        // directory mid-replay must not cost any of the branches.
        remove(&root.join("web"), &b.path.join("web")).unwrap();
        bindings
            .insert(ulid::Ulid(1), Binding { status: BindingStatus::Provisioning, ..b.clone() });
        assert!(reconcile_interrupted(&root, &mut bindings));
        let prior = &bindings[&ulid::Ulid(1)];
        assert_eq!(prior.status, BindingStatus::Evicted);
        for leg in prior.legs(&root, "") {
            assert_eq!(branch_tip(&leg.repo, &b.branch), leg.base_oid);
        }
        let b = provision_existing(&root, ulid::Ulid(1), prior).unwrap();
        assert!(verify_on_disk(ulid::Ulid(1), &b, &root));

        // A restart while still queued has no directories at all. The
        // committed leg and its untouched siblings must all replay.
        testrepo::commit(&b.path.join("api"), "new.ts", "x\n", "work");
        assert!(teardown(ulid::Ulid(1), &b, &b.legs(&root, ""), &|_| None));
        bindings.insert(ulid::Ulid(1), Binding { status: BindingStatus::Queued, ..b.clone() });
        assert!(reconcile_interrupted(&root, &mut bindings));
        assert_eq!(bindings[&ulid::Ulid(1)].status, BindingStatus::Evicted);
        let again = provision_existing(&root, ulid::Ulid(1), &bindings[&ulid::Ulid(1)]).unwrap();
        assert!(verify_on_disk(ulid::Ulid(1), &again, &root));
        assert!(again.path.join("api/new.ts").is_file());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn provision_existing_replays_a_workspace() {
        let Some(root) = workspace_scratch("wsreplay") else { return };
        let b = ws_provision(&root, true, &mut |_, _| {}).unwrap();
        testrepo::commit(&b.path.join("api"), "new.ts", "x\n", "work");
        let kept = teardown(ulid::Ulid(1), &b, &b.legs(&root, ""), &|_| None);
        assert!(kept, "no branch deleted");
        assert!(!b.path.exists());
        let again = provision_existing(&root, ulid::Ulid(1), &b).unwrap();
        assert_eq!(again.status, BindingStatus::Attached);
        assert_eq!(again.repos.len(), 3);
        for leg in again.legs(&root, "") {
            assert!(leg.path.is_dir(), "{}", leg.name);
            assert_eq!(marker_ticket(&leg.path), Some(ulid::Ulid(1)));
        }
        assert!(again.path.join("api/new.ts").is_file(), "the work came back");
        let api = again.repos.iter().find(|r| r.name == "api").unwrap();
        assert_eq!(api.branch_oid, branch_tip(&root.join("api"), &b.branch), "tip re-read");
        assert_ne!(api.branch_oid, api.base_oid);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn workspace_teardown_removes_every_leg_and_the_container() {
        let Some(root) = workspace_scratch("wsteardown") else { return };
        let b = ws_provision(&root, true, &mut |_, _| {}).unwrap();
        testrepo::commit(&b.path.join("api"), "new.ts", "x\n", "work");
        ff_merge(&root.join("api"), &b.branch, "main").unwrap();
        let kept = teardown(ulid::Ulid(1), &b, &b.legs(&root, ""), &|leg| {
            Some(!(leg.name == "api" || branch_tip(&leg.repo, "msmn/T-1-fix") == leg.base_oid))
        });
        assert!(!kept);
        assert!(!b.path.exists());
        for leg in ["", "api", "web"] {
            assert!(branch_tip(&root.join(leg), &b.branch).is_empty(), "{leg}");
            assert!(
                !testrepo::read(&root.join(leg), &["worktree", "list", "--porcelain"])
                    .contains("T-1-fix"),
                "{leg} still lists the tree"
            );
        }
        // A folder container is a plain directory, removed last.
        std::fs::remove_dir_all(root.join(".git")).unwrap();
        let b = ws_provision(&root, false, &mut |_, _| {}).unwrap();
        assert!(!teardown(ulid::Ulid(1), &b, &b.legs(&root, ""), &|_| Some(true)));
        assert!(!b.path.exists());
        std::fs::remove_dir_all(&root).ok();
    }

    fn leg_flags(
        name: &str,
        base_oid: &str,
        tip: &str,
        ahead: u32,
        merged: bool,
        nr: bool,
    ) -> RepoFlags {
        RepoFlags {
            name: name.into(),
            base: "main".into(),
            base_tip: format!("bt-{name}"),
            counted: String::new(),
            base_oid: base_oid.into(),
            tip: tip.into(),
            ahead,
            merged,
            needs_rebase: nr,
            conflict: false,
            merged_in: String::new(),
            merged_oid: String::new(),
            content: None,
            unchecked: false,
            trouble: None,
            ..Default::default()
        }
    }

    /// T-780: both legs read merged by patch-id against `origin/main` before
    /// the forge's read; the MR merged at the tip names the landing all the
    /// same, and a second fold changes nothing.
    #[test]
    fn the_forge_names_a_merge_the_git_road_found_first() {
        let mut leg = leg_flags("", "b0", "t1", 0, true, false);
        leg.merged_in = "origin/main".into();
        leg.merged_oid = "pm".into();
        let pr = mesimon_core::forge::Pr {
            forge: mesimon_core::forge::Forge::GitLab,
            repo: "g/r".into(),
            number: 8,
            title: String::new(),
            url: "https://gitlab.com/g/r/-/merge_requests/8".into(),
            state: mesimon_core::forge::PrState::Merged,
            head_oid: "t1".into(),
            head_ref: "msmn/T-10-x".into(),
            target_ref: "main".into(),
            merge_oid: "m8".into(),
            conflict: false,
            review: mesimon_core::forge::Review::None,
            pipeline: mesimon_core::forge::Pipeline::Passed,
            pipeline_run: 0,
            failed_runs: Vec::new(),
            updated_ms: 1,
            merged_ms: 0,
            deployed: Vec::new(),
            landed_tips: Vec::new(),
            lacks: Vec::new(),
            reviewed: false,
            aside: false,
        };
        assert!(leg.fold_forge_merge(&pr));
        assert_eq!((leg.merged_in.as_str(), leg.merged_oid.as_str()), ("main (MR !8)", "m8"));
        assert!(leg.merged);
        assert!(!leg.fold_forge_merge(&pr));
        // T-796: a leg still at its cut lands nothing, though a PR merged
        // fast-forward names that commit as its head.
        let mut fresh = leg_flags("", "t1", "t1", 0, false, false);
        assert!(!fresh.fold_forge_merge(&pr));
        assert!(!fresh.merged && fresh.merged_in.is_empty());
    }

    /// T-786: !9 from the ticket's branch merged and named the leg; then !11
    /// from `fix/a` merged, `origin/main` moved, and the git road re-judged
    /// the leg by patch-id against it (`origin/main`). The fold still finds
    /// !9 at the tip and the leg keeps `main (MR !9)`.
    #[test]
    fn a_leg_merged_by_the_forge_keeps_its_words_after_a_later_merge() {
        use mesimon_core::forge::{merged_at, ticket_set, Forge, Pipeline, Pr, PrState, Review};
        let mr = |number: u64, head: &str, head_ref: &str, merge: &str, updated_ms: u64| Pr {
            forge: Forge::GitLab,
            repo: "g/api".into(),
            number,
            title: String::new(),
            url: format!("https://gitlab.com/g/api/-/merge_requests/{number}"),
            state: PrState::Merged,
            head_oid: head.into(),
            head_ref: head_ref.into(),
            target_ref: "main".into(),
            merge_oid: merge.into(),
            conflict: false,
            review: Review::None,
            pipeline: Pipeline::Passed,
            pipeline_run: 0,
            failed_runs: Vec::new(),
            updated_ms,
            merged_ms: 0,
            deployed: Vec::new(),
            landed_tips: Vec::new(),
            lacks: Vec::new(),
            reviewed: false,
            aside: false,
        };
        let set =
            ticket_set(vec![mr(9, "t1", "msmn/T-13-a", "m9", 1), mr(11, "f1", "fix/a", "m11", 2)]);
        let mut leg = leg_flags("", "b0", "t1", 1, true, false);
        leg.merged_in = "origin/main".into();
        leg.merged_oid = "p11".into();
        let pr = merged_at(&set, &["g/api".into()], &leg.tip).expect("!9 is merged at the tip");
        assert!(leg.fold_forge_merge(pr));
        assert_eq!((leg.merged_in.as_str(), leg.merged_oid.as_str()), ("main (MR !9)", "m9"));
        assert!(!leg.fold_forge_merge(pr), "every later pass folds the same words");
    }

    /// A single leg's aggregate is that leg, field for field — the
    /// single-repo board reads exactly what it read before.
    #[test]
    fn aggregate_of_one_leg_is_that_leg() {
        for (tip, ahead, merged, nr) in [
            ("b0", 0, false, false),
            ("b1", 1, false, true),
            ("b2", 0, true, false),
            ("", 0, false, true),
        ] {
            let l = leg_flags("", "b0", tip, ahead, merged, nr);
            let a = aggregate(std::slice::from_ref(&l));
            assert_eq!((a.merged, a.ahead, a.needs_rebase), (merged, ahead, nr), "{tip}");
            assert_eq!(a.tip, tip);
            assert_eq!(a.base_tip, "bt-");
        }
    }

    #[test]
    fn aggregate_judges_touched_legs_and_sums_ahead() {
        // `api` has work, `web` is untouched with a moved base: `web` is silent.
        let api = leg_flags("api", "a0", "a3", 3, false, false);
        let web_stale = leg_flags("web", "w0", "w0", 0, false, true);
        let a = aggregate(&[api.clone(), web_stale.clone()]);
        assert!(!a.merged && a.ahead == 3 && !a.needs_rebase);
        assert_eq!(a.tip, "a3+w0");
        assert_eq!(a.base_tip, "bt-api+bt-web");
        // `api` landed, `web` untouched: merged.
        let api_landed = leg_flags("api", "a0", "a3", 0, true, false);
        assert!(aggregate(&[api_landed.clone(), web_stale.clone()]).merged);
        // Two touched, one landed, one behind: not merged, needs a rebase.
        let web_behind = leg_flags("web", "w0", "w1", 1, false, true);
        let a = aggregate(&[api_landed.clone(), web_behind]);
        assert!(!a.merged && a.needs_rebase && a.ahead == 1);
        // Nothing touched: every leg judges, like the single leg.
        let fresh = leg_flags("api", "a0", "a0", 0, false, false);
        let a = aggregate(&[fresh, web_stale]);
        assert!(!a.merged && a.needs_rebase, "single-repo stale parity");
        // An untouched leg cut past a local base behind it (T-1300): its
        // count is upstream commits, never the ticket's.
        let cut_ahead = leg_flags("web", "w0", "w0", 6, false, false);
        let a = aggregate(std::slice::from_ref(&cut_ahead));
        assert_eq!((a.merged, a.ahead), (false, 0));
        assert_eq!(merge_word(a.merged, a.needs_rebase, a.ahead), "clean");
        assert_eq!(aggregate(&[api.clone(), cut_ahead]).ahead, 3);
        // `merged_in`: the root's, else the first leg with one.
        let mut root = leg_flags("", "r0", "r1", 1, true, false);
        root.merged_in = "origin/master".into();
        let mut api_in = api_landed;
        api_in.merged_in = "main".into();
        assert_eq!(aggregate(&[api_in.clone(), root]).merged_in, "origin/master");
        assert_eq!(aggregate(&[api_in]).merged_in, "main");
        // A conflict anywhere is the ticket's.
        let mut c = api;
        c.conflict = true;
        assert!(aggregate(&[c]).conflict);
    }

    /// Unmerged only for want of a scan (T-1064): every judged leg not read
    /// merged is unchecked. One leg answered unmerged answers the ticket.
    #[test]
    fn aggregate_is_unchecked_only_where_no_leg_answered_unmerged() {
        let mut api = leg_flags("api", "a0", "a3", 3, false, false);
        api.unchecked = true;
        let web_landed = leg_flags("web", "w0", "w1", 0, true, false);
        let web_stale = leg_flags("web", "w0", "w0", 0, false, true);
        assert!(aggregate(&[api.clone()]).unchecked);
        assert!(aggregate(&[api.clone(), web_landed.clone()]).unchecked, "the rest landed");
        assert!(aggregate(&[api.clone(), web_stale]).unchecked, "an untouched leg is silent");
        let web_ahead = leg_flags("web", "w0", "w1", 1, false, false);
        assert!(!aggregate(&[api.clone(), web_ahead]).unchecked, "web answered unmerged");
        let mut both = web_landed.clone();
        both.name = "api".into();
        assert!(!aggregate(&[both, web_landed]).unchecked, "merged is an answer");
        // A forge's merge answers it, and so does cutting it again at its tip.
        let mut folded = api.clone();
        folded.rebase_on_tip();
        assert!(!folded.unchecked);
    }

    #[test]
    fn workspace_flags_come_back_per_leg() {
        let Some(root) = workspace_scratch("wsflags") else { return };
        let b = ws_provision(&root, true, &mut |_, _| {}).unwrap();
        testrepo::commit(&b.path.join("api"), "new.ts", "x\n", "work");
        let bound = b.legs(&root, "");
        let queries: Vec<RepoQuery> = bound
            .iter()
            .map(|leg| RepoQuery {
                name: leg.name.clone(),
                repo: leg.repo.clone(),
                base: leg.base.clone(),
                upstream: None,
                forge: false,
                inputs: vec![FlagInput {
                    landing_tip: None,
                    recut: None,
                    ticket: ulid::Ulid(1),
                    branch: b.branch.clone(),
                    base_oid: leg.base_oid.clone(),
                    seen: None,
                    since: String::new(),
                }],
            })
            .collect();
        let samples = compute_repo_flags(&queries);
        assert_eq!(samples.len(), 3);
        let legs: Vec<RepoFlags> = samples
            .iter()
            .zip(&bound)
            .map(|(s, leg)| RepoFlags::of(leg, s, &s.flags.flags[0], &b.branch))
            .collect();
        assert_eq!(legs[1].name, "api");
        assert_eq!(legs[1].ahead, 1);
        assert!(!legs[0].touched() && !legs[2].touched());
        let a = aggregate(&legs);
        assert!(!a.merged && a.ahead == 1 && !a.needs_rebase, "{a:?}");
        ff_merge(&root.join("api"), &b.branch, "main").unwrap();
        let samples = compute_repo_flags(&queries);
        assert!(samples[1].flags.flags[0].merged);
        std::fs::remove_dir_all(&root).ok();
    }

    /// The tip on record is the one that lands, whatever was committed after
    /// it was read, and only git's own no is a no.
    #[test]
    fn a_merge_lands_the_tip_it_was_given() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        testrepo::init(&repo, "a", "one");
        let base = branch_tip(&repo, "main");
        testrepo::run(&repo, &["checkout", "-qb", "topic"]);
        testrepo::commit(&repo, "b", "two", "deliver");
        let legs = [Leg {
            recut: None,
            name: String::new(),
            repo: repo.clone(),
            path: dir.path().join("topic"),
            base: "main".into(),
            base_oid: base.clone(),
            branch_oid: base.clone(),
        }];
        let tips = leg_tips(&legs, "topic");
        testrepo::run(&repo, &["commit", "-q", "--amend", "-m", "amended"]);
        testrepo::run(&repo, &["checkout", "-q", "main"]);
        assert_ne!(leg_tips(&legs, "topic"), tips);
        assert!(matches!(merge_legs(&legs, &tips, None), LegMerge::Merged(_)));
        assert_eq!(branch_tip(&repo, "main"), tips[0]);

        assert_eq!(ancestry(&repo, &base, "main"), Some(true));
        assert_eq!(ancestry(&repo, "topic", "main"), Some(false));
        let gone = "1".repeat(40);
        assert_eq!(ancestry(&repo, &gone, "main"), None);
        assert!(matches!(merge_legs(&legs, &[gone], None), LegMerge::Refused { error, .. }
            if error.contains("could not compare")));
        assert_eq!(branch_tip(&repo, "main"), tips[0]);
    }

    #[test]
    fn a_leg_that_stays_locked_keeps_the_ones_before_it_locked() {
        let Some(root) = workspace_scratch("wsunlock") else { return };
        let b = ws_provision(&root, true, &mut |_, _| {}).unwrap();
        let mut legs = b.legs(&root, "");
        let me = uuid::Uuid::new_v4();
        let locked = |legs: &[Leg]| {
            let of = |l: &Leg| {
                list_worktrees(&l.repo)
                    .unwrap()
                    .iter()
                    .filter(|r| r.locked_reason.is_some())
                    .count()
            };
            legs.iter().map(of).collect::<Vec<_>>()
        };
        assert!(lock_legs(&legs, "T-1", me));
        let taken = locked(&legs);
        assert!(taken.len() > 1 && taken.iter().all(|n| *n == 1), "{taken:?}");
        let last = legs.len() - 1;
        let path = std::mem::replace(&mut legs[last].path, root.join("nowhere"));
        assert_eq!(unlock_legs(&legs, "T-1", me), Unlocked::Held);
        assert_eq!(locked(&legs), taken);
        // The first leg's lock cannot be put back: said, and not called held.
        use std::os::unix::fs::PermissionsExt;
        unlock(&legs[0].repo, &legs[0].path).unwrap();
        let admin = git(&legs[0].path, &["rev-parse", "--absolute-git-dir"]).unwrap();
        let mode = |m| std::fs::set_permissions(admin.trim(), PermissionsExt::from_mode(m));
        mode(0o555).unwrap();
        assert_eq!(unlock_legs(&legs, "T-1", me), Unlocked::Torn);
        mode(0o755).unwrap();
        legs[last].path = path;
        assert!(locked(&legs)[0] == 0 && locked(&legs)[last] == 1);
        // The next lock takes the whole tree, over the leg still locked.
        assert!(lock_legs(&legs, "T-1", me));
        assert_eq!(locked(&legs), taken);
        assert!(!lock_legs(&legs, "T-2", me), "another ticket's lock is not ours");
        assert!(lock_legs(&legs, "T-1", me));
        assert_eq!(unlock_legs(&legs, "T-1", me), Unlocked::Whole);
        assert!(locked(&legs).iter().all(|n| *n == 0));
    }

    #[test]
    fn workspace_merge_lands_leg_by_leg_and_stops_at_a_refusal() {
        let Some(root) = workspace_scratch("wsmerge") else { return };
        let b = ws_provision(&root, true, &mut |_, _| {}).unwrap();
        let legs = b.legs(&root, "");
        assert_eq!(merge_legs(&legs, &leg_tips(&legs, &b.branch), None), LegMerge::Nothing);

        testrepo::commit(&b.path.join("api"), "new.ts", "x\n", "api work");
        testrepo::commit(&b.path.join("web"), "page.tsx", "branch side\n", "web work");
        // `web`'s checkout is dirty on the very file: git refuses that ff.
        std::fs::write(root.join("web/page.tsx"), "uncommitted\n").unwrap();
        let got = merge_legs(&legs, &leg_tips(&legs, &b.branch), None);
        match got {
            LegMerge::Refused { landed, leg, base, error, .. } => {
                assert_eq!(landed, vec![("api".to_string(), "main".to_string())]);
                assert_eq!((leg.as_str(), base.as_str()), ("web", "main"));
                assert!(merge_refusal_detail(&error, &base).contains("uncommitted"), "{error}");
            }
            other => panic!("{other:?}"),
        }
        assert!(root.join("api/new.ts").is_file(), "api landed");
        assert!(!is_merged(&root.join("web"), &b.branch, "main"));
        // Clean the checkout: the next call continues where it stopped.
        testrepo::run(&root.join("web"), &["checkout", "-q", "--", "page.tsx"]);
        assert_eq!(
            merge_legs(&legs, &leg_tips(&legs, &b.branch), None),
            LegMerge::Merged(vec![("web".to_string(), "main".to_string())])
        );
        assert_eq!(merge_legs(&legs, &leg_tips(&legs, &b.branch), None), LegMerge::Already);
        assert_eq!(
            landed_words(&[("".into(), "master".into()), ("api".into(), "main".into())]),
            "master, api/main"
        );

        // `web`'s main moves on and the leg commits again: only `web` is named.
        testrepo::commit(&root.join("web"), "other.tsx", "main moved\n", "main moved");
        testrepo::commit(&b.path.join("web"), "more.tsx", "y\n", "more web work");
        testrepo::commit(&b.path.join("api"), "more.ts", "y\n", "more api work");
        assert_eq!(
            merge_legs(&legs, &leg_tips(&legs, &b.branch), None),
            LegMerge::NeedsRebase(vec![("web".to_string(), "main".to_string())])
        );
        assert!(
            !is_merged(&root.join("api"), &b.branch, "main"),
            "nothing moved on a rebase answer"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    // ------------------------------------------------------- init script

    /// The init script runs in the worktree with both paths named, under
    /// `sh` when it is not executable and as itself when it is; a failure
    /// and a timeout are reported as what they are, and an absent file
    /// runs nothing (T-614).
    #[test]
    fn the_init_script_runs_in_the_worktree_and_reports_how_it_went() {
        let dir = std::env::temp_dir().join(format!("msmn-init-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        // Canonical, as a provisioned worktree's path is: `sh` reports the
        // real `$PWD`, and macOS keeps its temp dir behind a symlink.
        let dir = dir.canonicalize().unwrap();
        let (repo, wt) = (dir.join("repo"), dir.join("wt"));
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        let leg = Leg {
            recut: None,
            name: String::new(),
            repo: repo.clone(),
            path: wt.clone(),
            base: "main".into(),
            base_oid: String::new(),
            branch_oid: String::new(),
        };
        let vars = vec![("MESIMON_TICKET".to_string(), "T-1".to_string())];
        let long = Duration::from_secs(20);
        assert!(run_init(&[], &leg, &vars, long).is_none(), "no file, no run");

        // Not executable: runs under sh, in the worktree, with the paths.
        let script = repo.join(INIT_SCRIPT);
        std::fs::write(
            &script,
            "echo \"$MESIMON_CHECKOUT|$MESIMON_WORKTREE|$PWD|$MESIMON_TICKET\" > marker\n\
             echo hello\necho oops >&2\n",
        )
        .unwrap();
        let r = run_init(&[], &leg, &vars, long).expect("a run");
        assert!(r.run.ok(), "{:?}", r.run);
        assert_eq!(r.leg, "");
        let marker = std::fs::read_to_string(wt.join("marker")).unwrap();
        assert_eq!(
            marker.trim(),
            format!("{}|{}|{}|T-1", repo.display(), wt.display(), wt.display())
        );
        assert!(r.output.contains("hello") && r.output.contains("oops"), "{:?}", r.output);
        assert!(r.run.detail().is_none(), "a run that went well says nothing on the page");

        // Executable with a shebang: runs as itself; its exit code is kept.
        std::fs::write(&script, "#!/bin/sh\nexit 2\n").unwrap();
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        let r = run_init(&[], &leg, &vars, long).expect("a run");
        assert_eq!(r.run.exit, Some(2));
        assert!(!r.run.timed_out && !r.run.ok());
        assert_eq!(r.run.detail().as_deref(), Some("init failed ∙ exit 2"));

        // Past the timeout the script is killed and the run says so.
        std::fs::write(&script, "#!/bin/sh\nsleep 30\n").unwrap();
        let r = run_init(&[], &leg, &vars, Duration::from_millis(300)).expect("a run");
        assert!(r.run.timed_out, "{:?}", r.run);
        assert!(r.run.ms < 10_000, "the kill did not wait for the sleep: {} ms", r.run.ms);
        assert_eq!(r.run.detail().as_deref(), Some("init timed out"));

        // The seam, and its default.
        assert_eq!(init_timeout(), Duration::from_secs(600));
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod eviction_tests {
    use super::*;
    use crate::testrepo;

    /// A repository holding `file`, and T-1's worktree provisioned under
    /// `worktrees` beside it, with its legs.
    fn evictable(
        file: &str,
        body: &str,
    ) -> (tempfile::TempDir, PathBuf, PathBuf, ulid::Ulid, Binding, Vec<Leg>) {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        testrepo::init(&repo, file, body);
        let root = dir.path().join("worktrees");
        std::fs::create_dir(&root).unwrap();
        let id = ulid::Ulid(1);
        let b = provision(&repo, &root, id, "T-1", "test", false, None).unwrap();
        let legs = b.legs(&repo, "main");
        (dir, repo, root, id, b, legs)
    }

    #[test]
    fn provision_existing_rolls_back_mark_and_include_and_reuses_only_its_own_tree() {
        use std::fs;
        use std::os::unix::fs::{symlink, PermissionsExt};

        let (_dir, repo, _, id, mut b, _) = evictable(".gitignore", ".env\n");
        testrepo::commit(&b.path, "work", "B", "work");
        let tip = branch_tip(&repo, &b.branch);
        remove(&repo, &b.path).unwrap();
        b.status = BindingStatus::Evicted;

        // Leave a directory where the marker file should go, after add.
        let hooks = repo.join("hooks");
        fs::create_dir(&hooks).unwrap();
        testrepo::run(&repo, &["config", "core.hooksPath", hooks.to_str().unwrap()]);
        let hook = hooks.join("post-checkout");
        fs::write(&hook, "#!/bin/sh\nmkdir \"$(git rev-parse --git-path mesimon-ticket)\"\n")
            .unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        let fails = |stage: &str| {
            assert_eq!(provision_existing(&repo, id, &b).unwrap_err().0, stage);
            assert!(!b.path.exists());
            assert_eq!(branch_tip(&repo, &b.branch), tip);
        };
        fails("mark");
        fs::remove_file(hook).unwrap();

        fs::write(repo.join(".worktreeinclude"), ".env\n").unwrap();
        symlink("absent", repo.join(".env")).unwrap();
        fails("include");
        fs::remove_file(repo.join(".env")).unwrap();
        fs::write(repo.join(".env"), "local").unwrap();
        let restored = provision_existing(&repo, id, &b).unwrap();
        assert_eq!(fs::read_to_string(restored.path.join(".env")).unwrap(), "local");
        assert_eq!(restored.branch_oid, tip);
        assert_eq!(restored.base_oid, b.base_oid);

        // Retry after losing the successful reply. Keep local edits.
        fs::write(b.path.join(".env"), "edited").unwrap();
        assert!(provision_existing(&repo, ulid::Ulid(2), &b).is_err());
        assert_eq!(provision_existing(&repo, id, &b).unwrap().status, BindingStatus::Attached);
        testrepo::run(&b.path, &["checkout", "-qb", "other"]);
        assert!(provision_existing(&repo, id, &b).is_err());
        assert_eq!(fs::read_to_string(b.path.join(".env")).unwrap(), "edited");
    }

    #[test]
    fn eviction_preserves_untracked_and_modified_files_but_frees_ignored_builds() {
        let (_dir, repo, root, id, b, legs) = evictable(".gitignore", "target/\n");
        std::fs::create_dir_all(b.path.join("stray/nested")).unwrap();
        std::fs::write(b.path.join("stray/nested/precious"), "mine").unwrap();
        let result = evict(&repo, &root, id, &b, &legs);
        assert!(!result.evicted);
        assert!(result.trouble.unwrap().contains("untracked"));
        assert_eq!(std::fs::read_to_string(b.path.join("stray/nested/precious")).unwrap(), "mine");
        std::fs::remove_dir_all(b.path.join("stray")).unwrap();
        std::fs::write(b.path.join(".gitignore"), "changed").unwrap();
        assert!(!evict(&repo, &root, id, &b, &legs).evicted);
        testrepo::run(&b.path, &["restore", ".gitignore"]);
        std::fs::create_dir(b.path.join("target")).unwrap();
        std::fs::write(b.path.join("target/build"), "disposable").unwrap();
        let result = evict(&repo, &root, id, &b, &legs);
        assert!(result.evicted, "{:?}", result.trouble);
        assert!(result.trouble.is_none(), "{:?}", result.trouble);
        assert!(!b.path.exists());
        assert_eq!(branch_tip(&repo, &b.branch), b.branch_oid);
        let again = provision_existing(&repo, id, &Binding { status: BindingStatus::Evicted, ..b })
            .unwrap();
        assert!(again.path.join(".gitignore").exists());
        assert!(!again.path.join("target").exists());
    }

    #[test]
    fn eviction_distinguishes_a_failed_detach_from_partial_staged_cleanup() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, repo, root, id, b, legs) = evictable(".gitignore", "target/\n");
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o555)).unwrap();
        let result = evict(&repo, &root, id, &b, &legs);
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!result.evicted, "a failed rename leaves the original whole");
        assert!(b.path.join(".gitignore").exists());
        std::fs::create_dir(b.path.join("target")).unwrap();
        std::fs::write(b.path.join("target/locked"), "build").unwrap();
        std::fs::set_permissions(b.path.join("target"), std::fs::Permissions::from_mode(0o555))
            .unwrap();
        let result = evict(&repo, &root, id, &b, &legs);
        let staged = std::fs::read_dir(&root).unwrap().next().unwrap().unwrap().path();
        std::fs::set_permissions(staged.join("target"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        assert!(result.evicted && !b.path.exists());
        let trouble = result.trouble.expect("partial deletion must be reported");
        assert!(
            trouble.contains("incomplete cleanup") && trouble.contains(staged.to_str().unwrap()),
            "{trouble}"
        );
        assert_eq!(branch_tip(&repo, &b.branch), b.branch_oid);
        assert!(
            provision_existing(&repo, id, &Binding { status: BindingStatus::Evicted, ..b }).is_ok()
        );
    }

    #[test]
    fn eviction_refuses_foreign_paths_ownership_and_changed_tips() {
        let (dir, repo, root, id, b, legs) = evictable("file", "one");
        assert!(!evict(&repo, dir.path(), id, &b, &legs).evicted);
        assert!(!evict(&repo, &root, ulid::Ulid(2), &b, &legs).evicted);
        testrepo::commit(&b.path, "file", "two", "external commit");
        assert!(!evict(&repo, &root, id, &b, &legs).evicted);
        assert_eq!(std::fs::read_to_string(b.path.join("file")).unwrap(), "two");
    }

    #[test]
    fn eviction_checks_every_workspace_leg_before_detaching_the_whole_root() {
        for meta in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let repo = dir.path().join("repo");
            if meta {
                testrepo::init(&repo, ".gitignore", "api/\nweb/\n");
            }
            testrepo::init(&repo.join("api"), "file", "api");
            testrepo::init(&repo.join("web"), "file", "web");
            if !meta {
                std::fs::write(repo.join("CLAUDE.md"), "folder instructions").unwrap();
            }
            let root = dir.path().join("worktrees");
            std::fs::create_dir(&root).unwrap();
            let id = ulid::Ulid(1);
            let b = provision_workspace(
                &repo,
                &root,
                &crate::gitstatus::census(&repo),
                meta,
                id,
                "T-1",
                "workspace",
                false,
                None,
                &mut |_, _| {},
            )
            .unwrap();
            let legs = b.legs(&repo, "main");
            std::fs::write(b.path.join("web/precious"), "mine").unwrap();
            assert!(!evict(&repo, &root, id, &b, &legs).evicted);
            assert!(legs.iter().all(|l| l.path.join("file").exists() || l.name.is_empty()));
            std::fs::remove_file(b.path.join("web/precious")).unwrap();
            if !meta {
                std::fs::write(b.path.join("stray"), "mine").unwrap();
                assert!(!evict(&repo, &root, id, &b, &legs).evicted);
                std::fs::remove_file(b.path.join("stray")).unwrap();
            }
            let result = evict(&repo, &root, id, &b, &legs);
            assert!(result.evicted && result.trouble.is_none(), "{:?}", result.trouble);
            assert!(legs
                .iter()
                .all(|l| !l.path.exists() && branch_tip(&l.repo, &b.branch) == l.branch_oid));
            assert!(!b.path.exists());
            let again =
                provision_existing(&repo, id, &Binding { status: BindingStatus::Evicted, ..b })
                    .unwrap();
            assert!(verify_on_disk(id, &again, &repo));
            if !meta {
                assert_eq!(
                    std::fs::read_to_string(again.path.join("CLAUDE.md")).unwrap(),
                    "folder instructions"
                );
            }
        }
    }
}
