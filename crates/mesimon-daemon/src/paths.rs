//! Path layout (02 §2 + D33b): short-lived runtime under `/tmp/mesimon-<uid>/<proj16>/`
//! (sun_path budget), persisted state under `~/.local/state/mesimon/<repo-id>/`,
//! board data under `<repo>/.mesimon/` (uncommitted, D34.9).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};

/// The one spelling of the worktrees directory name, shared by the path it
/// is created at and the gate exemption that names it.
pub const WORKTREES_DIR: &str = "worktrees";

#[derive(Debug, Clone)]
pub struct Paths {
    pub repo_root: PathBuf,
    pub proj16: String,
    pub rt_dir: PathBuf,
    pub state_dir: PathBuf,
    pub board_dir: PathBuf,
}

impl Paths {
    pub fn for_repo(repo_root: &Path) -> Result<Self> {
        // Canonical path, not repo name — two checkouts must differ (D33b).
        let canon = repo_root.canonicalize().context("canonicalize repo root")?;
        let proj16 = project_key(&canon);

        let rt_dir = runtime_root().join(&proj16);
        let state_dir = state_root()?.join(&proj16);
        let board_dir = canon.join(".mesimon");

        Ok(Self { repo_root: canon, proj16, rt_dir, state_dir, board_dir })
    }

