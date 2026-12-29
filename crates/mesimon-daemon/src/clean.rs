//! Taking mesimon off a project (T-2133): what `mesimon clean`, `mesimon
//! uninstall` and `mesimon uninstall --all` share.
//!
//! Two halves. [`look`] reads and changes nothing: it is the preview and the
//! whole of `--dry-run`. [`clean`] stops this board's daemon and its private
//! tmux server, looks again now that nothing of the board's writes, and
//! removes only what both looks call finished.
//!
//! **It takes both a record and git's proof.** `worktrees.json` says which
//! worktrees and branches mesimon made; what it does not name is never
//! removed, whatever it is called. A named one goes when it stands on its own
//! `msmn/` branch with nothing uncommitted, nothing half done, no board of
//! its own inside and every commit reachable from the branch that ticket
//! merges into. A squash merge leaves the branch's own commits nowhere else,
//! so it is kept. Whatever git will not answer for is kept too, with the
//! reason. A ticket is all or nothing: one repository of a workspace with
//! work in it keeps the others.
//!
//! Every folder is [`pin`]ned at the preview, each checkout and each
//! repository's own Git directory with them, and asked again right before
//! each step that removes something, so a link is refused and nothing that
//! appeared since is deleted. Only this board's own two sockets are ever
//! spoken to.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::io::{Read, Seek, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context, Result};
use mesimon_core::board::MergeInto;
use mesimon_core::boardlink::Links;
use mesimon_core::command::{Command, Envelope, Response, PROTOCOL_VERSION};
use mesimon_core::Principal;

use crate::control::UNNAMED;
use crate::paths::{project_key, state_root, Paths};
use crate::store::MachineFile;
use crate::worktree::{self, git_read, Binding, Bindings, WtRow};

mod pin;
mod shape;
use pin::{ensure_plain, ensure_readable, open_own, own_socket, print_of, read_own, Pin, Print};
use shape::{sort, Sorted, TICKET_FILE};

/// How long the agents of a stopped server have to be gone.
const AGENTS_GONE: Duration = Duration::from_secs(10);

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
    if let Some(h) = own_socket(rt_dir, "orch.sock").ok().flatten().and_then(|s| hello(&s)) {
        out.push(PathBuf::from(h.repo_root));
    }
    for log in ["daemon.log", "daemon.log.1"] {
        let text = read_own(&state_dir.join(log)).unwrap_or_default();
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
    let sessions = read_own(&state_dir.join("sessions.json")).unwrap_or_default();
    if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&sessions) {
        for s in v["sessions"].as_array().into_iter().flatten() {
            if let Some(cwd) = s["cwd"].as_str() {
                out.extend(Path::new(cwd).ancestors().map(Path::to_path_buf));
            }
        }
    }
    for pair in state_dir.parent().map(read_links).unwrap_or_default().pairs {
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

const LINKS_FILE: &str = "links.toml";

/// The board links, read only: a file that does not parse links nothing.
fn read_links(root: &Path) -> Links {
    read_own(&root.join(LINKS_FILE))
        .and_then(|t| toml::from_str(&String::from_utf8_lossy(&t)).ok())
        .unwrap_or_default()
}

/// The links file, where a newer mesimon wrote it: what it says is not this
/// one's to change or remove.
fn newer_links(root: &Path) -> Option<PathBuf> {
    let file = root.join(LINKS_FILE);
    let text = read_own(&file)?;
    let v: toml::Value = toml::from_str(&String::from_utf8_lossy(&text)).ok()?;
    (v.get("schema_version")?.as_integer()? > i64::from(Links::NEWEST)).then_some(file)
}

/// The two files a clean writes again are this person's own and can be read,
/// whatever they say. The daemon follows a link that a clean does not, and one
/// taken for an empty file would be removed with what it says of this project.
fn hold_records(paths: &Paths) -> Result<()> {
    ensure_readable(&worktree::bindings_file(paths))?;
    ensure_readable(&paths.state_dir.parent().context("no state folder")?.join(LINKS_FILE))
}

/// Everything of mesimon's on this computer, read before it asks. Only what
/// is in here is ever removed.
pub struct Found {
    /// Every board with state here, and every team board joined without a
    /// checkout.
    pub boards: Vec<Board>,
    /// State directories no board ever ran in.
    pub scrap: Vec<Pin>,
    /// The machine-wide crown instructions, where a person wrote some.
    pub crown: Option<PathBuf>,
    /// What mesimon did not make in the folders it keeps for all of them.
    pub strangers: Vec<PathBuf>,
    /// The links between boards, where a newer mesimon wrote them: they stay.
    pub links: Option<PathBuf>,
    crown_print: Option<Print>,
    root: Pin,
    team: Pin,
    team_boards: Pin,
}

impl Found {
    /// Every folder of every board and of mesimon's own is still the one the
    /// preview read. Asked before the first board is touched: a team board is
    /// inside `team/`, so what holds for one has to hold for the other. The
    /// links are asked of here too: there may be no board to ask it for.
    pub fn hold(&self, plans: &[Plan]) -> Result<()> {
        ensure_readable(&self.root.path.join(LINKS_FILE))?;
        [&self.root, &self.team, &self.team_boards].into_iter().try_for_each(Pin::hold)?;
        plans.iter().try_for_each(Plan::hold)
    }
}

pub fn discover() -> Result<Found> {
    discover_at(&state_root()?)
}

fn discover_at(root: &Path) -> Result<Found> {
    ensure_readable(&root.join(LINKS_FILE))?;
    let team = root.join("team");
    let mut found = Found {
        boards: Vec::new(),
        scrap: Vec::new(),
        crown: Some(root.join("CROWN.md")).filter(|p| p.symlink_metadata().is_ok()),
        crown_print: print_of(&root.join("CROWN.md")),
        strangers: machine_strangers(root),
        links: newer_links(root),
        root: Pin::new(root)?,
        team: Pin::new(&team)?,
        team_boards: Pin::new(&team.join("boards"))?,
    };
    for (dir, key) in keyed(root) {
        if is_scrap(&dir) && !crate::paths::runtime_root().join(&key).exists() {
            found.scrap.push(Pin::new(&dir)?);
        } else {
            found.boards.push(Board::of_state_dir(&dir, &key));
        }
    }
    // A team board joined without a checkout keeps its tickets in `team/`,
    // with or without state of its own.
    for dir in subdirs(&found.team_boards.path) {
        if dir.join(".mesimon").symlink_metadata().is_err() {
            continue;
        }
        let dir = dir.canonicalize()?;
        let key = project_key(&dir);
        let paths = Paths {
            board_dir: dir.join(".mesimon"),
            repo_root: dir.clone(),
            rt_dir: crate::paths::runtime_root().join(&key),
            state_dir: root.join(&key),
            proj16: key,
        };
        found.boards.retain(|b| b.paths.proj16 != paths.proj16);
        found.boards.push(Board { root: Some(dir), was: None, paths });
    }
    found.boards.sort_by_key(|b| (b.root.is_none(), b.name(), b.paths.proj16.clone()));
    Ok(found)
}

/// The boards' state directories in the state root, with their keys.
fn keyed(root: &Path) -> Vec<(PathBuf, String)> {
    let key = |d: &PathBuf| d.file_name()?.to_str().filter(|n| is_key(n)).map(str::to_string);
    subdirs(root).into_iter().filter_map(|d| key(&d).map(|k| (d, k))).collect()
}

fn is_key(name: &str) -> bool {
    name.len() == 16 && name.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

/// No board ever ran here: nothing but empty directories and `hooks/`, the
/// launch settings mesimon writes for a session and can write again.
fn is_scrap(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries.into_iter().all(|e| {
            e.is_ok_and(|e| {
                e.file_type().is_ok_and(|t| t.is_dir())
                    && (is_empty(&e.path()) || e.file_name() == "hooks")
            })
        })
    }) && sort(dir, shape::SCRAP).others.iter().all(|p| is_empty(p))
}

