//! `SessionBackend` over a private tmux server (docs/19-tmux-backend-v01.md).
//! Private socket + `-f` config, never the user's tmux. Every fact this crate
//! relies on was verified in docs/spikes/T-*.md.

pub mod agy_stage;
pub mod conf;
mod listener;
mod opening;
pub use listener::{connect_probe, set_clofork, try_clone_clofork, ProbeFail};
pub use opening::during_open;
mod rebind;
mod routes;
pub use routes::{inspect_servers, socket_for_pane, Server};

/// A missing name (or a refused connect when the accept queue fills) says
/// nothing about an existing listener. This includes Codex's other endpoints.
pub fn listener_absent(sock: &Path) -> Result<bool> {
    Ok(listener::owners(sock)?.is_empty())
}

fn no_start() -> bool {
    static SUPPORTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        // 3.2 added -N and -D. Only a known older version takes the legacy path.
        let Ok(o) = opening::output(Command::new(tmux_bin()).arg("-V")) else { return true };
        let version = String::from_utf8_lossy(&o.stdout);
        let mut parts = version.trim_start_matches("tmux ").split('.');
        let major = parts.next().and_then(|s| s.parse::<u32>().ok());
        let minor =
            parts.next().and_then(|s| s.trim_end_matches(char::is_alphabetic).parse::<u32>().ok());
        !matches!((major, minor), (Some(0..=2), _) | (Some(3), Some(0..=1)))
    })
}

/// Build a client for a verified route. Never let a reader start a server.
pub fn client_at(sock: &Path) -> Command {
    let mut c = Command::new(tmux_bin());
    if no_start() {
        c.arg("-N");
    }
    c.arg("-S").arg(sock);
    c
}

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};
use mesimon_core::reconcile::PaneSnapshot;

/// D29: the child environment is built from an allowlist, never inherited.
const ENV_ALLOWLIST: &[&str] =
    &["HOME", "USER", "LOGNAME", "SHELL", "LANG", "LC_ALL", "LC_CTYPE", "TMPDIR", "PATH"];

/// Which tmux to run.
///
/// mesimon treats tmux as a private implementation detail — its own server, its
/// own socket, its own generated conf, never the user's tmux — so it ships one
/// and prefers it over whatever happens to be on PATH. That removes the class
/// of bug where a tester's tmux version behaves differently from the author's,
/// and it means a fresh machine needs nothing installed.
///
/// Ladder: an explicit override, then a `mesimon-tmux` sitting beside our own
/// executable (how the release lays it out), then PATH.
///
/// The sibling is deliberately NOT named `tmux`. Installing under that name
/// would put it on the user's PATH and shadow their own tmux — the exact
/// trespass mesimon promises never to commit — and a bare `tmux` sibling would
/// also mean installing mesimon into, say, /opt/homebrew/bin silently
/// "bundles" whatever tmux already lives there.
pub const BUNDLED_TMUX: &str = "mesimon-tmux";

/// Bounded dialog navigation; remote clients never supply tmux key names.
pub enum DialogKey {
    Up,
    Down,
    Escape,
    /// Ticks or unticks a several-choice row (T-571).
    Space,
}

/// The keys that can refuse a permission prompt (T-2083). None can allow
/// one: Escape is the prompt's own `No`, Down only moves its cursor, and the
/// Enter is `deny_key`'s to send on a `No` row alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DenyKey {
    Escape,
    Down,
    /// Enter, with the cursor on the prompt's row of this number.
    EnterOn(usize),
}

pub fn tmux_bin() -> PathBuf {
    if let Some(p) = std::env::var_os("MESIMON_TMUX_BIN") {
        return PathBuf::from(p);
    }
    if let Ok(exe) = mesimon_core::exe::current_exe() {
        if let Some(sibling) = exe.parent().map(|d| d.join(BUNDLED_TMUX)) {
            if sibling.is_file() {
                return sibling;
            }
        }
    }
    // Resolve against OUR OWN PATH, and return the absolute result. The two
    // rungs above are already absolute; this one has to become absolute for the
    // same reason, because `TmuxBackend::set_path` runs tmux with the USER's
    // captured PATH and a bare name would then be looked up there. A user whose
    // PATH does not happen to include tmux's directory would lose the backend
    // entirely — a spawn failing with ENOENT on the one binary mesimon cannot
    // do without, caused by a PATH change that has nothing to do with tmux.
    which_on_path("tmux").unwrap_or_else(|| PathBuf::from("tmux"))
}

/// First executable named `name` on the current process's `PATH`.
pub(crate) fn which_on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|cand| std::fs::metadata(cand).is_ok_and(|m| m.is_file()))
}

/// The field separator in every `-F` format this backend reads back, and it
/// is a PRINTABLE character on purpose.
///
/// Every tmux from 3.2a through 3.5a rewrites a control character in format
/// OUTPUT as `_` (measured 2026-09-01 on Ubuntu 22.04 and 24.04, Debian 12
/// and 13); only 3.6 passes a tab through, and 3.6 was the one tmux this code
/// had ever run against. With `\t` here the parse yielded nothing on every
/// distro tmux — an empty snapshot reads every session as crashed at
/// reconcile, and an empty activity list is an interrupt probe that never
/// fires — while the panes sat there alive. `|` cannot occur in a session
/// name (sid16 is hex) or in a pid, and the one free-text field, `pane_title`,
/// is always last, where `split_once` leaves it whole.
const SEP: char = '|';

/// `#{a}|#{b}|…` — the format string for `fields`, built from the same
/// separator the parsers split on, so the two cannot drift apart.
fn fields(names: &[&str]) -> String {
    let parts: Vec<String> = names.iter().map(|n| format!("#{{{n}}}")).collect();
    parts.join(&SEP.to_string())
}

/// `list-panes -a` output into snapshots: `session|pid|dead|status|signal|server|pane`, one per
/// line. A line with fewer than three fields is not a pane row and is skipped.
fn parse_snapshot(out: &str) -> Vec<PaneSnapshot> {
    let mut v = Vec::new();
    for line in out.lines() {
        let mut f = line.split(SEP);
        let (Some(name), Some(pid), Some(dead), status) = (f.next(), f.next(), f.next(), f.next())
        else {
            continue;
        };
        v.push(PaneSnapshot {
            session_name: name.to_string(),
            pane_pid: pid.parse().unwrap_or(0),
            pane_dead: dead == "1",
            dead_status: status.and_then(|s| s.parse().ok()),
            dead_signal: f.next().filter(|s| !s.is_empty()).map(str::to_string),
            pane_key: format!("{}:{}", f.next().unwrap_or_default(), f.next().unwrap_or_default()),
        });
    }
    v
}

/// What a dead pane still held (`TmuxBackend::harvest`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeadPane {
    pub status: Option<i32>,
    /// As tmux spells it: `kill`, or the number.
    pub signal: Option<String>,
    pub rows: Vec<String>,
}

const HARVEST_MARK: &str = "mesimon-end:";

fn parse_harvest(out: &str, lines: usize) -> DeadPane {
    let mut rows: Vec<&str> = out.lines().collect();
    // The last line, whatever the pane itself printed.
    let end = rows.pop().and_then(|l| l.strip_prefix(HARVEST_MARK)).unwrap_or_default();
    let (status, signal) = end.split_once(SEP).unwrap_or_default();
    while rows.last().is_some_and(|l| l.trim().is_empty()) {
        rows.pop();
    }
    // tmux's own words, joined (`-J`) onto a last row the pane left unfinished.
    if let Some(last) = rows.last_mut().filter(|l| l.ends_with(')')) {
        if let Some(at) = last.rfind("Pane is dead (") {
            *last = &last[..at];
        }
    }
    let mut kept: Vec<String> = rows
        .into_iter()
        .rev()
        .filter(|l| !l.trim().is_empty())
        .take(lines)
        .map(str::to_string)
        .collect();
    kept.reverse();
    DeadPane {
        status: status.parse().ok(),
        signal: Some(signal).filter(|s| !s.is_empty()).map(str::to_string),
        rows: kept,
    }
}

/// `session|value` rows. The split is on the FIRST separator, so a value that
/// itself contains one (a pane title can) comes back intact.
fn pairs(out: &str) -> impl Iterator<Item = (&str, &str)> {
    out.lines().filter_map(|l| l.split_once(SEP))
}

/// What one pane is doing, from the poll-bucket fork (`pane_facts`): its
/// name, whether it is a `remain-on-exit` corpse and whether tmux has reaped
/// it, the server's pid, the foreground process's name
/// (`#{pane_current_command}` — the shell's own at a prompt, the command's
/// while one runs), whether a client has its session open, and its OSC-0
/// title.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PaneFacts {
    pub session_name: String,
    /// The pane's process — the agent's own, since `mesimon exec` execs.
    pub pane_pid: i32,
    pub pane_dead: bool,
    /// A dead pane whose exit status or signal tmux has read: its process
    /// was waited for, so `pane-died` has fired. Dead and not reaped is the
    /// pane [`nudge_reaper`] is for.
    pub reaped: bool,
    /// The server's own pid (`#{pid}`), from the same read.
    pub server_pid: i32,
    /// `#{pane_id}` (`%4`), never given to another pane of this server.
    pub pane_id: String,
    pub current_command: String,
    /// `#{session_attached}` is above zero: a person is in the pane (T-918).
    pub attached: bool,
    /// `#{session_activity}`, epoch seconds (T-945): the last input tmux
    /// took from a client of this session, its attach included. `None` is
    /// a field that did not parse, and the row stands on its other fields.
    /// Measured on 3.6a: the board's `list-panes`, `capture-pane`,
    /// `send-keys -t` and `paste-buffer -p` never move it; a client's key,
    /// paste, mouse, focus or theme report, an attach and a resume do.
    pub activity: Option<u64>,
    pub title: String,
}

impl PaneFacts {
    /// The pane's key as [`TmuxBackend::pane_key`] reads it.
    pub fn pane_key(&self) -> String {
        format!("{}:{}", self.server_pid, self.pane_id)
    }

    /// tmux saw the pane's pty close and never waited for its process.
    pub fn unreaped(&self) -> bool {
        self.pane_dead && !self.reaped
    }
}

/// `session|pid|dead|status|signal|server|pane|command|attached|activity|title`
/// rows. Ten splits, so the title — the one free-text field, last — keeps any
/// separator of its own.
fn parse_facts(out: &str) -> Vec<PaneFacts> {
    out.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.splitn(11, SEP).collect();
            let [name, pid, dead, status, signal, server, pane, cmd, attached, activity, title] =
                f[..]
            else {
                return None;
            };
            Some(PaneFacts {
                session_name: name.to_string(),
                pane_pid: pid.parse().unwrap_or(0),
                pane_dead: dead == "1",
                reaped: !status.is_empty() || !signal.is_empty(),
                server_pid: server.parse().unwrap_or(0),
                pane_id: pane.to_string(),
                current_command: cmd.trim().to_string(),
                attached: attached.trim().parse::<u32>().is_ok_and(|n| n > 0),
                activity: activity.trim().parse().ok(),
                title: title.trim().to_string(),
            })
        })
        .collect()
}

/// Make the server wait for its children (T-917). A tmux before 3.6 built
/// with libutempter — Debian's and Ubuntu's — loses a child's exit:
/// `server_destroy_pane` calls `utempter_remove_record`, whose wait for its
/// helper sets SIGCHLD to `SIG_DFL` for its length, and a pane process that
/// turns zombie inside that window has its SIGCHLD discarded. tmux never
/// waits for it, never reads its status, and never fires `pane-died`. 3.6
/// raises SIGCHLD at itself after the call (`server-fn.c`); this is the same
/// raise, sent from outside. A SIGCHLD with no child to wait for costs the
/// server one empty `waitpid` loop.
pub fn nudge_reaper(server_pid: i32) -> bool {
    // SAFETY: `kill` takes plain integers; a pid of 1 or less is never sent
    // to (0 and -1 would signal a whole group).
    server_pid > 1 && unsafe { libc::kill(server_pid, libc::SIGCHLD) } == 0
}

/// `Clone` so the daemon's pane sampler (T-857) can carry a copy onto its
/// worker thread. All copies share the bootstrap gate and live routes. A
/// `set_path` on the writer's copy after the clone reaches the next sample's.
#[derive(Clone)]
pub struct TmuxBackend {
    routes: std::sync::Arc<std::sync::RwLock<routes::Routes>>,
    refusal: std::sync::Arc<std::sync::Mutex<Option<String>>>,
    bootstrap: std::sync::Arc<std::sync::Mutex<()>>,
    sock: PathBuf,
    conf: PathBuf,
    /// The `PATH` every tmux invocation runs with, when the daemon has
    /// captured a fresher one than its own — see [`TmuxBackend::set_path`].
    path: Option<String>,
    /// Kept so the conf can be re-rendered when a rendered preference moves
    /// (see [`TmuxBackend::set_status_position`]).
    pane_died_cmd: Option<String>,
    /// Where the status line sits (T-264): the Settings preference as the
    /// daemon last heard it. Bottom until told otherwise — tmux's default,
    /// so a daemon that was never told changes nothing.
    status_top: bool,
}

/// Client evidence fixed before the empty-box read. tmux timestamps
/// have second resolution: a tie with the start second is unsafe.
#[derive(Clone, Debug)]
pub enum InputClients {
    DetachedSince(u64),
    IdleSince { since: u64, activity: Vec<Option<u64>> },
}

impl InputClients {
    fn guard(&self) -> String {
        let (since, count) = match self {
            Self::DetachedSince(t) => (t, 0),
            Self::IdleSince { since, activity } => (since, activity.len()),
        };
        let unchanged = format!("#{{==:#{{session_attached}},{count}}}");
        let away =
            format!("#{{?session_last_attached,#{{<:#{{session_last_attached}},{since}}},1}}");
        // session_activity advances with client input, even if the
        // active client then leaves. Close the gap after list-clients.
        let quiet = if count == 0 {
            away
        } else {
            format!("#{{&&:{away},#{{<:#{{session_activity}},{since}}}}}")
        };
        format!("#{{&&:{unchanged},{quiet}}}")
    }
}

/// Visible rows and the application's active text cursor. A dead pane or
/// tmux copy mode has none. Claude paints its own caret at a hidden cursor.
#[derive(Debug, Clone)]
pub struct InputScreen {
    pub lines: Vec<String>,
    pub cursor: Option<(usize, usize)>,
}

/// Outcome of tmux dispatching an agy artifact-panel key.
pub enum ReviewKey {
    Sent,
    Attached,
    InMode,
}

impl TmuxBackend {
    /// `sock` must be short enough for `sun_path` (checked); `conf_dir` holds the
    /// generated tmux.conf (state dir — long paths fine). `pane_died_cmd` (from
    /// `conf::pane_died_cmd`) lands in the conf for FRESH servers only — a
    /// running server never re-reads `-f`, so callers also issue
    /// `install_pane_died_hook` against a live one.
    pub fn new(sock: PathBuf, conf_dir: &Path, pane_died_cmd: Option<&str>) -> Result<Self> {
        if sock.as_os_str().len() > 100
            || (sock.ends_with("tmux.sock")
                && sock.with_file_name("tmux-alt.sock").as_os_str().len() > 100)
        {
            bail!("tmux socket path too long for sun_path: {}", sock.display());
        }
        std::fs::create_dir_all(conf_dir)?;
        let conf = conf_dir.join("tmux.conf");
        std::fs::write(&conf, conf::render(pane_died_cmd, false))?;
        Ok(Self {
            routes: Default::default(),
            refusal: Default::default(),
            bootstrap: Default::default(),
            sock,
            conf,
            path: None,
            pane_died_cmd: pane_died_cmd.map(str::to_string),
            status_top: false,
        })
    }

    /// Where the status line sits, as last set.
    pub fn status_top(&self) -> bool {
        self.status_top
    }

