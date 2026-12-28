//! Taking mesimon off a project (T-2133): what `mesimon clean`, `mesimon
//! uninstall` and `mesimon uninstall --all` share.
//!
//! Two halves. [`look`] reads and changes nothing: it is the preview and the
//! whole of `--dry-run`. [`clean`] stops this board's daemon and its private
//! tmux server, looks again now that nothing of the board's writes, and
//! removes only what both looks call finished.
//!
//! **Finished is what git proves, never what a record says.** A worktree goes
//! when it stands on its own `msmn/` branch with nothing uncommitted, nothing
//! half done and every commit reachable from the branch the board merges
//! into. A squash merge leaves the branch's own commits nowhere else, so it
//! is kept. Whatever git will not answer for is kept too, with the reason. A
//! ticket is all or nothing: one repository of a workspace with work in it
//! keeps the others.
//!
//! Only this board's own two sockets are ever spoken to.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context, Result};
use mesimon_core::board::MergeInto;
use mesimon_core::boardlink::Links;
use mesimon_core::command::{Command, Envelope, Response, PROTOCOL_VERSION};
use mesimon_core::Principal;

use crate::paths::{machine_links_file, project_key, state_root, Paths};
use crate::worktree::{self, git_read, WtRow};

/// How long the agents of a stopped server have to be gone.
const AGENTS_GONE: Duration = Duration::from_secs(10);

/// The files and folders mesimon keeps for the whole computer, beside the
/// boards' own state (`docs/PROMISES.md`, "What mesimon writes"). `CROWN.md`
/// and `team/` have rules of their own.
const MACHINE_FILES: [&str; 9] = [
    "agy-models.tsv",
    "links.toml",
    "notifications",
    "prefs.json",
    "tiers.toml",
    "update-check.json",
    "usage.json",
    "usage.lock",
    "welcomed",
];

/// One board on this computer: its state and runtime directories, and its
/// project folder where that was found.
#[derive(Debug, Clone)]
pub struct Board {
    pub paths: Paths,
    /// The project folder, there now and matching the board's key.
    pub root: Option<PathBuf>,
    /// Where the project was, when it is not there now.
    pub was: Option<PathBuf>,
}

impl Board {
    pub fn at(repo: &Path) -> Result<Self> {
        let paths = Paths::for_repo(repo)?;
        Ok(Self { root: Some(paths.repo_root.clone()), was: None, paths })
    }

    /// The board a state directory belongs to. No file there is a registry,
    /// but the directory's name is its project path's hash, so a path found
    /// anywhere is proven or refused by it.
    fn of_state_dir(state_dir: &Path, key: &str) -> Self {
        let rt_dir = crate::paths::runtime_root().join(key);
        let hint = root_hints(state_dir, &rt_dir).into_iter().find_map(|hint| {
            let there = hint.canonicalize().ok();
            match &there {
                Some(real) if project_key(real) == key => Some((there, hint)),
                _ if project_key(&hint) == key => Some((None, hint)),
                _ => None,
            }
        });
        let (root, was) = match hint {
            Some((Some(real), _)) => (Some(real), None),
            Some((None, was)) => (None, Some(was)),
            None => (None, None),
        };
        let repo_root = root.clone().or_else(|| was.clone()).unwrap_or_default();
        let paths = Paths {
            board_dir: repo_root.join(".mesimon"),
            repo_root,
            proj16: key.to_string(),
            rt_dir,
            state_dir: state_dir.to_path_buf(),
        };
        Self { paths, root, was }
    }

    /// What a person calls this board.
    pub fn name(&self) -> String {
        match self.root.as_ref().or(self.was.as_ref()) {
            Some(p) => mesimon_core::boardlink::board_name(&p.to_string_lossy()),
            None => self.paths.proj16.clone(),
        }
    }
}

/// Every path that may be the project of `state_dir`, best first. None is
/// trusted: the caller checks each against the board's key.
fn root_hints(state_dir: &Path, rt_dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(h) = hello(&rt_dir.join("orch.sock")) {
        out.push(PathBuf::from(h.repo_root));
    }
    for log in ["daemon.log", "daemon.log.1"] {
        let text = std::fs::read(state_dir.join(log)).unwrap_or_default();
        out.extend(String::from_utf8_lossy(&text).lines().rev().find_map(root_in_log_line));
    }
    // A worktree's gitfile names `<repo>/.git/worktrees/<name>`.
    for tree in subdirs(&state_dir.join(crate::paths::WORKTREES_DIR)) {
        for tree in git_trees(&tree) {
            let Ok(text) = std::fs::read_to_string(tree.join(".git")) else { continue };
            let Some(admin) = text.trim().strip_prefix("gitdir: ").map(PathBuf::from) else {
                continue;
            };
            out.extend(admin.ancestors().skip(3).take(2).map(Path::to_path_buf));
        }
    }
    let sessions = std::fs::read(state_dir.join("sessions.json")).unwrap_or_default();
    if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&sessions) {
        for s in v["sessions"].as_array().into_iter().flatten() {
            if let Some(cwd) = s["cwd"].as_str() {
                out.extend(Path::new(cwd).ancestors().map(Path::to_path_buf));
            }
        }
    }
    for pair in read_links().pairs {
        out.extend([PathBuf::from(pair.a), PathBuf::from(pair.b)]);
    }
    out
}