/// What is in this board's folders that mesimon did not make: it stays.
fn strangers(paths: &Paths) -> Vec<PathBuf> {
    let mut out = sort(&paths.state_dir, shape::STATE).others;
    out.retain(|p| *p != paths.worktrees_root());
    out.extend(sort(&paths.rt_dir, shape::RUNTIME).others);
    out.extend(sort(&paths.board_dir, shape::MESIMON).others);
    out
}

/// The same for the folders of the whole computer. A board's own are told
/// with the board, and `CROWN.md` on a line of its own.
fn machine_strangers(root: &Path) -> Vec<PathBuf> {
    let (team, boards) = (root.join("team"), keyed(root));
    let mut out = sort(root, shape::MACHINE).others;
    out.retain(|p| {
        *p != team && *p != root.join("CROWN.md") && !boards.iter().any(|(dir, _)| dir == p)
    });
    out.extend(sort(&team, shape::TEAM).others.into_iter().filter(|p| *p != team.join("boards")));
    out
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
    version: u32,
    repo_root: String,
    board_open: Option<bool>,
}

fn hello(sock: &Path) -> Option<Hello> {
    let env = Envelope {
        principal: Principal::Local,
        command: Command::Hello { version: PROTOCOL_VERSION, client: "mesimon-clean".into() },
    };
    let wait = Some(Duration::from_secs(5));
    match crate::oneshot::one_shot(sock, &env, wait, wait).ok()? {
        Response::Hello { version, repo_root, board_open, .. } => {
            Some(Hello { version, repo_root, board_open })
        }
        _ => None,
    }
}

/// [`hello`] from this board's own daemon. One that will not say whose it is,
/// or says another project's, whatever brought its socket here, is an error.
fn own_hello(paths: &Paths, sock: &Path) -> Result<Hello> {
    let way_out = "Run mesimon daemon stop in the project, then run this again";
    let Some(hi) = hello(sock) else { bail!("{UNNAMED}. {way_out}") };
    if !crate::control::is_ours(paths, hi.version, &hi.repo_root)? {
        bail!("{UNNAMED}. {way_out}");
    }
    Ok(hi)
}

// ---- what is there ----------------------------------------------------------

/// One ticket's work in git: its worktree, its branch, or both.
#[derive(Debug, Clone)]
pub struct Work {
    /// The branch, or the folder's name where there is none.
    pub name: String,
    /// Its folder under this board's `worktrees/`, where it has one.
    pub dir: Option<PathBuf>,
    /// Where git has its branch checked out instead: a person moved it.
    elsewhere: Vec<PathBuf>,
    /// Why it stays. Empty is finished: safe to remove, unless `unproven`.
    pub keep: Vec<String>,
    legs: Vec<Leg>,
    /// It is a branch in a repository of a workspace, and no checkout is left
    /// to prove that is the one it was cut from: a clone put in its place has
    /// the same branch and commits. It stays, merged or not.
    pub unproven: bool,
    /// `dir`, where it was judged.
    pin: Option<Pin>,
}

impl Work {
    pub fn finished(&self) -> bool {
        self.keep.is_empty() && !self.unproven
    }

    /// Every folder with its files.
    fn folders(&self) -> impl Iterator<Item = &Path> {
        self.dir.iter().chain(&self.elsewhere).map(PathBuf::as_path)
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
    /// The repository itself, whichever folder leads to it: its common Git
    /// directory. Everything git is told to remove, it is told in there.
    common: Pin,
    /// The checkout, where it is on disk and git has it registered.
    tree: Option<Pin>,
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
    servers: Vec<mesimon_backend_tmux::Server>,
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
    /// What is in `<project>/.mesimon`, where that folder is there.
    pub tickets: Option<Tickets>,
    /// Branches named like mesimon's that this board has no record of.
    pub unowned: usize,
    /// The record of the board's worktrees, where it is damaged or a newer
    /// mesimon's: what it ties to a ticket is unknown, so it stays.
    pub record: Option<PathBuf>,
    /// There is state or a runtime directory to remove.
    pub state: bool,
    /// What is in the board's folders that mesimon did not make.
    pub strangers: Vec<PathBuf>,
    leftovers: Vec<PathBuf>,
    pins: Vec<Pin>,
    /// The project's own repository, where it is one: its common Git
    /// directory and the `info/` in it.
    git: Option<(Pin, Pin)>,
}

/// What a person would lose with a board's `.mesimon`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tickets {
    all: Vec<Ticket>,
    crown: Option<Print>,
}

/// A ticket by its own id, not only its key, which a new one can take over,
/// and by every file mesimon keeps in it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Ticket {
    path: PathBuf,
    id: Option<String>,
    files: BTreeMap<PathBuf, Option<Print>>,
}

impl Ticket {
    /// The ticket in `path`, and what is in it; `None` where that is none.
    fn read(path: &Path) -> Option<(Self, Sorted)> {
        let inside = shape::ticket(path)?;
        let id = read_own(&path.join(TICKET_FILE)).and_then(|text| {
            let t: toml::Value = toml::from_str(&String::from_utf8_lossy(&text)).ok()?;
            t.get("id")?.as_str().map(str::to_string)
        });
        let files = inside.files.iter().map(|f| (f.clone(), print_of(f))).collect();
        Some((Self { path: path.to_path_buf(), id, files }, inside))
    }
}

impl Tickets {
    fn read(board_dir: &Path) -> Self {
        let dirs = subdirs(&board_dir.join("board/tickets"));
        let all = dirs.iter().filter_map(|dir| Ticket::read(dir)).map(|(ticket, _)| ticket);
        Self { all: all.collect(), crown: print_of(&board_dir.join("CROWN.md")) }
    }

    pub fn count(&self) -> usize {
        self.all.len()
    }

    /// The board has crown instructions of its own.
    pub fn crown(&self) -> bool {
        self.crown.is_some()
    }

    pub fn attachments(&self) -> usize {
        let files = self.all.iter().flat_map(|t| t.files.keys());
        // One is a record and its payload, under the same id.
        let ids = files.filter(|f| f.parent().is_some_and(|d| d.ends_with("attachments")));
        ids.map(|f| f.with_extension("")).collect::<BTreeSet<_>>().len()
    }