    /// Move the status line to the top or the bottom of every pane (T-264).
    ///
    /// Both roads at once, because a running server never re-reads its conf:
    /// the conf is re-rendered so the NEXT server comes up on the right side,
    /// and a live server gets the `set-option`. No server is not a failure —
    /// the conf carries the word until one starts — and the value is held
    /// either way, so the snapshot reports what was asked, not what tmux
    /// happened to be running.
    pub fn set_status_position(&mut self, top: bool) -> Result<()> {
        self.status_top = top;
        std::fs::write(&self.conf, conf::render(self.pane_died_cmd.as_deref(), top))?;
        if self.paths()?.iter().any(|p| answers(p)) {
            self.run(&["set-option", "-g", "status-position", conf::status_position(top)])?;
        }
        Ok(())
    }

    /// Point every subsequent tmux invocation at a different `PATH`.
    ///
    /// This is the ONLY way to change what a pane's `PATH` will be, and the
    /// reason is a tmux behaviour that is easy to get backwards. tmux takes a
    /// pane's `PATH` from the environment of the *client process issuing the
    /// spawn* — so that a command given by bare name can be resolved — and it
    /// does so in preference to `new-session -e PATH=…`, which lands in the
    /// session's environment table where the child never reads it. Measured
    /// 2026-09-01 against tmux 3.6a: a pane spawned with `-e PATH=/EPATH/bin`
    /// from a client holding `PATH=/CLIENTPATH/bin` came up with the client's,
    /// while `show-environment` on that session reported `/EPATH/bin`; a bare
    /// command present only on the `-e` PATH exited 127.
    ///
    /// That is also why this needs no server restart. The server's own global
    /// environment is frozen at its first launch and `update-environment ""`
    /// keeps it that way, but it is not where a pane's `PATH` comes from.
    ///
    /// `None` restores the daemon's own `PATH`.
    pub fn set_path(&mut self, path: Option<String>) {
        self.path = path.filter(|p| !p.trim().is_empty());
    }

    /// Write `PATH` into the LIVE server's global environment as well.
    ///
    /// Cosmetic for panes — [`TmuxBackend::set_path`] is what they actually
    /// follow — but not cosmetic for a person debugging: `show-environment -g`
    /// is the first thing anyone reads when asking why a pane has the wrong
    /// `PATH`, and a server answering with a two-day-old one sends them down
    /// the wrong road. It is also what the server's own `run-shell` hooks see.
    /// Best-effort: a dead server is not an error here.
    pub fn publish_path(&self) -> Result<()> {
        let Some(path) = self.path.clone() else { return Ok(()) };
        if self.paths()?.iter().any(|p| answers(p)) {
            self.run(&["set-environment", "-g", "PATH", &path])?;
        }
        Ok(())
    }

    /// (Re-)install the pane-died hook on a live server — idempotent, and how
    /// a server that outlived a daemon restart learns the new binary path.
    pub fn install_pane_died_hook(&self, cmd: &str) -> Result<()> {
        self.run(&["set-hook", "-g", "pane-died", cmd])?;
        Ok(())
    }

    /// (Re-)install the copy-pipe bindings on a live server — same reason as
    /// the hook: a running server never re-reads the conf.
    pub fn install_copy_bindings(&self) -> Result<()> {
        for (table, key, pipe) in conf::copy_pipe_bindings() {
            self.run(&[
                "bind-key",
                "-T",
                table,
                key,
                "send-keys",
                "-X",
                "copy-pipe-and-cancel",
                &pipe,
            ])?;
        }
        Ok(())
    }

    /// Apply the scroll step to servers that survived a daemon reload.
    pub fn install_scroll_bindings(&self) -> Result<()> {
        for (table, key, command) in conf::SCROLL_BINDINGS {
            self.run(&["bind-key", "-T", table, key, command])?;
        }
        Ok(())
    }

    /// The environment every tmux invocation runs with. The server inherits
    /// it on first launch — scrubbed (D29, spike T-2): the allowlist is a
    /// floor rather than the whole story, because the daemon hands the
    /// user's captured shell environment to each pane through `mesimon exec`,
    /// and only PATH has to be here, since only PATH is read off the client
    /// (see `set_path`). One list, because on macOS the server is started by
    /// `posix_spawn` (`start_server`) and everywhere else by `Command`, and
    /// the two must not disagree.
    fn env_pairs(&self) -> Vec<(OsString, OsString)> {
        let mut env: Vec<(OsString, OsString)> = Vec::new();
        let mut set = |k: &str, v: OsString| {
            env.retain(|(name, _)| name != k);
            env.push((OsString::from(k), v));
        };
        for k in ENV_ALLOWLIST {
            if let Some(v) = std::env::var_os(k) {
                set(k, v);
            }
        }
        // Unit tests own this socket directory. Do not read personal shell
        // startup files; integration tests get the same isolation from their
        // daemon subprocess environment. Production behavior is unchanged.
        #[cfg(test)]
        {
            set("HOME", self.sock.parent().expect("test socket directory").into());
            set("SHELL", "/bin/sh".into());
        }
        if let Some(path) = &self.path {
            set("PATH", path.into());
        }
        set("TERM", "xterm-256color".into());
        env
    }

    fn tmux_at(&self, sock: &Path) -> Command {
        let mut c = client_at(sock);
        c.arg("-f").arg(&self.conf);
        c.env_clear();
        c.envs(self.env_pairs());
        c
    }

    pub fn resolve(&self) -> Result<bool> {
        let _guard = opening::lock(&self.bootstrap)?;
        self.resolve_locked()
    }

    /// The daemon drains worker diagnostics into its journal on the writer.
    pub fn take_refusal(&self) -> Option<String> {
        self.refusal.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    fn resolve_locked(&self) -> Result<bool> {
        self.recover().inspect_err(|e| {
            let message = format!("private server recovery refused: {e:#}");
            *self.refusal.lock().unwrap_or_else(|e| e.into_inner()) = Some(message);
        })
    }

    fn private_runtime(&self) -> Result<()> {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt};
        let dir = self.sock.parent().context("missing runtime directory")?;
        for path in [dir.parent().context("missing runtime root")?, dir] {
            if !path.try_exists()? {
                std::fs::DirBuilder::new().mode(0o700).create(path)?;
            }
            let meta = path.symlink_metadata()?;
            anyhow::ensure!(
                meta.is_dir()
                    && meta.uid() == unsafe { libc::getuid() }
                    && meta.mode() & 0o777 == 0o700,
                "unsafe runtime directory"
            );
        }
        Ok(())
    }