/// The project a journal's `started … repo <path> detached` line names.
fn root_in_log_line(line: &str) -> Option<PathBuf> {
    let (_, rest) = line.split_once(" started pid ")?;
    let (_, path) = rest.split_once(" repo ")?;
    let path = path.strip_suffix(" detached").or_else(|| path.strip_suffix(" foreground"))?;
    Some(PathBuf::from(path))
}

/// The board links, read only: a file that does not parse links nothing.
fn read_links() -> Links {
    machine_links_file()
        .ok()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| toml::from_str(&t).ok())
        .unwrap_or_default()
}

/// Every board with state on this computer, and the state directories that
/// no board ever ran in.
pub struct Found {
    pub boards: Vec<Board>,
    pub scrap: Vec<PathBuf>,
}

pub fn discover() -> Result<Found> {
    let mut found = Found { boards: Vec::new(), scrap: Vec::new() };
    for dir in subdirs(&state_root()?) {
        let Some(key) = dir.file_name().and_then(OsStr::to_str).filter(|n| is_key(n)) else {
            continue;
        };
        if is_scrap(&dir) && !crate::paths::runtime_root().join(key).exists() {
            found.scrap.push(dir);
        } else {
            found.boards.push(Board::of_state_dir(&dir, key));
        }
    }
    found.boards.sort_by_key(|b| (b.root.is_none(), b.name(), b.paths.proj16.clone()));
    Ok(found)
}

fn is_key(name: &str) -> bool {
    name.len() == 16 && name.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

/// No board ever ran here: nothing but empty directories and `hooks/`, the
/// launch settings mesimon writes for a session and can write again.
fn is_scrap(dir: &Path) -> bool {
    let bare = |d: &Path| std::fs::read_dir(d).is_ok_and(|mut r| r.next().is_none());
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries.into_iter().all(|e| {
            e.is_ok_and(|e| {
                e.file_type().is_ok_and(|t| t.is_dir())
                    && (e.file_name() == "hooks" || bare(&e.path()))
            })
        })
    })
}

/// The real directories in `dir`, sorted; none where it cannot be read.
fn subdirs(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect();
    out.sort();
    out
}

struct Hello {
    repo_root: String,
    board_open: Option<bool>,
}

fn hello(sock: &Path) -> Option<Hello> {
    let env = Envelope {
        principal: Principal::Local,
        command: Command::Hello { version: PROTOCOL_VERSION, client: "mesimon-clean".into() },
    };
    let wait = Some(Duration::from_secs(2));
    match crate::oneshot::one_shot(sock, &env, wait, wait).ok()? {
        Response::Hello { repo_root, board_open, .. } => Some(Hello { repo_root, board_open }),
        _ => None,
    }
}

// ---- what is there ----------------------------------------------------------

/// One ticket's work in git: its worktree, its branch, or both.
#[derive(Debug, Clone)]
pub struct Work {
    /// The branch, or the folder's name where there is none.
    pub name: String,
    /// Its folder under this board's `worktrees/`, where it has one.
    pub dir: Option<PathBuf>,
    /// Why it stays. Empty is finished: safe to remove.
    pub keep: Vec<String>,
    legs: Vec<Leg>,
}

impl Work {
    pub fn finished(&self) -> bool {
        self.keep.is_empty()
    }