    /// The same but for when each `ticket.toml` was saved: a daemon that is
    /// told to stop saves what it had pending.
    fn but_for_saves(&self) -> Self {
        let mut out = self.clone();
        for ticket in &mut out.all {
            ticket.files.remove(&ticket.path.join(TICKET_FILE));
        }
        out
    }
}

/// Every folder a clean of `board` reads or removes from, outermost first.
fn pins(board: &Board) -> Result<Vec<Pin>> {
    let paths = &board.paths;
    let trees = paths.worktrees_root();
    let mut dirs: Vec<&Path> = [paths.state_dir.parent(), paths.rt_dir.parent()]
        .into_iter()
        .flatten()
        .chain([paths.state_dir.as_path(), &trees, &paths.rt_dir])
        .collect();
    let inner = [paths.board_dir.clone(), paths.board_dir.join("board")];
    let tickets = paths.board_dir.join("board/tickets");
    let mut out = Vec::new();
    if let Some(root) = &board.root {
        ensure!(root.canonicalize()? == *root, "{} was moved or replaced", root.display());
        out.push(Pin::of_anyone(root)?);
        dirs.extend(inner.iter().map(PathBuf::as_path));
        dirs.push(&tickets);
    }
    for dir in dirs {
        out.push(Pin::new(dir)?);
    }
    Ok(out)
}

/// The project's own repository, for the one line mesimon wrote in it.
fn project_git(root: &Path) -> Option<(Pin, Pin)> {
    let git = root.join(".git").symlink_metadata().ok()?;
    if git.file_type().is_symlink() {
        return None;
    }
    let common = common_dir(root).ok()?;
    let info = Pin::new(&common.path.join("info")).ok()?;
    Some((common, info))
}

impl Plan {
    /// Every folder the preview read is the same one, in the same place.
    fn hold_folders(&self) -> Result<()> {
        self.hold_but(&[])
    }

    /// The same, but for what is under `gone`, which the clean itself removed.
    fn hold_but(&self, gone: &[&Path]) -> Result<()> {
        let still = |p: &&Pin| !gone.iter().any(|g| p.path.starts_with(g));
        self.pins.iter().filter(still).try_for_each(Pin::hold)
    }

    /// The project is still a checkout of the same repository.
    fn hold_repo(&self) -> Result<()> {
        if let Some((common, info)) = &self.git {
            is_repo(&self.board.paths.repo_root, common)?;
            info.hold()?;
        }
        Ok(())
    }

    fn hold(&self) -> Result<()> {
        self.hold_folders()?;
        self.hold_repo()
    }

    pub fn finished(&self) -> impl Iterator<Item = &Work> {
        self.work.iter().filter(|w| w.finished())
    }

    pub fn kept(&self) -> impl Iterator<Item = &Work> {
        self.work.iter().filter(|w| !w.finished())
    }

    /// The folder with a git repository of its own that holds the tickets:
    /// somebody keeps them there, so they are not a clean's to delete.
    pub fn tickets_in_git(&self) -> Option<PathBuf> {
        let dir = &self.board.paths.board_dir;
        let mut all = [dir.clone(), dir.join("board"), dir.join("board/tickets")].into_iter();
        all.find(|d| shape::is_checkout(d))
    }

    /// The pin of a folder the preview read.
    fn pin(&self, dir: &Path) -> Result<&Pin> {
        let pin = self.pins.iter().find(|p| p.path == dir);
        pin.with_context(|| format!("{} was not read", dir.display()))
    }

    /// Nothing of mesimon's is here but, at most, the tickets.
    pub fn is_clean(&self) -> bool {
        !self.state && self.leftovers.is_empty() && self.finished().next().is_none()
    }
}

fn servers(paths: &Paths) -> Result<Vec<mesimon_backend_tmux::Server>> {
    own_socket(&paths.rt_dir, "tmux.sock")?;
    own_socket(&paths.rt_dir, "tmux-alt.sock")?;
    mesimon_backend_tmux::inspect_servers(&paths.tmux_sock(), &paths.state_dir)
}

/// Read what a clean of `board` would stop, remove and keep.
pub fn look(board: &Board) -> Result<Plan> {
    let paths = &board.paths;
    let pins = pins(board)?;
    hold_records(paths)?;
    let orch = own_socket(&paths.rt_dir, "orch.sock")?;
    let servers = servers(paths)?;
    let orch = orch.filter(|sock| mesimon_backend_tmux::listening(sock));
    let hi = orch.map(|sock| own_hello(paths, &sock)).transpose()?;
    let mut panes = Vec::new();
    for server in &servers {
        panes.extend(mesimon_backend_tmux::running_panes(&server.path)?);
        server.verify()?;
    }
    let terminals = panes.iter().filter(|p| p.session.starts_with("msmn-term")).count();
    let there = work_of(board)?;
    let me = paths.repo_root.to_string_lossy();
    Ok(Plan {
        daemon: hi.is_some(),
        // An older one does not know, which is no "no".
        open: hi.map_or(Some(false), |h| h.board_open),
        inside: servers.iter().any(|s| inside(&s.path)),
        servers,
        agents: panes.len() - terminals,
        terminals,
        work: there.work,
        unowned: there.unowned,
        record: read_record(paths).is_err().then(|| worktree::bindings_file(paths)),
        phones: grants(&paths.state_dir.join("mesophon.json")),
        assistants: grants(&paths.state_dir.join("assistants.json")),
        shared: paths.team_file().exists(),
        links: paths.state_dir.parent().map_or(0, |root| read_links(root).partners(&me).len()),
        tickets: (board.root.is_some() && Pin::new(&paths.board_dir)?.there())
            .then(|| Tickets::read(&paths.board_dir)),
        state: is_empty(&paths.rt_dir)
            || sort(&paths.rt_dir, shape::RUNTIME).any()
            || holds_state(&paths.state_dir),
        strangers: strangers(paths),
        leftovers: there.leftovers,
        pins,
        git: board.root.as_deref().and_then(project_git),
        board: board.clone(),
    })
}

/// Whether a state directory holds more than what an earlier clean left for
/// kept work: its worktrees, and the file that ties them to their tickets.
fn holds_state(dir: &Path) -> bool {
    let Sorted { files, folders, .. } = sort(dir, shape::STATE);
    let kept = Some(OsStr::new("worktrees.json"));
    files.iter().chain(&folders).any(|p| p.file_name() != kept)
}

/// How many grants a Remote Control file lists.
fn grants(file: &Path) -> usize {
    read_own(file)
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
    common: Pin,
    rows: Vec<WtRow>,
    /// Its `msmn/` branches and their tips, whoever made them.
    branches: BTreeMap<String, String>,
    /// Each branch some ticket here merges into, by name. A ticket is held to
    /// its own alone: another's target says nothing about where this one went.
    targets: BTreeMap<String, Target>,
}

struct Target {
    /// The branch and its remote's copy, as full refs; empty where git has
    /// neither.
    refs: Vec<String>,
    /// The `msmn/` branches reachable from one of them.
    merged: BTreeSet<String>,
}