    fn rebind(&self, pid: i32) -> Result<()> {
        rebind::check(pid, &self.sock, &self.conf, true)?;
        let deadline = opening::deadline(SERVER_START_WAIT);
        while std::time::Instant::now() < deadline {
            if self.server_alive() {
                anyhow::ensure!(
                    server_pid(&self.sock) == Some(pid as u32),
                    "server changed during recovery"
                );
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        anyhow::bail!("server recovery timed out")
    }

    /// Called under bootstrap through the first new-session. A failed probe
    /// is not permission to start, even if connect() refused.
    fn ensure_server(&self) -> Result<bool> {
        if self.resolve_locked()? {
            return Ok(false);
        }
        anyhow::ensure!(self.endpoint_absent(), "private server unavailable, refusing replacement");
        if no_start() {
            self.start_server()?;
        }
        Ok(true)
    }

    /// macOS attributes a process's access to Documents, Desktop and
    /// Downloads to its *responsible process* — the app that launched the
    /// tree, inherited at fork. A server tmux forks for itself inherits the
    /// daemon's, which is the terminal app that opened the board, and once
    /// that app quits every pane under the server points at a dead pid. The
    /// kernel keeps a cached allow for a while (measured: a week), then every
    /// `git` and `claude` in a pane reads `Operation not permitted` on the
    /// checkout, agents die at launch, and nothing in the panes says why.
    ///
    /// `posix_spawn` with `responsibility_spawnattrs_setdisclaim` makes the
    /// spawned process responsible for itself, and `tmux -D` runs the server
    /// in that very process instead of forking one and exiting. Every pane
    /// and `run-shell` under it is then attributed to the server, alive as
    /// long as the panes are, and TCC's identity for the prompt and the
    /// stored grant is the tmux binary: macOS asks once, "`mesimon-tmux`
    /// would like to access files in your Documents folder", and keeps the
    /// answer by path and code hash (an ad-hoc signed binary asks again when
    /// its bytes change; a platform binary such as `/bin/ls` is refused with
    /// no prompt at all — measured 2026-10-07, STALE-MAP T-690).
    ///
    /// `-D` also turns `exit-empty` off, so this server stays up with no
    /// session where the forked one exited with its last; `kill_server`
    /// ends it, and a daemon that stops leaves it running as before.
    fn start_server(&self) -> Result<()> {
        opening::check()?;
        #[cfg(target_os = "macos")]
        let argv: Vec<OsString> = vec![
            tmux_bin().into_os_string(),
            "-S".into(),
            self.sock.clone().into_os_string(),
            "-f".into(),
            self.conf.clone().into_os_string(),
            "-D".into(),
        ];
        #[cfg(target_os = "macos")]
        let pid = disclaim::spawn(&argv, &self.env_pairs()).context("posix_spawn of tmux")?;
        #[cfg(not(target_os = "macos"))]
        let pid = {
            use std::os::unix::process::CommandExt;
            use std::process::Stdio;
            let mut c = Command::new(tmux_bin());
            c.arg("-S")
                .arg(&self.sock)
                .arg("-f")
                .arg(&self.conf)
                .arg("-D")
                .env_clear()
                .envs(self.env_pairs())
                .current_dir("/")
                .stdin(Stdio::null())
                .stdout(Stdio::null());
            // SAFETY: setsid is async-signal-safe.
            unsafe {
                c.pre_exec(|| {
                    if libc::setsid() == -1 {
                        Err(std::io::Error::last_os_error())
                    } else {
                        Ok(())
                    }
                });
            }
            c.spawn()?.id() as i32
        };
        // Reap: the server is a child now, where the forked one was launchd's.
        std::thread::spawn(move || unsafe {
            let mut status = 0;
            libc::waitpid(pid, &mut status, 0);
        });
        let deadline = opening::deadline(SERVER_START_WAIT);
        while std::time::Instant::now() < deadline {
            if self.server_alive() {
                return self.remember_start(pid);
            }
            // Reaped already: a tmux that refused `-D` or the socket.
            if unsafe { libc::kill(pid, 0) } != 0 {
                bail!("tmux (pid {pid}) exited before answering on the socket");
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        bail!("no server on {} after {:?}", self.sock.display(), SERVER_START_WAIT)
    }

    fn run(&self, args: &[&str]) -> Result<String> {
        // Route only command targets. Never interpret a string in user input,
        // a new-session command line or an if-shell body as an option.
        let target = match args.first().copied() {
            Some("new-session") => args.get(6).copied(),
            Some("detach-client") => args.get(2).copied(),
            Some(
                "display-message" | "send-keys" | "kill-session" | "if-shell" | "capture-pane"
                | "list-clients" | "paste-buffer",
            ) => args.windows(2).find(|w| w[0] == "-t").map(|w| w[1]),
            _ => None,
        };
        if let Some(target) = target {
            let path = self.target_path(target)?;
            let pane = target.split_once(":%").map(|(pid, _)| &target[pid.len() + 1..]);
            let mut args = args.to_vec();
            if let Some(pane) = pane {
                // Capture and paste queues may repeat the same physical target.
                for i in 1..args.len() {
                    if args[i - 1] == "-t" && args[i] == target {
                        args[i] = pane;
                    }
                }
            }
            return self.run_at(&path, &args);
        }
        let mut out = String::new();
        for path in self.paths()? {
            out.push_str(&self.run_at(&path, args)?);
        }
        Ok(out)
    }

    fn run_at(&self, path: &Path, args: &[&str]) -> Result<String> {
        let out = opening::output(self.tmux_at(path).args(args)).context("spawning tmux")?;
        if !out.status.success() {
            bail!(
                "tmux {:?} failed: {}",
                args.first().unwrap_or(&""),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// Whether a server answers on the socket. `list-sessions`, not
    /// `has-session`: the latter wants a current session and fails on a
    /// server with none, which a `-D` server is between its sessions
    /// (`exit-empty` off) — and read as dead, it was started twice (T-690).
    pub fn server_alive(&self) -> bool {
        answers(&self.sock)
    }

    /// Spawn a session: tmux session name = sid16, running `argv` in `cwd`.
    ///
    /// No `-e`, deliberately. A pane's environment is the launcher's job
    /// (`mesimon exec --env`): values on a `new-session` command line are
    /// readable by every user on the machine for as long as the spawn runs,
    /// and this argv is exactly where the user's exported secrets used to be.
    ///
    /// Returns the new pane's key (`conf::PANE_KEY`, via `-P -F`): the
    /// identity a death frame is matched against, because a wake reuses the
    /// session NAME (T-245).
    pub fn spawn(&self, sid16: &str, cwd: &Path, argv: &[String]) -> Result<String> {
        self.spawn_named(sid16, cwd, argv, None)
    }

    fn spawn_named(
        &self,
        sid16: &str,
        cwd: &Path,
        argv: &[String],
        guard: Option<(&str, &str)>,
    ) -> Result<String> {
        let _owner = opening::lock(&self.bootstrap)?;
        let fresh = self.ensure_server()?;
        // Clear only an exact, dead, unattached single pane. tmux tests
        // and removes it in one turn. A live session makes new-session
        // fail on that same route. Never list panes on the wake writer.
        if !fresh
            && sid16.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !sid16.is_empty()
        {
            let alone = "#{&&:#{==:#{session_windows},1},#{==:#{window_panes},1}}";
            let dead = "#{&&:#{pane_dead},#{==:#{session_attached},0}}";
            let _ = self.run(&[
                "if-shell",
                "-F",
                "-t",
                &format!("={sid16}:"),
                &format!("#{{&&:{alone},{dead}}}"),
                &format!("kill-session -t ={sid16}"),
            ]);
        }
        let mut args: Vec<String> = vec![
            "new-session".into(),
            "-d".into(),
            "-P".into(),
            "-F".into(),
            conf::PANE_KEY.into(),
            "-s".into(),
            sid16.into(),
            "-c".into(),
            cwd.display().to_string(),
        ];
        args.extend(argv.iter().cloned());
        if let Some((token, public)) = guard {
            let t = format!("={sid16}:");
            args.extend(
                [
                    ";",
                    "select-pane",
                    "-d",
                    "-t",
                    &t,
                    ";",
                    "set-option",
                    "-t",
                    &t,
                    "@mesimon_launch",
                    token,
                    ";",
                    "set-option",
                    "-F",
                    "-t",
                    &t,
                    "@mesimon_birth",
                    conf::PANE_KEY,
                    ";",
                    "set-hook",
                    "-t",
                    &t,
                    "client-attached",
                ]
                .map(str::to_owned),
            );
            // Explicit target: the hook runs on the global queue, where a bare
            // `detach-client` picks the newest-active client of any session (T-1561).
            args.push(format!("detach-client -s ={sid16}"));
            // A process can exit before the registry opens. Its ordinary
            // pane-died hook still names the durable session and exact pane.
            if let Some(hook) = &self.pane_died_cmd {
                args.extend([";", "set-hook", "-t", &t, "pane-died"].map(str::to_owned));
                args.push(hook.replace("#{session_name}", public));
            }
        }
        let argrefs: Vec<&str> = args.iter().map(String::as_str).collect();
        let pane = self.run(&argrefs);
        if fresh && !cfg!(target_os = "macos") && no_start() {
            // Preserve the Linux server's exit with its last session.
            let _ = self.run(&["set-option", "-s", "exit-empty", "on"]);
        }
        Ok(pane?.trim().to_string())
    }

    /// The key (`conf::PANE_KEY`) of a session's pane — for a pane that
    /// already exists, where `spawn`'s return is not on hand.
    pub fn pane_key(&self, sid16: &str) -> Result<String> {
        Ok(self.run(&["display-message", "-p", "-t", sid16, conf::PANE_KEY])?.trim().to_string())
    }

    /// Type literal text into a session's pane WITHOUT pressing Enter — a
    /// prefill for the agent's input box. `-l` disables key-name lookup so
    /// the text lands verbatim; `--` guards text starting with `-`. Keys
    /// sent before the agent's TUI is ready sit in the pty buffer, so no
    /// readiness wait is needed.
    pub fn send_text(&self, sid16: &str, text: &str) -> Result<()> {
        self.run(&["send-keys", "-t", sid16, "-l", "--", text])?;
        Ok(())
    }

    /// Press Enter in a session's pane, and nothing else — the second half of
    /// a `send_text` prefill the user asked to have submitted. It is a
    /// SEPARATE tmux call issued at a SEPARATE time for the same reason
    /// `paste_text` splits its Enter out: a CR arriving in the same byte burst
    /// as the text is absorbed as pasted content and never submits (T-5's
    /// negative test, reconfirmed 2026-08-31 against a fresh Claude pane).
    /// The caller owns the timing — see `Daemon::arm_owed` and `settle_owed`.
    pub fn send_enter(&self, sid16: &str) -> Result<()> {
        Self::check_enter()?;
        self.run(&["send-keys", "-t", sid16, "Enter"])?;
        Ok(())
    }

    fn check_enter() -> Result<()> {
        // A test seam (T-938): while the file it names exists, the Enter
        // fails after whatever went before it, as a pane gone between a
        // paste and its Enter does.
        if std::env::var_os("MESIMON_TEST_FAIL_ENTER")
            .is_some_and(|f| std::path::Path::new(&f).exists())
        {
            bail!("send-keys Enter failed (MESIMON_TEST_FAIL_ENTER)");
        }
        Ok(())
    }

    /// Claude Code's send-now (`mesimon_core::road::SEND_NOW_KEYS`, T-601)
    /// into a session's pane: the words in its composer go to the model at
    /// once, a running tool call moved to the background. A SEPARATE call
    /// after the words went in, as `send_enter` is.
    pub fn send_now(&self, sid16: &str) -> Result<()> {
        let [first, second] = mesimon_core::road::SEND_NOW_KEYS;
        self.run(&["send-keys", "-t", sid16, first, second])?;
        Ok(())
    }

    /// One Ctrl+C into a session's pane: Claude Code clears a composer that
    /// holds text on it (T-570). The caller sends exactly one, and only into
    /// a composer it has seen holding text — a second press, or one into an
    /// empty box followed by another, exits Claude.
    pub fn clear_input(&self, sid16: &str) -> Result<()> {
        self.run(&["send-keys", "-t", sid16, "C-c"])?;
        Ok(())
    }

    /// One named key into a session's pane (T-1208), a phone's key bar.
    /// `key` is tmux's own key name, from the caller's closed list
    /// (`mesimon_core::mesophon::PaneKey::tmux`), never a phone's spelling.
    pub fn press_key(&self, sid16: &str, key: &str) -> Result<()> {
        self.run(&["send-keys", "-t", sid16, key])?;
        Ok(())
    }

    /// Check the target at dispatch too: a client can attach or enter a mode
    /// after the daemon captures the selected row.
    pub fn press_review_key(&self, sid: &str, key: &str) -> Result<ReviewKey> {
        if sid.len() != 16
            || !sid.bytes().all(|b| b.is_ascii_hexdigit())
            || !matches!(key, "C-r" | "y" | "n" | "0")
        {
            bail!("invalid artifact key target");
        }
        let sent = self.run(&[
            "if-shell",
            "-F",
            "-t",
            &format!("{sid}:"),
            "#{||:#{session_attached},#{pane_in_mode}}",
            &format!("display-message -p -t {sid}: '#{{?pane_in_mode,mode,attached}}'"),
            &format!("send-keys -t {sid}: {key}"),
        ])?;
        match sent.trim() {
            "" => Ok(ReviewKey::Sent),
            "mode" => Ok(ReviewKey::InMode),
            "attached" => Ok(ReviewKey::Attached),
            _ => bail!("unknown tmux review key result"),
        }
    }

    /// One key of a refusal into a permission prompt (T-2083), judged by the
    /// tmux server as it sends it, not by an earlier read: this same pane
    /// selected, nobody attached, out of copy mode and still showing a
    /// numbered `No, …` row; for the Enter, the cursor on that very row and
    /// on no `Yes` one. `false` when any of it no longer held and no key
    /// went.
    pub fn deny_key(&self, sid: &str, key: &str, deny: DenyKey) -> Result<bool> {
        let (pid, pane) = key.split_once(':').context("missing pane key")?;
        anyhow::ensure!(
            sid.len() == 16
                && sid.bytes().all(|b| b.is_ascii_hexdigit())
                && pid.parse::<u32>().is_ok()
                && pane
                    .strip_prefix('%')
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())),
            "invalid permission target"
        );
        let both = |a: &str, b: &str| format!("#{{&&:{a},{b}}}");
        let original = format!("#{{==:{},{key}}}", conf::PANE_KEY);
        let free = "#{&&:#{==:#{session_attached},0},#{==:#{pane_in_mode},0}}";
        // `.` for the comma, which would end the format's argument.
        let (name, shown) = match deny {
            DenyKey::Escape => ("Escape", "#{C/r:[0-9]+\\. No. }".to_string()),
            DenyKey::Down => ("Down", "#{C/r:[0-9]+\\. No. }".to_string()),
            DenyKey::EnterOn(row) => {
                let no = format!("#{{C/r:^[[:space:]]*> {row}\\. No. }}");
                let yes = "#{==:#{C/r:^[[:space:]]*> [0-9]+\\. Yes},0}";
                ("Enter", both(&no, yes))
            }
        };
        let guard = both(&original, &both(free, &shown));
        let result = self.run(&[
            "if-shell",
            "-F",
            "-t",
            &format!("={sid}:"),
            &guard,
            &format!("send-keys -t {pane} {name}"),
            "display-message -p held",
        ])?;
        Ok(result.trim().is_empty())
    }

    /// The survey worker has just read this physical pane. At the key edge
    /// the session must still select it, unattached, out of mode, and still
    /// showing the skip choices. A new active split is a different target.
    pub fn skip_agy_survey(&self, sid: &str, key: &str) -> Result<bool> {
        let (pid, pane) = key.split_once(':').context("missing pane key")?;
        anyhow::ensure!(
            sid.len() == 16
                && sid.bytes().all(|b| b.is_ascii_hexdigit())
                && pid.parse::<u32>().is_ok()
                && pane
                    .strip_prefix('%')
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())),
            "invalid survey target"
        );
        let original = format!("#{{==:{},{key}}}", conf::PANE_KEY);
        let free = "#{&&:#{==:#{session_attached},0},#{==:#{pane_in_mode},0}}";
        let choices = "#{C/r:^[[:space:]]*\\[1\\] Good[[:space:]]+\\[2\\] Fine[[:space:]]+\\[3\\] Bad[[:space:]]+\\[0\\] Skip[[:space:]]*$}";
        let guard = format!("#{{&&:{original},#{{&&:{free},{choices}}}}}");
        let result = self.run(&[
            "if-shell",
            "-F",
            "-t",
            &format!("={sid}:"),
            &guard,
            &format!("send-keys -t {pane} 0"),
            "display-message -p held",
        ])?;
        Ok(result.trim().is_empty())
    }

    pub fn dialog_key(&self, sid16: &str, key: DialogKey) -> Result<()> {
        let key = match key {
            DialogKey::Up => "Up",
            DialogKey::Down => "Down",
            DialogKey::Escape => "Escape",
            DialogKey::Space => "Space",
        };
        self.run(&["send-keys", "-t", sid16, key])?;
        Ok(())
    }

    /// Check the original pane and absence of clients in the same tmux
    /// command queue as each write. Only internal command builders call this.
    fn guarded_input(
        &self,
        sid: &str,
        key: &str,
        clients: &InputClients,
        build: impl FnOnce(&str) -> String,
    ) -> Result<()> {
        let (pid, pane) = key.split_once(':').ok_or_else(|| anyhow::anyhow!("unknown pane"))?;
        anyhow::ensure!(
            pid.parse::<u32>().is_ok()
                && pane.strip_prefix('%').is_some_and(|n| n.parse::<u32>().is_ok())
                && sid.len() == 16
                && sid.bytes().all(|b| b.is_ascii_hexdigit()),
            "unknown pane"
        );
        let original = format!("#{{==:{},{key}}}", conf::PANE_KEY);
        let session = format!("#{{==:#{{session_name}},{sid}}}");
        if let InputClients::IdleSince { activity, .. } = clients {
            anyhow::ensure!(
                self.client_activities(&format!("={sid}"))? == *activity,
                "client activity changed"
            );
        }
        let permitted = clients.guard();
        let free = format!("#{{&&:{permitted},#{{==:#{{pane_in_mode}},0}}}}");
        let guard = format!("#{{&&:{original},#{{&&:{session},{free}}}}}");
        let result = self.run(&[
            "if-shell",
            "-F",
            "-t",
            key,
            &guard,
            &build(pane),
            "display-message -p unavailable",
        ])?;
        anyhow::ensure!(result.trim().is_empty(), "original pane is attached or unavailable");
        Ok(())
    }

    pub fn paste_to_pane(
        &self,
        sid: &str,
        key: &str,
        text: &str,
        shell: bool,
        permit: impl FnOnce() -> Result<InputClients>,
    ) -> Result<()> {
        let buf = self.load_paste_buffer(key, text)?;
        let result = permit().and_then(|clients| {
            self.guarded_input(sid, key, &clients, |pane| {
                let prefix =
                    if shell { format!("send-keys -t {pane} -l -- ! ; ") } else { String::new() };
                format!("{prefix}paste-buffer -p -d -b {buf} -t {pane}")
            })
        });
        if result.is_err() {
            self.drop_paste_buffer(&buf);
        }
        result
    }

    pub fn type_plan(&self, sid: &str, key: &str, clients: &InputClients) -> Result<()> {
        self.guarded_input(sid, key, clients, |pane| format!("send-keys -t {pane} -l -- /plan"))
    }

    pub fn submit_to_pane(
        &self,
        sid: &str,
        key: &str,
        clients: &InputClients,
        now: Option<mesimon_core::board::SessionKind>,
    ) -> Result<()> {
        let keys = match now {
            Some(mesimon_core::board::SessionKind::Agy) => {
                mesimon_core::road::AGY_SEND_NOW_KEY.to_string()
            }
            Some(_) => mesimon_core::road::SEND_NOW_KEYS.join(" "),
            None => {
                Self::check_enter()?;
                "Enter".to_owned()
            }
        };
        self.guarded_input(sid, key, clients, |pane| format!("send-keys -t {pane} {keys}"))
    }

    /// Bracketed input without submission. The provider owns readiness and
    /// the delay before Enter; native Codex paste detection needs that gap.
    pub fn paste_input(&self, sid16: &str, text: &str) -> Result<()> {
        self.paste_after_literal(sid16, "", text)
    }

    /// Type a literal prefix and paste its body in one tmux command queue.
    /// The buffer is loaded before either reaches the pane.
    pub fn paste_after_literal(&self, sid16: &str, prefix: &str, text: &str) -> Result<()> {
        if text.is_empty() && !prefix.is_empty() {
            return self.send_text(sid16, prefix);
        }
        let buffer = self.load_paste_buffer(sid16, text)?;
        self.paste_loaded(sid16, prefix, &buffer)
    }

    pub fn drop_paste_buffer(&self, buffer: &str) {
        let _ = self.run(&["delete-buffer", "-b", buffer]);
    }

    /// `paste_after_literal` for words loaded already: no Enter.
    pub fn paste_loaded(&self, sid16: &str, prefix: &str, buffer: &str) -> Result<()> {
        let mut keys = Vec::new();
        if !prefix.is_empty() {
            keys.extend(["send-keys", "-t", sid16, "-l", "--", prefix, ";"]);
        }
        keys.extend(["paste-buffer", "-p", "-b", buffer, "-d", "-t", sid16]);
        self.run(&keys).map(|_| ()).inspect_err(|_| self.drop_paste_buffer(buffer))
    }

    /// Words loaded for a paste to come: no key reaches any pane.
    pub fn load_paste_buffer(&self, target: &str, text: &str) -> Result<String> {
        // Each load/paste pair owns its buffer. Steers can now paste on a
        // worker while another seat receives words from the board.
        static NEXT_BUFFER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = NEXT_BUFFER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let buffer = format!("msmn-paste-{}-{seq}", std::process::id());
        use std::io::Write as _;
        use std::process::Stdio;
        let mut child = self
            .tmux_at(&self.target_path(target)?)
            .args(["load-buffer", "-b", &buffer, "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .context("spawn tmux load-buffer")?;
        child
            .stdin
            .take()
            .context("load-buffer stdin")?
            .write_all(text.as_bytes())
            .context("write paste buffer")?;
        let st = child.wait().context("wait load-buffer")?;
        if !st.success() {
            bail!("tmux load-buffer failed");
        }
        Ok(buffer)
    }

    /// Discovery snapshot for `reconcile()` after a daemon restart.
    pub fn snapshot(&self) -> Result<Vec<PaneSnapshot>> {
        Ok(self.panes()?.unwrap_or_default())
    }

    /// `snapshot`, keeping the difference between a server that answered
    /// with no pane and no server at all: `None` is the latter. A caller
    /// that reads an empty list as "the pane is gone" needs the first and
    /// must not take the second for it — and a `-D` server lives on between
    /// its sessions (T-690), so an empty answer is now an everyday one.
    pub fn panes(&self) -> Result<Option<Vec<PaneSnapshot>>> {
        if !self.resolve()? {
            return Ok(None);
        }
        let out = self.list_panes(&[
            "session_name",
            "pane_pid",
            "pane_dead",
            "pane_dead_status",
            "pane_dead_signal",
            "pid",
            "pane_id",
        ])?;
        Ok(Some(parse_snapshot(&out)))
    }

    /// True only after an exhaustive listener search. A moved socket may
    /// still answer under this name, so check the directory entry as well.
    pub fn endpoint_absent(&self) -> bool {
        match self.sock.symlink_metadata() {
            Ok(meta) => {
                use std::os::unix::fs::{FileTypeExt, MetadataExt};
                if !meta.file_type().is_socket()
                    || meta.nlink() != 1
                    || meta.uid() != unsafe { libc::getuid() }
                {
                    return false;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(_) => return false,
        }
        listener_absent(&self.sock).unwrap_or_else(|e| {
            eprintln!("mesimon: cannot verify private server absence: {e:#}");
            false
        }) && !listening(&self.sock)
    }

    pub fn guard_alive(&self) -> Option<bool> {
        self.resolve().ok()
    }

    /// Live pane directories, including terminals without session records.
    /// A failed read is not evidence that a worktree is unused.
    pub fn live_directories(&self) -> Result<Vec<PathBuf>> {
        let out = self.list_or_absent(&["pane_dead", "pane_current_path"])?;
        out.lines()
            .map(|line| {
                let (dead, path) = line.split_once(SEP).context("unreadable pane directory")?;
                match dead {
                    "1" => Ok(None),
                    "0" if !path.is_empty() => Ok(Some(PathBuf::from(path))),
                    _ => bail!("unreadable pane directory"),
                }
            })
            .filter_map(|r| r.transpose())
            .collect()
    }

    /// `list-panes -a -F <names>` over every session, and nothing — not an
    /// error — on a server with none. A `-D` server lives on between its
    /// sessions (T-690) and answers `list-panes -a` there with `no current
    /// target`, which read as a failure told the Codex cleanup it could not
    /// verify a pane was gone. `list-sessions` tells that server from a dead
    /// one: it answers with nothing on the first and not at all on the second.
    fn list_panes(&self, names: &[&str]) -> Result<String> {
        let mut all = String::new();
        for path in self.paths()? {
            all.push_str(&self.list_panes_at(&path, names)?);
        }
        Ok(all)
    }

    fn list_panes_at(&self, path: &Path, names: &[&str]) -> Result<String> {
        match self.run_at(path, &["list-panes", "-a", "-F", &fields(names)]) {
            Ok(out) => Ok(out),
            Err(e) => match opening::output(self.tmux_at(path).args(["list-sessions"])) {
                Ok(o) if o.status.success() && o.stdout.is_empty() => Ok(String::new()),
                _ => Err(e),
            },
        }
    }

    /// `list_panes`, and nothing where no server stands behind the socket. A
    /// listing that failed over a server that still answers there, a fork
    /// refused included, is an error and never "no panes" (T-2030): read as
    /// absence it took a live terminal off its row and let its ticket go.
    /// The liveness costs a fork only on a failure (T-838).
    fn list_or_absent(&self, names: &[&str]) -> Result<String> {
        match self.list_panes(names) {
            Err(e) if self.server_alive() || !self.endpoint_absent() => {
                Err(e.context("tmux did not list its panes"))
            }
            Err(_) => Ok(String::new()),
            listed => listed,
        }
    }

    /// Per-pane last-output time, epoch seconds (`#{window_activity}`; tmux
    /// tracks it server-side, attached or not). The working/idle
    /// discriminator for the Esc-interrupt probe (spike S-E): a turn in
    /// flight repaints continuously, an idle prompt emits only sparse
    /// statusline bursts.
    pub fn activity(&self) -> Result<Vec<(String, u64)>> {
        let out = self.list_or_absent(&["session_name", "window_activity"])?;
        Ok(pairs(&out).filter_map(|(name, t)| Some((name.to_string(), t.parse().ok()?))).collect())
    }

    const FACT_FIELDS: &'static [&'static str] = &[
        "session_name",
        "pane_pid",
        "pane_dead",
        "pane_dead_status",
        "pane_dead_signal",
        "pid",
        "pane_id",
        "pane_current_command",
        "session_attached",
        "session_activity",
        "pane_title",
    ];

    /// Resolve before opening one named session. Only a complete inventory
    /// may return an empty answer. A verified neighbour can prove presence
    /// even when another listener has lost its name and cannot be repaired.
    pub fn panes_for_open(&self, name: &str) -> Result<Vec<PaneFacts>> {
        let _guard = opening::lock(&self.bootstrap)?;
        let mut panes = match self.resolve_locked() {
            Ok(false) => return Ok(Vec::new()),
            Ok(true) => self
                .pane_facts()
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::WouldBlock, e))?,
            Err(error) => {
                let Ok(path) = self.target_path(name) else { return Err(error) };
                let out =
                    self.run_at(&path, &["list-panes", "-a", "-F", &fields(Self::FACT_FIELDS)])?;
                let panes = parse_facts(&out);
                if !panes.iter().any(|p| p.session_name == name) {
                    return Err(error);
                }
                panes
            }
        };
        panes.retain(|p| p.session_name == name);
        // A stale copy may still be attached or awaiting cleanup. Keep
        // all panes on a live server so a split window still fails closed.
        if let Some(live) = panes.iter().find(|p| !p.pane_dead) {
            let pid = live.server_pid;
            panes.retain(|p| !p.pane_dead || p.server_pid == pid);
        }
        Ok(panes)
    }

    /// Every pane's liveness, foreground command, attached count, session
    /// activity and OSC-0 title in one fork (the title: tmux reports the hostname when the app never set one —
    /// callers filter, same rule as `pane_title`). The title is the last
    /// field because it is the one that may contain the separator.
    pub fn pane_facts(&self) -> Result<Vec<PaneFacts>> {
        let out = self.list_or_absent(Self::FACT_FIELDS)?;
        Ok(parse_facts(&out))
    }

    /// Kill ladder rung 1: SIGTERM the pane's process group; caller escalates to
    /// `kill_pane` after grace (D23 — never SIGKILL mid-turn from here).
    pub fn signal_session(&self, sid16: &str) -> Result<()> {
        self.signal_checked(sid16, None)
    }

    /// Signal only a verified live pane. Never use the PID left behind by
    /// remain-on-exit: it may already belong to another process group.
    pub fn signal_checked(&self, name: &str, expected: Option<&str>) -> Result<()> {
        let out = self.run(&[
            "display-message",
            "-p",
            "-t",
            &format!("={name}:"),
            "#{session_name}|#{pid}:#{pane_id}|#{pane_dead}|#{pane_pid}",
        ])?;
        let parts: Vec<_> = out.trim().split(SEP).collect();
        let [actual, key, dead, pid] = parts[..] else { bail!("cannot identify session pane") };
        anyhow::ensure!(
            actual == name && expected.is_none_or(|k| k == key),
            "session pane changed"
        );
        anyhow::ensure!(dead != "1", "session pane already exited");
        let pid: i32 = pid.parse().context("pane_pid parse")?;
        anyhow::ensure!(dead == "0" && pid > 1, "unknown pane process");
        // Negative pid = process group (tmux setsid's the pane command).
        if unsafe { libc::kill(-pid, libc::SIGTERM) } != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(())
    }

    pub fn kill_session(&self, sid16: &str) -> Result<()> {
        self.run(&["kill-session", "-t", sid16])?;
        Ok(())
    }

    /// `kill_session` for a dead pane, reading first what it still holds
    /// (T-1975): how its process ended and its last `lines` rows. One tmux
    /// call, so it costs the caller what the kill alone did. tmux writes its
    /// own `Pane is dead` on the last row and scrolls one into the history
    /// to do it: that row is read back and tmux's is dropped.
    pub fn harvest(&self, sid16: &str, lines: usize) -> Result<DeadPane> {
        let format = format!("{HARVEST_MARK}{}", fields(&["pane_dead_status", "pane_dead_signal"]));
        let out = self.run(&[
            "capture-pane",
            "-p",
            "-J",
            "-S",
            "-1",
            "-t",
            sid16,
            ";",
            "display-message",
            "-p",
            "-t",
            sid16,
            &format,
            ";",
            "kill-session",
            "-t",
            sid16,
        ])?;
        Ok(parse_harvest(&out, lines))
    }

    /// End the session `name` only while it is what the caller read: this
    /// server's pane `key`, alone in it, with nobody attached. tmux judges
    /// all of it in the turn that kills. False when any of it changed.
    pub fn kill_session_if(&self, name: &str, key: &str) -> Result<bool> {
        self.guarded_kill(name, key, false)
    }

    /// Startup only. Keep the snapshot for exit status even if both copies
    /// are dead. A refusal (e.g. still attached) cannot block other names.
    pub fn reap_dead_duplicates(&self, panes: &[PaneSnapshot]) {
        for p in panes.iter().filter(|p| p.pane_dead) {
            if panes.iter().any(|q| p.other_server_copy(q)) {
                let _ = self.guarded_kill(&p.session_name, &p.pane_key, true);
            }
        }
    }

    fn guarded_kill(&self, name: &str, key: &str, dead_only: bool) -> Result<bool> {
        let (pid, pane) = key.split_once(':').context("unknown pane")?;
        anyhow::ensure!(
            pid.parse::<u32>().is_ok()
                && pane.strip_prefix('%').is_some_and(|n| n.parse::<u32>().is_ok())
                && !name.is_empty()
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
            "unknown pane"
        );
        let same =
            format!("#{{&&:#{{==:{},{key}}},#{{==:#{{session_name}},{name}}}}}", conf::PANE_KEY);
        let alone = "#{&&:#{==:#{session_windows},1},#{==:#{window_panes},1}}";
        let free = if dead_only {
            "#{&&:#{pane_dead},#{==:#{session_attached},0}}"
        } else {
            "#{==:#{session_attached},0}"
        };
        let named = format!("={name}:");
        let result = self.run(&[
            "if-shell",
            "-F",
            "-t",
            if dead_only { key } else { &named },
            &format!("#{{&&:{same},#{{&&:{alone},{free}}}}}"),
            &format!("kill-session -t {pane}"),
            "display-message -p unavailable",
        ])?;
        Ok(result.trim().is_empty())
    }

    /// Replace the focused status line's left text (the breadcrumb). Issued
    /// as a live command — a running server never re-reads its conf, and a
    /// server predating the 120-length conf still holds the old cap, so the
    /// length rides along.
    ///
    /// The ways back are bound before the text that names them (T-2162): a
    /// server that outlived its daemon never shows a button that does nothing.
    pub fn set_status_left(&self, text: &str) -> Result<()> {
        for bind in conf::BACK_BINDINGS {
            self.run(bind)?;
        }
        self.run(&["set-option", "-g", "status-style", conf::STATUS_STYLE])?;
        self.run(&["set-option", "-g", "status-left-length", "120"])?;
        self.run(&["set-option", "-g", "status-left", text])?;
        // The old hint lived on the right; the button says it now.
        self.run(&["set-option", "-g", "status-right", ""])?;
        // And the side (T-264): a server that outlived the daemon holding the
        // preference converges on what this daemon holds, on the first focus.
        self.run(&["set-option", "-g", "status-position", conf::status_position(self.status_top)])?;
        // And predate `extended-keys on` with its Shift+Enter bind (T-488):
        // converge, or a live server keeps typing iTerm2's XTVERSION reply
        // into nvim until it is restarted.
        self.run(&["set-option", "-g", "extended-keys", "on"])?;
        // Terminal.app sends Shift+Enter as ESC CR (tmux's M-Enter).
        for key in ["S-Enter", "M-Enter"] {
            let mut bind = vec!["bind-key", "-T", "root", key, "send-keys", "-H"];
            bind.extend(conf::SHIFT_ENTER_HEX.split(' '));
            self.run(&bind)?;
        }
        Ok(())
    }

    /// The pane's OSC-0 title (tmux tracks it in `#{pane_title}`). Defaults to
    /// the hostname when the app never set one — callers match app-specific
    /// content, not emptiness (startup-modal probe, 11 §11.5.3).
    pub fn pane_title(&self, sid16: &str) -> Result<String> {
        Ok(self.run(&["display-message", "-p", "-t", sid16, "#{pane_title}"])?.trim().to_string())
    }

    /// Last N logical lines of a pane, already SGR-free (spike T-9: no `-e`).
    pub fn capture_tail(&self, sid16: &str, lines: usize) -> Result<Vec<String>> {
        Ok(self.capture_tail_sized(sid16, lines)?.0)
    }

    /// `capture_tail` plus the pane's width in cells, read in the same tmux
    /// command queue (T-506): a remote screen that knows the width can put a
    /// joined line back where the pane wrapped it, and size its type so the
    /// whole pane fits. 0 when tmux did not say.
    pub fn capture_tail_sized(&self, sid16: &str, lines: usize) -> Result<(Vec<String>, u16)> {
        self.capture_tail_cursor(sid16, lines).map(|(tail, cols, _, _)| (tail, cols))
    }

    /// `capture_tail_sized` with the pane's height (T-1924: agy cuts a command
    /// by it; 0 when tmux did not say) and the application cursor's column,
    /// read in the same tmux command queue: `None` when the cursor is hidden
    /// (T-1571). A Codex dialog walk reads the column against a workspace
    /// divider, to tell the seat's dialog from a focused sidebar.
    pub fn capture_tail_cursor(
        &self,
        sid16: &str,
        lines: usize,
    ) -> Result<(Vec<String>, u16, u16, Option<usize>)> {
        let out = self.run(&[
            "capture-pane",
            "-p",
            "-J",
            "-t",
            sid16,
            ";",
            "display-message",
            "-p",
            "-t",
            sid16,
            "#{pane_width} #{pane_height} #{cursor_flag} #{cursor_x}",
        ])?;
        let mut rows: Vec<&str> = out.lines().collect();
        let metadata = rows.pop().unwrap_or_default();
        let mut fields = metadata.split_whitespace();
        let mut cells = || fields.next().and_then(|w| w.parse().ok()).unwrap_or(0);
        let (cols, height) = (cells(), cells());
        let cursor = match (fields.next(), fields.next()) {
            (Some("1"), Some(x)) => x.parse().ok(),
            _ => None,
        };
        let tail = rows
            .into_iter()
            .rev()
            .filter(|l| !l.trim().is_empty())
            .take(lines)
            .map(str::to_string)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        Ok((tail, cols, height, cursor))
    }

    /// Bounded physical scrollback for a shell capture. Blank lines stay.
    pub fn capture_shell(&self, pane: &str) -> Result<(String, bool, bool)> {
        let out = self.run(&[
            "capture-pane",
            "-p",
            "-S",
            "-200",
            "-t",
            pane,
            ";",
            "display-message",
            "-p",
            "-t",
            pane,
            "#{alternate_on}:#{history_size}",
        ])?;
        let (text, metadata) = out
            .trim_end_matches('\n')
            .rsplit_once('\n')
            .context("missing shell capture metadata")?;
        let (alternate, history) =
            metadata.split_once(':').context("invalid shell capture metadata")?;
        let history: usize = history.parse().context("invalid shell history size")?;
        Ok((text.to_owned(), alternate == "1", alternate != "1" && history > 200))
    }

    /// Exact client presence: a client whose activity reads malformed is
    /// still a client (`client_activities`), so it cannot look detached.
    pub fn has_clients(&self, pane: &str) -> Result<bool> {
        Ok(!self.client_activities(pane)?.is_empty())
    }

    /// Only the tty client spawned for this TUI's current handover counts.
    pub fn client_presence(&self, target: &str, pid: u32) -> Option<(bool, u64)> {
        let out = self
            .run(&[
                "list-clients",
                "-t",
                target,
                "-F",
                "#{client_pid} #{client_flags} #{client_activity}",
            ])
            .ok()?;
        out.lines().find_map(|line| {
            let mut row = line.split_whitespace();
            if row.next()?.parse::<u32>().ok()? != pid {
                return None;
            }
            let mut flags = row.next()?.split(',');
            if !flags.clone().any(|f| f == "attached")
                || flags.clone().any(|f| f == "control-mode" || f == "suspended")
            {
                return None;
            }
            Some((flags.any(|f| f == "focused"), row.next()?.parse().ok()?))
        })
    }

    /// `#{client_activity}` of every client on `target`, epoch seconds, one
    /// fork (T-966): the last input tmux read from each (`client_activities`).
    pub fn client_activities(&self, target: &str) -> Result<Vec<Option<u64>>> {
        let out = self.run(&["list-clients", "-t", target, "-F", "#{client_activity}"])?;
        Ok(client_activities(&out))
    }

    /// Preserve physical cells, including trailing spaces. Claude draws
    /// its own caret but still positions the hidden terminal cursor.
    pub fn capture_editor(&self, pane: &str, hidden_caret: bool) -> Result<InputScreen> {
        self.capture_input_screen_state(pane, Some(hidden_caret), None).map(|(s, _, _)| s)
    }

    /// The plain editor and the styled cursor row from the same tmux
    /// queue. A hint and a draft after Home can occupy identical cells.
    pub fn capture_prompt(&self, pane: &str, hidden_caret: bool) -> Result<(InputScreen, String)> {
        let mut row = String::new();
        let (screen, _, _) =
            self.capture_input_screen_state(pane, Some(hidden_caret), Some(&mut row))?;
        Ok((screen, row))
    }

    pub fn capture_input_screen(&self, sid16: &str) -> Result<InputScreen> {
        self.capture_input_screen_with_mode(sid16).map(|(screen, _)| screen)
    }

    pub(crate) fn capture_live_input_screen(&self, sid16: &str) -> Result<InputScreen> {
        let (screen, _, dead) = self.capture_input_screen_state(sid16, None, None)?;
        anyhow::ensure!(!dead, "pane exited");
        Ok(screen)
    }

    pub fn capture_input_screen_with_mode(&self, sid16: &str) -> Result<(InputScreen, bool)> {
        self.capture_input_screen_state(sid16, None, None)
            .map(|(screen, in_mode, _)| (screen, in_mode))
    }

    fn capture_input_screen_state(
        &self,
        sid16: &str,
        editor: Option<bool>,
        styled: Option<&mut String>,
    ) -> Result<(InputScreen, bool, bool)> {
        // Keep physical rows (no -J and no blank-line filtering): cursor_y
        // indexes this screen. Read screen and cursor in one tmux command queue.
        let format = fields(&["cursor_flag", "cursor_x", "cursor_y", "pane_in_mode", "pane_dead"]);
        let mut args =
            vec!["capture-pane", if editor.is_some() { "-pN" } else { "-p" }, "-t", sid16, ";"];
        if styled.is_some() {
            args.extend(["capture-pane", "-epN", "-t", sid16, ";"]);
        }
        args.extend(["display-message", "-p", "-t", sid16, &format]);
        let out = self.run(&args)?;
        let mut rows = out.lines();
        let metadata = rows.next_back().context("missing input cursor metadata")?;
        let height = if styled.is_some() {
            let n = rows.clone().count();
            anyhow::ensure!(n % 2 == 0, "incomplete editor capture");
            n / 2
        } else {
            usize::MAX
        };
        let lines: Vec<_> = rows.by_ref().take(height).map(str::to_owned).collect();
        let parts: Vec<_> = metadata.split(SEP).collect();
        let cursor = match parts.as_slice() {
            [visible, x, y, "0", "0"]
                if *visible == "1" || (*visible == "0" && editor == Some(true)) =>
            {
                let x = x.parse::<usize>().context("invalid input cursor column")?;
                let y = y.parse::<usize>().context("invalid input cursor row")?;
                (y < lines.len()).then_some((x, y))
            }
            [_, _, _, _, _] => None,
            _ => bail!("invalid input cursor metadata"),
        };
        if let (Some(row), Some((2, y))) = (styled, cursor) {
            *row = rows.nth(y).context("missing styled prompt row")?.to_owned();
        }
        Ok((InputScreen { lines, cursor }, parts[3] != "0", parts[4] != "0"))
    }

    /// How long every client attached to this session has been quiet, in
    /// SECONDS — the freshest one wins, and `None` means nobody is attached
    /// (T-299).
    ///
    /// `#{client_activity}` is the last time tmux read input from that
    /// client, which is the only evidence anywhere that the person is still
    /// at the terminal while the board is handed over: focus reporting is
    /// off for the duration of an attach and the keys go to tmux, not to
    /// the TUI. Seconds, because that is tmux's own resolution here — a
    /// `time_t` on the wire, measured against the same clock this process
    /// reads, so no timezone or format is involved.
    ///
    /// An empty listing is nobody attached, which is not an error: a client
    /// detaching is the ordinary end of every handover. A timestamp in the
    /// FUTURE (a clock stepped back under us) saturates to zero rather than
    /// wrapping into "quiet since the Bronze Age".
    pub fn client_quiet_secs(&self, sid16: &str) -> Result<Option<u64>> {
        let out = self.run(&["list-clients", "-t", sid16, "-F", "#{client_activity}"])?;
        let now = mesimon_core::clock::now_secs();
        Ok(out
            .lines()
            .filter_map(|l| l.trim().parse::<u64>().ok())
            .map(|at| now.saturating_sub(at))
            .min())
    }

    /// argv for the focus handover (docs/19 §2): the TUI execs this as a child.
    pub fn attach_argv(&self, sid16: &str) -> Vec<String> {
        let Ok(sock) = self.target_path(sid16) else { return Vec::new() };
        let mut argv = vec![
            // The same binary that started the server, not whatever `tmux`
            // resolves to for the user: a client and server from different
            // tmux builds refuse each other over protocol version, and this
            // argv is exec'd by the TUI for the focus handover.
            tmux_bin().display().to_string(),
            "-S".into(),
            sock.display().to_string(),
            "-f".into(),
            self.conf.display().to_string(),
            "attach".into(),
            "-t".into(),
            sid16.split_once(":%").map_or(sid16, |(pid, _)| &sid16[pid.len() + 1..]).into(),
        ];
        if no_start() {
            argv.insert(1, "-N".into());
        } else if !listening(&sock) {
            return Vec::new();
        }
        argv
    }

    pub fn detach_all_clients(&self, sid16: &str) -> Result<()> {
        self.run(&["detach-client", "-s", sid16])?;
        Ok(())
    }

    pub fn kill_server(&self) -> Result<()> {
        if self.resolve()? {
            self.run(&["kill-server"])?;
        }
        Ok(())
    }

    /// Whether a pane under this server may read `dir` — see [`folder_access`].
    pub fn folder_access(&self, dir: &Path) -> Access {
        folder_access(&self.sock, dir)
    }
}

/// How long `start_server` waits for the server it spawned to answer.
const SERVER_START_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

/// `posix_spawn` with the responsibility disclaimed (macOS, T-690): the
/// child is its own responsible process, so macOS keys its folder access
/// to the child's binary and its own lifetime, not to whatever terminal app
/// the daemon descends from.
#[cfg(target_os = "macos")]
mod disclaim {
    use std::ffi::{CString, OsString};
    use std::os::unix::ffi::OsStrExt;

    use anyhow::{bail, Result};
    use libc::{c_char, c_int, c_short, pid_t, posix_spawn_file_actions_t, posix_spawnattr_t};

    extern "C" {
        /// libSystem, private but stable since 10.14: Chromium, Emacs and
        /// Alacritty each spawn with it, for the same reason.
        fn responsibility_spawnattrs_setdisclaim(
            attr: *mut posix_spawnattr_t,
            disclaim: c_int,
        ) -> c_int;
        /// `<spawn.h>`: the one descriptor `POSIX_SPAWN_CLOEXEC_DEFAULT`
        /// leaves open. Not in the libc crate.
        fn posix_spawn_file_actions_addinherit_np(
            actions: *mut posix_spawn_file_actions_t,
            fd: c_int,
        ) -> c_int;
        /// `<spawn.h>` since 10.15. Not in the libc crate.
        fn posix_spawn_file_actions_addchdir_np(
            actions: *mut posix_spawn_file_actions_t,
            path: *const c_char,
        ) -> c_int;
    }

    /// `<spawn.h>`, not in the libc crate: the child is a session leader,
    /// as `daemon()` would have made the forked server.
    const POSIX_SPAWN_SETSID: c_short = 0x0400;

    /// Spawn `argv` with `env` as its whole environment, in `/`: stdin and
    /// stdout on `/dev/null`, stderr the caller's own (the daemon's journal,
    /// so a server that refuses its conf is heard), every other descriptor
    /// closed. `/` because the child is now what macOS asks about: a server
    /// started in the checkout reads its own cwd at startup, and a checkout
    /// under Documents would raise the prompt before any pane needed the
    /// folder. Every pane names its directory (`new-session -c`), so the
    /// server's own is read by nothing.
    pub fn spawn(argv: &[OsString], env: &[(OsString, OsString)]) -> Result<pid_t> {
        let c_argv: Vec<CString> = argv
            .iter()
            .map(|a| CString::new(a.as_bytes()))
            .collect::<std::result::Result<_, _>>()?;
        let c_env: Vec<CString> = env
            .iter()
            .map(|(k, v)| {
                let mut kv = k.as_bytes().to_vec();
                kv.push(b'=');
                kv.extend_from_slice(v.as_bytes());
                CString::new(kv)
            })
            .collect::<std::result::Result<_, _>>()?;
        let mut argv_p: Vec<*mut c_char> = c_argv.iter().map(|s| s.as_ptr().cast_mut()).collect();
        argv_p.push(std::ptr::null_mut());
        let mut env_p: Vec<*mut c_char> = c_env.iter().map(|s| s.as_ptr().cast_mut()).collect();
        env_p.push(std::ptr::null_mut());
        let devnull = CString::new("/dev/null")?;
        let root = CString::new("/")?;
        // SAFETY: every pointer handed to libc outlives the calls (the
        // CStrings and the null-terminated arrays live to the end of this
        // function), the attr and the file actions are initialised before
        // use and destroyed after, and nothing is read back from the child.
        unsafe {
            let mut attr: posix_spawnattr_t = std::mem::zeroed();
            check(libc::posix_spawnattr_init(&mut attr), "posix_spawnattr_init")?;
            let mut actions: posix_spawn_file_actions_t = std::mem::zeroed();
            if let Err(e) = check(
                libc::posix_spawn_file_actions_init(&mut actions),
                "posix_spawn_file_actions_init",
            ) {
                libc::posix_spawnattr_destroy(&mut attr);
                return Err(e);
            }
            let spawned = (|| {
                check(
                    responsibility_spawnattrs_setdisclaim(&mut attr, 1),
                    "responsibility_spawnattrs_setdisclaim",
                )?;
                let flags = POSIX_SPAWN_SETSID | libc::POSIX_SPAWN_CLOEXEC_DEFAULT as c_short;
                check(
                    libc::posix_spawnattr_setflags(&mut attr, flags),
                    "posix_spawnattr_setflags",
                )?;
                check(
                    libc::posix_spawn_file_actions_addopen(
                        &mut actions,
                        0,
                        devnull.as_ptr(),
                        libc::O_RDONLY,
                        0,
                    ),
                    "stdin on /dev/null",
                )?;
                check(
                    libc::posix_spawn_file_actions_addopen(
                        &mut actions,
                        1,
                        devnull.as_ptr(),
                        libc::O_WRONLY,
                        0,
                    ),
                    "stdout on /dev/null",
                )?;
                check(posix_spawn_file_actions_addinherit_np(&mut actions, 2), "stderr inherited")?;
                check(
                    posix_spawn_file_actions_addchdir_np(&mut actions, root.as_ptr()),
                    "chdir /",
                )?;
                let mut pid: pid_t = 0;
                check(
                    libc::posix_spawn(
                        &mut pid,
                        argv_p[0],
                        &actions,
                        &attr,
                        argv_p.as_ptr(),
                        env_p.as_ptr(),
                    ),
                    "posix_spawn",
                )?;
                Ok(pid)
            })();
            libc::posix_spawn_file_actions_destroy(&mut actions);
            libc::posix_spawnattr_destroy(&mut attr);
            spawned
        }
    }

    fn check(rc: c_int, what: &str) -> Result<()> {
        if rc == 0 {
            Ok(())
        } else {
            bail!("{what}: {}", std::io::Error::from_raw_os_error(rc))
        }
    }
}

/// What a process under the private server may read (T-690).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Access {
    /// No server on the socket: nothing is cut off, the next spawn starts one.
    NoServer,
    Readable,
    /// `ls` under the server refused the directory, in the system's words
    /// (`Operation not permitted`).
    Denied(String),
}

/// Whether a process under the private server on `sock` may list `dir`.
///
/// `ls` through `run-shell`, which runs under the server and so under the
/// server's responsible process, exactly as a pane does: the one way to see
/// macOS's cut-off from outside a pane. `doctor` prints it and the daemon
/// asks it when a spawn dies at launch (T-690).
pub fn folder_access(sock: &Path, dir: &Path) -> Access {
    let client = || client_at(sock);
    // `list-sessions`, as `server_alive` — an empty server answers it.
    if !client().arg("list-sessions").output().is_ok_and(|o| o.status.success()) {
        return Access::NoServer;
    }
    // The path rides the server's environment, never the command: argv in,
    // `"$MESIMON_PROBE_DIR"` out, and the command is a constant. `run-shell`
    // runs under the server's `default-shell` — the person's own shell, by
    // tmux's default — so no quoting written for `sh` is a promise here.
    let set = client().args(["set-environment", "-g", PROBE_DIR_VAR]).arg(dir).output();
    if !set.is_ok_and(|o| o.status.success()) {
        return Access::Denied("tmux set-environment failed".into());
    }
    let out = client().args(["run-shell", PROBE_CMD]).output();
    let _ = client().args(["set-environment", "-gu", PROBE_DIR_VAR]).output();
    match out {
        Ok(out) => {
            match parse_access(out.status.success(), &String::from_utf8_lossy(&out.stdout)) {
                Ok(()) => Access::Readable,
                Err(why) => Access::Denied(why),
            }
        }
        Err(e) => Access::Denied(format!("tmux run-shell: {e}")),
    }
}

/// Whether a server listens on `sock`: asked of the socket itself, so a
/// server of another tmux build still counts as one. A link, or a socket
/// with a second name, is not one: the server behind it is somebody else's.
pub fn listening(sock: &Path) -> bool {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    sock.symlink_metadata().is_ok_and(|m| m.file_type().is_socket() && m.nlink() == 1)
        && matches!(connect_probe(sock), Ok(Ok(())))
}

/// One pane of the server on a socket: its session's name and its process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningPane {
    pub session: String,
    pub pid: i32,
}

/// Every pane whose process runs on the server at `sock`; empty where no
/// server listens. An error is a server that would not say, or one that was
/// started on another socket: moved here, it is still that board's.
pub fn running_panes(sock: &Path) -> Result<Vec<RunningPane>> {
    if !listening(sock) {
        return Ok(Vec::new());
    }
    let format = fields(&["session_name", "pane_pid", "pane_dead", "socket_path"]);
    let out =
        client_at(sock).args(["list-panes", "-a", "-F", &format]).output().context("run tmux")?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr).trim().to_string();
        // A server with no session left answers so, and holds no pane.
        if why.contains("no sessions") || why.contains("no current") || !listening(sock) {
            return Ok(Vec::new());
        }
        bail!("tmux could not list this board's agents: {why}");
    }
    let real = |p: &Path| {
        p.parent().and_then(|d| d.canonicalize().ok()).zip(p.file_name().map(Into::into))
    };
    let here: Option<(PathBuf, std::ffi::OsString)> = real(sock);
    let mut panes = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut parts = line.split(SEP);
        let (Some(session), Some(pid), Some(dead)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let started = parts.next().map(str::trim).filter(|p| !p.is_empty()).map(Path::new);
        let original = sock.with_file_name("tmux.sock");
        if started.is_some_and(|p| {
            p != sock
                && real(p) != here
                && !(sock.ends_with("tmux-alt.sock") && real(p) == real(&original))
        }) {
            bail!("the tmux server at {} is another board's", sock.display());
        }
        if let (true, Ok(pid)) = (dead.trim() != "1", pid.parse()) {
            panes.push(RunningPane { session: session.to_string(), pid });
        }
    }
    Ok(panes)
}