    fn keep(&mut self, why: impl Into<String>) {
        let why = why.into();
        if !self.keep.contains(&why) {
            self.keep.push(why);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Leg {
    repo: PathBuf,
    /// The worktree git has registered here, on disk or not.
    tree: Option<PathBuf>,
    /// The branch and the commit it was judged at.
    branch: Option<(String, String)>,
}

/// What a clean of one board would do. Reading it changed nothing.
#[derive(Debug, Clone)]
pub struct Plan {
    pub board: Board,
    /// The board's background process runs.
    pub daemon: bool,
    /// A terminal has the board open; `None` when its daemon would not say.
    pub open: Option<bool>,
    /// This process runs inside one of the board's own panes.
    pub inside: bool,
    pub agents: usize,
    pub terminals: usize,
    pub work: Vec<Work>,
    /// Paired phones and browsers, and connected assistants.
    pub phones: usize,
    pub assistants: usize,
    /// The board is shared with a team.
    pub shared: bool,
    /// Other boards this one is linked with.
    pub links: usize,
    /// Tickets under `<project>/.mesimon`, where that folder is there.
    pub tickets: Option<usize>,
    /// There is state or a runtime directory to remove.
    pub state: bool,
    leftovers: Vec<PathBuf>,
}

impl Plan {
    pub fn finished(&self) -> impl Iterator<Item = &Work> {
        self.work.iter().filter(|w| w.finished())
    }

    pub fn kept(&self) -> impl Iterator<Item = &Work> {
        self.work.iter().filter(|w| !w.finished())
    }

    /// Nothing of mesimon's is here but, at most, the tickets.
    pub fn is_clean(&self) -> bool {
        !self.state && self.leftovers.is_empty() && self.finished().next().is_none()
    }
}

/// Read what a clean of `board` would stop, remove and keep.
pub fn look(board: &Board) -> Result<Plan> {
    let paths = &board.paths;
    let sock = paths.tmux_sock();
    let hi = hello(&paths.orch_sock());
    let listens = hi.is_some() || mesimon_backend_tmux::listening(&paths.orch_sock());
    let panes = mesimon_backend_tmux::running_panes(&sock)?;
    let terminals = panes.iter().filter(|p| p.session.starts_with("msmn-term")).count();
    let (work, leftovers) = work_of(board)?;
    let me = paths.repo_root.to_string_lossy();
    Ok(Plan {
        daemon: listens,
        // One of another version, or too busy to answer, has not said no.
        open: hi.map_or((!listens).then_some(false), |h| h.board_open),
        inside: inside(&sock),
        agents: panes.len() - terminals,
        terminals,
        work,
        phones: grants(&paths.state_dir.join("mesophon.json")),
        assistants: grants(&paths.state_dir.join("assistants.json")),
        shared: paths.team_file().exists(),
        links: read_links().partners(&me).len(),
        tickets: (board.root.is_some() && paths.board_dir.is_dir())
            .then(|| subdirs(&paths.board_dir.join("board/tickets")).len()),
        state: paths.rt_dir.exists() || holds_state(&paths.state_dir),
        leftovers,
        board: board.clone(),
    })
}

/// Whether a state directory holds more than what an earlier clean left for
/// kept work: its worktrees, and the file that ties them to their tickets.
fn holds_state(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries.flatten().any(|e| {
            let name = e.file_name();
            name != crate::paths::WORKTREES_DIR && name != "worktrees.json"
        })
    })
}

/// How many grants a Remote Control file lists.
fn grants(file: &Path) -> usize {
    std::fs::read(file)
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| v["grants"].as_array().map(Vec::len))
        .unwrap_or(0)
}

/// Whether this process runs under the tmux server at `sock`: by the pane's
/// own `TMUX`, or by its parents where something in between dropped it.
fn inside(sock: &Path) -> bool {
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    if let Some(tmux) = std::env::var_os("TMUX") {
        let tmux = tmux.to_string_lossy().into_owned();
        let named = tmux.split(',').next().unwrap_or_default();
        if !named.is_empty() && real(Path::new(named)) == real(sock) {
            return true;
        }
    }
    if !mesimon_backend_tmux::listening(sock) {
        return false;
    }
    let Some(server) = mesimon_backend_tmux::server_pid(sock) else { return false };
    let mut pid = std::process::id();
    for _ in 0..64 {
        if pid == server {
            return true;
        }
        let Some(parent) = parent_of(pid).filter(|p| *p > 1) else { return false };
        pid = parent;
    }
    false
}