/// The `msmn/` branches of `repo` and their tips; those reachable from `into`
/// alone where one is named. One git for all of them: a project of many
/// repositories has thousands. A ref that only points at another is no
/// branch of ours.
fn our_branches(repo: &Path, into: Option<&str>) -> Result<BTreeMap<String, String>> {
    let merged = into.map(|r| format!("--merged={r}"));
    let mut args = vec!["for-each-ref", "--format=%(objectname) %(refname:lstrip=2) %(symref)"];
    args.extend(merged.as_deref());
    args.push("refs/heads/msmn/");
    let refs = git_read(repo, &args)
        .with_context(|| format!("git could not list branches in {}", repo.display()))?;
    Ok(refs
        .lines()
        .filter_map(|l| {
            let mut parts = l.split(' ');
            let (tip, name, symref) = (parts.next()?, parts.next()?, parts.next()?);
            symref.is_empty().then(|| (name.to_string(), tip.to_string()))
        })
        .collect())
}

impl Repo {
    fn read(path: PathBuf, targets: &BTreeSet<String>) -> Result<Self> {
        let rows = worktree::list_worktrees(&path)
            .with_context(|| format!("git could not read {}", path.display()))?;
        let common = common_dir(&path)?;
        let branches = our_branches(&path, None)?;
        let mut read = BTreeMap::new();
        for name in targets {
            let mut refs = Vec::new();
            if !name.is_empty() && name != "HEAD" && !is_ours(name) {
                refs.push(format!("refs/heads/{name}"));
                refs.extend(
                    worktree::upstream_base(&path, name).map(|r| format!("refs/remotes/{r}")),
                );
                refs.retain(|r| git_read(&path, &["rev-parse", "--verify", "--quiet", r]).is_ok());
            }
            let mut merged = BTreeSet::new();
            for full in refs.iter().filter(|_| !branches.is_empty()) {
                merged.extend(our_branches(&path, Some(full))?.into_keys());
            }
            read.insert(name.clone(), Target { refs, merged });
        }
        Ok(Self { path, common, rows, branches, targets: read })
    }

    /// A leg here with nothing in it yet.
    fn leg(&self) -> Leg {
        Leg { repo: self.path.clone(), common: self.common.clone(), tree: None, branch: None }
    }

    /// The commit `branch` is at, and why it is not finished, if it is not.
    fn judge_branch(&self, branch: &str, into: &str) -> (String, Option<String>) {
        let Some(tip) = self.branches.get(branch).cloned() else {
            return (String::new(), Some("git could not read its branch".into()));
        };
        let Some(target) = self.targets.get(into).filter(|t| !t.refs.is_empty()) else {
            return (tip, Some("no main branch to compare it with".into()));
        };
        if target.merged.contains(branch) {
            return (tip, None);
        }
        let mut args = vec!["rev-list", "--count", tip.as_str(), "--not"];
        args.extend(target.refs.iter().map(String::as_str));
        let only_here =
            git_read(&self.path, &args).ok().and_then(|n| n.trim().parse::<usize>().ok());
        let why = match only_here {
            Some(0) => Some("changed while it was read".into()),
            Some(n) => Some(format!("{} not in {into}", count(n, "commit"))),
            None => Some("git could not read its commits".into()),
        };
        (tip, why)
    }

