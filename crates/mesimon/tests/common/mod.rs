//! Shared e2e harness: the tmux precondition, the line-protocol client every
//! test speaks to a supervised daemon with, and the `mesimon hook` sender.
//!
//! Each e2e used to carry its own copy of the client (fifteen of them, byte
//! identical structs, method sets that had drifted apart). A new e2e now
//! starts at `use crate::common::*;` instead of sixty pasted lines. The files
//! sit in six area directories, one binary each (`tests/CLAUDE.md`, T-1197).

// Integration-test crate: `allow-unwrap-in-tests` only reaches items marked
// #[test], not the helpers beside them, so the D26 exemption is stated here.
// Every test binary compiles this module and none uses all of it.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command as Proc, Stdio};
use std::time::{Duration, Instant};

use mesimon_core::board::{Board, SessionKind, SessionState, WorkspaceStrategy};
use mesimon_core::command::{
    AgentBoardView, AgentTicketView, Command, CrownTouch, Deliver, Envelope, Event, ExternalItem,
    GraceItem, Pending, RepoGit, Resources, Response, TerminalItem, WorktreeItem,
};
use mesimon_core::diff::FileEntry;
use mesimon_core::Principal;
use serde_json::{json, Value};

#[path = "../../../../ci/test_support.rs"]
pub mod support;

pub mod trace;

// Also used by the paid relay's product tests, compiled from its own repository
// beside this one: there `MESIMON_CORE_DIR` (its `.cargo/config.toml`) names
// this checkout, and those tests build mesimon first.
pub fn mesimon_binary() -> &'static str {
    static BIN: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    BIN.get_or_init(|| {
        if let Some(bin) = option_env!("CARGO_BIN_EXE_mesimon") {
            return bin.to_string();
        }
        let core = option_env!("MESIMON_CORE_DIR")
            .unwrap_or(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."));
        format!("{core}/target/debug/mesimon")
    })
}

/// The seams the daemon reads and an e2e sets. The child's environment is
/// built by `set_env` / `Harness::boot_with_env`, and every `MESIMON_*` in the
/// TEST PROCESS is dropped on the way — so `TestFixture::new` refuses to start
/// while one of these is set there: a test that set it with
/// `std::env::set_var` (the recipe until 2026-09-05) would otherwise run its
/// daemon on default timings and pass, or fail, for the wrong reason.
pub const DAEMON_SEAMS: &[&str] = &[
    "MESIMON_AGY_BIN",
    "MESIMON_AGY_HOME",
    "MESIMON_ARCHIVE_SUGGEST_MS",
    "MESIMON_ASYNC_HOOK_CAP_MS",
    "MESIMON_CLAUDE_BIN",
    "MESIMON_CLAUDE_HOME",
    "MESIMON_CLAUDE_ROAD",
    "MESIMON_COMPOSER_WAIT_MS",
    "MESIMON_DAEMON_BIN",
    "MESIMON_DAEMON_EXE",
    "MESIMON_DETACHED",
    "MESIMON_FAKE_BUILD",
    "MESIMON_HOOK_BIN",
    "MESIMON_NO_TAG_SEED",
    "MESIMON_PANE_QUIET_MS",
    "MESIMON_PINGPONG_MS",
    "MESIMON_RECORD_TRACE",
    "MESIMON_SERVER_GUARD_TICKS",
    "MESIMON_TEST_SESSION_SAVE_GATE",
    "MESIMON_SLEEP_MIN_AGE_MS",
    "MESIMON_INACTIVITY_PARK_TICKS",
    "MESIMON_INACTIVITY_MINUTE_MS",
    "MESIMON_MOD_BRIDGE_WAIT_MS",
    "MESIMON_RIG_NO_FLAGS",
    "MESIMON_SEAT_AWAKE_MS",
    "MESIMON_TEST_SEAT_HOLD",
    "MESIMON_TEST_WAKE_HOLD_MS",
    "MESIMON_WT_REFRESH_TICKS",
];

/// The road this run's daemons launch Claude on (T-574): `MESIMON_TEST_ROAD`
/// in the TEST process, `hooks` unless it says `mod`. The suite's second pass
/// sets it; the daemon gets `MESIMON_CLAUDE_ROAD` from `TestFixture`, never
/// `auto` (a stub must never be probed as Claude Code), and under `mod`
/// every stub is wrapped so the stand-in engine runs beside it and every
/// `hook_send` sends the mod's twin first.
pub fn test_road() -> &'static str {
    match std::env::var("MESIMON_TEST_ROAD").as_deref() {
        Ok("mod") => "mod",
        _ => "hooks",
    }
}

/// The in-pane half of the stand-in engine for the mod road (T-574).
pub const FAKE_CLAUDE_MOD: &str = include_str!("fake_claude_mod.py");

/// The stand-in for Codex's runtime (T-846), staged by [`TestFixture::fake_codex`].
const FAKE_CODEX: &str = include_str!("fake_codex_runtime.py");

/// A test's mark that its stub runs the stand-in engine beside it whatever
/// road the daemon's seam names (`TestFixture::spawn`); never in a child's
/// environment.
pub const FAKE_MOD: &str = "MESIMON_TEST_FAKE_MOD";

/// Test configuration is per child, never process-global. In particular a
/// missing stub must not launch the developer's installed, authenticated agent.
pub struct TestFixture {
    pub dir: PathBuf,
    owner: support::Fixture,
    env: std::cell::RefCell<std::collections::BTreeMap<String, String>>,
}