    pub fn orch_sock(&self) -> PathBuf {
        self.rt_dir.join("orch.sock")
    }
    pub fn tmux_sock(&self) -> PathBuf {
        self.rt_dir.join("tmux.sock")
    }
    /// Hook-ingest socket (0600 — filesystem permission IS the auth).
    pub fn hook_sock(&self) -> PathBuf {
        self.rt_dir.join("hook.sock")
    }
    /// Per-session generated Claude settings files (11 §11.2.1, D33b path).
    pub fn hooks_dir(&self) -> PathBuf {
        self.state_dir.join("hooks")
    }
    /// Append-only activity feed (D34.10: JSONL, not SQLite, for v0.1).
    pub fn activity_log(&self) -> PathBuf {
        self.state_dir.join("activity.jsonl")
    }
    pub fn lock_file(&self) -> PathBuf {
        self.rt_dir.join("daemon.lock")
    }
    /// Where the shell-environment capture writes its `env -0` dump. In the
    /// 0700 runtime dir rather than the state dir on purpose: it is a copy of
    /// the user's whole environment, so it belongs somewhere unreadable by
    /// others and cleared by a reboot. `crate::shellenv::capture` deletes it
    /// either way — this is the path, not a file that persists.
    pub fn shell_env_dump(&self) -> PathBuf {
        self.rt_dir.join("shellenv.dump")
    }
    /// The captured shell environment a pane is launched with (`mesimon exec
    /// --env`): `K=V\0` entries, 0600, in the runtime dir for the same reason
    /// as the dump — it holds whatever secrets the user's rc files export.
    pub fn shell_env_file(&self) -> PathBuf {
        self.rt_dir.join("shellenv.env")
    }
    pub fn sessions_file(&self) -> PathBuf {
        self.state_dir.join("sessions.json")
    }
    /// The ask queue's starts and wakes (T-418), beside `sessions.json`;
    /// absent whenever the queue is empty.
    pub fn queue_file(&self) -> PathBuf {
        self.state_dir.join("queue.json")
    }
    /// Every conversation a session mesimon spawned has held (T-441): what
    /// the External drawer leaves out, kept past the record.
    pub fn started_file(&self) -> PathBuf {
        self.state_dir.join("started.json")
    }
    /// What the crown has been told of the workers it started, and the
    /// wakes it is owed (T-602): kept through a restart so none is lost.
    pub fn crown_file(&self) -> PathBuf {
        self.state_dir.join("crown.json")
    }
    /// What the crown did, for the ticket page's conversation (T-1162).
    pub fn crown_acts_file(&self) -> PathBuf {
        self.state_dir.join("crown-acts.jsonl")
    }
    /// The plan or question dialog each Claude seat is stopped on (T-1641):
    /// what a restart or a handover would otherwise lose.
    pub fn dialogs_file(&self) -> PathBuf {
        self.state_dir.join("dialogs.json")
    }
    /// The merge train's rebase asks whose turn is still open (T-635): the
    /// hold a restart in the middle of one kept dropping.
    pub fn train_file(&self) -> PathBuf {
        self.state_dir.join("train.json")
    }
    /// The merge in hand and the merged notices on their way (T-2045), one
    /// file per ticket: what a daemon killed in one leaves the next.
    pub fn merges_dir(&self) -> PathBuf {
        self.state_dir.join("merges")
    }
    /// Each ticket's pull requests as the forge last read them (T-752): what
    /// a restart's first snapshot shows before the first pass answers.
    pub fn forge_file(&self) -> PathBuf {
        self.state_dir.join("forge.json")
    }
    /// What each ticket's agents have spent, in tokens by hour and model, and
    /// how far each transcript has been read (T-327).
    pub fn costs_file(&self) -> PathBuf {
        self.state_dir.join("costs.json")
    }
    /// This board's overrides of the machine's `prefs.json` (T-361): the
    /// TUI's file, not the daemon's, under the state dir so it is private to
    /// the machine and never rides a team board.
    pub fn prefs_file(&self) -> PathBuf {
        self.state_dir.join("prefs.json")
    }
    /// The mod mesimon lays for Claude Code (T-574), its probe cache and the
    /// road verdict `doctor` reads. Never under `hooks/`, whose files are
    /// read as minted session ids (`started.rs`).
    pub fn mod_root(&self) -> PathBuf {
        self.state_dir.join("mod")
    }
    pub fn gate_file(&self) -> PathBuf {
        self.state_dir.join("gate-passed")
    }
    pub fn daemon_log(&self) -> PathBuf {
        self.state_dir.join("daemon.log")
    }
    /// Ticket worktrees, `<state>/worktrees/<KEY>-<slug>/`. Inside the state
    /// dir but the agent's OWN to write: the gate is told so (`--allow`).
    pub fn worktrees_root(&self) -> PathBuf {
        self.state_dir.join(WORKTREES_DIR)
    }
    /// The state root the write gate guards (T-1644): `~/.local/state/mesimon`,
    /// the parent of this board's state dir, holding the machine's files
    /// (global `CROWN.md`, `tiers.toml`, `links.toml`, `prefs.json`,
    /// `team/device.toml`). Derived from `state_dir` with no disk read, so an
    /// isolated `HOME` gets its own; a bed whose state dir is not
    /// `<root>/<proj16>` gets the state dir itself, never a temp parent that
    /// may hold the repo.
    pub fn gate_root(&self) -> PathBuf {
        match self.state_dir.parent() {
            Some(parent)
                if self.state_dir.file_name().and_then(|n| n.to_str())
                    == Some(self.proj16.as_str()) =>
            {
                parent.to_path_buf()
            }
            _ => self.state_dir.clone(),
        }
    }
    /// User-authored global crown instructions (`~/.local/state/mesimon/CROWN.md`),
    /// derived from `state_dir` so subprocess harnesses with an isolated `HOME`
    /// and in-process unit tests never touch the developer's live machine file
    /// (T-1515).
    pub fn global_crown_file(&self) -> Option<PathBuf> {
        if self.state_dir.file_name().and_then(|n| n.to_str()) == Some(self.proj16.as_str()) {
            #[cfg(test)]
            if std::env::var_os("HOME")
                .is_some_and(|home| self.state_dir.starts_with(PathBuf::from(home)))
            {
                return Some(self.state_dir.join("global-CROWN.md"));
            }
            return self.state_dir.parent().map(|p| p.join("CROWN.md"));
        }
        Some(self.state_dir.join("global-CROWN.md"))
    }
    /// The directory this computer's boards keep their state dirs in, when
    /// this board's is one of them (`<root>/<proj16>`): where a board finds
    /// the others (T-2072). Derived from `state_dir` as `global_crown_file`
    /// is, so a harness with its own `HOME` and an in-process unit test
    /// never read the developer's own boards.
    pub fn boards_root(&self) -> Option<PathBuf> {
        if self.state_dir.file_name().and_then(|n| n.to_str()) != Some(self.proj16.as_str()) {
            return None;
        }
        #[cfg(test)]
        if std::env::var_os("HOME")
            .is_some_and(|home| self.state_dir.starts_with(PathBuf::from(home)))
        {
            return None;
        }
        self.state_dir.parent().map(Path::to_path_buf)
    }
    /// This computer's list of its boards that hold a connected assistant
    /// (T-2072): `team/assistants.json` beside the boards' state dirs, and
    /// inside this board's own where it has no such neighbours.
    pub fn assistants_pointer(&self) -> PathBuf {
        match self.boards_root() {
            Some(root) => root.join("team").join("assistants.json"),
            None => self.state_dir.join("machine-assistants.json"),
        }
    }
    /// User-authored per-board crown instructions (`<repo>/.mesimon/CROWN.md`,
    /// T-1515).
    pub fn board_crown_file(&self) -> PathBuf {
        self.board_dir.join("CROWN.md")
    }
    pub fn crown_file_for(&self, scope: mesimon_core::command::CrownScope) -> Option<PathBuf> {
        match scope {
            mesimon_core::command::CrownScope::Global => self.global_crown_file(),
            mesimon_core::command::CrownScope::Board => Some(self.board_crown_file()),
        }
    }
    /// This board's sharing state (T-215): keys, cursor, outbox. 0600, JSON,
    /// beside `sessions.json`.
    pub fn team_file(&self) -> PathBuf {
        self.state_dir.join("team.json")
    }
    /// Board sharing, per user rather than per repo: the device identity
    /// (`device.toml`, 0600) and the synthetic roots of joined boards under
    /// `boards/<board16>/`. Beside the per-project dirs, like
    /// `notifications/`.
    pub fn team_root() -> Result<PathBuf> {
        Ok(state_root()?.join("team"))
    }
    pub fn team_device_file() -> Result<PathBuf> {
        Ok(Self::team_root()?.join("device.toml"))
    }
    /// The root a joined board is opened at: a directory with no checkout,
    /// whose `.mesimon/` is the board and whose state dir is derived from it
    /// like any other root's.
    pub fn board_root_for(board16: &str) -> Result<PathBuf> {
        Ok(Self::team_root()?.join("boards").join(board16))
    }