    /// Judge the worktree at `tree`, adding its leg and every reason to stay.
    fn judge_tree(&self, tree: &Path, job: &Recorded, into: &str, work: &mut Work) {
        let mut leg = self.leg();
        // First of all: git follows a link here, and would empty what it
        // points at.
        let Ok(pin) = Pin::new(tree) else {
            work.keep(NOT_A_FOLDER);
            work.legs.push(leg);
            return;
        };
        let row = self.rows.iter().find(|row| row.path == *tree);
        let Some(row) = row.filter(|_| common_dir(tree).ok().as_ref() == Some(&self.common)) else {
            work.keep("git no longer knows this worktree");
            work.legs.push(leg);
            return;
        };
        leg.tree = Some(pin);
        if row.locked_reason.as_deref().is_some_and(|r| !r.starts_with("mesimon: ")) {
            work.keep("locked in git, not by mesimon");
        }
        if worktree::marker_ticket(tree) != Some(job.ticket) {
            work.keep("without mesimon's mark");
        }
        match git_read(tree, &["symbolic-ref", "--quiet", "--short", "HEAD"]) {
            Ok(branch) if branch.trim() == job.binding.branch => {
                let branch = branch.trim();
                let (tip, why) = self.judge_branch(branch, into);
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

/// Why a ticket's folder that is a link, or somebody else's, stays.
const NOT_A_FOLDER: &str = "its folder is a link or not yours, so what is in it is not touched";

fn common_dir(path: &Path) -> Result<Pin> {
    let dir = git_read(path, &["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
    let pin = Pin::new(&PathBuf::from(dir.trim()).canonicalize()?)?;
    ensure!(pin.there(), "{} has no Git directory", path.display());
    Ok(pin)
}

/// `path` still leads to the repository `common` is.
fn is_repo(path: &Path, common: &Pin) -> Result<()> {
    ensure!(
        common_dir(path)? == *common,
        "{} is another repository than when you were asked; run this again",
        path.display()
    );
    Ok(())
}

/// Run git in the leg's own repository, checked to be the one that was
/// judged. It runs inside the Git directory itself, so a project folder that
/// is redirected in the same moment leads it nowhere. `hold` is asked last,
/// with nothing between it and git.
fn in_repo(leg: &Leg, hold: impl Fn() -> Result<()>, args: &[&str]) -> Result<String> {
    is_repo(&leg.repo, &leg.common)?;
    let mut all = vec!["--git-dir=."];
    all.extend(args);
    leg.common.hold()?;
    hold()?;
    git_read(&leg.common.path, &all)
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

/// Whether a board of its own is somewhere under `dir`: git ignores one, and
/// removing a worktree takes what git ignores along. An error is a folder
/// that would not be read.
fn holds_board(dir: &Path) -> std::io::Result<bool> {
    let mut todo = vec![dir.to_path_buf()];
    while let Some(dir) = todo.pop() {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name();
            if name == ".mesimon" {
                return Ok(true);
            }
            if name != ".git" && entry.file_type()?.is_dir() {
                todo.push(entry.path());
            }
        }
    }
    Ok(false)
}

/// The worktrees and branches mesimon made here, by its own record. A record
/// that is a link, or that has another name too, is not its own.
fn read_record(paths: &Paths) -> Result<Bindings> {
    let file = worktree::bindings_file(paths);
    ensure_plain(&file)?;
    worktree::load_bindings(paths)
}

/// What is under a board's name in git and in `worktrees/`.
struct There {
    work: Vec<Work>,
    /// Empty folders in `worktrees/`.
    leftovers: Vec<PathBuf>,
    unowned: usize,
}

/// Every worktree and branch of the board, judged. Whatever is in
/// `worktrees/` and not on the record is kept, unjudged.
fn work_of(board: &Board) -> Result<There> {
    let paths = &board.paths;
    let trees = paths.worktrees_root();
    let trees = trees.canonicalize().unwrap_or(trees);
    let mut there = There { work: Vec::new(), leftovers: Vec::new(), unowned: 0 };
    let mut dirs = BTreeSet::new();
    let entries = match std::fs::read_dir(&trees) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        other => Some(other.context("read this board's worktrees")?),
    };
    for entry in entries.into_iter().flatten() {
        let entry = entry.context("read this board's worktrees")?;
        if OURS_IN_WORKTREES.iter().any(|n| entry.file_name() == *n) {
            continue;
        }
        let dir = entry.path();
        if entry.file_type().is_ok_and(|t| t.is_dir()) && is_empty(&dir) {
            there.leftovers.push(dir);
        } else {
            dirs.insert(dir);
        }
    }

    let record = read_record(paths);
    if let (Some(root), Ok(record)) = (&board.root, &record) {
        (there.work, there.unowned) = recorded_work(root, record, &trees, &dirs)?;
    }
    for dir in dirs {
        if there.work.iter().any(|w| w.dir.as_ref() == Some(&dir)) {
            continue;
        }
        let name = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let why = if board.root.is_none() {
            "its project folder is not there to check it against"
        } else if record.is_err() {
            "mesimon's record of its worktrees could not be read"
        } else if name.starts_with(".evicted-") {
            "left by an earlier cleanup that did not finish"
        } else {
            "mesimon has no record of it"
        };
        let (dir, keep) = (Some(dir), vec![why.into()]);
        there.work.push(Work {
            name,
            dir,
            elsewhere: Vec::new(),
            keep,
            legs: Vec::new(),
            unproven: false,
            pin: None,
        });
    }
    there.work.sort_by_key(|w| (ticket_number(&w.name), w.name.clone()));
    Ok(there)
}

/// What mesimon and the system put in `worktrees/` beside the worktrees.
const OURS_IN_WORKTREES: [&str; 2] = [".metadata_never_index", ".DS_Store"];

fn is_empty(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|mut r| r.next().is_none())
}

/// One entry of the record, with its repositories and what each merges into.
struct Recorded<'a> {
    ticket: ulid::Ulid,
    binding: &'a Binding,
    legs: Vec<worktree::Leg>,
}

/// Judge everything the record names, and count the branches of the same
/// repositories that are named like mesimon's and are not on it.
fn recorded_work(
    root: &Path,
    record: &Bindings,
    trees: &Path,
    dirs: &BTreeSet<PathBuf>,
) -> Result<(Vec<Work>, usize)> {
    let merge_into = match crate::store::read_structure(root).map(|b| b.merge_into) {
        Ok(MergeInto::Branch(name)) => Some(name),
        _ => None,
    };
    // `join("")` would add a slash.
    let at = |name: &str| if name.is_empty() { root.to_path_buf() } else { root.join(name) };
    let single = merge_into.clone().or_else(|| worktree::default_branch(root).ok());
    let single = single.unwrap_or_default();
    let jobs: Vec<Recorded> = record
        .iter()
        .filter(|(_, b)| is_ours(&b.branch))
        .map(|(ticket, binding)| {
            let mut legs = binding.legs_with_target(root, &single, merge_into.as_deref());
            // A repository of the project is directly inside it.
            legs.retain(|l| !l.name.contains('/') && l.name != "..");
            Recorded { ticket: *ticket, binding, legs }
        })
        .collect();

    let mut targets: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for name in std::iter::once(String::new()).chain(crate::gitstatus::census(root)) {
        targets.insert(name, BTreeSet::new());
    }
    for leg in jobs.iter().flat_map(|j| &j.legs) {
        targets.entry(leg.name.clone()).or_default().insert(leg.base.clone());
    }
    let mut repos = BTreeMap::new();
    for (name, into) in targets.iter().filter(|(name, _)| at(name).join(".git").exists()) {
        // One git will not read stops the clean: work in it is unseen.
        repos.insert(name.clone(), Repo::read(at(name), into)?);
    }

    let mut unowned = 0;
    let machine = trees.parent().and_then(Path::parent);
    for (name, repo) in &repos {
        for branch in repo.branches.keys() {
            let recorded = jobs
                .iter()
                .any(|j| j.binding.branch == *branch && j.legs.iter().any(|l| l.name == *name));
            let another_boards = repo.rows.iter().any(|r| {
                r.branch.as_ref() == Some(branch)
                    && !r.path.starts_with(trees)
                    && machine.is_some_and(|m| r.path.starts_with(m))
            });
            unowned += usize::from(!recorded && !another_boards);
        }
    }
    Ok((judge_all(&jobs, &repos, trees, dirs), unowned))
}

/// `T-12` of `msmn/T-12-fix-login`, as its number.
fn ticket_number(name: &str) -> u64 {
    name.split_once("T-")
        .map(|(_, rest)| rest.chars().take_while(char::is_ascii_digit).collect::<String>())
        .and_then(|n| n.parse().ok())
        .unwrap_or(u64::MAX)
}

/// Judge each ticket, a few at a time: every one is its own few git reads, and
/// a project of many repositories has minutes of them in a row.
fn judge_all(
    jobs: &[Recorded],
    repos: &BTreeMap<String, Repo>,
    trees: &Path,
    dirs: &BTreeSet<PathBuf>,
) -> Vec<Work> {
    const AT_ONCE: usize = 4;
    let next = std::sync::atomic::AtomicUsize::new(0);
    let one = || {
        let mut out = Vec::new();
        while let Some(job) = jobs.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
            let work = judge(job, repos, trees, dirs);
            // Neither a folder nor a branch: an old entry of nothing.
            if work.dir.is_some() || !work.legs.is_empty() || !work.keep.is_empty() {
                out.push(work);
            }
        }
        out
    };
    std::thread::scope(|s| {
        let hands: Vec<_> = (0..AT_ONCE).map(|_| s.spawn(one)).collect();
        hands
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_else(|p| std::panic::resume_unwind(p)))
            .collect()
    })
}

/// Judge one ticket: its folder where it has one, and its branch in each
/// repository.
fn judge(
    job: &Recorded,
    repos: &BTreeMap<String, Repo>,
    trees: &Path,
    dirs: &BTreeSet<PathBuf>,
) -> Work {
    let recorded = &job.binding.path;
    let dir = recorded.file_name().map(|n| trees.join(n)).filter(|d| {
        dirs.contains(d) && (d == recorded || recorded.canonicalize().ok().as_ref() == Some(d))
    });
    let mut work = Work {
        name: job.binding.branch.clone(),
        dir: dir.clone(),
        keep: Vec::new(),
        legs: Vec::new(),
        unproven: false,
        elsewhere: Vec::new(),
        pin: None,
    };
    if let Some(dir) = &dir {
        match Pin::new(dir) {
            Ok(pin) => work.pin = Some(pin),
            Err(_) => {
                work.keep(NOT_A_FOLDER);
                return work;
            }
        }
    }
    for leg in &job.legs {
        let Some(repo) = repos.get(&leg.name) else {
            if dir.is_some() {
                work.keep(format!("its repository {} is not there", leg.repo.display()));
            }
            continue;
        };
        if let Some(dir) = &dir {
            repo.judge_tree(&tree_of(dir, leg), job, &leg.base, &mut work);
            continue;
        }
        let branch = &job.binding.branch;
        if !repo.branches.contains_key(branch) {
            continue;
        }
        let (tip, why) = repo.judge_branch(branch, &leg.base);
        if let Some(why) = why {
            work.keep(why);
        }
        work.unproven |= !leg.name.is_empty();
        if let Some(row) = repo.rows.iter().find(|r| r.branch.as_ref() == Some(branch)) {
            // Moved by hand, its files still answer to git's record of it.
            if row.path.symlink_metadata().is_ok() {
                work.keep(format!("checked out in {}", row.path.display()));
                work.elsewhere.push(row.path.clone());
            } else {
                work.keep("its folder was moved or deleted, and git still lists it");
            }
        }
        work.legs.push(Leg { branch: Some((branch.clone(), tip)), ..repo.leg() });
    }
    let Some(dir) = dir else { return work };
    if git_trees(&dir).iter().any(|t| !job.legs.iter().any(|l| tree_of(&dir, l) == *t)) {
        work.keep("holds another repository");
    }
    if !job.binding.has_root_leg() {
        // A folder of repositories has no git of its own to say what is
        // loose in it.
        let brief = job.legs.first().and_then(|l| l.repo.parent()).map(|p| p.join("CLAUDE.md"));
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let leg = job.legs.iter().any(|l| dir.join(&l.name) == path);
            if !leg && !is_ours_in_folder(&path, brief.as_deref()) {
                work.keep("files outside its repositories");
            }
        }
    }
    // Last, for what would otherwise go: it reads every folder in there.
    if work.finished() {
        match holds_board(&dir) {
            Ok(false) => {}
            Ok(true) => work.keep("has a mesimon board of its own inside"),
            Err(_) => work.keep("has a folder that could not be read"),
        }
    }
    work
}