/// Stop the one server at `sock`, and every pane on it. `Ok` once nothing
/// listens there; no other server is asked anything.
pub fn stop_server(sock: &Path) -> Result<()> {
    if !listening(sock) {
        return Ok(());
    }
    running_panes(sock)?; // Refuses another board's.
    let out = client_at(sock).arg("kill-server").output().context("run tmux")?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while listening(sock) {
        if std::time::Instant::now() >= deadline {
            let why = String::from_utf8_lossy(&out.stderr).trim().to_string();
            bail!("tmux did not stop this board's agents: {why}");
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    Ok(())
}

/// The pid of the server on `sock`, if one answers.
pub fn server_pid(sock: &Path) -> Option<u32> {
    let out = opening::output(client_at(sock).args(["display-message", "-p", "#{pid}"])).ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().parse().ok())?
}

/// `run-shell`'s exit status and output into the probe's answer: the
/// system's words after `ls: <dir>: `, without tmux's own `'…' returned 1`
/// line, which `run-shell` appends to a failing command.
fn parse_access(ok: bool, out: &str) -> Result<(), String> {
    if ok {
        return Ok(());
    }
    let first = out.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    let why =
        first.strip_prefix("ls: ").and_then(|r| r.rsplit_once(": ")).map_or(first, |(_, w)| w);
    Err(if why.is_empty() { "ls failed".to_string() } else { why.to_string() })
}

/// The server's environment variable the probe's directory rides in: set
/// with `set-environment -g` (a tmux argv, no shell), read by the shell as
/// `"$MESIMON_PROBE_DIR"`, unset after. The checkout's path — which a
/// person may have named anything — is never parsed as shell.
const PROBE_DIR_VAR: &str = "MESIMON_PROBE_DIR";
/// stderr onto stdout, stdout away: the output is the error or nothing.
const PROBE_CMD: &str = "ls \"$MESIMON_PROBE_DIR\" 2>&1 >/dev/null";

/// The process macOS holds responsible for `pid`'s folder access (T-690):
/// `pid` itself for a server `ensure_server` started, the terminal app that
/// opened the board for one an older build's `new-session` forked. `None`
/// off macOS, or when libSystem has no answer.
#[cfg(target_os = "macos")]
pub fn responsible_pid(pid: u32) -> Option<u32> {
    extern "C" {
        fn responsibility_get_pid_responsible_for_pid(pid: libc::pid_t) -> libc::pid_t;
    }
    // SAFETY: a pid in, a pid out; libSystem reads nothing of ours.
    let r = unsafe { responsibility_get_pid_responsible_for_pid(pid as libc::pid_t) };
    (r > 0).then_some(r as u32)
}

#[cfg(not(target_os = "macos"))]
pub fn responsible_pid(_pid: u32) -> Option<u32> {
    None
}

/// macOS's word for the cut-off: `ls` under the server got EPERM
/// (`Operation not permitted`) on the directory — TCC's refusal, where a
/// plain permissions problem is EACCES (`Permission denied`) and a shell
/// that is not POSIX fails the probe in its own words. Only this raises the
/// board's notice and doctor's macOS advice; any other refusal is said as
/// what it is.
pub fn is_cut_off(why: &str) -> bool {
    why == "Operation not permitted"
}

fn answers(sock: &Path) -> bool {
    use std::process::Stdio;
    let Ok(mut child) = client_at(sock)
        .arg("list-sessions")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let deadline = opening::deadline(SERVER_START_WAIT);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(2))
            }
            _ => {
                // Only the probe client, never the server.
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

#[cfg(test)]
#[path = "../../../ci/test_support.rs"]
mod test_support;

/// One `#{client_activity}` reading per listed client (T-966, round 1):
/// every row is a client, and a row that does not parse, a blank one
/// included, is `None`, which a caller reads as unknown, never as idle.
/// Only no row at all is nobody attached.
fn client_activities(out: &str) -> Vec<Option<u64>> {
    out.lines().map(|l| l.trim().parse::<u64>().ok()).collect()
}

#[cfg(test)]
mod tests {
    /// T-966, round 1: a blank or malformed row is a client whose reading is
    /// unknown, beside a valid one too; only an empty listing is none.
    #[test]
    fn every_listed_client_is_a_reading_and_a_blank_one_is_unknown() {
        use super::client_activities;
        assert_eq!(client_activities(""), Vec::<Option<u64>>::new(), "nobody attached");
        assert_eq!(client_activities("\n"), vec![None], "a blank row");
        assert_eq!(client_activities("   \n"), vec![None], "a whitespace row");
        assert_eq!(client_activities("soon\n"), vec![None], "malformed");
        assert_eq!(client_activities("1792888057\n"), vec![Some(1_792_888_057)]);
        assert_eq!(
            client_activities("1792888057\n\n"),
            vec![Some(1_792_888_057), None],
            "an expired row beside a blank one"
        );
    }

    use super::*;

    fn fixture(name: &str, sock: &str) -> test_support::Fixture {
        let f = test_support::Fixture::new(name, &tmux_bin().to_string_lossy());
        // Fixture::drop stops the supervisor, which kills servers on registered
        // sockets before removing the directory, including during unwinding.
        f.register(&f.dir, None, None, &f.dir.join(sock));
        f
    }

    #[test]
    fn an_idle_clients_original_activity_guards_every_write() {
        use std::process::Stdio;
        use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
        let f = fixture("input-activity", "t.sock");
        let tm = TmuxBackend::new(f.dir.join("t.sock"), &f.dir, None).unwrap();
        let sid = "1234567890abcdef";
        let pane = tm.spawn(sid, &f.dir, &["sleep".into(), "30".into()]).unwrap();
        let mut client = tm
            .tmux_at(&tm.sock)
            .args(["-C", "attach", "-t", sid])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        let activity = loop {
            let a = tm.client_activities(sid).unwrap();
            if !a.is_empty() {
                break a;
            }
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(10));
        };
        let seconds = || SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
        while seconds() <= activity[0].unwrap() {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(10));
        }
        let since = seconds();
        let check =
            |clients| tm.guarded_input(sid, &pane, &clients, |_| "display-message -p ''".into());
        let idle = InputClients::IdleSince { since, activity };
        assert!(check(InputClients::DetachedSince(since)).is_err());
        assert!(check(idle.clone()).is_ok());
        // A bound key advances activity without changing the box.
        tm.run(&["bind-key", "-n", "F12", "set-option", "-g", "@test", "1"]).unwrap();
        let name = tm.run(&["list-clients", "-t", sid, "-F", "#{client_name}"]).unwrap();
        tm.run(&["send-keys", "-K", "-c", name.trim(), "F12"]).unwrap();
        assert!(check(idle.clone()).is_err());
        drop(client.stdin.take());
        client.wait().unwrap();
        assert!(check(idle).is_err());
        tm.kill_server().unwrap();
    }

    #[test]
    fn an_unlinked_listener_still_owns_the_address() {
        let f = fixture("unlinked", "t.sock");
        let path = f.dir.join("t.sock");
        let be = TmuxBackend::new(path.clone(), &f.dir, None).unwrap();
        let live = std::os::unix::net::UnixListener::bind(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(!be.endpoint_absent());
        assert_eq!(be.guard_alive(), None);
        assert!(be.panes().is_err());
        assert!(be.spawn("lost", &f.dir, &["true".into()]).is_err());
        assert!(!path.exists());
        drop(live);
        assert!(be.endpoint_absent());
        assert_eq!(be.guard_alive(), Some(false));
    }

    #[test]
    fn symlinked_tmux_real_survives_rename_and_symlink_removal() {
        let f = fixture("symlink-tmux-real", "t.sock");
        let bin_dir = f.dir.join("bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let real = bin_dir.join("tmux-real");
        std::fs::copy(tmux_bin(), &real).unwrap();
        let link = bin_dir.join("tmux");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        let sock = f.dir.join("t.sock");
        let conf = f.dir.join("tmux.conf");
        std::fs::write(&conf, "").unwrap();
        let srv = Command::new(&link)
            .arg("-S")
            .arg(&sock)
            .arg("-f")
            .arg(&conf)
            .arg("-D")
            .spawn()
            .unwrap();
        struct StopServer(PathBuf, PathBuf, std::process::Child);
        impl Drop for StopServer {
            fn drop(&mut self) {
                let _ = stop_server(&self.0);
                let _ = stop_server(&self.1);
                let _ = self.2.kill();
                let _ = self.2.wait();
            }
        }
        let rescue = f.dir.join("t.sock.rescue");
        let _guard = StopServer(sock.clone(), rescue.clone(), srv);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !listening(&sock) {
            assert!(std::time::Instant::now() < deadline, "tmux-real server never listened");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        // Named on disk via `tmux -> tmux-real`: inspect_servers must recognize it, not reject it.
        let servers = inspect_servers(&sock, &f.dir).unwrap();
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0].path, sock);

        // Remove the `tmux` symlink AND rename the socket: absence and inspect_servers still find it.
        std::fs::remove_file(&link).unwrap();
        std::fs::rename(&sock, &rescue).unwrap();
        assert!(!listener_absent(&sock).unwrap());
        let err = inspect_servers(&sock, &f.dir).unwrap_err();
        assert!(format!("{err:#}").contains("lost its name"), "{err:#}");
        std::fs::rename(&rescue, &sock).unwrap();
        assert_eq!(inspect_servers(&sock, &f.dir).unwrap().len(), 1);
    }

    /// The separator is printable, because every tmux before 3.6 rewrites a
    /// control character in format output as `_` — and `spawn_snapshot_kill_roundtrip`
    /// below is the live half of this: on Debian's tmux 3.3a it failed with
    /// the pane alive, which is how the tab was found.
    #[test]
    fn the_format_separator_is_printable_and_a_title_may_contain_it() {
        assert!(!SEP.is_control(), "tmux < 3.6 turns a control character in -F output into `_`");
        assert!(!SEP.is_whitespace(), "a title is trimmed, a whitespace separator would vanish");
        assert_eq!(fields(&["session_name", "pane_pid"]), "#{session_name}|#{pane_pid}");

        let snap = parse_snapshot(
            "abc123|42|0|||10|%0\ndead1|43|1|7||11|%1\nkilled|44|1||kill|10|%2\nnot a row\n",
        );
        assert_eq!(snap[1].pane_key, "11:%1");
        assert_eq!(snap.len(), 3);
        assert_eq!((snap[2].dead_status, snap[2].dead_signal.as_deref()), (None, Some("kill")));
        assert_eq!(snap[1].dead_signal, None);
        assert_eq!(
            (snap[0].session_name.as_str(), snap[0].pane_pid, snap[0].pane_dead),
            ("abc123", 42, false)
        );
        assert_eq!(snap[0].dead_status, None);
        assert_eq!((snap[1].pane_dead, snap[1].dead_status), (true, Some(7)));

        let dead = parse_harvest(
            "scrolled\n  last words\n\n\nPane is dead (signal kill, Sun)\nmesimon-end:|kill\n",
            12,
        );
        assert_eq!(dead.rows, ["scrolled", "  last words"]);
        let joined = parse_harvest("❯\n  ? helpPane is dead (status 1, Sun)\nmesimon-end:1|\n", 9);
        assert_eq!(joined.rows, ["❯", "  ? help"]);
        assert_eq!((dead.status, dead.signal.as_deref()), (None, Some("kill")));
        let dead = parse_harvest("a\nb\nc\nmesimon-end:7|\n", 2);
        assert_eq!(
            (dead.rows, dead.status, dead.signal),
            (vec!["b".into(), "c".into()], Some(7), None)
        );

        let titled: Vec<_> = pairs("abc123|claude | T-12 fix\nbare\n").collect();
        assert_eq!(
            titled,
            [("abc123", "claude | T-12 fix")],
            "split once: the title keeps its own bar"
        );

        let facts = parse_facts(
            "abc123|41|0|||900|%1|cargo|0|1792850000|claude | T-12 fix\n\
             msmn-term-x|42|1|7||900|%2|zsh|2|soon|host\n\
             c0dex|43|1|||900|%3|python3|0|1|host\nkilled|44|1||9|900|%4|sh|0|1|host\nbare\n",
        );
        assert_eq!(
            facts[..2],
            [
                PaneFacts {
                    session_name: "abc123".into(),
                    pane_pid: 41,
                    pane_dead: false,
                    reaped: false,
                    server_pid: 900,
                    pane_id: "%1".into(),
                    current_command: "cargo".into(),
                    attached: false,
                    activity: Some(1_792_850_000),
                    title: "claude | T-12 fix".into(),
                },
                PaneFacts {
                    session_name: "msmn-term-x".into(),
                    pane_pid: 42,
                    pane_dead: true,
                    reaped: true,
                    server_pid: 900,
                    pane_id: "%2".into(),
                    current_command: "zsh".into(),
                    attached: true,
                    // A field that does not parse is unknown, and the row
                    // keeps its attachment (T-945).
                    activity: None,
                    title: "host".into(),
                },
            ],
            "ten splits: the title, last, keeps its own bar"
        );
        assert_eq!(facts[1].pane_key(), "900:%2");
        // Dead with no status and no signal: tmux never waited for it
        // (T-917). A signal's death is reaped too.
        let unreaped: Vec<_> =
            facts.iter().filter(|f| f.unreaped()).map(|f| f.session_name.as_str()).collect();
        assert_eq!(unreaped, ["c0dex"]);
        assert_eq!(facts.len(), 4, "a line short of the fields is not a pane row");
    }

    #[test]
    fn the_access_probe_reads_the_system_words_off_run_shell() {
        assert_eq!(parse_access(true, ""), Ok(()));
        assert_eq!(
            parse_access(
                false,
                "ls: /Users/me/Documents/code/app: Operation not permitted\n'ls …' returned 1\n"
            ),
            Err("Operation not permitted".to_string())
        );
        // A path with a colon in it: the LAST `: ` is the one before the words.
        assert_eq!(
            parse_access(false, "ls: /Users/me/Documents/a: b: No such file or directory\n"),
            Err("No such file or directory".to_string())
        );
        assert_eq!(parse_access(false, "\n"), Err("ls failed".to_string()));
        assert!(is_cut_off("Operation not permitted"));
        assert!(!is_cut_off("Permission denied"));
        assert!(!is_cut_off("No such file or directory"));
        // No byte of the directory reaches the command: it is a constant,
        // and the path rides the server's environment.
        assert!(!PROBE_CMD.contains('\''), "nothing to quote in a constant");
    }

    /// The mechanism T-690 rests on, asserted where it can be: the server a
    /// spawn starts on macOS is its own responsible process, so the folder
    /// access macOS grants it outlives the terminal that opened the board.
    /// TCC itself cannot be simulated; the manual check is in STALE-MAP.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_private_server_answers_to_macos_for_itself() {
        let f = fixture("backend-responsible", "t.sock");
        let be = TmuxBackend::new(f.dir.join("t.sock"), &f.dir, None).unwrap();
        be.spawn("resp", &PathBuf::from("/tmp"), &["sleep".into(), "60".into()]).unwrap();
        let pid = server_pid(&f.dir.join("t.sock")).expect("a server answers on the socket");
        assert_eq!(
            responsible_pid(pid),
            Some(pid),
            "the server must be responsible for itself, not for the terminal this test runs in"
        );
        // And the probe reads through it: the fixture dir is nobody's
        // protected folder — and a directory named to break a shell is
        // read all the same, since its path never meets one. The variable
        // is gone afterwards.
        assert_eq!(be.folder_access(&f.dir), Access::Readable);
        let odd = f.dir.join("it's $(odd) `here`; \"x\"");
        std::fs::create_dir_all(&odd).unwrap();
        assert_eq!(be.folder_access(&odd), Access::Readable);
        assert_eq!(
            be.folder_access(&f.dir.join("absent")),
            Access::Denied("No such file or directory".into())
        );
        assert!(
            be.run(&["show-environment", "-g", PROBE_DIR_VAR]).is_err(),
            "unset after the probe"
        );
        // `-D` keeps the server up with no session, where the forked one
        // exited with its last; a wake into an empty server is then a plain
        // `new-session`, with no `%0` reuse.
        be.kill_session("resp").unwrap();
        assert!(be.server_alive(), "a -D server outlives its last session");
        // And an empty server reads as empty, never as a failure: the
        // Codex cleanup's "cannot verify private pane absence" was this.
        assert_eq!(be.snapshot().unwrap(), Vec::new());
        assert_eq!(be.panes().unwrap(), Some(Vec::new()), "answered, with no pane");
        assert_eq!(be.pane_facts().unwrap(), Vec::new());
        assert_eq!(be.activity().unwrap(), Vec::new());
        be.kill_server().unwrap();
        assert_eq!(folder_access(&f.dir.join("t.sock"), &f.dir), Access::NoServer);
        assert_eq!(be.panes().unwrap(), None, "no server answered");
    }

    /// A socket that answers is a server that may hold every pane: tmux
    /// failing over it proves nothing gone (T-2030). Only a socket nobody
    /// stands behind does.
    #[test]
    fn a_failed_listing_over_an_answering_socket_is_no_empty_board() {
        let f = fixture("backend-no-answer", "t.sock");
        let sock = f.dir.join("t.sock");
        let be = TmuxBackend::new(sock.clone(), &f.dir, None).unwrap();
        assert_eq!(be.pane_facts().unwrap(), Vec::new(), "no server");
        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        listener.set_nonblocking(true).unwrap();
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|s| {
            // It answers and hangs up, so every tmux command fails at once.
            s.spawn(|| {
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    drop(listener.accept());
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            });
            let answers =
                (be.pane_facts().is_err(), be.activity().is_err(), be.live_directories().is_err());
            done.store(true, std::sync::atomic::Ordering::Relaxed);
            assert_eq!(answers, (true, true, true));
        });
        drop(listener);
        assert_eq!(be.pane_facts().unwrap(), Vec::new(), "a dead server's stale socket");
    }

    #[test]
    fn duplicate_cleanup_rechecks_death_and_identity_in_tmux() {
        let f = fixture("backend-duplicate", "t.sock");
        let be = TmuxBackend::new(f.dir.join("t.sock"), &f.dir, None).unwrap();
        let key = be.spawn("ticket", &f.dir, &["sleep".into(), "60".into()]).unwrap();
        assert!(!be.guarded_kill("ticket", &key, true).unwrap());
        assert!(be.signal_checked("ticket", Some("1:%0")).is_err());
        assert_eq!(be.pane_key("ticket").unwrap(), key);
        assert!(!be.snapshot().unwrap()[0].pane_dead);
    }

    #[test]
    fn a_guarded_kill_ends_only_the_pane_that_was_read() {
        let f = fixture("backend-guarded-kill", "t.sock");
        let be = TmuxBackend::new(f.dir.join("t.sock"), &f.dir, None).unwrap();
        let sleep = ["sleep".to_string(), "60".into()];
        let key = be.spawn("msmn-term-A", &f.dir, &sleep).unwrap();
        // Its name begins the other's: an exact target, never a prefix.
        let own = be.spawn("msmn-term", &f.dir, &sleep).unwrap();
        let names = || {
            let mut names: Vec<_> =
                be.pane_facts().unwrap().into_iter().map(|p| p.session_name).collect();
            names.sort();
            names
        };
        let both = ["msmn-term", "msmn-term-A"];
        let (pid, _) = key.split_once(':').unwrap();
        for (name, key) in [
            ("msmn-term-A", format!("{pid}:%99")),
            ("msmn-term-A", format!("1:{}", key.split_once(':').unwrap().1)),
            ("msmn-term-A", own.clone()),
            ("msmn-term", key.clone()),
        ] {
            assert!(!be.kill_session_if(name, &key).unwrap(), "{name} {key}");
        }
        assert!(be.kill_session_if("msmn-term; kill-server", &key).is_err());
        be.run(&["split-window", "-t", "=msmn-term-A:", "sleep", "60"]).unwrap();
        assert!(!be.kill_session_if("msmn-term-A", &key).unwrap(), "a pane nobody drew");
        assert_eq!(names(), ["msmn-term", "msmn-term-A", "msmn-term-A"]);
        be.run(&["kill-pane", "-a", "-t", key.split_once(':').unwrap().1]).unwrap();
        assert_eq!(names(), both);
        assert!(be.kill_session_if("msmn-term-A", &key).unwrap());
        assert_eq!(names(), ["msmn-term"]);
    }

    #[test]
    fn input_screen_preserves_cursor_rows_and_excludes_hidden_and_copy_mode_cursors() {
        let f = fixture("backend-input-cursor", "t.sock");
        let be = TmuxBackend::new(f.dir.join("t.sock"), &f.dir, None).unwrap();
        let code = "import os,tty\ntty.setraw(0)\nos.write(1,b'\\x1b[2J\\x1b[Hheading\\r\\n> prompt\\r\\n\\r\\ncustom footer\\x1b[2;3H\\x1b[?25h')\nwhile True:\n b=os.read(0,1)\n os.write(1,b'\\x1b[?25l' if b==b'h' else b'\\x1b[?25h')\n";
        be.spawn("cursor", &f.dir, &["python3".into(), "-c".into(), code.into()]).unwrap();
        let wait = |expected| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                let screen = be.capture_input_screen("cursor").unwrap();
                if screen.cursor == expected && screen.lines[0] == "heading" {
                    return screen;
                }
                assert!(std::time::Instant::now() < deadline, "{screen:?}");
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        };
        let screen = wait(Some((2, 1)));
        assert_eq!(&screen.lines[..4], &["heading", "> prompt", "", "custom footer"]);
        be.send_text("cursor", "h").unwrap();
        wait(None);
        let (claude, row) = be.capture_prompt("cursor", true).unwrap();
        assert_eq!(claude.cursor, Some((2, 1)));
        assert_eq!(row.trim_end(), "> prompt");
        assert_eq!(be.capture_prompt("cursor", false).unwrap().0.cursor, None);
        be.send_text("cursor", "s").unwrap();
        wait(Some((2, 1)));
        be.run(&["copy-mode", "-t", "cursor"]).unwrap();
        assert!(be.capture_input_screen("cursor").unwrap().cursor.is_none());
        assert!(be.capture_prompt("cursor", true).unwrap().0.cursor.is_none());
        be.run(&["send-keys", "-t", "cursor", "-X", "cancel"]).unwrap();
        wait(Some((2, 1)));
        be.kill_server().unwrap();
    }

    #[test]
    fn review_key_checks_for_a_mode_entered_after_capture() {
        let f = fixture("backend-review-mode", "t.sock");
        let be = TmuxBackend::new(f.dir.join("t.sock"), &f.dir, None).unwrap();
        let sid = "abcdef1234567890";
        be.spawn(sid, &f.dir, &["sleep".into(), "60".into()]).unwrap();
        let (_, in_mode) = be.capture_input_screen_with_mode(sid).unwrap();
        assert!(!in_mode);
        be.run(&["copy-mode", "-t", sid]).unwrap();
        for key in ["C-r", "y", "n"] {
            assert!(matches!(be.press_review_key(sid, key).unwrap(), ReviewKey::InMode));
        }
        be.kill_server().unwrap();
    }

    #[test]
    fn survey_skip_checks_the_target_and_visible_choices_at_dispatch() {
        use std::process::Stdio;
        let f = fixture("survey-key", "t.sock");
        let be = TmuxBackend::new(f.dir.join("t.sock"), &f.dir, None).unwrap();
        let sid = "abc1234567890123";
        let program = r#"import os, tty
tty.setraw(0)
os.write(1, b'[1] Good  [2] Fine  [3] Bad  [0] Skip')
while True:
    key = os.read(0, 1)
    os.write(1, b'\x1b[2J\x1b[H> ' + key)
"#;
        let argv = ["python3".into(), "-c".into(), program.into()];
        let original = be.spawn(sid, &f.dir, &argv).unwrap();
        let wait_for = |word: &str| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(4);
            while !be.capture_input_screen(sid).unwrap().lines.iter().any(|s| s.contains(word)) {
                assert!(std::time::Instant::now() < until, "missing {word}");
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
        };
        wait_for("[0] Skip");
        be.run(&["copy-mode", "-t", sid]).unwrap();
        assert!(!be.skip_agy_survey(sid, &original).unwrap());
        be.run(&["send-keys", "-t", sid, "-X", "cancel"]).unwrap();
        let mut client = be
            .tmux_at(&be.sock)
            .args(["-C", "attach", "-t", sid])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(4);
        while !be.has_clients(sid).unwrap() {
            assert!(std::time::Instant::now() < until);
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        assert!(!be.skip_agy_survey(sid, &original).unwrap());
        drop(client.stdin.take());
        client.wait().unwrap();
        assert!(be.skip_agy_survey(sid, &original).unwrap());
        wait_for("> 0");
        assert!(!be.skip_agy_survey(sid, &original).unwrap(), "composer restored");
        be.kill_session(sid).unwrap();
        let replacement = be.spawn(sid, &f.dir, &argv).unwrap();
        wait_for("[0] Skip");
        assert!(!be.skip_agy_survey(sid, &original).unwrap(), "same session name, new pane");
        assert!(be.skip_agy_survey(sid, &replacement).unwrap());
        be.kill_server().unwrap();
    }

    /// T-2083: the server judges each key of a refusal as it sends it. An
    /// Enter goes with the cursor on that `No` row alone, so a prompt that
    /// changed after the read, `Yes` under the cursor, gets none.
    #[test]
    fn a_refusal_s_keys_are_judged_by_the_pane_as_they_are_sent() {
        let f = fixture("deny-key", "t.sock");
        let be = TmuxBackend::new(f.dir.join("t.sock"), &f.dir, None).unwrap();
        let sid = "abc1234567890124";
        // Draws what its stdin names and counts the keys it is sent.
        let program = r#"import os, tty
tty.setraw(0)
screens = {b'y': '> 1. Yes, go\r\n  2. No, cancel', b'n': '  1. Yes, go\r\n> 2. No, cancel',
           b'm': '  1. Yes, go\r\n> 2. Yes, always\r\n  3. No, cancel', b'g': 'gone'}
shown, keys = 'y', []
while True:
    os.write(1, ('\x1b[2J\x1b[H' + screens[shown.encode()] + '\r\nat ' + shown + ' keys ' + ','.join(keys) + ';').encode())
    got = os.read(0, 16)
    if got in screens: shown = got.decode()
    else: keys.append({b'\r': 'enter', b'\x1b': 'esc'}.get(got, 'down' if got.endswith(b'B') else 'other'))
"#;
        let argv = ["python3".into(), "-c".into(), program.into()];
        let pane = be.spawn(sid, &f.dir, &argv).unwrap();
        let wait_for = |word: &str| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(4);
            while !be.capture_input_screen(sid).unwrap().lines.iter().any(|s| s.contains(word)) {
                assert!(std::time::Instant::now() < until, "missing {word}");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        let show = |name: &str| {
            be.run(&["send-keys", "-t", sid, name]).unwrap();
            wait_for(&format!("at {name} "));
        };
        wait_for("at y keys ;");
        assert!(!be.deny_key(sid, &pane, DenyKey::EnterOn(2)).unwrap(), "the cursor is on Yes");
        assert!(!be.deny_key(sid, &pane, DenyKey::EnterOn(1)).unwrap(), "row 1 is no No");
        assert!(be.deny_key(sid, &pane, DenyKey::Down).unwrap());
        wait_for("keys down;");
        show("m");
        assert!(!be.deny_key(sid, &pane, DenyKey::EnterOn(2)).unwrap(), "row 2 is Yes, always");
        assert!(!be.deny_key(sid, &pane, DenyKey::EnterOn(3)).unwrap(), "not there yet");
        show("n");
        assert!(!be.deny_key(sid, "1:%99", DenyKey::EnterOn(2)).unwrap(), "another pane");
        be.run(&["copy-mode", "-t", sid]).unwrap();
        for key in [DenyKey::Escape, DenyKey::Down, DenyKey::EnterOn(2)] {
            assert!(!be.deny_key(sid, &pane, key).unwrap(), "in copy mode");
        }
        be.run(&["send-keys", "-t", sid, "-X", "cancel"]).unwrap();
        assert!(be.deny_key(sid, &pane, DenyKey::EnterOn(2)).unwrap());
        wait_for("keys down,enter;");
        assert!(be.deny_key(sid, &pane, DenyKey::Escape).unwrap());
        wait_for("keys down,enter,esc;");
        show("g");
        for key in [DenyKey::Escape, DenyKey::Down, DenyKey::EnterOn(2)] {
            assert!(!be.deny_key(sid, &pane, key).unwrap(), "the prompt is gone");
        }
        wait_for("keys down,enter,esc;");
        be.kill_server().unwrap();
    }

    #[test]
    fn an_ejected_private_client_blocks_only_through_its_attachment_second() {
        let f = fixture("agy-private-clock", "t.sock");
        let tm = TmuxBackend::new(f.dir.join("t.sock"), &f.dir, None).unwrap();
        let token = "0123456789abcdef0123456789abcdef";
        let stage = agy_stage::AgyStage::new(token, "abc1234567890123");
        stage.spawn(&tm, &f.dir, &["sleep".into(), "30".into()]).unwrap();
        let target = format!("=msmn-init-{token}");
        let client = tm.tmux_at(&tm.sock).args(["-C", "attach", "-t", &target]).output().unwrap();
        assert!(client.status.success(), "{client:?}");
        let last: u64 = tm
            .run(&[
                "display-message",
                "-p",
                "-t",
                &format!("{target}:"),
                "#{session_last_attached}",
            ])
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(!stage.private_detached_since(&tm, last));
        assert!(stage.private_detached_since(&tm, last + 1));
        tm.kill_server().unwrap();
    }

    #[test]
    fn staged_recovery_and_delivery_require_the_original_physical_pane() {
        let f = fixture("agy-stage-identity", "t.sock");
        let be = TmuxBackend::new(f.dir.join("t.sock"), &f.dir, None).unwrap();
        let public = "abc1234567890123";
        let stage = agy_stage::AgyStage::new("0123456789abcdef0123456789abcdef", public);
        let argv = ["sleep".into(), "60".into()];
        let birth = stage.spawn(&be, &f.dir, &argv).unwrap();
        stage.publish(&be).unwrap();
        assert_eq!(be.pane_key(public).unwrap(), birth);
        assert!(stage.published(&be));

        be.run(&["split-window", "-t", public, "sleep 60"]).unwrap();
        assert!(!stage.published(&be));
        assert!(stage.paste_checked(&be, "original launch", || Ok(1)).is_err());
        stage.discard(&be);
        assert_eq!(be.snapshot().unwrap().len(), 2);
        be.kill_session(public).unwrap();

        let replacement = be.spawn(public, &f.dir, &argv).unwrap();
        assert_ne!(replacement, birth);
        stage.discard(&be);
        assert_eq!(be.pane_key(public).unwrap(), replacement);
        be.kill_server().unwrap();
    }

    #[test]
    fn spawn_snapshot_kill_roundtrip() {
        if Command::new("tmux").arg("-V").output().is_err() {
            eprintln!("tmux not installed; skipping");
            return;
        }
        let f = fixture("backend-roundtrip", "t.sock");
        let dir = f.dir.clone();
        let be = TmuxBackend::new(dir.join("t.sock"), &dir, None).unwrap();
        be.spawn("abc123", &PathBuf::from("/tmp"), &["sleep".into(), "60".into()]).unwrap();
        let snap = be.snapshot().unwrap();
        assert!(snap.iter().any(|p| p.session_name == "abc123" && !p.pane_dead));
        // Dead pane preserved by remain-on-exit:
        be.spawn("dead1", &PathBuf::from("/tmp"), &["sh".into(), "-c".into(), "exit 7".into()])
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let snap = be.snapshot().unwrap();
        let d = snap.iter().find(|p| p.session_name == "dead1").unwrap();
        assert!(d.pane_dead);
        assert_eq!(d.dead_status, Some(7));
        be.kill_server().unwrap();
    }

    /// The actual bytes from Terminal.app pass through a real attached tmux
    /// client. Enter stays Enter, ESC CR becomes modified Enter, and ^] leaves
    /// the client without reaching or killing the pane. Repeat after upgrading
    /// an already-running server's bindings.
    #[test]
    fn legacy_enter_and_detach_reach_fresh_and_surviving_clients() {
        const READER: &str = r#"
import os, pathlib, select, sys, termios, time, tty
saved = termios.tcgetattr(0)
try:
    tty.setraw(0)
    pathlib.Path(sys.argv[2]).write_text('ready')
    data = b''
    until = time.monotonic() + 30
    while time.monotonic() < until:
        if select.select([0], [], [], 0.1)[0]:
            data += os.read(0, 4096)
            pathlib.Path(sys.argv[1]).write_bytes(data)
finally:
    termios.tcsetattr(0, termios.TCSADRAIN, saved)
"#;
        const CLIENT: &str = r#"
import fcntl, os, pathlib, pty, select, signal, struct, sys, termios, time
received, ready = map(pathlib.Path, sys.argv[1:3])
argv = sys.argv[3:]
pid, fd = pty.fork()
if pid == 0:
    os.environ['TERM'] = 'xterm-256color'
    os.environ.pop('TMUX', None)
    os.execv(argv[0], argv)
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack('HHHH', 24, 80, 0, 0))
reaped = False
transcript = bytearray()
def wait_for(predicate):
    until = time.monotonic() + 3
    while time.monotonic() < until:
        if predicate(): return
        if select.select([fd], [], [], 0.02)[0]:
            try: transcript.extend(os.read(fd, 65536))
            except OSError: pass
    raise AssertionError('timed out: ' + repr(bytes(transcript[-2000:])))
try:
    wait_for(lambda: ready.exists() and len(transcript) > 0)
    expected = b''
    for physical, delivered in [(b'\r', b'\r'), (b'\x1b\r', b'\x1b[27;2;13~'),
                                 (b'\x1b[27;2;13~', b'\x1b[27;2;13~')]:
        os.write(fd, physical)
        expected += delivered
        wait_for(lambda: received.exists() and len(received.read_bytes()) >= len(expected))
        assert received.read_bytes() == expected, repr(received.read_bytes())
    os.write(fd, b'\x1d')
    def detached():
        global reaped
        got, status = os.waitpid(pid, os.WNOHANG)
        if got:
            reaped = True
            assert status == 0, status
        return reaped
    wait_for(detached)
    assert received.read_bytes() == expected, 'detach leaked into the pane'
finally:
    if not reaped:
        os.kill(pid, signal.SIGTERM)
        os.waitpid(pid, 0)
    os.close(fd)
"#;
        for upgrade in [false, true] {
            let f = fixture("backend-legacy-keys", "t.sock");
            let be = TmuxBackend::new(f.dir.join("t.sock"), &f.dir, None).unwrap();
            let received = f.dir.join("received");
            let ready = f.dir.join("ready");
            be.spawn(
                "keys",
                &f.dir,
                &[
                    "python3".into(),
                    "-c".into(),
                    READER.into(),
                    received.display().to_string(),
                    ready.display().to_string(),
                ],
            )
            .unwrap();
            if upgrade {
                be.run(&["unbind-key", "-T", "root", "M-Enter"]).unwrap();
                be.set_status_left("key test").unwrap();
                be.set_status_left("key test").unwrap();
            }
            let mut argv = vec![
                "python3".into(),
                "-c".into(),
                CLIENT.into(),
                received.display().to_string(),
                ready.display().to_string(),
            ];
            argv.extend(be.attach_argv("keys"));
            f.spawn(argv, Default::default()).join().unwrap();
            assert!(!be.has_clients("keys").unwrap());
            assert!(be
                .snapshot()
                .unwrap()
                .iter()
                .any(|pane| pane.session_name == "keys" && !pane.pane_dead));
            be.kill_server().unwrap();
        }
    }

    /// Every way back to the board, through a real attached client, on a fresh
    /// server and on one that was already running when the button came
    /// (T-2162): the button, F12 and both spellings of the older keys. A click
    /// on the title or on empty bar, and a drag out of the pane that ends on
    /// the button, stay in the session.
    #[test]
    fn every_way_back_leaves_and_the_rest_of_the_bar_does_not() {
        const CLIENT: &str = r#"
import fcntl, os, pty, select, struct, sys, termios, time
argv = sys.argv[1:]
def client():
    pid, fd = pty.fork()
    if pid == 0:
        os.environ['TERM'] = 'xterm-256color'
        os.environ.pop('TMUX', None)
        os.execv(argv[0], argv)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack('HHHH', 24, 100, 0, 0))
    return pid, fd, bytearray()
def pump(c, seconds, until=lambda: False):
    end = time.monotonic() + seconds
    while time.monotonic() < end and not until():
        if select.select([c[1]], [], [], 0.02)[0]:
            try: c[2].extend(os.read(c[1], 65536))
            except OSError: time.sleep(0.02)
    return until()
gone = {}
def left(c):
    if c[0] not in gone:
        got, status = os.waitpid(c[0], os.WNOHANG)
        if got: gone[c[0]] = status
    return c[0] in gone
def attach():
    c = client()
    assert pump(c, 5, lambda: 'Back to Mesimon'.encode() in c[2]), bytes(c[2][-900:])
    pump(c, 0.2)
    return c
def click(col): return b'\x1b[<0;%d;24M\x1b[<0;%d;24m' % (col, col)
def leaves(c, what, typed):
    os.write(c[1], typed)
    assert pump(c, 5, lambda: left(c)), what + ' did not leave: ' + repr(bytes(c[2][-900:]))
    assert gone[c[0]] == 0, (what, gone[c[0]])
def stays(c, what, typed):
    os.write(c[1], typed)
    pump(c, 0.5)
    assert not left(c), what + ' left the session'
for what, typed in [('F12', b'\x1b[24~'), ('ctrl+]', b'\x1d'), ('ctrl+] extended', b'\x1b[93;5u'),
                    ('ctrl+5 extended', b'\x1b[53;5u'), ('ctrl+5 modifyOtherKeys', b'\x1b[27;5;53~'),
                    ('the first cell', click(1)), ('column 5', click(5)), ('the last cell', click(19))]:
    leaves(attach(), what, typed)
c = attach()
stays(c, 'the cell after the button', click(20))
stays(c, 'the ticket title', click(45))
stays(c, 'empty bar', click(95))
stays(c, 'a drag ending on the button',
      b'\x1b[<0;10;10M\x1b[<32;12;12M\x1b[<32;8;23M\x1b[<32;5;24M\x1b[<0;5;24m')
stays(c, 'a wheel up', b'\x1b[<64;10;10M')
leaves(c, 'the button while scrolled up', click(5))
"#;
        for upgrade in [false, true] {
            let f = fixture("backend-ways-back", "t.sock");
            let be = TmuxBackend::new(f.dir.join("t.sock"), &f.dir, None).unwrap();
            let pane = "seq 200; exec sleep 60";
            be.spawn("way", &f.dir, &["sh".into(), "-c".into(), pane.into()]).unwrap();
            if upgrade {
                // What a server from before the button holds.
                for key in ["F12", "MouseDown1StatusLeft", "C-5"] {
                    be.run(&["unbind-key", "-T", "root", key]).unwrap();
                }
                be.run(&["set-option", "-g", "status-left", " mesimon "]).unwrap();
                be.run(&["set-option", "-g", "status-right", " ^] back  "]).unwrap();
            }
            let line = format!("{} #[bold]shortlink#[nobold] \u{203a} T-4 title", conf::way_back());
            be.set_status_left(&line).unwrap();
            let shown = be.run(&["show-options", "-gv", "status-right"]).unwrap();
            assert_eq!(shown.trim(), "", "the old hint is gone");
            let mut argv = vec!["python3".into(), "-c".into(), CLIENT.into()];
            argv.extend(be.attach_argv("way"));
            f.spawn(argv, Default::default()).join().unwrap();
            assert!(!be.has_clients("way").unwrap());
            assert!(be.snapshot().unwrap().iter().any(|p| p.session_name == "way" && !p.pane_dead));
            be.kill_server().unwrap();
        }
    }

    /// T-1561: the staged session's `client-attached` hook detaches its own
    /// client by name. The hook runs on the server's global queue, where a bare
    /// `detach-client` takes the newest-active client of ANY session; a
    /// `wait-for` barrier in front of it holds the hook while the operator
    /// types, so a bare hook detaches the operator and fails this test.
    #[test]
    fn staged_attach_hook_detaches_only_the_staged_session() {
        // argv: <dir> <tag> <tmux attach argv>. Appends the client's output to
        // `<tag>.out`, types the contents of `<tag>.send` when it appears, and
        // writes the client's exit status to `<tag>.status`.
        const CLIENT: &str = r#"
import fcntl, os, pty, select, struct, sys, termios, time
d, tag, argv = sys.argv[1], sys.argv[2], sys.argv[3:]
pid, fd = pty.fork()
if pid == 0:
    os.environ['TERM'] = 'xterm-256color'
    os.environ.pop('TMUX', None)
    os.execv(argv[0], argv)
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack('HHHH', 24, 80, 0, 0))
send = os.path.join(d, tag + '.send')
deadline = time.time() + 60
while time.time() < deadline:
    if select.select([fd], [], [], 0.05)[0]:
        try: data = os.read(fd, 65536)
        except OSError: data = b''
        if data:
            with open(os.path.join(d, tag + '.out'), 'ab') as out: out.write(data)
    if os.path.exists(send):
        os.write(fd, open(send, 'rb').read())
        os.remove(send)
    got, status = os.waitpid(pid, os.WNOHANG)
    if got:
        with open(os.path.join(d, tag + '.status'), 'w') as out: out.write(str(os.waitstatus_to_exitcode(status)))
        sys.exit(0)