    /// The 0700 directories ARE the trust boundary: `orch.sock` answers any
    /// same-uid caller and `hook.sock` admits any same-uid frame, so what
    /// keeps another user out is that they cannot reach either socket. Both
    /// trees are created here and verified here, every start — sticky `/tmp`
    /// lets anyone pre-plant `/tmp/mesimon-<uid>`, and a symlink or a
    /// directory someone else owns must be refused, not used.
    pub fn ensure_dirs(&self) -> Result<()> {
        if let Some(parent) = self.rt_dir.parent() {
            own_private_dir(parent)?;
        }
        own_private_dir(&self.rt_dir)?;
        if let Some(parent) = self.state_dir.parent() {
            own_private_dir(parent)?;
        }
        own_private_dir(&self.state_dir)?;
        std::fs::create_dir_all(self.board_dir.join("board/tickets"))?;
        self.ensure_excluded()?;
        Ok(())
    }

    /// macOS tmp_cleaner ages regular files even while a flock is held.
    /// Keep the existing inodes and contents, never follow a substituted link.
    pub(crate) fn refresh_runtime(&self, lock: &std::fs::File) -> Result<()> {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let now = std::time::SystemTime::now();
        let times = std::fs::FileTimes::new().set_accessed(now).set_modified(now);
        lock.set_times(times)?;
        if self.private_runtime_exists()? {
            match std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(self.shell_env_file())
            {
                Ok(file) => {
                    let meta = file.metadata()?;
                    anyhow::ensure!(
                        meta.is_file()
                            && meta.nlink() == 1
                            && meta.uid() == unsafe { libc::getuid() },
                        "unsafe launch environment"
                    );
                    file.set_times(times)?;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }

    /// Check the socket's trust boundary without creating or repairing it.
    pub(crate) fn private_runtime_exists(&self) -> Result<bool> {
        use std::os::unix::fs::MetadataExt;
        for dir in [self.rt_dir.parent().context("runtime parent")?, self.rt_dir.as_path()] {
            let meta = match std::fs::symlink_metadata(dir) {
                Ok(meta) => meta,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
                Err(e) => return Err(e).context("inspect daemon runtime directory"),
            };
            check_owned_dir(dir, &meta)?;
            anyhow::ensure!(meta.mode() & 0o077 == 0, "{} is not private", dir.display());
        }
        Ok(true)
    }

    /// D34.9: `.mesimon/` is excluded via `$GIT_DIR/info/exclude` — the one
    /// permitted write to the repo's git metadata (D8/D33c). Never `.gitignore`.
    fn ensure_excluded(&self) -> Result<()> {
        let git_dir = self.repo_root.join(".git");
        if !git_dir.is_dir() {
            return Ok(()); // not a git repo — nothing to exclude
        }
        let info = git_dir.join("info");
        std::fs::create_dir_all(&info)?;
        let exclude = info.join("exclude");
        let existing = std::fs::read_to_string(&exclude).unwrap_or_default();
        if !existing.lines().any(|l| l.trim() == "/.mesimon/") {
            let mut content = existing;
            if !content.is_empty() && !content.ends_with('\n') {
                content.push('\n');
            }
            content.push_str("/.mesimon/\n");
            std::fs::write(&exclude, content)?;
        }
        Ok(())
    }
}

/// The project key of a canonical repository root: the name of its state and
/// runtime directories, so a path found anywhere can be checked against one.
pub(crate) fn project_key(canon: &Path) -> String {
    let mut h = Sha256::new();
    h.update(canon.as_os_str().as_encoded_bytes());
    hex(&h.finalize())[..16].to_string()
}

/// `/tmp/mesimon-<uid>`, the parent of every per-project runtime dir — and of
/// `mesimon update`'s staging dir, which has no project (T-445). Callers
/// verify it with [`own_private_dir`] before putting anything in it.
pub fn runtime_root() -> PathBuf {
    let uid = unsafe { libc::getuid() };
    PathBuf::from(format!("/tmp/mesimon-{uid}"))
}

/// `~/.local/state/mesimon`, the parent of every per-project state dir.
pub fn state_root() -> Result<PathBuf> {
    let home = std::env::var("HOME").context("HOME unset")?;
    Ok(PathBuf::from(home).join(".local/state/mesimon"))
}

/// The machine's agent tiers (T-443), `tiers.toml` beside every board's
/// state dir: the one list every repo's daemon reads, like
/// `team/device.toml`, and writes only on a person's gesture.
pub fn machine_tiers_file() -> Result<PathBuf> {
    Ok(state_root()?.join("tiers.toml"))
}

/// The boards that reach each other on this machine (T-733), `links.toml`
/// beside `tiers.toml`: one list every repo's daemon reads, written only on
/// a person's gesture, so a link made on either board holds for both.
pub fn machine_links_file() -> Result<PathBuf> {
    Ok(state_root()?.join("links.toml"))
}

/// Create `dir` if missing, then insist it is a real directory that this uid
/// owns, and close it to everyone else. Errors name the path.
pub fn own_private_dir(dir: &Path) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e).with_context(|| format!("create {}", dir.display())),
    }
    let meta = std::fs::symlink_metadata(dir).with_context(|| format!("stat {}", dir.display()))?;
    check_owned_dir(dir, &meta)?;
    if meta.mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, PermissionsExt::from_mode(0o700))
            .with_context(|| format!("chmod 0700 {}", dir.display()))?;
    }
    Ok(())
}