fn parent_of(pid: u32) -> Option<u32> {
    let out = std::process::Command::new("ps")
        .args(["-o", "ppid=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

/// A repository of the board, read once.
struct Repo {
    path: PathBuf,
    common: PathBuf,
    rows: Vec<WtRow>,
    /// The branches finished work is in, as full refs.
    into: Vec<String>,
    /// What to call them.
    into_word: String,
    /// The board's branches here and their tips.
    branches: BTreeMap<String, String>,
    /// The ones reachable from a branch in `into`.
    merged: BTreeSet<String>,
}

/// The `msmn/` branches of `repo` and their tips; those reachable from `into`
/// alone where one is named. One git for all of them: a project of many
/// repositories has thousands.
fn our_branches(repo: &Path, into: Option<&str>) -> Result<BTreeMap<String, String>> {
    let merged = into.map(|r| format!("--merged={r}"));
    let mut args = vec!["for-each-ref", "--format=%(objectname) %(refname:lstrip=2)"];
    args.extend(merged.as_deref());
    args.push("refs/heads/msmn/");
    let refs = git_read(repo, &args)
        .with_context(|| format!("git could not list branches in {}", repo.display()))?;
    Ok(refs
        .lines()
        .filter_map(|l| l.split_once(' '))
        .map(|(tip, name)| (name.to_string(), tip.to_string()))
        .collect())
}

impl Repo {
    fn read(path: PathBuf, merge_into: Option<&str>, bases: &BTreeSet<String>) -> Result<Self> {
        let rows = worktree::list_worktrees(&path)
            .with_context(|| format!("git could not read {}", path.display()))?;
        let common = common_dir(&path)?;
        let default = worktree::default_branch(&path).unwrap_or_default();
        let mut names: Vec<&str> = merge_into.into_iter().collect();
        names.push(&default);
        names.extend(bases.iter().map(String::as_str));
        let mut into: Vec<String> = Vec::new();
        let mut into_word = String::new();
        for name in names {
            if name.is_empty() || name == "HEAD" || is_ours(name) {
                continue;
            }
            let local = format!("refs/heads/{name}");
            let remote = worktree::upstream_base(&path, name).map(|r| format!("refs/remotes/{r}"));
            for full in std::iter::once(local).chain(remote) {
                let there = git_read(&path, &["rev-parse", "--verify", "--quiet", &full]).is_ok();
                if there && !into.contains(&full) {
                    into.push(full);
                    if into_word.is_empty() {
                        into_word = name.to_string();
                    }
                }
            }
        }
        let branches = our_branches(&path, None)?;
        let mut merged = BTreeSet::new();
        for full in into.iter().filter(|_| !branches.is_empty()) {
            merged.extend(our_branches(&path, Some(full))?.into_keys());
        }
        Ok(Self { path, common, rows, into, into_word, branches, merged })
    }

    /// The commit `branch` is at, and why it is not finished, if it is not.
    fn judge_branch(&self, branch: &str) -> (String, Option<String>) {
        let Some(tip) = self.branches.get(branch).cloned() else {
            return (String::new(), Some("git could not read its branch".into()));
        };
        if self.merged.contains(branch) {
            return (tip, None);
        }
        if self.into.is_empty() {
            return (tip, Some("no main branch to compare it with".into()));
        }
        let mut args = vec!["rev-list", "--count", tip.as_str(), "--not"];
        args.extend(self.into.iter().map(String::as_str));
        let only_here =
            git_read(&self.path, &args).ok().and_then(|n| n.trim().parse::<usize>().ok());
        let why = match only_here {
            Some(0) => Some("changed while it was read".into()),
            Some(n) => Some(format!("{} not in {}", count(n, "commit"), self.into_word)),
            None => Some("git could not read its commits".into()),
        };
        (tip, why)
    }

    /// Judge the worktree at `tree`, adding its leg and every reason to stay.
    fn judge_tree(&self, tree: &Path, row: &WtRow, work: &mut Work) {
        let mut leg = Leg { repo: self.path.clone(), tree: Some(tree.to_path_buf()), branch: None };
        if common_dir(tree).ok().as_ref() != Some(&self.common) {
            work.keep("git no longer knows this worktree");
            work.legs.push(leg);
            return;
        }
        if row.locked_reason.as_deref().is_some_and(|r| !r.starts_with("mesimon: ")) {
            work.keep("locked in git, not by mesimon");
        }
        if worktree::marker_ticket(tree).is_none() {
            work.keep("without mesimon's mark");
        }
        match git_read(tree, &["symbolic-ref", "--quiet", "--short", "HEAD"]) {
            Ok(branch) if is_ours(branch.trim()) => {
                let branch = branch.trim();
                let (tip, why) = self.judge_branch(branch);
                if let Some(why) = why {
                    work.keep(why);
                }
                leg.branch = Some((branch.to_string(), tip));
            }
            Ok(branch) => work.keep(format!("on the branch {}", branch.trim())),
            Err(_) => work.keep("on no branch, as in the middle of a rebase"),
        }
        let git_dir = git_read(tree, &["rev-parse", "--path-format=absolute", "--git-dir"])
            .map(|d| PathBuf::from(d.trim()));
        match &git_dir {
            Err(_) => work.keep("git could not read it"),
            Ok(dir) => {
                const UNDER_WAY: [&str; 6] = [
                    "MERGE_HEAD",
                    "CHERRY_PICK_HEAD",
                    "REVERT_HEAD",
                    "BISECT_LOG",
                    "rebase-merge",
                    "rebase-apply",
                ];
                if UNDER_WAY.iter().any(|f| dir.join(f).exists()) {
                    work.keep("a merge or rebase is under way");
                }
                // A submodule's own commits live in here and go with it.
                if !subdirs(&dir.join("modules")).is_empty() {
                    work.keep("has submodules, whose commits may be only there");
                }
            }
        }
        match uncommitted(tree) {
            Ok(0) => {}
            Ok(n) => work.keep(count(n, "uncommitted file")),
            Err(_) => work.keep("git could not read its files"),
        }
        work.legs.push(leg);
    }
}

fn common_dir(path: &Path) -> Result<PathBuf> {
    let dir = git_read(path, &["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
    Ok(PathBuf::from(dir.trim()).canonicalize()?)
}

/// Files with changes git has not committed, the ones it was told to look
/// past (`assume-unchanged`, `skip-worktree`) included.
fn uncommitted(tree: &Path) -> Result<usize> {
    let status = git_read(
        tree,
        &["status", "--porcelain=v1", "--no-renames", "-uall", "--ignore-submodules=none", "-z"],
    )?;
    let listed = git_read(tree, &["ls-files", "-v", "-z"])?;
    let hidden = listed.split('\0').filter(|f| {
        let (Some(tag), Some(file)) = (f.chars().next(), f.get(2..)) else { return false };
        tag.is_ascii_lowercase() || (tag == 'S' && tree.join(file).symlink_metadata().is_ok())
    });
    Ok(status.split('\0').filter(|s| !s.is_empty()).count() + hidden.count())
}

fn is_ours(branch: &str) -> bool {
    branch
        .strip_prefix(mesimon_core::workspace::BRANCH_NS)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// `1 commit`, `3 commits`, `2 branches`.
pub fn count(n: usize, word: &str) -> String {
    let end = match n {
        1 => "",
        _ if word.ends_with("ch") => "es",
        _ => "s",
    };
    format!("{n} {word}{end}")
}

/// `dir` and its immediate children that carry a `.git` of any kind.
fn git_trees(dir: &Path) -> Vec<PathBuf> {
    std::iter::once(dir.to_path_buf())
        .chain(subdirs(dir))
        .filter(|d| d.join(".git").symlink_metadata().is_ok())
        .collect()
}

/// Every worktree and branch of the board, judged, and the remains of
/// cleanups that did not finish.
fn work_of(board: &Board) -> Result<(Vec<Work>, Vec<PathBuf>)> {
    let paths = &board.paths;
    let trees = paths.worktrees_root();
    let trees = trees.canonicalize().unwrap_or(trees);
    let mut out: Vec<Work> = Vec::new();
    let mut leftovers = Vec::new();
    let mut to_judge = Vec::new();

    let repos = match &board.root {
        Some(root) => repos_of(root, paths)?,
        None => Vec::new(),
    };
    for entry in std::fs::read_dir(&trees).into_iter().flatten() {
        let entry = entry.context("read this board's worktrees")?;
        let (dir, name) = (entry.path(), entry.file_name().to_string_lossy().into_owned());
        if matches!(name.as_str(), ".metadata_never_index" | ".DS_Store") {
            continue;
        }
        let mut work = Work { name, dir: Some(dir.clone()), keep: Vec::new(), legs: Vec::new() };
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            work.keep("not a worktree");
            out.push(work);
            continue;
        }
        if std::fs::read_dir(&dir).is_ok_and(|mut r| r.next().is_none())
            || is_eviction_remains(&dir, &work.name)
        {
            leftovers.push(dir);
            continue;
        }
        if board.root.is_none() {
            work.keep("its project folder is not there to check it against");
            out.push(work);
            continue;
        }
        to_judge.push(work);
    }
    out.extend(judge_all(to_judge, &repos, board));

    let bound: BTreeSet<String> = worktree::load_bindings(paths)
        .map(|b| b.into_values().map(|b| b.branch).collect())
        .unwrap_or_default();
    let machine = trees.parent().and_then(Path::parent).map(Path::to_path_buf);
    for repo in &repos {
        let elsewhere = |row: &&WtRow| !row.path.starts_with(&trees);
        let another_boards = |row: &WtRow| {
            !row.path.starts_with(&trees)
                && machine.as_ref().is_some_and(|m| row.path.starts_with(m))
        };
        // Two boards may share one repository. A branch neither checked out
        // here nor in this board's record may then be the other's.
        let shared = repo.rows.iter().any(another_boards);
        for branch in repo.branches.keys() {
            let judged = |w: &Work| {
                w.legs.iter().any(|l| {
                    l.repo == repo.path && l.branch.as_ref().is_some_and(|(b, _)| b == branch)
                })
            };
            if out.iter().any(judged) {
                continue;
            }
            let row = repo.rows.iter().find(|r| r.branch.as_ref() == Some(branch));
            if row.is_some_and(another_boards) || (shared && !bound.contains(branch)) {
                continue;
            }
            let (tip, why) = repo.judge_branch(branch);
            let leg = Leg {
                repo: repo.path.clone(),
                tree: row.filter(|r| !elsewhere(r)).map(|r| r.path.clone()),
                branch: Some((branch.to_string(), tip)),
            };
            // The same ticket in another repository, or a folder that left
            // its branch (a rebase stopped half way).
            let folder = &branch[mesimon_core::workspace::BRANCH_NS.len() + 1..];
            let same = |w: &Work| {
                w.name == *branch
                    || w.dir.as_ref().and_then(|d| d.file_name()) == Some(OsStr::new(folder))
            };
            let at = out.iter().position(same).unwrap_or_else(|| {
                out.push(Work {
                    name: branch.to_string(),
                    dir: None,
                    keep: Vec::new(),
                    legs: Vec::new(),
                });
                out.len() - 1
            });
            let work = &mut out[at];
            work.name = branch.to_string();
            if let Some(why) = why {
                work.keep(why);
            }
            if let Some(r) = row.filter(elsewhere) {
                work.keep(format!("checked out in {}", r.path.display()));
            }
            work.legs.push(leg);
        }
    }
    out.sort_by_key(|w| (ticket_number(&w.name), w.name.clone()));
    Ok((out, leftovers))
}

/// `T-12` of `msmn/T-12-fix-login`, as its number.
fn ticket_number(name: &str) -> u64 {
    name.split_once("T-")
        .map(|(_, rest)| rest.chars().take_while(char::is_ascii_digit).collect::<String>())
        .and_then(|n| n.parse().ok())
        .unwrap_or(u64::MAX)
}

/// The board's repositories: the project where it is one, and those directly
/// inside it. One git will not read stops the clean: work in it is unseen.
fn repos_of(root: &Path, paths: &Paths) -> Result<Vec<Repo>> {
    let merge_into = match crate::store::read_structure(root).map(|b| b.merge_into) {
        Ok(MergeInto::Branch(name)) => Some(name),
        _ => None,
    };
    // The branch each repository's checkout stood on when a ticket was cut
    // is where that ticket's work was merged.
    let bindings = worktree::load_bindings(paths).unwrap_or_default();
    let bases = |name: &str| -> BTreeSet<String> {
        let legs = bindings.values().flat_map(|b| &b.repos).filter(|r| r.name == name);
        legs.flat_map(|r| [r.base.clone(), r.default_base.clone()]).collect()
    };
    let mut out = Vec::new();
    if root.join(".git").exists() {
        out.push(Repo::read(root.to_path_buf(), merge_into.as_deref(), &bases(""))?);
    }
    for name in crate::gitstatus::census(root) {
        out.push(Repo::read(root.join(&name), merge_into.as_deref(), &bases(&name))?);
    }
    Ok(out)
}

/// Judge each folder, a few at a time: every one is its own few git reads, and
/// a project of many repositories has minutes of them in a row.
fn judge_all(mut works: Vec<Work>, repos: &[Repo], board: &Board) -> Vec<Work> {
    const AT_ONCE: usize = 4;
    let share = works.len().div_ceil(AT_ONCE).max(1);
    std::thread::scope(|s| {
        for part in works.chunks_mut(share) {
            s.spawn(move || {
                for work in part {
                    let Some(dir) = work.dir.clone() else { continue };
                    judge_dir(&dir, repos, board, work);
                    if let Some((branch, _)) = work.legs.iter().find_map(|l| l.branch.as_ref()) {
                        work.name = branch.clone();
                    }
                }
            });
        }
    });
    works
}

/// Judge every checkout in one folder of `worktrees/`.
fn judge_dir(dir: &Path, repos: &[Repo], board: &Board, work: &mut Work) {
    let trees = git_trees(dir);
    if trees.is_empty() {
        work.keep("not a worktree git knows");
    }
    for tree in &trees {
        let found = repos
            .iter()
            .find_map(|r| r.rows.iter().find(|row| row.path == *tree).map(|row| (r, row)));
        match found {
            Some((repo, row)) => repo.judge_tree(tree, row, work),
            None if tree == dir => work.keep("git no longer knows this worktree"),
            None => work.keep("holds another repository"),
        }
    }
    if trees.first().is_some_and(|t| t == dir) {
        return;
    }
    // A folder of repositories has no git of its own to say what is loose in
    // it. Mesimon puts two things there: a copy of the project's CLAUDE.md
    // and an empty `.codex`.
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let ours = trees.contains(&path)
            || (entry.file_name() == "CLAUDE.md"
                && std::fs::read(&path).ok()
                    == std::fs::read(board.paths.repo_root.join("CLAUDE.md")).ok())
            || (entry.file_name() == ".codex"
                && std::fs::read_dir(&path).is_ok_and(|mut r| r.next().is_none()));
        if !ours {
            work.keep("files outside its repositories");
        }
    }
}

/// What an earlier cleanup of a finished worktree left behind: `evict` found
/// it clean, moved it aside and had git forget it before deleting it.
fn is_eviction_remains(dir: &Path, name: &str) -> bool {
    name.starts_with(".evicted-")
        && git_trees(dir).iter().all(|tree| {
            std::fs::read_to_string(tree.join(".git"))
                .ok()
                .and_then(|t| t.trim().strip_prefix("gitdir: ").map(PathBuf::from))
                .is_some_and(|admin| !admin.exists())
        })
}

// ---- the clean --------------------------------------------------------------

/// What a clean did.
#[derive(Debug, Default)]
pub struct Done {
    /// Finished work that is gone.
    pub removed: Vec<Work>,
    /// Work left where it is.
    pub kept: Vec<Work>,
    /// The tickets were deleted.
    pub tickets_deleted: bool,
}

/// Clean one board: `seen` is the preview a person agreed to. Nothing it did
/// not call finished is removed, whatever is found now.
pub fn clean(seen: &Plan, delete_tickets: bool) -> Result<Done> {
    let board = &seen.board;
    let paths = &board.paths;
    ensure!(!inside(&paths.tmux_sock()), "this terminal is one of the board's own panes");
    for dir in [&paths.state_dir, &paths.rt_dir] {
        if let Ok(meta) = dir.symlink_metadata() {
            // SAFETY: getuid has no preconditions and cannot fail.
            let mine = meta.uid() == unsafe { libc::getuid() };
            ensure!(meta.is_dir() && mine, "{} is not a folder of yours", dir.display());
        }
    }

    crate::control::stop_at(paths).context("the background process did not stop")?;
    // Held to the end: a board opened now waits for it.
    let lock = hold_daemon_lock(paths)?;
    stop_agents(&paths.tmux_sock())?;

    let (mut now, leftovers) = work_of(board)?;
    for work in now.iter_mut().filter(|w| w.finished()) {
        if !seen.finished().any(|w| w.name == work.name && w.legs == work.legs) {
            work.keep("changed since you were asked");
        } else if let Err(e) = remove_trees(work) {
            work.keep(format!("could not be removed: {e:#}"));
        }
    }
    delete_branches(&mut now)?;
    let (removed, kept): (Vec<Work>, Vec<Work>) = now.into_iter().partition(Work::finished);
    kept.iter().for_each(release_locks);
    let mut done = Done { removed, kept, tickets_deleted: false };
    for dir in leftovers.iter().filter(|d| seen.leftovers.contains(d)) {
        std::fs::remove_dir_all(dir).with_context(|| format!("remove {}", dir.display()))?;
    }

    remove_state(paths, &done.kept, delete_tickets)?;
    if seen.links > 0 {
        unlink_boards(&paths.repo_root)?;
    }
    if delete_tickets && board.root.is_some() {
        done.tickets_deleted = delete_board_dir(paths)?;
    }
    if paths.rt_dir.exists() {
        std::fs::remove_dir_all(&paths.rt_dir)
            .with_context(|| format!("remove {}", paths.rt_dir.display()))?;
    }
    drop(lock);
    Ok(done)
}

/// Take the lock a daemon of this board holds while it runs, so none starts
/// under the clean.
fn hold_daemon_lock(paths: &Paths) -> Result<Option<std::fs::File>> {
    use rustix::fs::{flock, open, FlockOperation, Mode, OFlags};
    if !paths.private_runtime_exists()? {
        return Ok(None);
    }
    let flags = OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let file = open(paths.lock_file(), flags, Mode::RUSR | Mode::WUSR)
        .map(std::fs::File::from)
        .context("open the daemon lock")?;
    flock(&file, FlockOperation::NonBlockingLockExclusive)
        .map_err(|_| anyhow::anyhow!("the board was opened again; quit it and try once more"))?;
    Ok(Some(file))
}

/// Stop the board's private tmux server and wait for every agent on it: one
/// still running could write into a worktree already judged clean.
fn stop_agents(sock: &Path) -> Result<()> {
    let panes = mesimon_backend_tmux::running_panes(sock)?;
    mesimon_backend_tmux::stop_server(sock)?;
    // SAFETY: signal 0 sends nothing; it asks whether the process is there.
    let runs = |pid: i32| pid > 1 && unsafe { libc::kill(pid, 0) } == 0;
    let deadline = Instant::now() + AGENTS_GONE;
    loop {
        let left = panes.iter().filter(|p| runs(p.pid)).count();
        if left == 0 {
            return Ok(());
        }
        if Instant::now() >= deadline {
            bail!("{} did not stop; nothing was removed", count(left, "agent"));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Remove a finished ticket's checkouts, by git's own unforced `worktree
/// remove`, which refuses one that is not clean.
fn remove_trees(work: &Work) -> Result<()> {
    // Inner checkouts first: the root's own would take their gitfiles along.
    for leg in work.legs.iter().rev() {
        let Some(tree) = &leg.tree else { continue };
        let path = tree.to_string_lossy();
        worktree::unlock(&leg.repo, tree)?;
        let mut args = vec!["worktree", "remove"];
        if !tree.exists() {
            args.push("--force"); // The folder is gone; only git's record is left.
        }
        args.push(&path);
        git_read(&leg.repo, &args)?;
    }
    if let Some(dir) = work.dir.as_ref().filter(|d| d.exists()) {
        std::fs::remove_dir_all(dir)?;
    }
    Ok(())
}

/// Delete the branches of finished tickets whose checkouts are gone, each
/// still at the commit it was judged at; a ticket one of whose branches is
/// there afterwards is kept.
fn delete_branches(works: &mut [Work]) -> Result<()> {
    let repos: BTreeSet<PathBuf> = works
        .iter()
        .filter(|w| w.finished())
        .flat_map(|w| w.legs.iter().map(|l| l.repo.clone()))
        .collect();
    for repo in repos {
        let tips = our_branches(&repo, None)?;
        let gone: Vec<&str> = works
            .iter()
            .filter(|w| w.finished())
            .flat_map(|w| &w.legs)
            .filter(|l| l.repo == repo)
            .filter_map(|l| l.branch.as_ref())
            .filter(|(name, tip)| tips.get(name) == Some(tip))
            .map(|(name, _)| name.as_str())
            .collect();
        for names in gone.chunks(200) {
            let mut args = vec!["branch", "-q", "-D"];
            args.extend(names);
            // One it refuses is found by the look below.
            let _ = git_read(&repo, &args);
        }
        let left = our_branches(&repo, None)?;
        for work in works.iter_mut().filter(|w| w.finished()) {
            let stays = work.legs.iter().any(|l| {
                l.repo == repo && l.branch.as_ref().is_some_and(|(b, _)| left.contains_key(b))
            });
            if stays {
                work.keep("its branch could not be deleted");
            }
        }
    }
    Ok(())
}

/// Let go of mesimon's own lock on a worktree that stays, so a person can
/// remove it with git later.
fn release_locks(work: &Work) {
    for leg in &work.legs {
        let Some(tree) = &leg.tree else { continue };
        let ours = worktree::list_worktrees(&leg.repo).unwrap_or_default().iter().any(|r| {
            r.path == *tree
                && r.locked_reason.as_deref().is_some_and(|l| l.starts_with("mesimon: "))
        });
        if ours {
            let _ = worktree::unlock(&leg.repo, tree);
        }
    }
}

/// Remove the board's state directory, but for kept worktrees and, while the
/// tickets stay, the record that ties kept work to them: a board opened here
/// again finds it.
fn remove_state(paths: &Paths, kept: &[Work], tickets_go: bool) -> Result<()> {
    if !paths.state_dir.exists() {
        return Ok(());
    }
    let mut stays: Vec<&str> = Vec::new();
    if kept.iter().any(|w| w.dir.is_some()) {
        stays.push(crate::paths::WORKTREES_DIR);
    }
    if !kept.is_empty() && !tickets_go {
        match worktree::load_bindings(paths) {
            Ok(mut bindings) => {
                // By its folder too: a project that is not there names no branch.
                let holds = |w: &Work, b: &worktree::Binding| {
                    w.name == b.branch
                        || w.dir.as_ref().is_some_and(|d| d.file_name() == b.path.file_name())
                };
                bindings.retain(|_, b| kept.iter().any(|w| holds(w, b)));
                if !bindings.is_empty() {
                    worktree::save_bindings(paths, &bindings)?;
                    stays.push("worktrees.json");
                }
            }
            Err(_) => stays.push("worktrees.json"),
        }
    }
    for entry in std::fs::read_dir(&paths.state_dir)? {
        let entry = entry?;
        if !stays.iter().any(|s| entry.file_name() == *s) {
            remove_any(&entry.path())?;
        }
    }
    if stays.is_empty() {
        std::fs::remove_dir(&paths.state_dir)?;
    }
    Ok(())
}

/// Remove a file, a link (never what it points at) or a folder.
fn remove_any(path: &Path) -> Result<()> {
    let is_dir = path.symlink_metadata().is_ok_and(|m| m.is_dir());
    let gone = if is_dir { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
    gone.with_context(|| format!("remove {}", path.display()))
}

fn unlink_boards(root: &Path) -> Result<()> {
    let file = machine_links_file()?;
    let me = root.to_string_lossy();
    let mut links = crate::store::load_machine_file::<Links>(&file);
    if !links.barred {
        links.body.pairs.retain(|p| p.a != me && p.b != me);
        crate::store::save_machine_file(&file, &links.body)?;
    }
    Ok(())
}

/// Delete `<project>/.mesimon`, and then the line that hid it from git.
fn delete_board_dir(paths: &Paths) -> Result<bool> {
    let dir = &paths.board_dir;
    match dir.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).with_context(|| format!("read {}", dir.display())),
        Ok(meta) => {
            ensure!(meta.is_dir(), "{} is a link; delete it yourself", dir.display());
            std::fs::remove_dir_all(dir).with_context(|| format!("remove {}", dir.display()))?;
        }
    }
    let exclude = paths.repo_root.join(".git/info/exclude");
    if let Ok(text) = std::fs::read_to_string(&exclude) {
        let left: String =
            text.split_inclusive('\n').filter(|l| l.trim() != "/.mesimon/").collect();
        if left != text {
            std::fs::write(&exclude, left)
                .with_context(|| format!("write {}", exclude.display()))?;
        }
    }
    Ok(true)
}

// ---- the whole computer -----------------------------------------------------

/// The machine-wide crown instructions, where a person wrote some.
pub fn crown_instructions() -> Option<PathBuf> {
    state_root().ok().map(|r| r.join("CROWN.md")).filter(|p| p.exists())
}

/// Remove what mesimon keeps for the whole computer, after every board: its
/// own files, state directories no board ran in, and the two roots once
/// empty. Answers what is left in the state root.
pub fn clean_machine(scrap: &[PathBuf], delete_tickets: bool) -> Result<Vec<PathBuf>> {
    let left = clean_machine_at(&state_root()?, scrap, delete_tickets)?;
    // Only when empty: another home's boards have their sockets here too.
    let _ = std::fs::remove_dir(crate::paths::runtime_root());
    Ok(left)
}

fn clean_machine_at(root: &Path, scrap: &[PathBuf], delete_tickets: bool) -> Result<Vec<PathBuf>> {
    for dir in scrap.iter().filter(|d| is_scrap(d)) {
        std::fs::remove_dir_all(dir).with_context(|| format!("remove {}", dir.display()))?;
    }
    for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        // A file mesimon could not read was moved aside under its own name.
        let stem = name.split(".quarantine-").next().unwrap_or(&name);
        if MACHINE_FILES.contains(&stem) || (delete_tickets && stem == "CROWN.md") {
            remove_any(&entry.path())?;
        }
    }
    // A team board joined without a checkout keeps its tickets in here.
    let team = root.join("team");
    for entry in std::fs::read_dir(&team).into_iter().flatten().flatten() {
        let holds_tickets = entry.file_name() == "boards"
            && subdirs(&entry.path()).iter().any(|b| b.join(".mesimon").exists());
        if delete_tickets || !holds_tickets {
            remove_any(&entry.path())?;
        }
    }
    let _ = std::fs::remove_dir(&team);
    let _ = std::fs::remove_dir(root); // Only when empty.
    let mut left: Vec<PathBuf> =
        std::fs::read_dir(root).into_iter().flatten().flatten().map(|e| e.path()).collect();
    left.sort();
    Ok(left)
}

#[cfg(test)]
mod tests;