os.kill(pid, 15)
sys.exit(1)
"#;
        let f = fixture("backend-stage-detach", "t.sock");
        let be = TmuxBackend::new(f.dir.join("t.sock"), &f.dir, None).unwrap();
        let typed = f.dir.join("typed");
        // The operator's session name starts with the whole staged name.
        let operator_name = "msmn-init-x-operator";
        be.spawn(
            operator_name,
            &f.dir,
            &["sh".into(), "-c".into(), format!("cat > {}", typed.display())],
        )
        .unwrap();
        be.spawn_named(
            "msmn-init-x",
            &f.dir,
            &["sleep".into(), "60".into()],
            Some(("token", "public")),
        )
        .unwrap();
        // Hold the installed hook before its detach, whatever that detach is.
        let hooks = be.run(&["show-hooks", "-t", "=msmn-init-x:"]).unwrap();
        let installed = hooks
            .lines()
            .find_map(|l| l.strip_prefix("client-attached"))
            .and_then(|l| l.split_once(' '))
            .map(|(_, cmd)| cmd.trim().to_string())
            .unwrap_or_else(|| panic!("no client-attached hook: {hooks}"));
        assert!(installed.starts_with("detach-client"), "{installed}");
        be.run(&[
            "set-hook",
            "-t",
            "=msmn-init-x:",
            "client-attached",
            &format!("wait-for -S reached ; wait-for go ; {installed}"),
        ])
        .unwrap();

        let until = |what: &str, ok: &dyn Fn() -> bool| {
            for _ in 0..400 {
                if ok() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            panic!("timed out: {what}");
        };
        let status = |tag: &str| std::fs::read_to_string(f.dir.join(format!("{tag}.status"))).ok();
        let output = |tag: &str| {
            String::from_utf8_lossy(
                &std::fs::read(f.dir.join(format!("{tag}.out"))).unwrap_or_default(),
            )
            .into_owned()
        };
        let clients = || -> Vec<(String, String)> {
            be.run(&["list-clients", "-F", "#{session_name} #{client_pid}"])
                .unwrap()
                .lines()
                .filter_map(|l| l.split_once(' '))
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect()
        };
        let attach = |tag: &str, session: &str| {
            let mut argv = vec![
                "python3".into(),
                "-c".into(),
                CLIENT.into(),
                f.dir.display().to_string(),
                tag.into(),
            ];
            argv.extend(be.attach_argv(session));
            f.spawn(argv, Default::default())
        };
        let operator = attach("operator", operator_name);
        until("operator attached", &|| clients().iter().any(|c| c.0 == operator_name));
        let operator_pid =
            clients().into_iter().find(|c| c.0 == operator_name).map(|c| c.1).unwrap();
        let staged = attach("staged", "msmn-init-x");
        until("staged attached", &|| clients().iter().any(|c| c.0 == "msmn-init-x"));
        let staged_pid = clients().into_iter().find(|c| c.0 == "msmn-init-x").map(|c| c.1).unwrap();
        assert_ne!(operator_pid, staged_pid);
        // The hook has fired and waits at the barrier. The operator types now,
        // so the operator is the newest-active client when the detach resolves.
        be.run(&["wait-for", "reached"]).unwrap();
        std::fs::write(f.dir.join("operator.send"), "hello\n").unwrap();
        until("operator's keys reach its pane", &|| {
            std::fs::read_to_string(&typed).is_ok_and(|t| t.contains("hello"))
        });
        assert!(status("staged").is_none(), "the hook ran past the barrier");
        be.run(&["wait-for", "-S", "go"]).unwrap();
        until("staged client exits", &|| status("staged").is_some());
        assert_eq!(status("staged").as_deref(), Some("0"));
        assert!(
            output("staged").contains("detached (from session msmn-init-x)"),
            "{}",
            output("staged")
        );
        let left = clients();
        assert_eq!(left, vec![(operator_name.to_string(), operator_pid)], "{left:?}");
        assert!(status("operator").is_none(), "operator exited early");
        // End the operator explicitly (C-]) and see its own clean exit.
        std::fs::write(f.dir.join("operator.send"), "\x1d").unwrap();
        until("operator exits", &|| status("operator").is_some());
        assert_eq!(status("operator").as_deref(), Some("0"));
        staged.join().unwrap();
        operator.join().unwrap();
        be.kill_server().unwrap();
    }

    #[test]
    fn wheel_scrolls_three_lines_on_fresh_and_surviving_servers() {
        let f = fixture("backend-scroll", "t.sock");
        let be = TmuxBackend::new(f.dir.join("t.sock"), &f.dir, None).unwrap();
        be.spawn("scroll", &f.dir, &["sleep".into(), "60".into()]).unwrap();
        // A key's line from its whole table: `list-keys -T <table> <key>`
        // prints nothing on tmux 3.7c (T-1019).
        let binding_of = |table: &str, key: &str| {
            let listing = be.run(&["list-keys", "-T", table]).unwrap();
            listing
                .lines()
                .find(|l| l.split_whitespace().take(4).eq(["bind-key", "-T", table, key]))
                .unwrap_or_default()
                .to_string()
        };
        let assert_bindings = || {
            for table in ["copy-mode", "copy-mode-vi"] {
                for (key, direction) in [("WheelUpPane", "up"), ("WheelDownPane", "down")] {
                    let binding = binding_of(table, key);
                    assert!(
                        binding.contains("select-pane")
                            && binding.contains("send-keys")
                            && binding.contains("-N 3 ")
                            && binding.contains("-X")
                            && binding.trim_end().ends_with(&format!("scroll-{direction}")),
                        "{binding}"
                    );
                }
            }
        };
        assert_bindings();
        // Simulate a server born with the old defaults, then reload twice:
        // the upgrade must cover both key tables and be idempotent.
        for table in ["copy-mode", "copy-mode-vi"] {
            for (key, direction) in [("WheelUpPane", "up"), ("WheelDownPane", "down")] {
                be.run(&[
                    "bind-key",
                    "-T",
                    table,
                    key,
                    &format!("select-pane; send-keys -N 5 -X scroll-{direction}"),
                ])
                .unwrap();
            }
        }
        be.install_scroll_bindings().unwrap();
        be.install_scroll_bindings().unwrap();
        assert_bindings();
        // Applications still receive their mouse events through tmux's
        // root binding, rather than being forced into history scrolling.
        assert!(binding_of("root", "WheelUpPane").contains("send-keys -M"));
        be.kill_server().unwrap();
    }

    /// The measured tmux behaviour `set_path` rests on, pinned so a future
    /// tmux bump cannot change it silently: a pane's `PATH` comes from the
    /// CLIENT that spawned it. (The other half of the old measurement — that
    /// `-e PATH=…` never reaches the child — no longer matters: nothing
    /// travels through `-e` any more.)
    #[test]
    fn a_panes_path_is_the_clients() {
        if Command::new("tmux").arg("-V").output().is_err() {
            eprintln!("tmux not installed; skipping");
            return;
        }
        let f = fixture("backend-env", "t.sock");
        let dir = f.dir.clone();
        let mut be = TmuxBackend::new(dir.join("t.sock"), &dir, None).unwrap();
        be.set_path(Some("/CLIENT-SENTINEL/bin:/usr/bin:/bin".into()));
        be.spawn("envpr1", &PathBuf::from("/tmp"), &["/usr/bin/env".into()]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(400));
        let pane = be.capture_tail("envpr1", 200).unwrap().join("\n");
        be.kill_server().unwrap();

        assert!(
            pane.contains("/CLIENT-SENTINEL/bin"),
            "the pane must take PATH from the client env:\n{pane}"
        );
    }

    #[test]
    fn an_empty_path_override_is_refused_rather_than_breaking_every_lookup() {
        // No tmux is started here, so no supervisor: a private dir is enough.
        let dir = std::env::temp_dir().join(format!("msmn-path-refusal-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut be = TmuxBackend::new(dir.join("t2.sock"), &dir, None).unwrap();
        be.set_path(Some("   ".into()));
        assert!(be.path.is_none());
        be.set_path(Some("/a/bin".into()));
        assert_eq!(be.path.as_deref(), Some("/a/bin"));
        be.set_path(None);
        assert!(be.path.is_none());
        std::fs::remove_dir_all(&dir).ok();
    }
}