fn check_owned_dir(dir: &Path, meta: &std::fs::Metadata) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    if meta.file_type().is_symlink() {
        anyhow::bail!("{} is a symlink; refusing to use it", dir.display());
    }
    if !meta.is_dir() {
        anyhow::bail!("{} is not a directory", dir.display());
    }
    let uid = unsafe { libc::getuid() };
    if meta.uid() != uid {
        anyhow::bail!("{} is owned by uid {}, not {uid}", dir.display(), meta.uid());
    }
    Ok(())
}

/// A file's identity and version, held in memory to tell a file read
/// before from one replaced or grown since: a rename-in or a replacement of
/// the same size moves the device or inode. Never persisted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStamp {
    dev: u64,
    ino: u64,
    modified: Option<std::time::SystemTime>,
    len: u64,
}

impl FileStamp {
    pub fn from_metadata(meta: &std::fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;
        Self { dev: meta.dev(), ino: meta.ino(), modified: meta.modified().ok(), len: meta.len() }
    }

    /// `None` when `path` cannot be read.
    pub fn of(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        Some(Self::from_metadata(&meta))
    }

    /// Stamp of a regular file without following symlinks (`symlink_metadata`):
    /// symlinks, FIFOs, sockets and directories return `None` (`T-1515`).
    pub fn of_regular(path: &Path) -> Option<Self> {
        let meta = std::fs::symlink_metadata(path).ok()?;
        meta.file_type().is_file().then(|| Self::from_metadata(&meta))
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_keeps_the_held_inode_and_ignores_a_substituted_environment() {
        use std::os::unix::fs::MetadataExt;
        let dir = tempfile::tempdir().unwrap();
        let mut p = Paths::for_repo(dir.path()).unwrap();
        p.rt_dir = dir.path().join("private/rt");
        own_private_dir(p.rt_dir.parent().unwrap()).unwrap();
        own_private_dir(&p.rt_dir).unwrap();
        let lock = std::fs::File::create(p.lock_file()).unwrap();
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(86400);
        lock.set_modified(old).unwrap();
        let env = std::fs::File::create(p.shell_env_file()).unwrap();
        env.set_modified(old).unwrap();
        let ino = env.metadata().unwrap().ino();
        p.refresh_runtime(&lock).unwrap();
        assert!(lock.metadata().unwrap().modified().unwrap() > old);
        assert!(env.metadata().unwrap().modified().unwrap() > old);
        assert_eq!(p.shell_env_file().metadata().unwrap().ino(), ino);
        std::fs::rename(p.shell_env_file(), p.rt_dir.join("other")).unwrap();
        env.set_modified(old).unwrap();
        std::os::unix::fs::symlink("other", p.shell_env_file()).unwrap();
        assert!(p.refresh_runtime(&lock).is_err());
        assert_eq!(env.metadata().unwrap().modified().unwrap(), old);
    }

    #[test]
    fn socket_paths_fit_sun_path() {
        let dir = std::env::temp_dir().join(format!("msmn-paths-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = Paths::for_repo(&dir).unwrap();
        assert!(p.orch_sock().as_os_str().len() <= 100, "{:?}", p.orch_sock());
        assert!(p.tmux_sock().as_os_str().len() <= 100, "{:?}", p.tmux_sock());
        assert!(p.rt_dir.join("tmux-alt.sock").as_os_str().len() <= 100);
        assert!(p.hook_sock().as_os_str().len() <= 100, "{:?}", p.hook_sock());
        assert_eq!(p.proj16.len(), 16);
        std::fs::remove_dir_all(dir).ok();
    }

    /// The boundary is checked, not assumed: a pre-planted symlink where a
    /// private dir should be is refused, and a lax mode is tightened.
    #[test]
    fn a_private_dir_is_ours_alone() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let base = std::env::temp_dir().join(format!("msmn-priv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let fresh = base.join("fresh/deeper");
        own_private_dir(&fresh).unwrap();
        assert_eq!(std::fs::metadata(&fresh).unwrap().mode() & 0o777, 0o700);

        let lax = base.join("lax");
        std::fs::create_dir(&lax).unwrap();
        std::fs::set_permissions(&lax, PermissionsExt::from_mode(0o755)).unwrap();
        own_private_dir(&lax).unwrap();
        assert_eq!(std::fs::metadata(&lax).unwrap().mode() & 0o777, 0o700);

        let target = base.join("elsewhere");
        std::fs::create_dir(&target).unwrap();
        let link = base.join("planted");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let err = own_private_dir(&link).unwrap_err().to_string();
        assert!(err.contains("symlink"), "{err}");

        std::fs::remove_dir_all(base).ok();
    }

    #[test]
    fn two_checkouts_differ() {
        let base = std::env::temp_dir().join(format!("msmn-two-{}", std::process::id()));
        let a = base.join("a");
        let b = base.join("b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let pa = Paths::for_repo(&a).unwrap();
        let pb = Paths::for_repo(&b).unwrap();
        assert_ne!(pa.proj16, pb.proj16);
        std::fs::remove_dir_all(base).ok();
    }

    #[test]
    fn the_gate_root_is_the_state_dirs_parent_or_the_state_dir() {
        let base = std::env::temp_dir().join(format!("msmn-gate-root-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let p = Paths::for_repo(&base).unwrap();
        assert_eq!(p.gate_root(), state_root().unwrap());
        assert!(p.state_dir.starts_with(p.gate_root()) && p.state_dir != p.gate_root());
        assert!(p.worktrees_root().starts_with(p.gate_root()));
        let mut bed = p;
        bed.state_dir = base.join("state");
        assert_eq!(bed.gate_root(), base.join("state"), "never the bed's temp parent");
        std::fs::remove_dir_all(base).ok();
    }

    #[test]
    fn global_crown_file_isolates_in_tests_and_harnesses() {
        let base = std::env::temp_dir().join(format!("msmn-crown-path-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let p = Paths::for_repo(&base).unwrap();
        let live = state_root().unwrap().join("CROWN.md");
        assert_ne!(
            p.global_crown_file().as_deref(),
            Some(live.as_path()),
            "unit tests must never resolve global_crown_file to live ~/.local/state/mesimon/CROWN.md"
        );

        let mut harness_paths = p.clone();
        let fake_home = base.join("home");
        harness_paths.state_dir = fake_home.join(".local/state/mesimon").join(&p.proj16);
        assert_eq!(
            harness_paths.global_crown_file(),
            Some(fake_home.join(".local/state/mesimon/CROWN.md"))
        );

        let mut bed_paths = p;
        bed_paths.state_dir = base.join("state");
        assert_eq!(bed_paths.global_crown_file(), Some(base.join("state/global-CROWN.md")));
        std::fs::remove_dir_all(base).ok();
    }
}