/// Where in a ticket's folder one repository's checkout is.
fn tree_of(dir: &Path, leg: &worktree::Leg) -> PathBuf {
    if leg.name.is_empty() {
        dir.to_path_buf()
    } else {
        dir.join(&leg.name)
    }
}

/// The two things mesimon puts in a folder of repositories: a copy of the
/// project's CLAUDE.md, still the same, and an empty `.codex`.
fn is_ours_in_folder(path: &Path, brief: Option<&Path>) -> bool {
    match path.file_name().and_then(OsStr::to_str) {
        Some("CLAUDE.md") => {
            let copy = read_own(path);
            copy.is_some() && copy == brief.and_then(|b| std::fs::read(b).ok())
        }
        Some(".codex") => path.symlink_metadata().is_ok_and(|m| m.is_dir()) && is_empty(path),
        _ => false,
    }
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
    /// Something small that was left, in words.
    pub notes: Vec<String>,
}

/// Clean one board: `seen` is the preview a person agreed to. Nothing it did
/// not call finished is removed, whatever is found now, and tickets go only
/// where it listed them.
pub fn clean(seen: &Plan, delete_tickets: bool) -> Result<Done> {
    let board = &seen.board;
    let paths = &board.paths;
    seen.hold()?;
    ensure!(seen.servers == servers(paths)?, "private servers changed since preview");
    ensure!(
        !seen.servers.iter().any(|s| inside(&s.path)),
        "this terminal is one of the board's own panes"
    );
    let goes = seen.tickets.as_ref().filter(|_| delete_tickets);
    if let Some(tickets) = goes {
        if let Some(dir) = seen.tickets_in_git() {
            bail!("{} is a git checkout of its own; nothing was removed", dir.display());
        }
        same_tickets(paths, tickets).context("nothing was removed")?;
    }
    hold_records(paths)?; // While nothing is stopped.

    own_socket(&paths.rt_dir, "orch.sock")?;
    crate::control::stop_at(paths, true).context("the background process was not stopped")?;
    // Held to the end: a board opened now waits for it.
    let lock = hold_daemon_lock(paths)?;
    ensure!(seen.servers == servers(paths)?, "private servers changed during shutdown");
    for server in &seen.servers {
        server.verify()?;
        stop_agents(&server.path)?;
    }
    ensure!(servers(paths)?.is_empty(), "private server still running");
    seen.hold_folders()?;
    // What the daemon saved as it stopped is not a person's edit; from here
    // on nobody of mesimon's writes, so every file counts.
    let goes = goes.map(|listed| (listed, Tickets::read(&paths.board_dir)));
    if let Some((listed, now)) = &goes {
        ensure!(now.but_for_saves() == listed.but_for_saves(), "nothing was removed: {CHANGED}");
    }

    let there = work_of(board)?;
    let mut now = there.work;
    for work in now.iter_mut().filter(|w| w.finished()) {
        let same = |w: &&Work| w.name == work.name && w.legs == work.legs && w.pin == work.pin;
        if !seen.finished().any(|w| same(&w)) {
            work.keep("changed since you were asked");
        } else if let Err(e) = remove_trees(work, seen) {
            work.keep(format!("could not be removed: {e:#}"));
        }
    }
    delete_branches(&mut now);
    let (removed, kept): (Vec<Work>, Vec<Work>) = now.into_iter().partition(Work::finished);
    for leg in kept.iter().flat_map(|w| &w.legs) {
        let _ = release_lock(leg, seen);
    }
    let mut done = Done { removed, kept, ..Done::default() };
    seen.hold_folders()?;
    for dir in there.leftovers.iter().filter(|d| seen.leftovers.contains(d)) {
        let _ = std::fs::remove_dir(dir); // Only while still empty.
    }

    // Wherever one of these was moved to, nothing in it is mesimon's.
    let kept_dirs: Vec<PathBuf> =
        done.kept.iter().flat_map(Work::folders).map(Path::to_path_buf).collect();
    let stays: Vec<&Path> = kept_dirs.iter().map(PathBuf::as_path).collect();
    // Before the board's state: if the tickets are not the ones that were
    // listed, everything needed to ask again is still there.
    let mut gone: Vec<&Path> = Vec::new();
    if let Some((_, tickets)) = &goes {
        delete_tickets_of(seen, tickets, &stays)?;
        done.tickets_deleted = true;
        gone.push(&paths.board_dir);
        // While something of a person's is in there, git stays blind to it.
        if !paths.board_dir.exists() {
            if let Err(e) = unhide(seen) {
                done.notes.push(format!("Left the /.mesimon/ line in git's exclude file: {e:#}."));
            }
        }
    }
    seen.hold_but(&gone)?;
    done.notes.extend(remove_state(seen, &done.kept)?);
    done.notes.extend(unlink_boards(seen)?);
    gone.push(&paths.state_dir);
    seen.hold_but(&gone)?;
    sort(&paths.rt_dir, shape::RUNTIME).remove(&stays)?;
    let _ = std::fs::remove_dir(&paths.rt_dir); // Only when empty.
                                                // What the preview named may now be told by the folder around it.
    let told = |p: &Path| seen.strangers.iter().any(|s| s.starts_with(p));
    for path in strangers(paths).iter().filter(|p| !told(p)) {
        if delete_tickets || !path.starts_with(&paths.board_dir) {
            done.notes.push(format!("Left {}: mesimon did not make it.", path.display()));
        }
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
/// remove`, which refuses one that is not clean. Git follows a link in the
/// path it is given, so each checkout, and every folder above it, is asked
/// again right before.
fn remove_trees(work: &Work, seen: &Plan) -> Result<()> {
    let hold = |tree: &Pin| -> Result<()> {
        seen.hold_folders()?;
        work.pin.iter().try_for_each(Pin::hold)?;
        tree.hold()
    };
    // Again, for what appeared since: git would not say.
    if let Some(dir) = &work.dir {
        work.pin.iter().try_for_each(Pin::hold)?;
        ensure!(!holds_board(dir)?, "a mesimon board of its own appeared inside");
    }
    // Inner checkouts first: the root's own would take their gitfiles along.
    for leg in work.legs.iter().rev() {
        let Some(tree) = &leg.tree else { continue };
        release_lock(leg, seen)?;
        in_repo(leg, || hold(tree), &["worktree", "remove", &tree.path.to_string_lossy()])?;
    }
    // A folder of repositories is left, with mesimon's own two things in it.
    if let Some(dir) = work.dir.as_ref().filter(|d| d.exists()) {
        seen.hold_folders()?;
        work.pin.iter().try_for_each(Pin::hold)?;
        let project = work.legs.first().and_then(|l| l.repo.parent()).map(|p| p.join("CLAUDE.md"));
        for name in ["CLAUDE.md", ".codex"] {
            let path = dir.join(name);
            if is_ours_in_folder(&path, project.as_deref()) {
                let _ = std::fs::remove_file(&path).or_else(|_| std::fs::remove_dir(&path));
            }
        }
        std::fs::remove_dir(dir).with_context(|| format!("remove {}", dir.display()))?;
    }
    Ok(())
}

/// Delete the branches of finished tickets whose checkouts are gone. Git
/// itself checks, as it deletes, that each is still at the commit that was
/// found merged: one that moved since stays, and so does its ticket.
fn delete_branches(works: &mut [Work]) {
    let mut rows: BTreeMap<PathBuf, Option<Vec<WtRow>>> = BTreeMap::new();
    for work in works.iter_mut().filter(|w| w.finished()) {
        for leg in work.legs.clone() {
            let Some((branch, _)) = &leg.branch else { continue };
            let rows = rows
                .entry(leg.common.path.clone())
                .or_insert_with(|| worktree::list_worktrees(&leg.common.path).ok());
            let free = rows
                .as_ref()
                .is_some_and(|rows| rows.iter().all(|r| r.branch.as_ref() != Some(branch)));
            if !free {
                work.keep("its branch is checked out");
            } else if delete_branch(&leg).is_err() {
                work.keep("its branch changed since you were asked");
            }
        }
    }
}

/// Delete the leg's branch if it is at the commit it was judged at, in one
/// step of git's. Only the branch: a description or a setting a person gave
/// it is in their git config, which mesimon never writes.
fn delete_branch(leg: &Leg) -> Result<()> {
    let Some((branch, tip)) = &leg.branch else { return Ok(()) };
    ensure!(is_ours(branch) && !tip.is_empty(), "not a branch of mesimon's");
    let full = format!("refs/heads/{branch}");
    in_repo(leg, || Ok(()), &["update-ref", "--no-deref", "-d", &full, tip]).map(|_| ())
}

/// Let go of mesimon's own lock on a worktree: one that goes, or one that
/// stays and a person may remove with git later.
fn release_lock(leg: &Leg, seen: &Plan) -> Result<()> {
    let Some(tree) = &leg.tree else { return Ok(()) };
    let ours = worktree::list_worktrees(&leg.common.path)?.iter().any(|r| {
        r.path == tree.path
            && r.locked_reason.as_deref().is_some_and(|l| l.starts_with("mesimon: "))
    });
    if ours {
        let hold = || seen.hold_folders().and_then(|()| tree.hold());
        in_repo(leg, hold, &["worktree", "unlock", &tree.path.to_string_lossy()])?;
    }
    Ok(())
}

/// Remove what mesimon keeps in the board's state directory, but for
/// `worktrees/` with anything in it and the record of the work that stays: a
/// board opened here again finds it, and so does the next clean. The
/// directory itself goes only when that leaves it empty.
fn remove_state(seen: &Plan, kept: &[Work]) -> Result<Option<String>> {
    let paths = &seen.board.paths;
    if !paths.state_dir.exists() {
        return Ok(None);
    }
    let trees = paths.worktrees_root();
    let empty = std::fs::read_dir(&trees).is_ok_and(|mut entries| {
        entries.all(|e| e.is_ok_and(|e| OURS_IN_WORKTREES.iter().any(|n| e.file_name() == *n)))
    });
    if empty {
        for name in OURS_IN_WORKTREES {
            let _ = std::fs::remove_file(trees.join(name));
        }
        let _ = std::fs::remove_dir(&trees); // Only while still empty.
    }
    let record = worktree::bindings_file(paths);
    let mut stays: Vec<&Path> = kept.iter().flat_map(Work::folders).collect();
    let mut note = None;
    match read_record(paths) {
        Ok(mut bindings) => {
            // By its folder too: a project that is not there names no branch.
            let holds = |w: &Work, b: &Binding| {
                w.name == b.branch
                    || w.dir.as_ref().is_some_and(|d| d.file_name() == b.path.file_name())
            };
            bindings.retain(|_, b| kept.iter().any(|w| holds(w, b)));
            if !bindings.is_empty() {
                let text = worktree::bindings_text(&bindings)?;
                seen.pin(&paths.state_dir)?.replace("worktrees.json", &text)?;
                stays.push(&record);
            }
        }
        // Whether any work was kept or not: what it says is not known.
        Err(_) => {
            stays.push(&record);
            let file = record.display();
            note = Some(format!("Left the record of its worktrees, not understood: {file}"));
        }
    }
    sort(&paths.state_dir, shape::STATE).remove(&stays)?;
    let _ = std::fs::remove_dir(&paths.state_dir); // Only when empty.
    Ok(note)
}

/// Take the project off the board links, whatever the preview counted. What
/// could not be is told in words.
fn unlink_boards(seen: &Plan) -> Result<Option<String>> {
    let paths = &seen.board.paths;
    let root = paths.state_dir.parent().context("no state folder")?;
    hold_records(paths)?;
    let me = paths.repo_root.to_string_lossy();
    if let Some(file) = newer_links(root) {
        return Ok(Some(format!(
            "Left the links between boards as they are: {} is from a newer mesimon.",
            file.display()
        )));
    }
    let mut links = read_links(root);
    if links.partners(&me).is_empty() {
        return Ok(None);
    }
    links.pairs.retain(|p| p.a != me && p.b != me);
    let text = crate::store::machine_file_text(&links)?;
    seen.pin(root)?.replace(LINKS_FILE, &text)?;
    Ok(None)
}

const CHANGED: &str = "the board's tickets, their files or CROWN.md changed since you were asked; \
     run this again";

/// The board's tickets are the ones that were listed, each by its own id and
/// files, and its crown instructions the same file.
fn same_tickets(paths: &Paths, seen: &Tickets) -> Result<()> {
    ensure!(Tickets::read(&paths.board_dir) == *seen, "{CHANGED}");
    Ok(())
}

/// Delete the board in `<project>/.mesimon`: the listed tickets one by one,
/// each asked again right before, then the rest of what mesimon keeps there
/// once no ticket is. One that was filed or replaced meanwhile stops it, and
/// stays. So does whatever mesimon did not make, and each folder it is in.
fn delete_tickets_of(seen: &Plan, listed: &Tickets, stays: &[&Path]) -> Result<()> {
    let paths = &seen.board.paths;
    let left = "the tickets left were kept";
    seen.hold_folders()?;
    same_tickets(paths, listed).context(left)?;
    let dir = paths.board_dir.join("board/tickets");
    for ticket in &listed.all {
        seen.hold_folders()?;
        let now = Ticket::read(&ticket.path).filter(|(now, _)| now == ticket);
        let Some((_, inside)) = now else {
            bail!("{} changed since you were asked; {left}", ticket.path.display());
        };
        inside.remove(stays)?;
        let _ = std::fs::remove_dir(&ticket.path); // Only when empty.
    }
    seen.hold_folders()?;
    let gone = Tickets { all: Vec::new(), crown: listed.crown.clone() };
    same_tickets(paths, &gone).context(left)?;
    let mut last = sort(&dir, shape::TICKETS);
    last.files.retain(|f| f.parent() == Some(&dir)); // Finder's.
    last.remove(stays)?;
    // Fails on a ticket filed this very moment, and nothing below is of one.
    if dir.exists() && last.others.is_empty() {
        std::fs::remove_dir(&dir).context(left)?;
    }
    let mut rest = sort(&paths.board_dir, shape::MESIMON);
    rest.files.retain(|f| !f.starts_with(&dir));
    rest.remove(stays)?;
    let _ = std::fs::remove_dir(&paths.board_dir); // Only when empty.
    Ok(())
}

/// The line `ensure_dirs` hides a board from git with.
const HIDES: &[u8] = b"/.mesimon/";

/// Take the line that hid the deleted board out of the repository's exclude
/// file: that one line, exactly, from that one file. Every checkout of a
/// repository shares the file, so it stays while another of them may have a
/// board.
fn unhide(seen: &Plan) -> Result<()> {
    let Some((common, info)) = &seen.git else {
        let git = seen.board.paths.repo_root.join(".git");
        ensure!(git.symlink_metadata().is_err(), "{} is a link or unreadable", git.display());
        return Ok(());
    };
    seen.hold_but(&[&seen.board.paths.board_dir])?;
    seen.hold_repo()?;
    if !info.there() {
        return Ok(());
    }
    let path = info.path.join("exclude");
    if path.symlink_metadata().is_err() {
        return Ok(());
    }
    let mut file = open_own(&path, rustix::fs::OFlags::RDWR)?;
    ensure!(file.metadata()?.nlink() == 1, "{} is also a file elsewhere", path.display());
    let mut text = Vec::new();
    file.read_to_end(&mut text)?;
    let left: Vec<u8> = text
        .split_inclusive(|b| *b == b'\n')
        .filter(|line| line.strip_suffix(b"\n").unwrap_or(line) != HIDES)
        .flatten()
        .copied()
        .collect();
    if left == text {
        return Ok(());
    }
    for row in worktree::list_worktrees(&common.path)? {
        let gone = row.path.symlink_metadata().is_err();
        let boards = row.path.join(".mesimon").symlink_metadata().is_ok();
        ensure!(
            !gone && !boards,
            "{} is another checkout of this repository {}",
            row.path.display(),
            if gone { "and is not there to ask" } else { "with a board" }
        );
    }
    file.rewind()?;
    file.write_all(&left)?;
    file.set_len(left.len() as u64)?;
    Ok(())
}

// ---- the whole computer -----------------------------------------------------

/// Remove what mesimon keeps for the whole computer, after every board: its
/// own files, state directories no board ran in, and the two roots once
/// empty. Answers what is left in the state root.
pub fn clean_machine(found: &Found, delete_tickets: bool) -> Result<Vec<PathBuf>> {
    let left = clean_machine_at(found, delete_tickets)?;
    // Only when empty: another home's boards have their sockets here too.
    let _ = std::fs::remove_dir(crate::paths::runtime_root());
    Ok(left)
}

fn clean_machine_at(found: &Found, delete_tickets: bool) -> Result<Vec<PathBuf>> {
    let root = &found.root.path;
    found.hold(&[])?;
    let known = |dir: &Path| {
        found.boards.iter().any(|b| b.paths.state_dir == dir)
            || found.scrap.iter().any(|s| s.path == dir)
    };
    if let Some((dir, _)) = keyed(root).iter().find(|(d, _)| !known(d) && !is_scrap(d)) {
        bail!("a board was opened since you were asked ({}); run this again", dir.display());
    }
    for pin in found.scrap.iter().filter(|p| is_scrap(&p.path)) {
        pin.hold()?;
        sort(&pin.path, shape::SCRAP).remove(&[])?;
        for dir in subdirs(&pin.path) {
            let _ = std::fs::remove_dir(dir); // Only when empty, as each was.
        }
        let _ = std::fs::remove_dir(&pin.path);
    }
    found.hold(&[])?;
    if let Some(crown) = found.crown.as_ref().filter(|p| delete_tickets && print_of(p).is_some()) {
        ensure!(
            print_of(crown) == found.crown_print,
            "{} changed since you were asked; run this again",
            crown.display()
        );
        std::fs::remove_file(crown).with_context(|| format!("remove {}", crown.display()))?;
    }
    let links = found.links.clone().or_else(|| newer_links(root));
    let stays: Vec<&Path> = links.iter().map(PathBuf::as_path).collect();
    sort(root, shape::MACHINE).remove(&stays)?;
    found.hold(&[])?;
    if found.team.there() {
        sort(&found.team.path, shape::TEAM).remove(&[])?;
        // Each only when empty: a joined board's tickets went with that
        // board, or stay.
        for dir in subdirs(&found.team_boards.path) {
            let _ = std::fs::remove_dir(dir);
        }
        let _ = std::fs::remove_dir(&found.team_boards.path);
        let _ = std::fs::remove_dir(&found.team.path);
    }
    let _ = std::fs::remove_dir(root); // Only when empty.
    let mut left: Vec<PathBuf> =
        std::fs::read_dir(root).into_iter().flatten().flatten().map(|e| e.path()).collect();
    left.sort();
    Ok(left)
}

#[cfg(test)]
mod tests;