impl TestFixture {
    pub fn new(name: &str) -> Self {
        let stray: Vec<&str> =
            DAEMON_SEAMS.iter().copied().filter(|k| std::env::var_os(k).is_some()).collect();
        assert!(
            stray.is_empty(),
            "{stray:?} is set in the test process, where the daemon (a child now) would never \
             see it: pass it through Harness::boot_with_env or fixture.set_env instead"
        );
        let owner =
            support::Fixture::new(name, &mesimon_backend_tmux::tmux_bin().to_string_lossy());
        let dir = owner.dir.clone();
        let env = std::env::vars()
            .filter(|(key, _)| {
                !key.starts_with("MESIMON_")
                    || matches!(
                        key.as_str(),
                        "MESIMON_TMUX_BIN" | "MESIMON_CI" | "MESIMON_TEST_RUN"
                    )
            })
            .collect();
        let fixture = Self { dir, owner, env: std::cell::RefCell::new(env) };
        let stub = fixture.dir.join("default-agent.sh");
        std::fs::write(&stub, "#!/bin/sh\nexec sleep 120\n").unwrap();
        std::fs::set_permissions(&stub, std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .unwrap();
        let shell_home = fixture.dir.join("home");
        std::fs::create_dir(&shell_home).unwrap();
        fixture.set_env("HOME", &shell_home);
        fixture.set_env("SHELL", "/bin/sh");
        fixture.set_env("MESIMON_HOOK_BIN", mesimon_binary());
        fixture.set_env("MESIMON_CLAUDE_BIN", &stub);
        fixture.set_env("MESIMON_CLAUDE_HOME", fixture.dir.join("claude-home"));
        fixture.set_env("MESIMON_AGY_BIN", fixture.dir.join("no-such-agy"));
        fixture.set_env("CODEX_HOME", fixture.dir.join("codex-home"));
        fixture.set_env("MESIMON_CLAUDE_ROAD", test_road());
        fixture
    }

    pub fn set_env(&self, key: &str, value: impl AsRef<std::ffi::OsStr>) {
        self.env
            .borrow_mut()
            .insert(key.into(), value.as_ref().to_str().expect("test env is UTF-8").into());
    }

    /// The next daemon's Codex is the stand-in, and no road leads to an
    /// installed one.
    pub fn fake_codex(&self) {
        let runtime = self.dir.join("fake-codex-runtime.py");
        std::fs::write(&runtime, FAKE_CODEX).unwrap();
        std::fs::set_permissions(&runtime, std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .unwrap();
        self.set_env("MESIMON_CODEX_RUNTIME_BIN", runtime);
        self.set_env("MESIMON_CODEX_BIN", self.dir.join("must-not-launch-real-codex"));
        self.set_env("MESIMON_CODEX_HOME", self.dir.join("synthetic-codex-home"));
    }

    pub fn paths(&self, repo: &Path) -> mesimon_daemon::Paths {
        let mut paths = mesimon_daemon::Paths::for_repo(repo).unwrap();
        paths.state_dir = PathBuf::from(&self.env.borrow()["HOME"])
            .join(".local/state/mesimon")
            .join(&paths.proj16);
        self.owner.register(repo, Some(&paths.state_dir), Some(&paths.rt_dir), &paths.tmux_sock());
        paths
    }

    pub fn daemon(&self, repo: &Path) -> support::TestProcess {
        self.spawn(vec![
            mesimon_binary().into(),
            "daemon".into(),
            "--repo".into(),
            repo.to_str().unwrap().into(),
        ])
    }

    pub fn spawn(&self, argv: Vec<String>) -> support::TestProcess {
        let mut env = self.env.borrow().clone();
        // Under the mod road a daemon's Claude panes run the stand-in engine
        // beside the stub (T-574). Wrapped on this spawn's copy of the env,
        // so a restart wraps the original once, never a wrapper. A test on
        // `auto` that wants the engine beside its stub all the same (T-650:
        // a mod that loads and hears nothing) says so with `FAKE_MOD`, a
        // mark the harness alone reads.
        let fake_mod = env.remove(FAKE_MOD).is_some();
        if argv.get(1).map(String::as_str) == Some("daemon")
            && (fake_mod || env.get("MESIMON_CLAUDE_ROAD").map(String::as_str) == Some("mod"))
        {
            if let Some(stub) = env.get("MESIMON_CLAUDE_BIN").cloned() {
                env.insert("MESIMON_CLAUDE_BIN".into(), self.wrap_for_mod(&stub));
            }
        }
        self.owner.spawn(argv, env)
    }

    /// A launcher that starts `fake_claude_mod.py` in the background, its
    /// output to a file (never the pane, where it would cover the composer),
    /// and then execs the stub as the pane's process, so the engine's parent
    /// is the stand-in for Claude Code.
    fn wrap_for_mod(&self, stub: &str) -> String {
        static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let engine = self.dir.join("fake_claude_mod.py");
        if !engine.exists() {
            std::fs::write(&engine, FAKE_CLAUDE_MOD).unwrap();
        }
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let wrap = self.dir.join(format!("claude-mod-wrap-{n}.sh"));
        let quote = |p: &str| format!("'{}'", p.replace('\'', "'\\''"));
        // The engine types a `submit` into its own pane (T-575) through the
        // tmux build the server runs: a client of another build is refused.
        let tmux_bin = mesimon_backend_tmux::tmux_bin().display().to_string();
        std::fs::write(
            &wrap,
            format!(
                "#!/bin/sh\nMESIMON_FAKE_TMUX={} python3 {} >>{} 2>&1 </dev/null &\nexec {} \"$@\"\n",
                quote(&tmux_bin),
                quote(&engine.display().to_string()),
                quote(&self.dir.join("fake-mod.log").display().to_string()),
                quote(stub),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&wrap, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        wrap.display().to_string()
    }

    pub fn remove_env(&self, key: &str) {
        self.env.borrow_mut().remove(key);
    }

    /// The environment a child is given, for a test that starts the real
    /// binary in a terminal of its own (T-2134).
    pub fn env(&self) -> std::collections::BTreeMap<String, String> {
        self.env.borrow().clone()
    }
}

/// True when the test may proceed.
///
/// Every e2e used to carry its own copy of "tmux missing? print and return",
/// which meant a machine without tmux ran almost nothing and still reported a
/// fully green suite — a release gate that certifies nothing. Locally the skip
/// is still the right behaviour; in CI, `MESIMON_REQUIRE_TMUX=1` turns it into
/// a hard failure so a green run means the tests actually ran.
pub fn require_tmux() -> bool {
    if Proc::new(mesimon_backend_tmux::tmux_bin()).arg("-V").output().is_ok() {
        return true;
    }
    assert!(
        std::env::var_os("MESIMON_REQUIRE_TMUX").is_none(),
        "tmux is required (MESIMON_REQUIRE_TMUX=1) but is not installed",
    );
    eprintln!("tmux not installed; skipping");
    false
}

/// One connection to `orch.sock`, speaking the newline-delimited JSON protocol.
pub struct TestClient {
    pub write: UnixStream,
    pub read: BufReader<UnixStream>,
}

/// The part of a dialog's handle (T-2036) that names whose it is: the session
/// and the provider's own id. What the dialog shows follows it.
fn dialog_name(session: uuid::Uuid, raw: &str) -> String {
    let named = format!("{session}\u{0}{raw}");
    format!("dialog:{:016x}", mesimon_core::text::fnv1a(named.bytes()))
}

/// Whether `needs_you.request` is the handle of `session`'s dialog `raw`.
pub fn names_dialog(request: &Option<String>, session: uuid::Uuid, raw: &str) -> bool {
    request.as_deref().is_some_and(|r| r.starts_with(&dialog_name(session, raw)))
}

impl TestClient {
    /// Retries for up to 5 s: the socket file exists from `bind` a moment
    /// before `listen` is accepting on it, and a test that restarts the daemon
    /// mid-run connects into that window on a slower runner.
    pub fn connect(sock: &Path) -> Self {
        Self::try_connect(sock, Duration::from_secs(5)).expect("daemon never accepted")
    }

    /// `connect` that gives up quietly: for teardown, where the daemon may
    /// already be gone.
    pub fn try_connect(sock: &Path, timeout: Duration) -> Option<Self> {
        let deadline = Instant::now() + timeout;
        let stream = loop {
            match UnixStream::connect(sock) {
                Ok(s) => break s,
                Err(_) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(_) => return None,
            }
        };
        mesimon_backend_tmux::set_clofork(&stream).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let read = BufReader::new(mesimon_backend_tmux::try_clone_clofork(&stream).unwrap());
        Some(Self { write: stream, read })
    }

    /// Send as a person (`Principal::Local`) and wait for the reply.
    pub fn request(&mut self, command: Command) -> Response {
        self.send(Principal::Local, command)
    }

    /// Send as any principal and wait for the reply. Events interleave on a
    /// subscribed connection; they are skipped here. A crowned session's
    /// first call comes back with the crown's rules beside it (T-930); this
    /// hands back the call's own answer, and `send_raw` the whole of it.
    pub fn send(&mut self, principal: Principal, command: Command) -> Response {
        match self.send_raw(principal, command) {
            Response::CrownRules { inner, .. } => *inner,
            other => other,
        }
    }

    /// `send` with the crown's rules left on (T-930).
    pub fn send_raw(&mut self, principal: Principal, command: Command) -> Response {
        let name = command.wire_name();
        self.send_result(principal, command)
            .unwrap_or_else(|error| panic!("daemon response to {name}: {error}"))
    }

    /// `send` that reports a dead connection instead of panicking. Every
    /// pasted copy of this loop spun forever on EOF — the daemon's listener
    /// thread outlives its shutdown, so a late connect succeeds and then
    /// closes — which is why the harness's teardown uses this one.
    pub fn try_send(&mut self, principal: Principal, command: Command) -> Option<Response> {
        match self.send_result(principal, command).ok()? {
            Response::CrownRules { inner, .. } => Some(*inner),
            other => Some(other),
        }
    }

    /// `try_send` that gives up after `within` without an answer, then puts
    /// the connection's usual 10 s back.
    pub fn try_send_within(
        &mut self,
        principal: Principal,
        command: Command,
        within: Duration,
    ) -> Option<Response> {
        self.read.get_ref().set_read_timeout(Some(within)).unwrap();
        let response = self.try_send(principal, command);
        self.read.get_ref().set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        response
    }

    /// One bare envelope on the connection, its answer left unread.
    pub fn post(&mut self, principal: Principal, command: Command) {
        let env = Envelope { principal, command };
        writeln!(self.write, "{}", serde_json::to_string(&env).unwrap()).unwrap();
    }

    fn send_result(&mut self, principal: Principal, command: Command) -> std::io::Result<Response> {
        self.send_capable(principal, command, false)
    }

    pub fn send_capable(
        &mut self,
        principal: Principal,
        command: Command,
        focus_v1: bool,
    ) -> std::io::Result<Response> {
        let env = Envelope { principal, command };
        let wire = mesimon_core::command::WireRequest {
            setup_v1: false,
            focus_v1,
            envelope: env,
            mcp_protocol: mesimon_core::command::MCP_PROTOCOL,
        };
        writeln!(self.write, "{}", serde_json::to_string(&wire).unwrap())?;
        loop {
            let mut buf = String::new();
            if self.read.read_line(&mut buf)? == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "connection closed before response",
                ));
            }
            match serde_json::from_str::<Response>(&buf) {
                Ok(response) => return Ok(response),
                Err(_) if serde_json::from_str::<Event>(&buf).is_ok() => {}
                Err(error) => {
                    return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, error))
                }
            }
        }
    }

    /// A ticket on TODO in the board's default workspace (T-875).
    pub fn create_ticket(&mut self, title: &str) -> ulid::Ulid {
        match self.request(Command::CreateTicket {
            column: "TODO".into(),
            title: title.into(),
            workspace: None,
            tier: None,
        }) {
            Response::Created { id, .. } => id,
            other => panic!("create: {other:?}"),
        }
    }

    /// A Claude session on `ticket`, its launch words unsent (T-875).
    pub fn spawn_claude(&mut self, ticket: ulid::Ulid) -> uuid::Uuid {
        match self.request(Command::SpawnSession {
            ticket,
            kind: mesimon_core::board::SessionKind::Claude,
            submit_prompt: false,
            plan: false,
        }) {
            Response::Spawned { id, .. } => id,
            other => panic!("spawn: {other:?}"),
        }
    }

    /// `id`'s short key, the name an agent's keyed tools take.
    pub fn key_of(&mut self, id: ulid::Ulid) -> String {
        self.board().ticket(id).unwrap().short_key.clone()
    }

    /// `session`'s `get_ticket` of `key` (not full), or the refusal's words.
    pub fn agent_read(
        &mut self,
        session: uuid::Uuid,
        key: &str,
    ) -> Result<AgentTicketView, String> {
        match self.send(
            Principal::Agent { session },
            Command::AgentReadTicket { key: key.into(), full: false, plan: false },
        ) {
            Response::AgentTicket { ticket } => Ok(ticket),
            Response::Err { message } => Err(message),
            other => panic!("read {key}: {other:?}"),
        }
    }

    /// The board's handle (T-2036) for the dialog the agent of `key` stands
    /// at, where the provider's id of it is `raw`; the handle a gone dialog
    /// `raw` would have had, where it is another or none. Off that agent's
    /// own read, so the crown has read nothing for it.
    pub fn dialog(&mut self, key: &str, raw: &str) -> String {
        let board = self.board();
        let ticket = board.tickets.iter().find(|t| t.short_key == key).expect("its ticket").id;
        let Some(session) = board.live_agent(ticket).map(|s| s.id) else { return raw.into() };
        let stands = self.agent_read(session, key).ok().and_then(|v| v.needs_you?.request);
        match stands {
            Some(handle) if handle.starts_with(&dialog_name(session, raw)) => handle,
            _ => format!("{}-00000000", dialog_name(session, raw)),
        }
    }

    /// The crown's `start_agent` on `key` in `workspace`, judged against a
    /// fresh read's stamp: no plan, no tier, no expectation.
    pub fn crown_start(&mut self, crown: uuid::Uuid, key: &str, workspace: &str) -> Response {
        let v = self.agent_read(crown, key).unwrap();
        self.send(
            Principal::Agent { session: crown },
            Command::AgentStartTicket {
                key: key.into(),
                seen: v.seen,
                plan: false,
                tier: None,
                workspace: Some(workspace.into()),
                expect_secs: None,
            },
        )
    }

    /// The crown's `ask_agent` on `key`, judged against a fresh read's stamp.
    pub fn crown_ask(
        &mut self,
        crown: uuid::Uuid,
        key: &str,
        text: &str,
        deliver: Deliver,
        expect_secs: Option<u64>,
    ) -> Response {
        let v = self.agent_read(crown, key).unwrap();
        self.send(
            Principal::Agent { session: crown },
            Command::AgentAskTicket {
                key: key.into(),
                text: text.into(),
                seen: v.seen,
                plan: false,
                deliver,
                expect_secs,
            },
        )
    }

    /// The cards the crown's writes touched, as the snapshot carries them.
    pub fn crown_touches(&mut self) -> Vec<CrownTouch> {
        match self.request(Command::Snapshot) {
            Response::Board { crown_touches, .. } => crown_touches,
            other => panic!("snapshot: {other:?}"),
        }
    }

    /// `session`'s `list_board`.
    pub fn crown_board(&mut self, session: uuid::Uuid) -> AgentBoardView {
        match self.send(Principal::Agent { session }, Command::AgentListBoard) {
            Response::AgentBoard { board } => board,
            other => panic!("list_board: {other:?}"),
        }
    }

    /// The crown's `sleep_agent` on `key`, judged against a fresh read's stamp.
    pub fn crown_sleep(&mut self, crown: uuid::Uuid, key: &str) -> Response {
        let v = self.agent_read(crown, key).unwrap();
        self.send(
            Principal::Agent { session: crown },
            Command::AgentSleepTicket { key: key.into(), seen: v.seen },
        )
    }

    /// A person's prompt to `ticket`'s agent, every option off.
    pub fn prompt(&mut self, ticket: ulid::Ulid, text: &str) -> Response {
        self.request(Command::PromptSession {
            ticket,
            text: text.into(),
            queued: false,
            immediately: false,
            accept_plan: false,
            plan: false,
            tier: None,
            recipient: None,
            resend: false,
            uploads: Vec::new(),
        })
    }

    /// A fresh snapshot's board.
    pub fn board(&mut self) -> Board {
        board_of(self.request(Command::Snapshot))
    }

    /// `id`'s record off a fresh snapshot; a session the board does not hold
    /// is a panic.
    pub fn record(&mut self, id: uuid::Uuid) -> mesimon_core::board::SessionRecord {
        self.board().sessions.into_iter().find(|s| s.id == id).expect("session record")
    }

    /// One ticket's records, an archived ticket's parked ones included: the
    /// snapshot leaves those out (T-804).
    pub fn sessions_of(&mut self, ticket: ulid::Ulid) -> Vec<mesimon_core::board::SessionRecord> {
        match self.request(Command::TicketSessions { ticket }) {
            Response::Sessions { sessions, .. } => sessions,
            other => panic!("ticket_sessions: {other:?}"),
        }
    }

    /// The archived tickets, newest archive first: the snapshot leaves them
    /// out (T-842).
    pub fn archived(&mut self) -> Vec<mesimon_core::board::Ticket> {
        match self.request(Command::ArchivedTickets) {
            Response::Tickets { tickets, .. } => tickets,
            other => panic!("archived_tickets: {other:?}"),
        }
    }

    /// A ticket by id, on the board or archived (T-842); `None` is deleted.
    pub fn ticket_any(&mut self, id: ulid::Ulid) -> Option<mesimon_core::board::Ticket> {
        self.board()
            .ticket(id)
            .cloned()
            .or_else(|| self.archived().into_iter().find(|t| t.id == id))
    }

    /// Whether `id` is archived (T-842): off the board and in the archive.
    /// Panics on a ticket that is neither, as `board.ticket(id).unwrap()` did.
    pub fn is_archived(&mut self, id: ulid::Ulid) -> bool {
        self.ticket_any(id).unwrap_or_else(|| panic!("no such ticket {id}")).is_archived()
    }

    /// Let `column` take new tickets (T-764), for a test that mints straight
    /// into a column the template closes (IN PROGRESS, REVIEW).
    pub fn open_to_new(&mut self, column: &str) {
        let mut settings = self.board().column(column).expect("column").settings.clone();
        settings.refuses_new = false;
        let r = self.request(Command::SetColumnSettings { name: column.into(), settings });
        assert!(matches!(r, Response::Ok), "{r:?}");
    }

    /// Swallow any already-queued pushes so the next wait sees only new ones.
    pub fn drain_events(&mut self) {
        while self.next_event(Duration::from_millis(300)).is_some() {}
    }

    /// Wait for one pushed event (no request outstanding).
    pub fn next_event(&mut self, timeout: Duration) -> Option<Event> {
        let deadline = Instant::now() + timeout;
        self.write.set_nonblocking(false).unwrap();
        self.read.get_ref().set_read_timeout(Some(timeout)).unwrap();
        while Instant::now() < deadline {
            let mut buf = String::new();
            match self.read.read_line(&mut buf) {
                Ok(0) => return None,
                Ok(_) => {
                    if let Ok(ev) = serde_json::from_str::<Event>(&buf) {
                        return Some(ev);
                    }
                }
                Err(_) => return None,
            }
        }
        None
    }

    /// `ticket`'s `!` terminal, as the board lists it.
    pub fn terminal(&mut self, ticket: ulid::Ulid) -> Option<TerminalItem> {
        match self.request(Command::Snapshot) {
            Response::Board { terminals, .. } => {
                terminals.into_iter().find(|t| t.ticket == Some(ticket))
            }
            other => panic!("expected a board, got {other:?}"),
        }
    }

    /// `x` on the terminal row the board drew, once its shell is through its
    /// startup.
    pub fn close_terminal(&mut self, ticket: ulid::Ulid) {
        let pane_key = self.terminal(ticket).unwrap().pane_key.unwrap();
        wait_until_says(
            Duration::from_secs(10),
            "the terminal to close",
            || self.request(Command::CloseTerminal { ticket, pane_key: pane_key.clone() }),
            |r| matches!(r, Response::Ok),
        );
    }

    /// Poll until `id` reaches a state the predicate accepts, or give up.
    pub fn await_state(
        &mut self,
        id: uuid::Uuid,
        what: &str,
        ok: impl Fn(&SessionState) -> bool,
    ) -> SessionState {
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut last = SessionState::unknown();
        while Instant::now() < deadline {
            last = self.record(id).state;
            if ok(&last) {
                return last;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        panic!("session never reached {what}; stuck at {last:?}");
    }
}

pub fn board_of(resp: Response) -> Board {
    match resp {
        Response::Board { board, .. } => board,
        other => panic!("expected board, got {other:?}"),
    }
}

pub fn board_and_grace_of(resp: Response) -> (Board, Vec<GraceItem>) {
    match resp {
        Response::Board { board, grace, .. } => (board, grace),
        other => panic!("expected board, got {other:?}"),
    }
}

pub fn snapshot_of(resp: Response) -> (Board, Resources) {
    match resp {
        Response::Board { board, resources, .. } => (board, resources),
        other => panic!("expected board, got {other:?}"),
    }
}

pub fn err_containing(resp: Response, needle: &str) {
    match resp {
        Response::Err { message } => {
            assert!(message.contains(needle), "expected {needle:?} in {message:?}")
        }
        other => panic!("expected refusal containing {needle:?}, got {other:?}"),
    }
}

/// Run the real `mesimon hook` binary against `sock` as Claude Code would.
pub fn hook_send(sock: &Path, session: &str, event: &str, body: &str) {
    hook_send_with(sock, session, event, None, body);
}

/// `hook_send` with a `--reason`. Asserts the observer's two invariants on
/// every call: exit 0, and nothing on stdout (stdout lands in the agent's
/// context).
pub fn hook_send_with(sock: &Path, session: &str, event: &str, reason: Option<&str>, body: &str) {
    hook_send_from_pane(sock, session, event, reason, None, body);
}

/// `hook_send_with` from a named tmux pane (`--pane <server pid>:%N`): what
/// a frame from inside a pane carries through `TMUX` and `TMUX_PANE`. The
/// test process is outside every pane, so a straggler from the OLD pane is
/// spelled here (T-245).
pub fn hook_send_from_pane(
    sock: &Path,
    session: &str,
    event: &str,
    reason: Option<&str>,
    pane: Option<&str>,
    body: &str,
) {
    // A synthetic first prompt consumes the stub's launch title.
    if event == "UserPromptSubmit" && pane.is_none() {
        if let Ok(id) = uuid::Uuid::parse_str(session) {
            let _ = std::fs::write(sock.with_file_name(format!("turn-{id}")), []);
        }
    }
    // The mod sees every hook-set event before the command hook does, and
    // relays it: the stand-in engine's relay half (T-574). Both are sent on
    // both passes, and the daemon takes one (T-577): the mod's for a pane
    // that reports through it alone, the hook set's for every other. So a
    // test that pins a road, either one, reads the same under both passes.
    if mesimon_core::road::RELAYED_EVENTS.contains(&event) {
        let twin = mod_body(event, body);
        hook_send_road(sock, session, event, reason, pane, &twin, Some("mod"));
    }
    hook_send_road(sock, session, event, reason, pane, body, None);
}

/// What the mod relays for `body`: the payload itself, except `PreToolUse`,
/// which the mod rebuilds from the tool envelope (`register.ts`'s
/// `preToolUseBody`): the tool, its id, its input, and a subagent's id.
pub fn mod_body(event: &str, body: &str) -> String {
    if event != "PreToolUse" {
        return body.to_string();
    }
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    let mut rebuilt = serde_json::json!({
        "hook_event_name": "PreToolUse",
        "tool_name": v.get("tool_name"),
        "tool_use_id": v.get("tool_use_id"),
        "tool_input": v.get("tool_input"),
    });
    if let Some(agent) = v.get("agent_id").filter(|a| a.is_string()) {
        rebuilt["agent_id"] = agent.clone();
    }
    rebuilt.to_string()
}

/// `hook_send_with` from inside a tmux the seat never had (T-1418): the
/// hook process is given `TMUX` and `TMUX_PANE` of its own, as a hook run
/// from a test runner's pane or a nested tmux inherits them, so the frame's
/// pane key is `<server pid>:<pane>` of that other server whatever the test
/// process itself was started under. Twinned on the mod road as
/// `hook_send_from_pane` is.
pub fn hook_send_in_tmux(
    sock: &Path,
    session: &str,
    event: &str,
    reason: Option<&str>,
    (tmux, tmux_pane): (&str, &str),
    body: &str,
) {
    let env = [("TMUX", tmux), ("TMUX_PANE", tmux_pane)];
    if mesimon_core::road::RELAYED_EVENTS.contains(&event) {
        let twin = mod_body(event, body);
        hook_run(sock, session, event, reason, None, &twin, Some("mod"), &env);
    }
    hook_run(sock, session, event, reason, None, body, None, &env);
}

/// One frame through the real hook binary, on one road (`None` is the hook
/// set's), and nothing else: no twin.
pub fn hook_send_road(
    sock: &Path,
    session: &str,
    event: &str,
    reason: Option<&str>,
    pane: Option<&str>,
    body: &str,
    road: Option<&str>,
) {
    hook_run(sock, session, event, reason, pane, body, road, &[]);
}

#[allow(clippy::too_many_arguments)]
fn hook_run(
    sock: &Path,
    session: &str,
    event: &str,
    reason: Option<&str>,
    pane: Option<&str>,
    body: &str,
    road: Option<&str>,
    env: &[(&str, &str)],
) {
    let mut cmd = Proc::new(mesimon_binary());
    cmd.envs(env.iter().copied());
    cmd.args(["hook", "--sock"]).arg(sock).args(["--session", session, "--event", event]);
    if let Some(r) = reason {
        cmd.args(["--reason", r]);
    }
    if let Some(p) = pane {
        cmd.args(["--pane", p]);
    }
    if let Some(r) = road {
        cmd.args(["--road", r]);
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn hook");
    child.stdin.take().unwrap().write_all(body.as_bytes()).unwrap();
    let out = child.wait_with_output().expect("hook exit");
    assert!(out.status.success(), "hook must exit 0");
    assert!(out.stdout.is_empty(), "hook must never write stdout");
}

/// Poll `f` until it holds, or panic naming `what`.
/// Ask for the external census and wait for it to land (T-437): the reply
/// carries the *previous* answer with `external_scanning` set, and the
/// walk's result rides the next snapshots.
pub fn rescan_external(c: &mut TestClient) -> Vec<ExternalItem> {
    match c.request(Command::RescanExternal) {
        Response::Board { .. } => {}
        other => panic!("rescan: {other:?}"),
    }
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        match c.request(Command::Snapshot) {
            Response::Board { external, external_scanning: false, .. } => return external,
            Response::Board { .. } => {}
            other => panic!("snapshot after rescan: {other:?}"),
        }
        assert!(Instant::now() < deadline, "the external census never landed");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Waits for the composer a stub paints in `sid`'s pane (T-961): a stub's
/// first exec can be held by Gatekeeper for a second (T-738), and a command
/// (`!`, `/`) on a seat this young goes only into a box read empty, so a
/// test that sends one waits for the box first, as a person sees it.
pub fn wait_composer(h: &Harness, sid: uuid::Uuid) {
    let sid16: String = sid.simple().to_string().chars().take(16).collect();
    let sock = h.paths.tmux_sock();
    wait_until(Duration::from_secs(15), "the stub's composer", || {
        tmux(&sock)
            .args(["capture-pane", "-p", "-t", &sid16])
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains('❯'))
    });
}

pub fn wait_until(timeout: Duration, what: &str, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// `wait_until` for a fact the board reads off a value (T-937): `read`
/// polls it, `done` judges it, and a timeout says the last value read, so
/// a red names the state it stopped in.
pub fn wait_until_says<T: std::fmt::Debug>(
    timeout: Duration,
    what: &str,
    mut read: impl FnMut() -> T,
    done: impl Fn(&T) -> bool,
) {
    let deadline = Instant::now() + timeout;
    loop {
        let value = read();
        if done(&value) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}; last read: {value:#?}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// A tmux client for the private server at `sock` — the SAME build the daemon
/// runs, via `tmux_bin()`. The release gate runs this suite under
/// `MESIMON_TMUX_BIN`, and a client from another build refuses the server
/// over protocol version, so a bare `tmux` here leaked one server per test.
pub fn tmux(sock: &Path) -> Proc {
    let mut cmd = Proc::new(mesimon_backend_tmux::tmux_bin());
    cmd.arg("-S").arg(sock);
    cmd
}

/// Every pane on the private server: `(session name, cwd, dead)`.
pub fn list_panes(sock: &Path) -> Vec<(String, String, bool)> {
    let out = tmux(sock)
        .args(["list-panes", "-a", "-F", "#{session_name}|#{pane_current_path}|#{pane_dead}"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut it = l.splitn(3, '|');
            Some((it.next()?.to_string(), it.next()?.to_string(), it.next()? == "1"))
        })
        .collect()
}

/// The command line a session's pane was started with: the launcher, its
/// `--set` variables and the agent's argv.
pub fn pane_start(tmux_sock: &Path, rec: &mesimon_core::board::SessionRecord) -> String {
    let out = tmux(tmux_sock)
        .args(["list-panes", "-t", &rec.sid16(), "-F", "#{pane_start_command}"])
        .output()
        .expect("tmux list-panes");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The tier of tools a Claude launch hands its session (T-117, T-577): on
/// the hook set's road the `--tools` word on the inline `--mcp-config`
/// blob's shim argv; on the mod road the `MESIMON_MOD_TOOLS` its pane
/// carries, which the mod registers (and no blob, no allow rule ride argv).
/// `None` when it hands none.
pub fn launch_tools(tmux_sock: &Path, rec: &mesimon_core::board::SessionRecord) -> Option<String> {
    let blob = rec.argv.iter().position(|a| a == "--mcp-config");
    if rec.road == mesimon_core::road::Road::Mod {
        assert!(blob.is_none(), "the mod road names no MCP server: {:?}", rec.argv);
        assert!(!rec.argv.iter().any(|a| a == "--allowedTools"), "{:?}", rec.argv);
        let start = pane_start(tmux_sock, rec);
        let at = start.find("MESIMON_MOD_TOOLS=")?;
        let word = start[at + "MESIMON_MOD_TOOLS=".len()..].split_whitespace().next()?;
        return Some(word.trim_matches('\'').to_string());
    }
    let blob: Value = serde_json::from_str(&rec.argv[blob? + 1]).unwrap();
    let args = blob["mcpServers"]["mesimon"]["args"].as_array().unwrap();
    let i = args.iter().position(|a| a == "--tools").expect("--tools on the shim's argv");
    Some(args[i + 1].as_str().unwrap().to_string())
}

/// A file a stand-in reads the moment it exists (`fake_claude_mod.py`'s
/// `mod-release`, whose words are the engine's outcome), written beside it
/// and renamed in: a plain write creates it empty first, and a poll between
/// the two read `entered` for a `dropped` (T-1002).
pub fn write_whole(path: &Path, text: &str) {
    let part = path.with_extension("part");
    std::fs::write(&part, text).unwrap();
    std::fs::rename(&part, path).unwrap();
}

pub fn kill_tmux(sock: &Path) {
    let _ = tmux(sock).arg("kill-server").output();
}

/// A subprocess daemon with an owner established before fallible startup.
pub struct Harness {
    pub dir: PathBuf,
    pub repo: PathBuf,
    pub paths: mesimon_daemon::Paths,
    pub stub: Option<PathBuf>,
    fixture: TestFixture,
}

/// What the stand-in Codex runtime of `session` publishes or draws next. One
/// equal to the last is skipped.
pub fn codex_control(paths: &mesimon_daemon::Paths, session: uuid::Uuid, value: &Value) {
    let path = mesimon_daemon::agents::codex::snapshot_path(paths, session);
    let control = PathBuf::from(format!("{}.control", path.display()));
    mesimon_daemon::agents::codex::write_json(&control, value).unwrap();
}

/// The feed rows naming `ticket` whose command is exactly `cmd`.
pub fn feed_count(h: &Harness, cmd: &str, ticket: ulid::Ulid) -> usize {
    feed_count_with(h, cmd, ticket, "")
}

/// [`feed_count`]'s rows that also hold `extra`.
pub fn feed_count_with(h: &Harness, cmd: &str, ticket: ulid::Ulid, extra: &str) -> usize {
    let needle = format!("\"cmd\":\"{cmd}\"");
    let id = ticket.to_string();
    h.feed().lines().filter(|l| l.contains(&needle) && l.contains(&id) && l.contains(extra)).count()
}

/// Claude Code's composer as a stub paints it (T-570): a rule, the `❯ `
/// row, a rule, and a footer, at the bottom of the pane — then the cursor
/// goes home, so whatever the stub echoes or prints starts on row 0 as it
/// did before. The daemon pastes a launch's words only into a pane showing
/// one (`agents::claude::composer`), so every stand-in for Claude paints it.
/// It names itself in the pane's title first, as Claude Code does (T-1002):
/// a pane that printed and has no such title is what the startup probe
/// reads, 10 s into a spawn no hook ended, as a modal Claude Code is
/// holding, and the flip stales every stamp read before it. Its rows are
/// placed by cursor moves, never a newline: a pty's output stops at each
/// newline to translate it, and an echo waiting then lands there, so a
/// start's title typed during the paint was drawn onto the top rule, which
/// then read as no composer (T-1019, the Ubuntu runner).
pub const COMPOSER: &str =
    "printf '\\033]0;✳ Claude Code\\007\\033[999;1H\\033[3A────────────────────\
                            \\033[999;1H\\033[2A❯ \\033[999;1H\\033[1A────────────────────\
                            \\033[999;1H  ? for shortcuts\\033[H'\n";

/// T-961's stand-in for Claude Code's box, as 2.1.310 behaves around it.
/// While `nopaint` exists beside it the pane is a cooked tty with no box:
/// keys typed then wait in the tty. Once it goes, the stub takes raw mode
/// (keeping those keys), reads every key already waiting, and draws its
/// first frame, [`COMPOSER`]'s shape, with them in the box, as Claude Code
/// shows a start's typed title; that first box is written to `first.txt`.
/// Then it edits the box itself: printable keys join it, a backspace takes
/// one off, one Ctrl+C empties it (counted in `cleared.txt`), and Enter
/// submits it as a line of `got.txt`. It asks for no bracketed paste, so a
/// paste arrives as keys. It answers Claude Code's probes as a 2.1.288 whose
/// mods validate and load nothing (`mod_auto_e2e`'s silent launch).
pub const BOX_STUB: &str = r#"#!/usr/bin/env python3
import os, select, sys, termios, time, tty
argv = sys.argv[1:3]
answers = {
    ("--version",): "2.1.288 (Claude Code)",
    ("plugin", "validate"): "✔ Validation passed",
    ("plugin", "test"): " 1 pass",
    ("auth", "status"): '{"loggedIn":true,"subscriptionType":"max"}',
}
for key, answer in answers.items():
    if tuple(argv[:len(key)]) == key:
        print(answer)
        sys.exit(0)
d = os.path.dirname(os.path.abspath(__file__))
fd = sys.stdin.fileno()
while os.path.exists(os.path.join(d, "nopaint")):
    time.sleep(0.05)
# TCSANOW: keys typed before the box stay for it (the default flushes them).
tty.setraw(fd, termios.TCSANOW)
box, esc, pasted = "", False, False
print("\x1b[?2004h",end="",flush=True)
def take(data):
    global box, esc, pasted
    if b"\x1b[200~" in data:
        first, body = data.split(b"\x1b[200~",1)
        take(first)
        pasted = True
        take(body)
        return
    if pasted:
        body, end, rest = data.partition(b"\x1b[201~")
        box += body.decode().replace("\r","\n")
        if end:
            pasted = False
            take(rest)
        return
    for ch in data.decode("utf-8", "replace"):
        if esc:
            esc = not (ch.isalpha() or ch == "~")
        elif ch == "\x1b":
            esc = True
        elif ch in "\r\n":
            with open(os.path.join(d, "got.txt"), "a") as f:
                f.write(box + "\n")
            box = ""
        elif ch == "\x03":
            box = ""
            with open(os.path.join(d, "cleared.txt"), "a") as f:
                f.write("^C\n")
        elif ch in "\x7f\x08":
            box = box[:-1]
        elif ch >= " ":
            box += ch
def draw():
    rule = "─" * 20
    sys.stdout.write("\x1b[2J\x1b[H" + rule + "\r\n❯ " + box.replace("\n","\r\n  ") +
                     "\x1b7\r\n" + rule + "\r\n  ? for shortcuts\x1b8")
    sys.stdout.flush()
while select.select([fd], [], [], 0.1)[0]:
    data = os.read(fd, 4096)
    if not data:
        sys.exit(0)
    take(data)
draw()
with open(os.path.join(d, "first.tmp"), "w") as f:
    f.write(box)
os.replace(os.path.join(d, "first.tmp"), os.path.join(d, "first.txt"))
while True:
    data = os.read(fd, 4096)
    if not data:
        break
    take(data)
    draw()
"#;

/// A background task's `<task-notification>`, as Claude Code fires it: the
/// `prompt` of a `UserPromptSubmit` (T-135).
pub const TASK_NOTIFICATION: &str = r#"{"prompt":"<task-notification>\n<task-id>bqvffdb91</task-id>\n<status>completed</status>\n<summary>Background command \"cargo ut\" completed (exit code 0)</summary>\n</task-notification>"}"#;

/// A Claude stub that reads its launch words and says nothing.
pub const SILENT_STUB: &str =
    "#!/bin/sh\nstty -icanon 2>/dev/null\ncat | while IFS= read -r line; do :; done\n";

/// The seams a crown e2e sets: no tag seed, panes never read quiet, the
/// worktree flags on a 1 s cadence.
pub const CROWN_ENV: &[(&str, &str)] = &[
    ("MESIMON_NO_TAG_SEED", "1"),
    ("MESIMON_PANE_QUIET_MS", "600000"),
    ("MESIMON_WT_REFRESH_TICKS", "4"),
];

/// A claude stub that appends every line it reads to `got.txt` beside it,
/// so a test reads what reached the pane ([`Harness::got`]).
pub const RECORDING_STUB: &str =
    "#!/bin/sh\nstty -icanon 2>/dev/null\ncat | while IFS= read -r line; do \
                              printf '%s\\n' \"$line\" >> \"$(dirname \"$0\")/got.txt\"; done\n";

/// [`RECORDING_STUB`] that also appends to one file per ticket
/// (`got-<MESIMON_TICKET>.txt`), so a count of what reached one pane reads
/// that pane alone (T-937).
pub const RECORDING_STUB_PER_TICKET: &str =
    "#!/bin/sh\nstty -icanon 2>/dev/null\ncat | while IFS= read -r line; do \
                              printf '%s\\n' \"$line\" >> \"$(dirname \"$0\")/got.txt\"; \
                              printf '%s\\n' \"$line\" \
                              >> \"$(dirname \"$0\")/got-${MESIMON_TICKET:-none}.txt\"; done\n";

// Give stdin recorders a composer. Scripts drawing their own dialog keep it.
fn line_recorder(body: &str) -> bool {
    body.split_once("cat | while").is_some_and(|(before, _)| {
        before.lines().all(|line| {
            line.starts_with("#!")
                || line.starts_with("stty ")
                || line.starts_with("sleep ")
                || line.starts_with("[ -e ")
                || line.starts_with("while [ -e ")
                || line.starts_with("printf '\\033]0;")
                || line.is_empty()
        })
    })
}

fn with_editor(body: &str) -> String {
    if line_recorder(body) {
        let editor = format!("python3 -u -c '{}' ❯ \"$@\" | while", include_str!("editor.py"));
        body.replace("cat | while", &editor)
    } else {
        body.to_string()
    }
}

/// A shell stub for Claude that paints [`COMPOSER`] before its own body.
/// A stub in another language is left as written: it paints its own, or
/// takes no launch road that needs one.
pub fn claude_stub(body: &str) -> String {
    match body.split_once('\n') {
        Some((shebang, rest)) if shebang.starts_with("#!") && shebang.ends_with("sh") => {
            if line_recorder(rest) {
                // Direct fixtures install the returned script without Harness.
                format!("{shebang}\nprintf '\\033]0;✳ Claude Code\\007'\n{}", with_editor(rest))
            } else {
                format!("{shebang}\n{COMPOSER}{rest}")
            }
        }
        _ => body.to_string(),
    }
}

/// `script` as the daemon's tmux (`MESIMON_TMUX_BIN`): a wrapper in the
/// fixture's own directory around the real one, for a
/// [`Harness::boot_staged`] stage, so the daemon reads it from its first fork.
pub fn stage_tmux(fixture: &TestFixture, script: &str) {
    let wrapper = fixture.dir.join("tmux.sh");
    std::fs::write(&wrapper, script).unwrap();
    std::fs::set_permissions(&wrapper, std::os::unix::fs::PermissionsExt::from_mode(0o755))
        .unwrap();
    fixture.set_env("MESIMON_TMUX_BIN", &wrapper);
}

impl Harness {
    pub fn boot(name: &str, stub: Option<&str>) -> Option<Self> {
        Self::boot_with_env(name, stub, &[])
    }

    /// The stub paints Claude's composer first ([`claude_stub`]).
    pub fn boot_with_env(name: &str, stub: Option<&str>, env: &[(&str, &str)]) -> Option<Self> {
        Self::boot_bare(name, stub.map(claude_stub).as_deref(), env)
    }

    /// The stub exactly as written: one that paints its own composer, or
    /// none (T-570).
    pub fn boot_bare(name: &str, stub: Option<&str>, env: &[(&str, &str)]) -> Option<Self> {
        Self::boot_staged(name, stub, env, |_, _| {})
    }

    /// `boot_bare`, with `stage` run on the fixture and its (empty) repo
    /// directory before the daemon starts: a file the daemon's environment
    /// names, a stand-in for another agent's binary, a repository the first
    /// boot should already find. One daemon, where a boot, `set_env` and a
    /// `restart` made two.
    pub fn boot_staged(
        name: &str,
        stub: Option<&str>,
        env: &[(&str, &str)],
        stage: impl FnOnce(&TestFixture, &Path),
    ) -> Option<Self> {
        if !require_tmux() {
            return None;
        }
        let fixture = TestFixture::new(name);
        let dir = fixture.dir.clone();
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        for (key, value) in env {
            fixture.set_env(key, value);
        }
        // A PATH a test sets is the person's PATH, and the daemon reads a
        // tool off the login shell's before its own (`shellenv::capture`
        // starts that shell from `/usr/bin:/bin:…`, `forge::find_cli`): the
        // fixture's `~/.profile` names it too, or a binary the distro put in
        // `/usr/bin` shadows the test's stand-in (T-917: GitHub's Ubuntu
        // runner ships `/usr/bin/gh`, signed out).
        if let Some((_, path)) = env.iter().find(|(key, _)| *key == "PATH") {
            assert!(!path.contains('\''), "a test PATH is quoted into ~/.profile: {path}");
            let home = PathBuf::from(&fixture.env.borrow()["HOME"]);
            std::fs::write(home.join(".profile"), format!("PATH='{path}'\nexport PATH\n")).unwrap();
        }
        let stub = stub.map(|body| {
            let p = dir.join("claude-stub.sh");
            std::fs::write(&p, with_editor(body)).unwrap();
            std::fs::set_permissions(&p, std::os::unix::fs::PermissionsExt::from_mode(0o755))
                .unwrap();
            fixture.set_env("MESIMON_CLAUDE_BIN", &p);
            p
        });
        stage(&fixture, &repo);
        let paths = fixture.paths(&repo);
        let _daemon = fixture.daemon(&repo);
        wait_until(Duration::from_secs(5), "the daemon socket", || paths.orch_sock().exists());
        Some(Self { dir, repo, paths, stub, fixture })
    }

    /// Stop the daemon cleanly and boot a fresh one on the same fixture:
    /// the state dir, the private tmux and its panes all survive, exactly as
    /// a `U` reload or a `pkill` does for a real board. Returns once the new
    /// socket answers.
    pub fn restart(&self) {
        self.restart_after(|| {});
    }

    /// `restart`, with `between` run while no daemon is up: what happens in
    /// a restart's window, a merge made in a terminal among it (T-602).
    pub fn restart_after(&self, between: impl FnOnce()) {
        if let Some(mut c) =
            TestClient::try_connect(&self.paths.orch_sock(), Duration::from_millis(500))
        {
            let _ = c.request(Command::Shutdown);
        }
        wait_until(Duration::from_secs(10), "the old daemon to leave", || {
            !self.paths.orch_sock().exists()
        });
        between();
        let _daemon = self.fixture.daemon(&self.repo);
        wait_until(Duration::from_secs(10), "the replacement daemon socket", || {
            self.paths.orch_sock().exists()
        });
    }

    /// Another project's board under the same home, its daemon running
    /// (T-2133): what a command on this one must leave alone.
    pub fn sibling(&self, name: &str) -> (PathBuf, mesimon_daemon::Paths) {
        let repo = self.dir.join(name);
        init_repo(&repo, "a.txt", "hello\n");
        let paths = self.fixture.paths(&repo);
        let _daemon = self.fixture.daemon(&repo);
        wait_until(Duration::from_secs(5), "the sibling's daemon", || paths.orch_sock().exists());
        (repo, paths)
    }

    /// The real binary, as a person's shell would run it against this
    /// board (T-693): the fixture's environment, the repo as the cwd, the
    /// output captured. For a subcommand that speaks the wire itself,
    /// `mesimon ticket create`; the daemon stays the harness's.
    pub fn command(&self, args: &[&str]) -> std::process::Command {
        let mut cmd = std::process::Command::new(mesimon_binary());
        cmd.args(args).current_dir(&self.repo).env_clear().envs(self.fixture.env.borrow().iter());
        cmd
    }

    /// A daemon seam for the next boot (`restart`): a harness that needs a
    /// file under its own `dir` named in the environment (T-846: the fake
    /// Codex runtime beside the Claude stub) writes it after `boot`, sets it
    /// here and restarts.
    pub fn set_env(&self, key: &str, value: impl AsRef<std::ffi::OsStr>) {
        self.fixture.set_env(key, value);
    }

    /// [`TestFixture::fake_codex`], for the daemon the next `restart` boots.
    pub fn fake_codex(&self) {
        self.fixture.fake_codex();
    }

    /// One turn of `sid`, by its hooks: a prompt, `running`, a `Stop`,
    /// and back to idle (T-875).
    pub fn one_turn(&self, c: &mut TestClient, sid: uuid::Uuid) {
        self.prompt_turn(c, sid);
        self.end_turn(c, sid);
    }

    /// A turn's first half: `UserPromptSubmit`, then running.
    pub fn prompt_turn(&self, c: &mut TestClient, sid: uuid::Uuid) {
        self.prompt_turn_with(c, sid, "go");
    }

    /// A shell recording stub keeps the launch title on stdin until Enter.
    /// Finish that fixture line when simulating its first turn, before a
    /// later board delivery whose submit hook must report the actual words.
    pub fn submit_stub_line(&self, sid: uuid::Uuid) {
        let target = sid.simple().to_string();
        assert!(tmux(&self.paths.tmux_sock())
            .args(["send-keys", "-t", &target[..16], "Enter"])
            .status()
            .unwrap()
            .success());
    }

    /// Reproduce a plain start whose title the user submitted. A fill
    /// or a command needs the next, empty editor, even on the mod road.
    pub fn take_stub_title(&self, sid: uuid::Uuid, title: &str) {
        wait_composer(self, sid);
        self.submit_stub_line(sid);
        wait_until(Duration::from_secs(5), "the prefilled title", || self.got().contains(title));
    }

    pub fn prompt_turn_with(&self, c: &mut TestClient, sid: uuid::Uuid, words: &str) {
        let body = serde_json::json!({"prompt": words}).to_string();
        hook_send(&self.paths.hook_sock(), &sid.to_string(), "UserPromptSubmit", &body);
        c.await_state(sid, "running", |s| *s == SessionState::Running);
    }

    /// A turn's second half: `Stop`, then idle.
    pub fn end_turn(&self, c: &mut TestClient, sid: uuid::Uuid) {
        let hook_sock = self.paths.hook_sock();
        hook_send(&hook_sock, &sid.to_string(), "Stop", r#"{"stop_hook_active":false}"#);
        c.await_state(sid, "idle", |s| matches!(s, SessionState::Idle { .. }));
    }

    /// The board's feed so far.
    pub fn feed(&self) -> String {
        std::fs::read_to_string(self.paths.state_dir.join("activity.jsonl")).unwrap_or_default()
    }

    /// Every line a [`RECORDING_STUB`] read so far.
    pub fn got(&self) -> String {
        std::fs::read_to_string(self.dir.join("got.txt")).unwrap_or_default()
    }

    /// `a`'s claude, crowned and walked through one turn to idle: the stub
    /// emits no `SessionStart`, so it sits at `Spawning` until then.
    pub fn crown_idle(&self, c: &mut TestClient, a: ulid::Ulid) -> uuid::Uuid {
        let sa = c.spawn_claude(a);
        assert!(matches!(c.request(Command::CrownTicket { id: a }), Response::Ok));
        std::thread::sleep(Duration::from_millis(500));
        self.one_turn(c, sa);
        sa
    }

    pub fn client(&self, name: &str) -> TestClient {
        let mut c = TestClient::connect(&self.paths.orch_sock());
        assert!(matches!(
            c.request(Command::Hello {
                version: mesimon_core::command::PROTOCOL_VERSION,
                client: name.into()
            }),
            Response::Hello { .. }
        ));
        c
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        if let Some(mut c) =
            TestClient::try_connect(&self.paths.orch_sock(), Duration::from_millis(100))
        {
            let _ = c.write.set_write_timeout(Some(Duration::from_millis(200)));
            let env = Envelope { principal: Principal::Local, command: Command::Shutdown };
            let _ = writeln!(c.write, "{}", serde_json::to_string(&env).unwrap());
        }
        // The supervisor owns bounded termination and checked resource removal.
        // It remains responsible if this process panics or is forcibly killed.
        let _ = &self.fixture;
    }
}

// ------------------------------------------------------------- git, on disk

/// One `git -C <repo> …`, asserted to succeed; stdout as text.
pub fn git(repo: &Path, args: &[&str]) -> String {
    let out = Proc::new("git").arg("-C").arg(repo).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// A fresh repository on `main` with one committed file and an e2e identity.
pub fn init_repo(dir: &Path, file: &str, body: &str) {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["config", "user.email", "e2e@t"]);
    git(dir, &["config", "user.name", "e2e"]);
    std::fs::write(dir.join(file), body).unwrap();
    git(dir, &["add", "--", file]);
    git(dir, &["commit", "-qm", "init"]);
}

/// One commit in `repo` touching `file`; the new HEAD, short.
pub fn commit(repo: &Path, file: &str) -> String {
    std::fs::write(repo.join(file), format!("{file}\n")).unwrap();
    git(repo, &["add", file]);
    git(repo, &["commit", "-qm", file]);
    git(repo, &["rev-parse", "--short=7", "HEAD"]).trim().to_string()
}

/// Whether `branch` is an ancestor of `base` in `repo`: merged into it.
pub fn is_ancestor(repo: &Path, branch: &str, base: &str) -> bool {
    Proc::new("git")
        .arg("-C")
        .arg(repo)
        .args(["merge-base", "--is-ancestor", branch, base])
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Whether `repo` has a local branch `branch`.
pub fn branch_exists(repo: &Path, branch: &str) -> bool {
    Proc::new("git")
        .arg("-C")
        .arg(repo)
        .args(["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")])
        .output()
        .unwrap()
        .status
        .success()
}

/// The lines a recording stub appended to `got` that hold `needle`.
pub fn lines_in(got: &Path, needle: &str) -> Vec<String> {
    std::fs::read_to_string(got)
        .unwrap_or_default()
        .lines()
        .filter(|l| l.contains(needle))
        .map(str::to_string)
        .collect()
}

/// A worktree ticket with a spawned (stub) claude, its branch as it was cut:
/// the ticket, its session, its branch and its path.
pub fn cut(c: &mut TestClient, title: &str) -> (ulid::Ulid, uuid::Uuid, String, PathBuf) {
    let id = c.create_ticket(title);
    assert!(matches!(
        c.request(Command::SetWorkspace { id, workspace: Some(WorkspaceStrategy::Worktree) }),
        Response::Ok
    ));
    assert!(matches!(
        c.request(Command::SpawnSession {
            ticket: id,
            kind: SessionKind::Claude,
            submit_prompt: false,
            plan: false
        }),
        Response::Provisioning
    ));
    let wt = wait_attached(c, id);
    let path = PathBuf::from(wt.path.clone().expect("an attached binding has a path"));
    wait_until(Duration::from_secs(15), "the parked spawn to land", || {
        c.board().sessions.iter().any(|s| s.ticket == id)
    });
    let sid = c.board().sessions.iter().find(|s| s.ticket == id).unwrap().id;
    (id, sid, wt.branch, path)
}

/// [`cut`], then one commit (`<title>.txt`) on the branch.
pub fn ready(c: &mut TestClient, title: &str) -> (ulid::Ulid, uuid::Uuid, String, PathBuf) {
    let (id, sid, branch, path) = cut(c, title);
    std::fs::write(path.join(format!("{title}.txt")), format!("{title}\n")).unwrap();
    git(&path, &["add", "."]);
    git(&path, &["commit", "-qm", title]);
    (id, sid, branch, path)
}

/// Kill the ticket's claude and wait for the reaper: the archive gate wants
/// nothing on the ticket holding a pane.
pub fn quiet(c: &mut TestClient, id: ulid::Ulid, sid: uuid::Uuid) {
    let _ = c.request(Command::KillSession { id: sid });
    wait_until(Duration::from_secs(15), "the ticket to go quiet", || {
        c.board().sessions.iter().filter(|s| s.ticket == id).all(|s| !s.state.has_pane())
    });
}

// ------------------------------------------------------------- time

/// Now, in milliseconds past the epoch.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64
}

/// `YYYY-MM-DDTHH:MM:SS.fffZ` for `ms` past the epoch, as Claude Code stamps
/// a transcript record.
pub fn iso_ms(ms: u64) -> String {
    let t = mesimon_core::usage::utc_of(ms / 1000);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        t.year + 1900,
        t.mon + 1,
        t.mday,
        t.hour,
        t.min,
        t.sec,
        ms % 1000
    )
}

/// The snapshot's git clause.
pub fn git_of(resp: Response) -> RepoGit {
    match resp {
        Response::Board { git, .. } => git,
        other => panic!("expected board, got {other:?}"),
    }
}

/// A diff list's rows.
pub fn files_of(resp: &Response) -> Vec<FileEntry> {
    match resp {
        Response::DiffList { files, .. } => files.clone(),
        other => panic!("expected DiffList, got {other:?}"),
    }
}

/// The snapshot's worktree rows.
pub fn worktrees_of(c: &mut TestClient) -> Vec<WorktreeItem> {
    match c.request(Command::Snapshot) {
        Response::Board { worktrees, .. } => worktrees,
        other => panic!("not a board: {other:?}"),
    }
}

/// One ticket's worktree row, if it has one.
pub fn wt_of(c: &mut TestClient, ticket: ulid::Ulid) -> Option<WorktreeItem> {
    worktrees_of(c).into_iter().find(|w| w.ticket == ticket)
}

/// An archived ticket's binding, as its page reads it after it leaves the snapshot.
pub fn archived_worktree(c: &mut TestClient, ticket: ulid::Ulid) -> Option<WorktreeItem> {
    match c.request(Command::TicketSessions { ticket }) {
        Response::Sessions { worktree, .. } => worktree,
        other => panic!("ticket_sessions: {other:?}"),
    }
}

/// Poll until the ticket's binding reads `attached` (a lazy provision lands
/// off the writer thread), and return the row.
pub fn wait_attached(c: &mut TestClient, ticket: ulid::Ulid) -> WorktreeItem {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let item = wt_of(c, ticket);
        if let Some(w) = &item {
            if w.status == "attached" {
                return w.clone();
            }
        }
        assert!(Instant::now() < deadline, "binding never attached; last: {item:?}");
        std::thread::sleep(Duration::from_millis(150));
    }
}

/// What the snapshot says mesimon owes — every ticket, or one.
pub fn pending_of(c: &mut TestClient, ticket: Option<ulid::Ulid>) -> Vec<Pending> {
    match c.request(Command::Snapshot) {
        Response::Board { pending, .. } => {
            pending.into_iter().filter(|p| ticket.is_none_or(|t| p.ticket == t)).collect()
        }
        other => panic!("not a board: {other:?}"),
    }
}

// ------------------------------------------- the shim, driven as Claude does

/// The real `mesimon mcp` process, spoken to over stdin/stdout exactly the way
/// Claude Code speaks to a stdio MCP server. Under the mod road's pass
/// (T-577) a `tools/call` goes instead the way the mod makes it: one
/// `mesimon mcp --call <tool>` per call, the arguments on stdin, the result
/// on stdout, so every test's tool calls hold on both roads.
pub struct Shim {
    child: Child,
    binary: PathBuf,
    out: BufReader<std::process::ChildStdout>,
    next_id: i64,
    argv: Vec<String>,
}

impl Shim {
    pub fn start(sock: &Path, session: uuid::Uuid) -> Self {
        Self::start_with(sock, session, &[])
    }

    /// The shim with extra argv — `--tools <tier>`, the way the daemon's
    /// blob starts it (T-117).
    pub fn start_with(sock: &Path, session: uuid::Uuid, extra: &[&str]) -> Self {
        Self::start_binary(Path::new(mesimon_binary()), sock, session, extra)
    }

    pub fn start_binary(binary: &Path, sock: &Path, session: uuid::Uuid, extra: &[&str]) -> Self {
        let mut argv: Vec<String> = vec!["mcp".into(), "--sock".into(), sock.display().to_string()];
        argv.extend(["--session".into(), session.to_string()]);
        argv.extend(extra.iter().map(|a| a.to_string()));
        let mut child = Proc::new(binary)
            .args(&argv)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn mcp shim");
        let out = BufReader::new(child.stdout.take().unwrap());
        Self { child, binary: binary.into(), out, next_id: 1, argv }
    }

    /// The shim past MCP's handshake: `initialize`, its reply unread, then
    /// `notifications/initialized`.
    pub fn ready(sock: &Path, session: uuid::Uuid) -> Self {
        Self::ready_with(sock, session, &[])
    }

    /// [`Shim::ready`] with extra argv, as [`Shim::start_with`].
    pub fn ready_with(sock: &Path, session: uuid::Uuid, extra: &[&str]) -> Self {
        let mut shim = Self::start_with(sock, session, extra);
        shim.rpc("initialize", json!({"protocolVersion": "2025-11-25"}));
        shim.notify("notifications/initialized");
        shim
    }

    /// One call as the mod makes it (T-577): `mesimon mcp --call`.
    fn call_as_the_mod(&self, params: &Value) -> Value {
        let mut argv = self.argv.clone();
        argv.extend(["--call".into(), params["name"].as_str().unwrap_or_default().into()]);
        if let Some(id) = params["_meta"]["claudecode/toolUseId"].as_str() {
            argv.extend(["--tool-use-id".into(), id.into()]);
        }
        let mut child = Proc::new(&self.binary)
            .args(&argv)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn mesimon mcp --call");
        let args = params.get("arguments").cloned().unwrap_or(Value::Null);
        child.stdin.take().unwrap().write_all(args.to_string().as_bytes()).unwrap();
        let out = child.wait_with_output().expect("mesimon mcp --call");
        serde_json::from_slice(&out.stdout).expect("mesimon mcp --call prints json")
    }

    pub fn rpc(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        if method == "tools/call" && test_road() == "mod" {
            return json!({"jsonrpc": "2.0", "id": id, "result": self.call_as_the_mod(&params)});
        }
        let msg = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        let stdin = self.child.stdin.as_mut().unwrap();
        writeln!(stdin, "{msg}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        self.out.read_line(&mut line).expect("shim reply");
        let v: Value = serde_json::from_str(&line).expect("shim reply is json");
        assert_eq!(v["id"], json!(id), "reply id must match the request");
        v
    }

    pub fn notify(&mut self, method: &str) {
        let stdin = self.child.stdin.as_mut().unwrap();
        writeln!(stdin, "{}", json!({"jsonrpc":"2.0","method":method})).unwrap();
        stdin.flush().unwrap();
    }

    /// A tool call's raw result object, error or not.
    pub fn call(&mut self, name: &str, args: Value) -> Value {
        self.rpc("tools/call", json!({"name": name, "arguments": args}))["result"].clone()
    }

    /// A tool call's text, asserting it was not an error — for a tool whose
    /// answer is prose (a note's body), not JSON.
    pub fn call_ok_text(&mut self, name: &str, args: Value) -> String {
        let r = self.call(name, args);
        assert_eq!(r["isError"], false, "{name} failed: {r}");
        r["content"][0]["text"].as_str().unwrap().to_string()
    }

    /// A tool call's parsed result body, asserting it was not an error.
    pub fn call_ok(&mut self, name: &str, args: Value) -> Value {
        serde_json::from_str(&self.call_ok_text(name, args)).unwrap()
    }

    /// A tool call that is refused. Returns the message the model sees.
    pub fn call_err(&mut self, name: &str, args: Value) -> String {
        let r = self.call(name, args);
        assert_eq!(r["isError"], true, "{name} unexpectedly succeeded: {r}");
        r["content"][0]["text"].as_str().unwrap().to_string()
    }

    pub fn call_with_meta(&mut self, name: &str, args: Value, tool_use_id: &str) -> Value {
        let r = self.rpc(
            "tools/call",
            json!({"name": name, "arguments": args,
                   "_meta": {"claudecode/toolUseId": tool_use_id}}),
        );
        assert_eq!(r["result"]["isError"], false, "{name} failed: {r}");
        serde_json::from_str(r["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
    }
}

impl Drop for Shim {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A tmux client on `sid`'s pane, as a person who opened it from another
/// terminal (T-958): a control-mode client, listed once the server has it.
/// Kill it and wait on it to leave.
pub fn person_attaches(sock: &std::path::Path, sid: &str) -> std::process::Child {
    let client = tmux(sock)
        .args(["-C", "attach", "-t", sid])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("a control-mode tmux client");
    let listed = || {
        tmux(sock)
            .args(["list-clients", "-t", sid, "-F", "#{client_name}"])
            .output()
            .is_ok_and(|o| !String::from_utf8_lossy(&o.stdout).trim().is_empty())
    };
    wait_until(std::time::Duration::from_secs(10), "the person's client listed", listed);
    client
}

/// The person's client gone, and the server says so.
pub fn person_leaves(sock: &std::path::Path, sid: &str, mut client: std::process::Child) {
    client.kill().unwrap();
    let _ = client.wait();
    wait_until(std::time::Duration::from_secs(10), "the person's client gone", || {
        tmux(sock)
            .args(["list-clients", "-t", sid, "-F", "#{client_name}"])
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim().is_empty())
    });
}

/// A browser's WebSocket to the fake relay's `/control`: client frames
/// masked with a zero key, text frames read back.
pub struct WsSocket(std::net::TcpStream);

impl WsSocket {
    pub fn open(http_port: u16) -> Self {
        use std::io::Read;
        let mut sock = std::net::TcpStream::connect(("127.0.0.1", http_port)).unwrap();
        mesimon_backend_tmux::set_clofork(&sock).unwrap();
        sock.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
        sock.set_write_timeout(Some(Duration::from_secs(10))).unwrap();
        write!(
            sock,
            "GET /control HTTP/1.1\r\nHost: 127.0.0.1:{http_port}\r\nUpgrade: websocket\r\n\
             Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
             Sec-WebSocket-Version: 13\r\n\r\n"
        )
        .unwrap();
        sock.flush().unwrap();
        let mut hdr = Vec::new();
        let mut byte = [0u8; 1];
        while !hdr.ends_with(b"\r\n\r\n") {
            sock.read_exact(&mut byte).unwrap();
            hdr.push(byte[0]);
        }
        assert!(String::from_utf8_lossy(&hdr).starts_with("HTTP/1.1 101"), "{hdr:?}");
        Self(sock)
    }

    pub fn send(&mut self, text: &str) {
        let payload = text.as_bytes();
        let n = payload.len();
        let mut frame = Vec::with_capacity(14 + n);
        frame.push(0x81);
        if n < 126 {
            frame.push(0x80 | n as u8);
        } else if n < 65536 {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(n as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(n as u64).to_be_bytes());
        }
        frame.extend_from_slice(&[0, 0, 0, 0]);
        frame.extend_from_slice(payload);
        self.0.write_all(&frame).unwrap();
        self.0.flush().unwrap();
    }

    pub fn send_json(&mut self, value: &impl serde::Serialize) {
        self.send(&serde_json::to_string(value).unwrap());
    }

    /// The next text frame, a ping answered on the way, or `None` once the
    /// relay closed the socket.
    pub fn read(&mut self) -> Option<String> {
        use std::io::Read;
        loop {
            let mut h = [0u8; 2];
            self.0.read_exact(&mut h).ok()?;
            let opcode = h[0] & 0x0f;
            let masked = (h[1] & 0x80) != 0;
            let mut len = (h[1] & 0x7f) as usize;
            if len == 126 {
                let mut b = [0u8; 2];
                self.0.read_exact(&mut b).ok()?;
                len = u16::from_be_bytes(b) as usize;
            } else if len == 127 {
                let mut b = [0u8; 8];
                self.0.read_exact(&mut b).ok()?;
                len = u64::from_be_bytes(b) as usize;
            }
            let mut mask = [0u8; 4];
            if masked {
                self.0.read_exact(&mut mask).ok()?;
            }
            let mut data = vec![0u8; len];
            self.0.read_exact(&mut data).ok()?;
            if masked {
                for (i, b) in data.iter_mut().enumerate() {
                    *b ^= mask[i & 3];
                }
            }
            match opcode {
                0x1 => return Some(String::from_utf8(data).unwrap()),
                0x8 => return None,
                0x9 => {
                    let mut pong = vec![0x8A, 0x80 | (data.len() as u8), 0, 0, 0, 0];
                    pong.extend_from_slice(&data);
                    self.0.write_all(&pong).unwrap();
                    self.0.flush().unwrap();
                }
                _ => {}
            }
        }
    }

    /// The next text frame, parsed; the relay closing the socket is a panic.
    pub fn read_json<T: serde::de::DeserializeOwned>(&mut self) -> T {
        serde_json::from_str(&self.read().expect("the relay closed the socket")).unwrap()
    }

    /// Whether the relay closed the socket: read to its end, a silence of
    /// five seconds being no close.
    pub fn closed(&mut self) -> bool {
        use std::io::Read;
        self.0.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut buf = [0u8; 4096];
        loop {
            match self.0.read(&mut buf) {
                Ok(0) => return true,
                Ok(_) => continue,
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    return false
                }
                Err(_) => return true,
            }
        }
    }
}

/// The fake relay (`common/fake_relay.py`), supervised by a fixture and
/// serving from its folder, once it listens.
pub struct FakeRelay {
    pub tls_port: u16,
    pub pin: String,
    /// The browser port: where a phone's `/control` socket opens.
    pub http_port: u16,
    _process: support::TestProcess,
}

impl FakeRelay {
    pub fn start(fixture: &TestFixture) -> Self {
        let root = &fixture.dir;
        let relay_py = root.join("fake_relay.py");
        std::fs::write(&relay_py, include_str!("fake_relay.py")).unwrap();
        let process = fixture.spawn(vec![
            "python3".into(),
            "-B".into(),
            relay_py.to_str().unwrap().into(),
            root.to_str().unwrap().into(),
        ]);
        let info_path = root.join("relay-info.json");
        wait_until(Duration::from_secs(10), "fake relay listening", || info_path.exists());
        let info: Value = serde_json::from_slice(&std::fs::read(info_path).unwrap()).unwrap();
        let port = |key: &str| info[key].as_u64().unwrap() as u16;
        Self {
            tls_port: port("tls_port"),
            pin: info["pin"].as_str().unwrap().into(),
            http_port: port("http_port"),
            _process: process,
        }
    }

    /// The relay as a sign-in names it: `127.0.0.1:<tls port> <pin>`.
    pub fn endpoint(&self) -> String {
        format!("127.0.0.1:{} {}", self.tls_port, self.pin)
    }
}
