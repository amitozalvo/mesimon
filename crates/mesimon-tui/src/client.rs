//! Daemon client: connect (spawning the daemon if needed), send typed envelopes,
//! receive responses; a reader thread routes async events to a dirty flag.
//! A dead connection (daemon update restart, crash) is survivable: the next
//! request reopens — respawning the daemon when it is gone — instead of
//! killing the TUI.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use mesimon_core::command::{Command, Envelope, ExeStamp, Notice, Response, PROTOCOL_VERSION};
use mesimon_core::Principal;
use mesimon_daemon::Paths;
use semver::Version;

/// The app's seam to the daemon: the real `Client` over `orch.sock`, or a
/// canned fake under test (the TestBackend harness never spawns a daemon).
pub trait Transport {
    fn presence(&mut self, _focused: bool, _input: Option<Instant>, _attached_pid: Option<u32>) {}
    fn request(&mut self, command: Command) -> Result<Response>;
    /// The same request, answered through a channel instead of the return
    /// (T-431): the caller keeps drawing while the daemon works. The default
    /// is the synchronous request with its reply already in the channel —
    /// what the fakes get — and the real client opens a second connection
    /// on a thread, so the board's own connection is never the one held.
    fn request_detached(&mut self, command: Command) -> Receiver<Result<Response>> {
        let (tx, rx) = channel();
        let _ = tx.send(self.request(command));
        rx
    }
    fn prompt_with_files(
        &mut self,
        command: Command,
        draft: Vec<crate::image_paste::DraftImage>,
        history: std::sync::mpsc::Sender<String>,
    ) -> Receiver<Result<Response>> {
        let (tx, rx) = channel();
        let _ = tx.send(crate::image_paste::send_prompt(command, &draft, history, |cmd| {
            self.request(cmd)
        }));
        rx
    }
    /// A read on a reusable, unsubscribed connection, off the input thread.
    fn read_detached(&mut self, command: Command) -> Receiver<Result<Response>> {
        self.request_detached(command)
    }
    /// Loan the owned connection to a worker. Focus belongs to this connection,
    /// so a short-lived detached connection cannot prepare an attachment.
    fn request_async(&mut self, command: Command) -> Receiver<Result<Response>> {
        self.request_detached(command)
    }
    fn request_until(&mut self, command: Command, _until: Instant) -> Receiver<Result<Response>> {
        self.request_async(command)
    }
    fn abandon_focus(&mut self) {}
    /// The board's snapshot, answered through a channel (T-812): the real
    /// client asks it on a second connection it keeps for snapshots, from
    /// a thread of its own, so the loop that draws never waits out the
    /// writer thread's turn. The default is the synchronous request with
    /// its reply already in the channel — what the fakes get.
    fn snapshot_detached(&mut self) -> Receiver<Result<Response>> {
        let (tx, rx) = channel();
        let _ = tx.send(self.request(Command::Snapshot));
        rx
    }
    /// Bring the board's connection back when it is down, with no request
    /// riding it (T-812): `Ok(true)` when it is up, `Ok(false)` while the
    /// reopen is still dialling on its thread (T-856), `Err` when that
    /// attempt failed — the next call starts another. Fakes are up.
    fn redial(&mut self) -> Result<bool> {
        Ok(true)
    }
    /// Non-blocking: true when an async board-changed event has arrived.
    fn poll_event(&mut self) -> bool;
    /// False when the connection is known dead (the app enters its slow
    /// reconnect cadence). Fakes are always healthy.
    fn healthy(&mut self) -> bool {
        true
    }
    /// A transport-level advisory (a build skew that would not settle),
    /// taken once. Fakes never produce one.
    fn take_notice(&mut self) -> Option<Notice> {
        None
    }
    /// A known older wire protocol needs an explicit `U` handover.
    fn daemon_upgrade_needed(&self) -> bool {
        false
    }
    /// The pid of the daemon this connection talks to, from its handshake.
    fn daemon_pid(&self) -> Option<u32> {
        None
    }
}

pub struct Client {
    presence: Option<PresenceLane>,
    repo_root: PathBuf,
    conn: Option<Conn>,
    /// A restart that did not converge disables the mechanism for this
    /// process. "At most one restart per connect" must not become "one
    /// restart every 2 s" on the app's reconnect cadence.
    restart_suppressed: bool,
    /// A second connection on this board (`Client::connect_observer`), which
    /// never brings a daemon UP: reopening goes through `open_existing`, so
    /// nothing is spawned and nothing waits on the lock. The board's own
    /// client owns the daemon's life — and a `U` reload asks the daemon to
    /// stop and then waits for it to be GONE, a wait a thread respawning it
    /// behind the reload would turn into thirty seconds of nothing.
    observer: bool,
    /// Surfaced once, when a skew could not be settled.
    notice: Option<Notice>,
    legacy_daemon: bool,
    /// The board's connection being reopened on its own thread (T-856): the
    /// dial, the spawn, the handshake and any skew restart happen there,
    /// and the loop keeps drawing. `request` answers `Reopening` meanwhile
    /// and takes the connection once it lands.
    reopening: Option<Receiver<Reopened>>,
    /// The snapshot lane (T-812): a second connection, kept from one ask to
    /// the next and never subscribed, on which `snapshot_detached` asks for
    /// the board from a thread of its own. Shared under a mutex because
    /// each ask is its own thread; the app sends one at a time.
    lane: Arc<Mutex<Option<Conn>>>,
    reads: Arc<Mutex<Option<Conn>>>,
    loan: Option<Receiver<Option<Conn>>>,
}

/// What a reopen thread hands back: the connection and any skew notice.
type Reopened = Result<(Conn, Option<Notice>)>;

#[derive(Debug)]
struct ProtocolMismatch(u32);

impl std::fmt::Display for ProtocolMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "daemon speaks protocol {}; this client speaks {PROTOCOL_VERSION}", self.0)
    }
}

impl std::error::Error for ProtocolMismatch {}

fn upgradeable(error: &anyhow::Error) -> bool {
    matches!(error.downcast_ref::<ProtocolMismatch>(), Some(ProtocolMismatch(1)))
}

/// The daemon took the request and did not answer within the wait it was
/// given (T-856), `RESPONSE_WAIT` or a handshake's `HELLO_WAIT`: the socket
/// is open, so the process is up, and its writer thread is in a turn that
/// has outrun the board's patience. Not an outage — the journal's
/// `slow turn` line will name what it was doing.
#[derive(Debug)]
pub struct ResponseTimeout(pub(crate) Duration);

impl std::fmt::Display for ResponseTimeout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the daemon did not answer within {} s", self.0.as_secs())
    }
}

impl std::error::Error for ResponseTimeout {}

/// A reopen is in flight on its own thread (T-856): the request was not
/// sent, and the next one asks again.
#[derive(Debug)]
struct Reopening;

impl std::fmt::Display for Reopening {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("reconnecting to the daemon")
    }
}

impl std::error::Error for Reopening {}

pub(crate) const FOCUS_WAIT: Duration = Duration::from_secs(3);

/// How long one request waits for the writer thread's answer.
pub const RESPONSE_WAIT: Duration = Duration::from_secs(10);

/// How long a board connection's `Hello` waits (T-1149). A daemon binds its
/// socket in its first milliseconds and answers from its writer's first
/// turn, after the whole startup: the board's files, the panes' reconcile and
/// one synchronous worktree-flags sample across every leg. On a 13-repo
/// workspace with 31 bindings that took 11.5 s, past `RESPONSE_WAIT`, and a
/// `U` reload came up saying "no daemon yet" over a daemon that answered a
/// second later. The bound is `HANDOVER_MAX`'s, the wait the same reload
/// already allows the old daemon to stop.
pub const HELLO_WAIT: Duration = HANDOVER_MAX;
const _: () = assert!(HELLO_WAIT.as_secs() > RESPONSE_WAIT.as_secs());

/// What a failed request says about the daemon, for the status row (T-856):
/// the one word a person acts on differently. `Slow` is a daemon that is up
/// and did not answer in time; `Gone` is one that hung up or is not there;
/// `Dialing` is a reopen still in flight, which changes nothing said so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outage {
    Slow,
    Gone,
    Dialing,
}

pub fn outage(error: &anyhow::Error) -> Outage {
    if error.downcast_ref::<ResponseTimeout>().is_some() {
        Outage::Slow
    } else if error.downcast_ref::<Reopening>().is_some() {
        Outage::Dialing
    } else {
        Outage::Gone
    }
}

/// One live connection's worth of channel plumbing — replaced wholesale on
/// reconnect so a stale reader thread can never route into fresh channels.
struct Conn {
    write: UnixStream,
    responses: Receiver<Response>,
    events: Receiver<()>,
    daemon: DaemonIdent,
}

/// What the daemon said about itself in the handshake.
#[derive(Debug, Clone, Default)]
struct DaemonIdent {
    presence_token: Option<uuid::Uuid>,
    pid: u32,
    build: String,
    exe_stamp: Option<ExeStamp>,
    detached: bool,
}

/// Is this daemon running older code than we are?
///
/// The version string is frozen at `0.1.0-dev` across every dev rebuild, so
/// the exe stamp is the load-bearing signal and `build` is the release-time
/// backstop. Both sides read the stamp through `mesimon_daemon::exe_stamp`,
/// so they cannot disagree about which fields they compare.
fn build_skew(d: &DaemonIdent, mine: Option<ExeStamp>) -> bool {
    // A daemon inside our own process is the in-process one the e2e tests
    // run. Structural guard, not an env seam: no test can trip it.
    if d.pid == std::process::id() {
        return false;
    }
    // Only a daemon mesimon spawned detached is ours to restart. A human's
    // foreground `mesimon daemon --repo` is never killed under them.
    if !d.detached {
        return false;
    }
    if std::env::var_os("MESIMON_NO_DAEMON_RESTART").is_some() {
        return false;
    }
    // Ordered, not merely different. "Different" would make two TUIs of
    // different builds on one repo restart each other forever: A restarts the
    // daemon to its build, B sees a mismatch and restarts it back. Only a
    // client that is strictly NEWER acts; an older one leaves the daemon
    // alone and says so.
    let ours = env!("CARGO_PKG_VERSION");
    if !d.build.is_empty() && d.build != ours {
        return match (Version::parse(&d.build), Version::parse(ours)) {
            (Ok(theirs), Ok(mine)) => mine > theirs,
            // Unparseable on either side: we cannot order them, so we cannot
            // know who is newer. Do nothing (D26 fails closed).
            _ => false,
        };
    }
    // Same version — the dogfood case, where 0.1.0-dev never moves. The exe
    // mtime is the only thing that does, and it orders the same way.
    match (d.exe_stamp, mine) {
        (Some(theirs), Some(ours)) => ours.mtime_ms > theirs.mtime_ms,
        // Unknown on either side is never "changed" (D26 fails closed).
        _ => false,
    }
}

impl Transport for Client {
    fn presence(&mut self, focused: bool, input: Option<Instant>, attached_pid: Option<u32>) {
        let Some(token) = self.conn.as_ref().and_then(|c| c.daemon.presence_token) else { return };
        if self.observer {
            return;
        }
        let lane = self.presence.get_or_insert_with(|| PresenceLane::start(self.repo_root.clone()));
        lane.update(Pulse { token, focused, input, attached_pid });
    }
    fn request(&mut self, command: Command) -> Result<Response> {
        self.collect_loan();
        if self.loan.is_some() {
            return Err(anyhow!("attachment preparation in progress"));
        }
        let res = match self.conn.as_mut() {
            Some(c) => c.request(command),
            // Only an explicit local reload uses the compatible v1 control
            // messages. Never subscribe, fetch a board, or send a mutation
            // through a downgraded connection; never spawn during shutdown.
            None if !self.observer && matches!(command, Command::Shutdown) => {
                shutdown_existing(&Paths::for_repo(&self.repo_root)?.orch_sock())
            }
            None if self.observer => open_existing(&self.repo_root)
                .map(|c| self.conn.insert(c))
                .and_then(|c| c.request(command)),
            None => match self.reopened() {
                Ok(Some(c)) => c.request(command),
                Ok(None) => Err(Reopening.into()),
                Err(e) => Err(e),
            },
        };
        if let Err(error) = &res {
            // Connection is toast; drop it so the next request reopens. No
            // blind replay — a mutation may have landed before its reply died.
            self.conn = None;
            // A reopen in flight is no verdict on the daemon's protocol: the
            // last one stands until the handshake lands or fails.
            if outage(error) != Outage::Dialing {
                self.legacy_daemon = !self.observer && upgradeable(error);
            }
        } else {
            self.legacy_daemon = false;
        }
        res
    }

    /// A second connection, opened by the observer's road (no spawn, no
    /// lock wait) on a thread of its own, sends the command and dies with
    /// its reply. The board's own connection stays free for the loop that
    /// is drawing the wait — which is the whole point: `Conn::request`
    /// blocks, and a merge holds the daemon's writer for the merge plus a
    /// flags sample over every worktree (T-352).
    fn request_detached(&mut self, command: Command) -> Receiver<Result<Response>> {
        let (tx, rx) = channel();
        let repo_root = self.repo_root.clone();
        std::thread::spawn(move || {
            // A named artifact decision parks this RPC for the key walk
            // (up to 8s) and the provider's acknowledgement (up to 5s).
            let wait = if matches!(
                command,
                Command::ReviewPlan { .. } | Command::PromptColumn { accept_plan: true, .. }
            ) {
                Duration::from_secs(20)
            } else {
                RESPONSE_WAIT
            };
            let reply = open_existing(&repo_root).and_then(|mut c| c.request_within(command, wait));
            let _ = tx.send(reply);
        });
        rx
    }

    fn prompt_with_files(
        &mut self,
        command: Command,
        draft: Vec<crate::image_paste::DraftImage>,
        history: std::sync::mpsc::Sender<String>,
    ) -> Receiver<Result<Response>> {
        let (tx, rx) = channel();
        let repo = self.repo_root.clone();
        std::thread::spawn(move || {
            let result = open_existing(&repo).and_then(|mut c| {
                crate::image_paste::send_prompt(command, &draft, history, |cmd| c.request(cmd))
            });
            let _ = tx.send(result);
        });
        rx
    }
    /// The snapshot, on the lane (T-812). The thread takes the lane, dials
    /// it when there is none, asks, and dies with the reply; a snapshot is
    /// ~14 a minute with one agent working, so the connection is kept
    /// rather than dialled per ask as the merge's is. The lane is opened by
    /// the observer's road: no spawn, no lock wait — a daemon that is gone
    /// is the board's own connection's to bring back (`redial`).
    fn snapshot_detached(&mut self) -> Receiver<Result<Response>> {
        on_lane(&self.lane, &self.repo_root, Command::Snapshot)
    }

    fn read_detached(&mut self, command: Command) -> Receiver<Result<Response>> {
        on_lane(&self.reads, &self.repo_root, command)
    }

    fn request_async(&mut self, command: Command) -> Receiver<Result<Response>> {
        self.request_until(command, Instant::now() + RESPONSE_WAIT)
    }

    fn abandon_focus(&mut self) {
        // An unclaimed grant belongs to this connection, even if the worker
        // returned it just before the UI deadline.
        self.loan = None;
        self.conn = None;
    }

    fn request_until(&mut self, command: Command, until: Instant) -> Receiver<Result<Response>> {
        self.collect_loan();
        let (tx, rx) = channel();
        if self.loan.is_some() {
            let _ = tx.send(Err(anyhow!("attachment preparation in progress")));
            return rx;
        }
        let Some(mut conn) = self.conn.take() else {
            let _ = tx.send(Err(Reopening.into()));
            return rx;
        };
        let (returned, receive) = channel();
        self.loan = Some(receive);
        std::thread::spawn(move || {
            let result = conn.exchange(command, RESPONSE_WAIT, Some((&tx, until)));
            // Return the ownership before exposing the answer: its consumer
            // may immediately send the next step on this same connection.
            let _ = returned.send(result.is_ok().then_some(conn));
            let _ = tx.send(result);
        });
        rx
    }

    fn redial(&mut self) -> Result<bool> {
        self.collect_loan();
        if self.loan.is_some() {
            return Ok(false);
        }
        if self.conn.is_some() {
            return Ok(true);
        }
        match self.reopened() {
            Ok(Some(_)) => Ok(true),
            Ok(None) => Ok(false),
            Err(e) => {
                self.legacy_daemon = !self.observer && upgradeable(&e);
                Err(e)
            }
        }
    }

    fn poll_event(&mut self) -> bool {
        self.collect_loan();
        match self.conn.as_mut().map(|c| c.events.try_recv()) {
            Some(Ok(())) => true,
            Some(Err(TryRecvError::Disconnected)) => {
                // Reader thread exited: the daemon hung up.
                self.conn = None;
                false
            }
            _ => false,
        }
    }

    fn healthy(&mut self) -> bool {
        self.collect_loan();
        self.conn.is_some() || self.loan.is_some()
    }

    fn take_notice(&mut self) -> Option<Notice> {
        self.notice.take()
    }

    fn daemon_upgrade_needed(&self) -> bool {
        self.legacy_daemon
    }

    fn daemon_pid(&self) -> Option<u32> {
        self.conn.as_ref().map(|c| c.daemon.pid).filter(|&p| p != 0 && p != std::process::id())
    }
}

impl Client {
    /// A client on `repo_root` with nothing dialled, flagged or lent: what
    /// each constructor starts from.
    fn base(repo_root: &Path) -> Self {
        Client {
            presence: None,
            repo_root: repo_root.to_path_buf(),
            conn: None,
            restart_suppressed: false,
            observer: false,
            notice: None,
            legacy_daemon: false,
            reopening: None,
            lane: Default::default(),
            reads: Default::default(),
            loan: None,
        }
    }

    fn collect_loan(&mut self) {
        let Some(rx) = &self.loan else { return };
        match rx.try_recv() {
            Ok(conn) => {
                self.conn = conn;
                self.loan = None;
            }
            Err(TryRecvError::Disconnected) => {
                self.loan = None;
            }
            Err(TryRecvError::Empty) => {}
        }
    }
    /// The board's connection, reopened off the loop's thread (T-856).
    ///
    /// `open_current` dials, spawns a daemon that is gone, waits out a
    /// handover and runs the handshake — up to `HELLO_WAIT` on the `Hello` and
    /// `RESPONSE_WAIT` on `Subscribe` when the daemon is up but its writer is
    /// in a long turn or still starting. Done on this thread, every one of those held the loop,
    /// and a daemon that was merely slow froze the board for the stall plus
    /// a handshake per 2 s reconnect (the author's work machine, on a Zoom
    /// call: 30 s at a time, said as "unreachable"). The thread does the
    /// waiting; the loop asks `Ok(None)` each time until the connection
    /// lands (`Ok(Some)`), or the attempt fails (`Err`, the next request
    /// starts another).
    fn reopened(&mut self) -> Result<Option<&mut Conn>> {
        let Some(rx) = self.reopening.as_ref() else {
            let (tx, rx) = channel::<Reopened>();
            let root = self.repo_root.clone();
            let allow_restart = !self.restart_suppressed;
            std::thread::spawn(move || {
                let _ = tx.send(open_current(&root, allow_restart));
            });
            self.reopening = Some(rx);
            return Ok(None);
        };
        match rx.try_recv() {
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => {
                self.reopening = None;
                Ok(None)
            }
            Ok(Ok((c, n))) => {
                self.reopening = None;
                // One failed restart disables the mechanism for this
                // process — the 2 s reconnect cadence must not turn
                // "one attempt per connect" into a restart storm.
                if n.is_some() {
                    self.restart_suppressed = true;
                    self.notice = n;
                }
                Ok(Some(self.conn.insert(c)))
            }
            Ok(Err(e)) => {
                self.reopening = None;
                Err(e)
            }
        }
    }

    /// Whether a daemon answered: what the reload screen ends on (T-1102).
    pub fn connected(&self) -> bool {
        self.conn.is_some()
    }

    /// Connect, or come up DISCONNECTED with the reason as a notice.
    ///
    /// A daemon that cannot be reached at launch used to be fatal — the
    /// board never opened and the error was one line on a terminal the user
    /// had just handed over to a `U` reload (dogfood 2026-09-04: the reload
    /// landed during a full parallel e2e run, the handover overran the
    /// client's stopwatch, and the board was gone with twelve sessions live
    /// behind it). The board is a better place to say "daemon unreachable"
    /// than an exit status: the app's reconnect cadence keeps dialling, and
    /// the reopen inside it respawns the daemon when it is truly gone.
    pub fn connect(repo_root: &Path) -> Result<Self> {
        // The path itself is fatal — nothing to dial, ever.
        let _ = Paths::for_repo(repo_root)?;
        match open_current(repo_root, true) {
            Ok((conn, notice)) => Ok(Client {
                conn: Some(conn),
                restart_suppressed: notice.is_some(),
                notice,
                ..Client::base(repo_root)
            }),
            Err(why) => Ok(Client {
                legacy_daemon: upgradeable(&why),
                notice: Some(if upgradeable(&why) {
                    Notice::new(
                        "protocol_mismatch",
                        "older daemon — press U to upgrade; sessions keep running",
                    )
                    .with_detail(why.to_string())
                } else {
                    Notice::new("daemon_down", format!("no daemon yet — {why}"))
                        .with_detail("reconnecting on a 2 s cadence; `mesimon doctor` says why a daemon will not start".to_string())
                }),
                ..Client::base(repo_root)
            }),
        }
    }

    /// An additional connection for a board-owned observer: notifications
    /// (`crate::notifier`) or sleep inhibition (`crate::caffeine_watch`).
    ///
    /// Two things it deliberately does not do. It never restarts the daemon
    /// over a build skew — the board's own client owns that decision, and two
    /// clients racing to restart one daemon is exactly the loop
    /// `build_skew`'s ordering rule exists to prevent. And it raises no
    /// notice, because a second client has nowhere to put an advisory: the
    /// status line and the advisory row are the board's.
    ///
    /// A daemon that is not there is not fatal, as for [`Client::connect`]:
    /// the caller comes up disconnected and dials again on its own cadence.
    pub fn connect_observer(repo_root: &Path) -> Result<Self> {
        let _ = Paths::for_repo(repo_root)?;
        Ok(Client {
            conn: open_existing(repo_root).ok(),
            restart_suppressed: true,
            observer: true,
            ..Client::base(repo_root)
        })
    }
}

/// How long a client will wait on a daemon that is HOLDING the lock — the
/// old one finishing its shutdown, or one just spawned still binding —
/// before it calls the handover wedged. Generous on purpose: a shutdown
/// commits every pending settle through automove (worktree flags, git forks
/// per binding) and a busy box stretches all of it; the alternative is a
/// board that exits under the user with its sessions live.
pub const HANDOVER_MAX: Duration = Duration::from_secs(30);

/// Is `daemon.lock` flocked by a daemon right now?
///
/// The daemon takes the lock before it binds `orch.sock` and holds it to
/// process exit, so "socket gone, lock held" is the handover gap. Probed with
/// a SHARED lock, released at once: it never claims the daemon's role, only
/// asks whether someone holds it. A file that cannot be opened reads as free
/// — the caller falls back to the stopwatch it always had.
fn lock_held(lock: &Path) -> bool {
    let Ok(f) =
        std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(lock)
    else {
        return false;
    };
    let fd = std::os::unix::io::AsRawFd::as_raw_fd(&f);
    // SAFETY: flock on a descriptor this function owns; the file closes on
    // drop, which releases anything the probe took.
    let rc = unsafe { libc::flock(fd, libc::LOCK_SH | libc::LOCK_NB) };
    if rc == 0 {
        unsafe { libc::flock(fd, libc::LOCK_UN) };
        return false;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EWOULDBLOCK)
}

/// Wait for a daemon asked to stop to be GONE: socket unlinked and lock
/// released, up to [`HANDOVER_MAX`]. True when it is; false when the wait ran
/// out (the caller proceeds anyway — a wedged daemon is not improved by a
/// client that will not start).
///
/// The reload (`U`) calls this between `Shutdown` and its exec, because the
/// fresh client it becomes only tolerates a few seconds of no daemon — and
/// a shutdown is not bounded by the client's patience.
pub fn await_daemon_gone(repo_root: &Path, old: Option<u32>) -> bool {
    let Ok(paths) = Paths::for_repo(repo_root) else { return true };
    await_gone(&paths.orch_sock(), &paths.lock_file(), old, HANDOVER_MAX)
}

/// Socket unlinked and lock released, or the daemon that was asked to stop
/// gone (`old`): a restart from the phone (T-1994) leaves a successor that
/// takes the socket and the lock back within milliseconds, so waiting for
/// both to be free waited the whole `max` on a board already served.
fn await_gone(sock: &Path, lock: &Path, old: Option<u32>, max: Duration) -> bool {
    let start = Instant::now();
    loop {
        if !sock.exists() && !lock_held(lock) {
            return true;
        }
        if old.is_some_and(|pid| !alive(pid)) {
            return true;
        }
        // The reload screen says what this is, and counts it when it is
        // slow (T-1102).
        if start.elapsed() >= max {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A process that runs, ours or not. An exited one its parent has not
/// reaped yet is gone: `kill(pid, 0)` still finds such a zombie, and the
/// daemon that was asked to stop is one until its parent waits for it.
#[cfg(target_os = "macos")]
fn alive(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else { return false };
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: a correctly sized writable buffer, read only once the kernel
    // filled all of it.
    let read = unsafe {
        libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, info.as_mut_ptr().cast(), size)
    };
    if read == size {
        // SAFETY: the read above filled every byte.
        return unsafe { info.assume_init() }.pbi_status != libc::SZOMB;
    }
    // ESRCH for a zombie too (measured, macOS 27); another user's is EPERM.
    std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

#[cfg(not(target_os = "macos"))]
fn alive(pid: u32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        // The state follows the command's closing parenthesis.
        Ok(stat) => {
            stat.rsplit_once(')').and_then(|(_, rest)| rest.trim_start().chars().next())
                != Some('Z')
        }
        Err(_) => false,
    }
}

/// `open`, plus the at-most-one build-skew restart.
///
/// Deliberate reversal of "never automatic" (STALE-MAP): a daemon running
/// older code than its client is invisible until something behaves oddly, and
/// the restart itself is provably state-preserving — `Shutdown` touches no
/// session, panes live on the tmux server, and records re-derive from
/// `Unknown{DaemonRestarted}`. The guard rails are in `build_skew`.
fn open_current(repo_root: &Path, allow_restart: bool) -> Result<(Conn, Option<Notice>)> {
    let conn = open(repo_root)?;
    let mine = mesimon_daemon::exe_stamp();
    if !allow_restart || !build_skew(&conn.daemon, mine) {
        return Ok((conn, None));
    }
    let theirs = conn.daemon.clone();
    match restart_daemon(repo_root, conn) {
        Ok(fresh) => Ok((fresh, None)),
        Err(why) => {
            // We already asked the old daemon to stop, so get a working
            // connection back before surfacing anything: a board that opens
            // beats a diagnosis that does not.
            let conn = open(repo_root)?;
            let notice = Notice::new(
                "build_skew",
                format!("the daemon is running an older mesimon than this client — {why}",),
            )
            .with_detail(format!(
                "daemon {} (pid {}), client {}",
                if theirs.build.is_empty() { "unknown build" } else { &theirs.build },
                theirs.pid,
                env!("CARGO_PKG_VERSION"),
            ));
            Ok((conn, Some(notice)))
        }
    }
}

/// Shut the current daemon down and bring a fresh one up on our binary.
/// Single-shot: the caller reopens on failure rather than retrying here.
fn restart_daemon(repo_root: &Path, conn: Conn) -> std::result::Result<Conn, String> {
    let paths = Paths::for_repo(repo_root).map_err(|e| e.to_string())?;
    let sock = paths.orch_sock();
    let old_pid = conn.daemon.pid;

    let mut conn = conn;
    crate::loader::step(crate::loader::Step::Stop);
    let _ = conn.request(Command::Shutdown);
    drop(conn); // release our fd so the daemon can finish hanging up

    // Wait for the socket to go. Load-bearing: the daemon answers Shutdown
    // BEFORE it breaks its loop, so for a moment the old listener is still
    // accepting and a reconnect would be handed the very daemon we asked to
    // die — which reads as "the restart failed".
    let mut gone = false;
    for _ in 0..60 {
        if !sock.exists() {
            gone = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if !gone {
        // Wedged (a blocked writer, a stuck provisioning join). Do not spawn
        // into that — churn without progress.
        return Err("it did not shut down".into());
    }

    let stream =
        connect_or_spawn(repo_root, &sock, Duration::from_secs(8)).map_err(|e| e.to_string())?;
    let fresh = handshake(stream).map_err(|e| e.to_string())?;
    if fresh.daemon.pid == old_pid {
        return Err("it came back as the same process".into());
    }
    Ok(fresh)
}

/// Connect, re-spawning the daemon on a cadence while we wait.
///
/// `budget` is how long a daemon may take to come up once the lock is FREE.
/// While something holds the lock — the old daemon finishing its shutdown,
/// or the one we just spawned between its flock and its bind — nothing is
/// spawned (it would only lose the flock and exit) and the budget does not
/// run; that wait is bounded by [`HANDOVER_MAX`] instead. Before this the
/// stopwatch ran through the handover, and a shutdown that outlasted it left
/// the user with no board and no daemon (dogfood 2026-09-04: a `U` during a
/// parallel e2e run).
///
/// Repeat-spawning stays safe: a spawn that lands in the last millisecond of
/// a handover loses the flock and exits quietly without touching the socket,
/// the lock file, or any state. One extra fork+exec, and the next attempt
/// wins.
fn connect_or_spawn(repo_root: &Path, sock: &Path, budget: Duration) -> Result<UnixStream> {
    let lock = Paths::for_repo(repo_root)?.lock_file();
    let start = Instant::now();
    let mut deadline = start + budget;
    let mut next_spawn = start;
    loop {
        let last = match UnixStream::connect(sock) {
            Ok(s) => {
                mesimon_backend_tmux::set_clofork(&s)?;
                return Ok(s);
            }
            Err(e) => e,
        };
        let now = Instant::now();
        if lock_held(&lock) {
            crate::loader::step(crate::loader::Step::Stop);
            if now >= start + HANDOVER_MAX {
                bail!(
                    "a daemon still holds {} after {} s — it did not finish shutting down",
                    lock.display(),
                    HANDOVER_MAX.as_secs()
                );
            }
            // The budget is the next daemon's, from the moment the lock is
            // its to take.
            deadline = now + budget;
            std::thread::sleep(Duration::from_millis(50));
            continue;
        }
        if now >= deadline {
            bail!("daemon did not come up: {last}");
        }
        if now >= next_spawn {
            crate::loader::step(crate::loader::Step::Spawn);
            mesimon_daemon::spawn_detached(repo_root)?;
            next_spawn = now + Duration::from_millis(400);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Connect to a daemon that is ALREADY listening, or fail at once.
///
/// The observer's road (T-291). No spawn, no lock wait, no budget: a second
/// connection is a passive reader, and bringing a daemon up — or holding
/// still for thirty seconds while one shuts down — is the board's own
/// client's business, not a background thread's.
fn open_existing(repo_root: &Path) -> Result<Conn> {
    handshake(connect_existing(repo_root)?)
}

/// The listening daemon's socket, dialled, or why not.
fn connect_existing(repo_root: &Path) -> Result<UnixStream> {
    let sock = Paths::for_repo(repo_root)?.orch_sock();
    let stream =
        UnixStream::connect(&sock).with_context(|| format!("no daemon on {}", sock.display()))?;
    mesimon_backend_tmux::set_clofork(&stream)?;
    Ok(stream)
}

fn open(repo_root: &Path) -> Result<Conn> {
    let paths = Paths::for_repo(repo_root)?;
    let sock = paths.orch_sock();
    let stream = connect_or_spawn(repo_root, &sock, Duration::from_secs(5))?;
    handshake(stream)
}

/// The snapshot lane's connection (T-812): `open_existing` without the
/// `Subscribe`. A lane never reads a push — the board's own connection
/// does — and a subscriber nobody drains would grow its event channel by
/// one entry per push for the board's whole life.
fn open_lane(repo_root: &Path) -> Result<Conn> {
    // A lane opens beside a board connection that already had its Hello
    // answered, so its wait stays a request's: a starting daemon is the
    // board connection's to wait out.
    hello(connect_existing(repo_root)?, PROTOCOL_VERSION, RESPONSE_WAIT)
}

/// One read asked on `lane` from a thread of its own, which dies with the
/// reply (`ask_read_lane`).
fn on_lane(
    lane: &Arc<Mutex<Option<Conn>>>,
    repo_root: &Path,
    command: Command,
) -> Receiver<Result<Response>> {
    let (tx, rx) = channel();
    let repo_root = repo_root.to_path_buf();
    let lane = Arc::clone(lane);
    std::thread::spawn(move || {
        let mut lane = lane.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let _ = tx.send(ask_read_lane(&mut lane, &repo_root, command));
    });
    rx
}

/// One read (a snapshot, a note) on the lane: the kept connection, or a
/// fresh one when there is none. A kept connection that fails outright was
/// opened on a daemon that is gone (a `U` reload, a crash and a respawn):
/// one fresh dial asks the one that is there now, and a read is safe to ask
/// twice. A timeout is not that — the daemon is up and slow, and a second
/// wait would double it. Any failure drops the lane, so the next ask dials.
fn ask_read_lane(lane: &mut Option<Conn>, repo_root: &Path, command: Command) -> Result<Response> {
    let kept = lane.is_some();
    let first = match lane.as_mut() {
        Some(c) => c.request(command.clone()),
        None => open_lane(repo_root).and_then(|c| lane.insert(c).request(command.clone())),
    };
    let reply = match first {
        Err(e) if kept && outage(&e) != Outage::Slow => {
            *lane = None;
            open_lane(repo_root).and_then(|c| lane.insert(c).request(command))
        }
        other => other,
    };
    if reply.is_err() {
        *lane = None;
    }
    reply
}

/// Wire up the reader thread, say Hello, subscribe — and record what the
/// daemon said about itself.
fn handshake(stream: UnixStream) -> Result<Conn> {
    let mut c = hello(stream, PROTOCOL_VERSION, HELLO_WAIT)?;
    c.request(Command::Subscribe)?;
    Ok(c)
}

/// Hello and Shutdown have the same wire shape in protocols 1 and 2. This
/// connection is deliberately short-lived and never enters `Client::conn`.
fn shutdown_existing(sock: &Path) -> Result<Response> {
    let mut c = match hello(UnixStream::connect(sock)?, PROTOCOL_VERSION, HELLO_WAIT) {
        Ok(c) => c,
        Err(error) if upgradeable(&error) => hello(UnixStream::connect(sock)?, 1, HELLO_WAIT)?,
        Err(error) => return Err(error),
    };
    c.request(Command::Shutdown)
}

/// `wait` bounds the `Hello`'s answer alone; every later request on the
/// connection waits `RESPONSE_WAIT`.
fn hello(stream: UnixStream, version: u32, wait: Duration) -> Result<Conn> {
    // A write the daemon never drains ends within the same wait a reply
    // gets (T-812 re-review): the lane's thread, and the board's, never
    // hang on a full socket buffer.
    mesimon_backend_tmux::set_clofork(&stream)?;
    stream.set_write_timeout(Some(RESPONSE_WAIT))?;
    let write = mesimon_backend_tmux::try_clone_clofork(&stream)?;
    let (rtx, rrx): (Sender<Response>, Receiver<Response>) = channel();
    let (etx, erx) = channel();
    let reader = BufReader::new(stream);
    std::thread::spawn(move || {
        for line in reader.lines() {
            let Ok(line) = line else { break };
            if let Ok(resp) = serde_json::from_str::<Response>(&line) {
                if rtx.send(resp).is_err() {
                    break;
                }
            } else if serde_json::from_str::<mesimon_core::command::Event>(&line).is_ok() {
                let _ = etx.send(());
            }
        }
    });

    let mut c = Conn { write, responses: rrx, events: erx, daemon: DaemonIdent::default() };
    let hello = c.request_within(
        Command::Hello { version, client: format!("mesimon-tui/{}", env!("CARGO_PKG_VERSION")) },
        wait,
    )?;
    match hello {
        Response::Hello {
            version: received,
            daemon_pid,
            build,
            exe_stamp,
            detached,
            presence_token,
            ..
        } if received == version => {
            c.daemon = DaemonIdent { pid: daemon_pid, build, exe_stamp, detached, presence_token };
        }
        Response::Err { message } => {
            if let Some(other) = message
                .strip_prefix(&format!("protocol {version} unsupported; daemon speaks "))
                .and_then(|other| other.parse::<u32>().ok())
            {
                return Err(ProtocolMismatch(other).into());
            }
            bail!("daemon refused: {message}");
        }
        other => bail!("unexpected hello response: {other:?}"),
    }
    Ok(c)
}

impl Drop for Conn {
    fn drop(&mut self) {
        // Wake the reader even when a refused Hello leaves the peer open.
        // Otherwise each reconnect leaks a reader and its socket descriptor.
        let _ = self.write.shutdown(std::net::Shutdown::Both);
    }
}

impl Conn {
    fn request(&mut self, command: Command) -> Result<Response> {
        self.request_within(command, RESPONSE_WAIT)
    }

    fn request_within(&mut self, command: Command, wait: Duration) -> Result<Response> {
        self.exchange(command, wait, None)
    }

    fn exchange(
        &mut self,
        command: Command,
        wait: Duration,
        progress: Option<(&Sender<Result<Response>>, Instant)>,
    ) -> Result<Response> {
        let focus = matches!(
            command,
            Command::FocusStart { .. } | Command::OpenTerminal { .. } | Command::GateStatus
        );
        let wait = if focus { wait.min(FOCUS_WAIT) } else { wait };
        let limit = Instant::now() + wait;
        let until = progress.map_or(limit, |(_, end)| end.min(limit));
        let envelope = Envelope { principal: Principal::Local, command };
        let mut json = serde_json::to_vec(&mesimon_core::command::WireRequest {
            envelope,
            mcp_protocol: 0,
            focus_v1: focus,
            setup_v1: true,
        })?;
        json.push(b'\n');
        let remaining = || {
            until
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
                .ok_or(ResponseTimeout(wait))
        };
        let bounded = progress.is_some() || focus;
        if bounded {
            self.write.set_write_timeout(Some(remaining()?))?;
        }
        self.write.write_all(&json).context("write to daemon")?;
        if bounded {
            self.write.set_write_timeout(Some(RESPONSE_WAIT))?;
        }
        loop {
            match self.responses.recv_timeout(if bounded { remaining()? } else { wait }) {
                Ok(Response::FocusRepairing) if focus => {
                    // Even if the view is gone, drain the final reply before returning the loan.
                    if let Some((tx, _)) = progress {
                        let _ = tx.send(Ok(Response::FocusRepairing));
                    }
                }
                Ok(response) => return Ok(response),
                Err(RecvTimeoutError::Timeout) => return Err(ResponseTimeout(wait).into()),
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(anyhow!("the daemon hung up before answering"))
                }
            }
        }
    }
}

/// A separate, existing-daemon-only lane. Coalesce keystrokes and never
/// make drawing or the terminal handover wait for a socket response.
#[derive(Clone, Copy)]
struct Pulse {
    token: uuid::Uuid,
    focused: bool,
    input: Option<Instant>,
    attached_pid: Option<u32>,
}
struct PresenceLane {
    latest: Arc<Mutex<Option<Pulse>>>,
    wake: std::sync::mpsc::SyncSender<()>,
    sent: Option<(Pulse, Instant)>,
}
impl PresenceLane {
    fn start(repo: PathBuf) -> Self {
        let (wake, rx) = std::sync::mpsc::sync_channel(1);
        let latest = Arc::new(Mutex::new(None::<Pulse>));
        let slot = latest.clone();
        std::thread::spawn(move || {
            let mut conn = None;
            loop {
                let timed = match rx.recv_timeout(Duration::from_secs(5)) {
                    Ok(()) => false,
                    Err(RecvTimeoutError::Timeout) => true,
                    Err(RecvTimeoutError::Disconnected) => break,
                };
                let Some(p) = *slot.lock().unwrap_or_else(|p| p.into_inner()) else { continue };
                // The UI loop is blocked for the duration of a tmux attach.
                // On screen, only a live loop renews the lease.
                if timed && p.attached_pid.is_none() {
                    continue;
                }
                if conn.is_none() {
                    conn = open_lane(&repo).ok()
                }
                let Some(c) = &mut conn else { continue };
                if c.daemon.presence_token.is_none() {
                    continue;
                }
                let cmd = Command::BoardPresence {
                    token: p.token,
                    focused: p.focused,
                    input_age_ms: p.input.map(|i| i.elapsed().as_millis() as u64),
                    attached_pid: p.attached_pid,
                };
                if !matches!(c.request(cmd), Ok(Response::Ok)) {
                    conn = None
                }
            }
        });
        Self { latest, wake, sent: None }
    }
    fn update(&mut self, p: Pulse) {
        if let Some((prev, at)) = self.sent {
            if prev.token == p.token
                && prev.focused == p.focused
                && prev.attached_pid == p.attached_pid
                && at.elapsed() < Duration::from_secs(5)
                && (prev.input == p.input
                    || (prev.input.is_some() && at.elapsed() < Duration::from_millis(500)))
            {
                return;
            }
        }
        self.sent = Some((p, Instant::now()));
        *self.latest.lock().unwrap_or_else(|p| p.into_inner()) = Some(p);
        let _ = self.wake.try_send(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// T-1994, walk row 2: a restart from the phone leaves a successor that
    /// holds the socket and the lock within milliseconds. The reload waits
    /// for the daemon it saw to be gone, never the whole handover.
    #[test]
    fn the_reload_waits_for_the_daemon_it_saw_never_its_successor() {
        let dir = std::env::temp_dir().join(format!("msmn-gone-{}", ulid::Ulid::new()));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("orch.sock");
        let lock = dir.join("lock");
        std::fs::write(&sock, "").unwrap();
        let held = std::fs::File::create(&lock).unwrap();
        // SAFETY: an exclusive flock on a descriptor this test owns.
        assert_eq!(
            unsafe { libc::flock(std::os::unix::io::AsRawFd::as_raw_fd(&held), libc::LOCK_EX) },
            0
        );

        // The successor holds both; the old daemon exits, and its parent has
        // not reaped it yet: the wait ends all the same.
        let mut old = std::process::Command::new("sleep").arg("0.2").spawn().unwrap();
        let pid = old.id();
        let began = Instant::now();
        assert!(await_gone(&sock, &lock, Some(pid), Duration::from_secs(20)));
        assert!(began.elapsed() < Duration::from_secs(5), "{:?}", began.elapsed());
        old.wait().unwrap();

        // The old daemon still running, socket and lock held: it waits.
        assert!(!await_gone(&sock, &lock, Some(std::process::id()), Duration::from_millis(200)));

        // Nothing known of the old daemon (`U` on a closed connection): the
        // socket gone and the lock free end it, as before.
        drop(held);
        std::fs::remove_file(&sock).unwrap();
        assert!(await_gone(&sock, &lock, None, Duration::from_secs(5)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn read_command(reader: &mut BufReader<UnixStream>) -> Command {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let envelope: Envelope = serde_json::from_str(&line).unwrap();
        assert_eq!(envelope.principal, Principal::Local);
        envelope.command
    }

    fn reply(reader: &mut BufReader<UnixStream>, response: Response) {
        writeln!(reader.get_mut(), "{}", serde_json::to_string(&response).unwrap()).unwrap();
    }

    #[test]
    fn focus_failure_timeout_drops_the_loan_and_retry_uses_the_fresh_connection() {
        let pair = || {
            let (write, peer) = UnixStream::pair().unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let (send, responses) = channel();
            (
                Conn { write, responses, events: channel().1, daemon: DaemonIdent::default() },
                send,
                BufReader::new(peer),
            )
        };
        let capable = |peer: &mut BufReader<UnixStream>| {
            let mut line = String::new();
            peer.read_line(&mut line).unwrap();
            let req: mesimon_core::command::WireRequest = serde_json::from_str(&line).unwrap();
            assert!(req.focus_v1 && req.envelope.principal == Principal::Local);
            req.envelope.command
        };
        let mut client = Client::base(Path::new("."));
        let (conn, send, mut peer) = pair();
        client.conn = Some(conn);
        let until = Instant::now() + Duration::from_millis(400);
        let rx = client.request_until(Command::GateStatus, until);
        assert!(matches!(capable(&mut peer), Command::GateStatus));
        std::thread::sleep(Duration::from_millis(200));
        send.send(Response::FocusRepairing).unwrap();
        assert!(matches!(rx.recv().unwrap().unwrap(), Response::FocusRepairing));
        assert_eq!(
            outage(&rx.recv_timeout(Duration::from_millis(310)).unwrap().unwrap_err()),
            Outage::Slow
        );
        assert!(!client.healthy());
        assert_eq!(peer.read_line(&mut String::new()).unwrap(), 0);

        let (dial, dialing) = channel();
        client.reopening = Some(dialing);
        assert!(!client.redial().unwrap());
        let (conn, send, mut peer) = pair();
        dial.send(Ok((conn, None))).unwrap();
        assert!(client.redial().unwrap());
        let rx = client.request_async(Command::FocusStart { session: uuid::Uuid::nil() });
        assert!(matches!(capable(&mut peer), Command::FocusStart { .. }));
        send.send(Response::FocusRepairing).unwrap();
        send.send(Response::Attach { argv: vec!["grant".into()] }).unwrap();
        assert!(matches!(rx.recv().unwrap().unwrap(), Response::FocusRepairing));
        assert!(matches!(rx.recv().unwrap().unwrap(), Response::Attach { .. }));

        // Losing a consumer must not leave its final reply for the next command.
        drop(client.request_async(Command::OpenTerminal { ticket: None }));
        assert!(matches!(capable(&mut peer), Command::OpenTerminal { .. }));
        send.send(Response::FocusRepairing).unwrap();
        send.send(Response::FocusUnavailable {
            reason: mesimon_core::command::FocusUnavailableReason::Ended,
        })
        .unwrap();
        let limit = Instant::now() + Duration::from_secs(1);
        while !client.redial().unwrap() {
            assert!(Instant::now() < limit);
        }
        send.send(Response::Ok).unwrap();
        assert!(matches!(client.request(Command::TerminalEnd).unwrap(), Response::Ok));
        assert!(matches!(read_command(&mut peer), Command::TerminalEnd));
    }

    /// Reproduce the old daemon's literal refusal on a socket which stays
    /// open. The normal handshake must neither downgrade nor leave its
    /// reader alive. Only the explicit shutdown road can use protocol 1.
    #[test]
    fn refused_hello_closes_the_connection_without_downgrading() {
        let (client, server) = UnixStream::pair().unwrap();
        server.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let peer = std::thread::spawn(move || {
            let mut reader = BufReader::new(server);
            assert!(matches!(read_command(&mut reader), Command::Hello { version: 2, .. }));
            reply(
                &mut reader,
                Response::Err { message: "protocol 2 unsupported; daemon speaks 1".into() },
            );
            let mut line = String::new();
            assert_eq!(reader.read_line(&mut line).unwrap(), 0, "no fallback or subscription");
        });
        let error = handshake(client).err().expect("v1 is not a board connection");
        assert!(upgradeable(&error));
        peer.join().unwrap();
    }

    #[test]
    fn explicit_shutdown_negotiates_only_the_known_legacy_control_protocol() {
        use std::os::unix::net::UnixListener;
        struct SocketFile(PathBuf);
        impl Drop for SocketFile {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        for version in [1, 2, 3] {
            // Short enough for macOS sun_path; unique, owned, and removed
            // on unwind. No daemon, tmux, model, or user repository involved.
            let socket =
                SocketFile(PathBuf::from(format!("/tmp/msmn-wire-{}.sock", ulid::Ulid::new())));
            let listener = UnixListener::bind(&socket.0).unwrap();
            listener.set_nonblocking(true).unwrap();
            let peer = std::thread::spawn(move || {
                let accept = || {
                    let deadline = Instant::now() + Duration::from_secs(5);
                    loop {
                        match listener.accept() {
                            Ok((stream, _)) => {
                                stream.set_nonblocking(false).unwrap();
                                stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                                return BufReader::new(stream);
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                                assert!(Instant::now() < deadline, "control connection missing");
                                std::thread::sleep(Duration::from_millis(5));
                            }
                            Err(e) => panic!("accept: {e}"),
                        }
                    }
                };
                let mut reader = accept();
                assert!(matches!(read_command(&mut reader), Command::Hello { version: 2, .. }));
                if version != 2 {
                    reply(
                        &mut reader,
                        Response::Err {
                            message: format!("protocol 2 unsupported; daemon speaks {version}"),
                        },
                    );
                    assert_eq!(reader.read_line(&mut String::new()).unwrap(), 0);
                    if version == 3 {
                        return;
                    }
                    reader = accept();
                    assert!(matches!(read_command(&mut reader), Command::Hello { version: 1, .. }));
                }
                reply(
                    &mut reader,
                    Response::Hello {
                        presence_token: None,
                        bound_prompts: false,
                        version,
                        daemon_pid: 123,
                        build: "0.0.1".into(),
                        exe_stamp: None,
                        detached: false,
                        repo_root: String::new(),
                        crown: None,
                        board_open: None,
                    },
                );
                assert!(matches!(read_command(&mut reader), Command::Shutdown));
                reply(&mut reader, Response::Ok);
                assert_eq!(reader.read_line(&mut String::new()).unwrap(), 0);
            });
            let result = shutdown_existing(&socket.0);
            if version == 3 {
                assert!(result.is_err(), "never downgrade an unknown protocol");
            } else {
                assert!(matches!(result.unwrap(), Response::Ok));
            }
            peer.join().unwrap();
        }
    }

    /// A daemon still starting answers its first Hello late (T-1149): the
    /// handshake waits the wait it was given, and a timeout names it.
    #[test]
    fn a_late_hello_is_waited_for_within_its_own_wait() {
        let late = |wait: Duration| {
            let (client, server) = UnixStream::pair().unwrap();
            let peer = std::thread::spawn(move || {
                let mut reader = BufReader::new(server);
                let _ = read_command(&mut reader);
                std::thread::sleep(Duration::from_millis(400));
                // A client that gave up has hung up: the late answer may
                // meet a closed socket.
                let hello = serde_json::to_string(&Response::Hello {
                    presence_token: None,
                    bound_prompts: false,
                    version: PROTOCOL_VERSION,
                    daemon_pid: 7,
                    build: String::new(),
                    exe_stamp: None,
                    detached: true,
                    repo_root: String::new(),
                    crown: None,
                    board_open: None,
                })
                .unwrap();
                let _ = writeln!(reader.get_mut(), "{hello}");
            });
            let got = hello(client, PROTOCOL_VERSION, wait);
            peer.join().unwrap();
            got
        };
        assert_eq!(late(Duration::from_secs(5)).expect("waited out").daemon.pid, 7);
        let error = late(Duration::from_millis(100)).err().expect("gave up");
        assert_eq!(outage(&error), Outage::Slow);
        assert!(error.downcast_ref::<ResponseTimeout>().is_some_and(|t| t.0.as_millis() == 100));
    }

    #[test]
    fn hello_must_echo_the_requested_version() {
        let (client, server) = UnixStream::pair().unwrap();
        let peer = std::thread::spawn(move || {
            let mut reader = BufReader::new(server);
            let _ = read_command(&mut reader);
            reply(
                &mut reader,
                Response::Hello {
                    presence_token: None,
                    bound_prompts: false,
                    version: 99,
                    daemon_pid: 123,
                    build: String::new(),
                    exe_stamp: None,
                    detached: false,
                    repo_root: String::new(),
                    crown: None,
                    board_open: None,
                },
            );
        });
        assert!(handshake(client).is_err());
        peer.join().unwrap();
    }

    /// The probe reads a daemon's exclusive flock as held, and its release
    /// as free — without ever taking the lock itself.
    #[test]
    fn lock_probe_follows_the_holder() {
        let dir = std::env::temp_dir().join(format!("msmn-lock-probe-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let lock = dir.join("daemon.lock");
        assert!(!lock_held(&lock), "a lock nobody holds reads free (and the probe creates it)");
        assert!(lock.exists());

        // A stand-in daemon: exclusive flock, held for the scope.
        let holder = std::fs::OpenOptions::new().write(true).open(&lock).unwrap();
        let fd = std::os::unix::io::AsRawFd::as_raw_fd(&holder);
        assert_eq!(unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) }, 0);
        assert!(lock_held(&lock), "an exclusive holder reads held");
        // The probe took nothing: the holder can still re-lock exclusively.
        assert_eq!(unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) }, 0);
        drop(holder);
        // Release is prompt, not instantaneous, and the assertion has to say
        // the first thing rather than the second. Another thread in this
        // binary can be between `fork` and `exec` holding an INHERITED copy
        // of this descriptor — same open file description, so the same flock
        // — which keeps the lock alive past our close until CLOEXEC fires.
        // (`release.rs`'s install test runs a `Command`; at
        // `--test-threads=128` this landed in the window about 2% of runs,
        // and `lsof` found no holder at all by the next probe.) The product
        // never notices: both callers poll, so a stale `held` costs one more
        // 100 ms turn of a loop that was already turning.
        let deadline = Instant::now() + Duration::from_secs(5);
        while lock_held(&lock) {
            assert!(Instant::now() < deadline, "release reads free");
            std::thread::sleep(Duration::from_millis(1));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn ident(build: &str, mtime: u64, detached: bool) -> DaemonIdent {
        DaemonIdent {
            presence_token: None,
            // Any pid but our own: the in-process guard is tested separately.
            pid: std::process::id() + 1,
            build: build.into(),
            exe_stamp: Some(ExeStamp { mtime_ms: mtime, len: 100 }),
            detached,
        }
    }

    fn stamp(mtime: u64) -> Option<ExeStamp> {
        Some(ExeStamp { mtime_ms: mtime, len: 100 })
    }

    /// `build_skew` reads `MESIMON_NO_DAEMON_RESTART`, and the seam test sets
    /// it — process-wide, while cargo runs the rest of this module on other
    /// threads. Every test here takes this lock first, or the seam leaks into
    /// whichever positive assertion happens to be mid-flight (seen:
    /// `empty_build_falls_through_to_the_stamp` failing about one workspace
    /// run in three). A poisoned lock is not a failure of the thing under
    /// test, so the guard steps over it.
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn env_guard() -> std::sync::MutexGuard<'static, ()> {
        ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A daemon living inside our own process is the in-process one the e2e
    /// tests run. Structural guard: no test can trip the restart path.
    #[test]
    fn never_restarts_a_daemon_in_our_own_process() {
        let _env = env_guard();
        let mut d = ident("0.0.1", 1, true);
        d.pid = std::process::id();
        assert!(!build_skew(&d, stamp(2)));
    }

    /// A human's foreground `mesimon daemon --repo` is never killed under
    /// them, however stale it looks.
    #[test]
    fn never_restarts_a_foreground_daemon() {
        let _env = env_guard();
        assert!(!build_skew(&ident("0.0.1", 1, false), stamp(2)));
    }

    /// The release-time signal: an OLDER daemon is skew.
    #[test]
    fn older_build_is_skew() {
        let _env = env_guard();
        assert!(build_skew(&ident("0.0.1", 1, true), stamp(1)));
    }

    /// ...and a NEWER daemon is not. This is the rule that stops two TUIs of
    /// different builds from restarting each other forever.
    #[test]
    fn newer_daemon_is_left_alone() {
        let _env = env_guard();
        assert!(!build_skew(&ident("99.0.0", 1, true), stamp(1)));
    }

    /// A version we cannot order is a version we do not act on.
    #[test]
    fn unparseable_build_is_never_skew() {
        let _env = env_guard();
        assert!(!build_skew(&ident("not-a-version", 1, true), stamp(1)));
    }

    /// The dogfood signal: the version is frozen at 0.1.0-dev across every
    /// rebuild, so the exe stamp is what actually moves.
    #[test]
    fn same_build_newer_exe_is_skew() {
        let _env = env_guard();
        let d = ident(env!("CARGO_PKG_VERSION"), 5, true);
        assert!(build_skew(&d, stamp(6)), "our binary is newer");
        assert!(!build_skew(&d, stamp(5)), "identical stamp is not skew");
        assert!(!build_skew(&d, stamp(4)), "an older client leaves it alone");
    }

    /// Unknown on either side means unknown, never "changed" (D26).
    #[test]
    fn unknown_stamp_is_never_skew() {
        let _env = env_guard();
        let mut d = ident(env!("CARGO_PKG_VERSION"), 1, true);
        assert!(!build_skew(&d, None));
        d.exe_stamp = None;
        assert!(!build_skew(&d, stamp(2)));
    }

    /// A daemon too old to name itself reports an empty build. It is left
    /// alone unless its exe stamp says otherwise — the bootstrap gap.
    #[test]
    fn empty_build_falls_through_to_the_stamp() {
        let _env = env_guard();
        let d = ident("", 5, true);
        assert!(build_skew(&d, stamp(6)));
        assert!(!build_skew(&d, stamp(4)));
    }

    /// The seam that turns the whole mechanism off.
    #[test]
    fn env_seam_disables_restart() {
        let _env = env_guard();
        let d = ident("0.0.1", 1, true);
        // (0.0.1 is older than any real build, so this is genuine skew.)
        assert!(build_skew(&d, stamp(2)), "skew without the seam");
        // SAFETY: `env_guard` holds off every other reader in this module,
        // and no daemon thread reads env here.
        unsafe { std::env::set_var("MESIMON_NO_DAEMON_RESTART", "1") };
        let off = build_skew(&d, stamp(2));
        unsafe { std::env::remove_var("MESIMON_NO_DAEMON_RESTART") };
        assert!(!off);
    }

    /// The snapshot lane (T-812) dials once and keeps the connection across
    /// asks, never subscribes, and when the daemon behind it hangs up (a
    /// reload) one fresh dial answers the next ask. A listening socket at a
    /// scratch repo's own `orch.sock` plays the daemon: no daemon, tmux or
    /// user repository involved.
    #[test]
    fn the_snapshot_lane_keeps_one_connection_and_never_subscribes() {
        use std::os::unix::net::UnixListener;
        struct Scratch(PathBuf, PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.1);
                let _ = std::fs::remove_dir(self.1.parent().unwrap());
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let repo = std::env::temp_dir().join(format!("msmn-lane-{}", ulid::Ulid::new()));
        std::fs::create_dir_all(&repo).unwrap();
        let paths = Paths::for_repo(&repo).unwrap();
        std::fs::create_dir_all(&paths.rt_dir).unwrap();
        let scratch = Scratch(repo.clone(), paths.orch_sock());
        let listener = UnixListener::bind(&scratch.1).unwrap();
        listener.set_nonblocking(true).unwrap();
        let peer = std::thread::spawn(move || {
            let accept = || {
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            stream.set_nonblocking(false).unwrap();
                            stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                            return BufReader::new(stream);
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(Instant::now() < deadline, "lane connection missing");
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(e) => panic!("accept: {e}"),
                    }
                }
            };
            let hello = Response::Hello {
                presence_token: None,
                bound_prompts: false,
                version: PROTOCOL_VERSION,
                daemon_pid: 123,
                build: "0.0.1".into(),
                exe_stamp: None,
                detached: false,
                repo_root: String::new(),
                crown: None,
                board_open: None,
            };
            let mut hellos = 0;
            // The first connection: one Hello, then two snapshots, then the
            // daemon hangs up under it.
            let mut reader = accept();
            assert!(matches!(read_command(&mut reader), Command::Hello { .. }));
            hellos += 1;
            reply(&mut reader, hello.clone());
            for _ in 0..2 {
                assert!(matches!(read_command(&mut reader), Command::Snapshot), "no Subscribe");
                reply(&mut reader, Response::Ok);
            }
            drop(reader);
            // The second: the ask after the hang-up dials again, once.
            let mut reader = accept();
            assert!(matches!(read_command(&mut reader), Command::Hello { .. }));
            hellos += 1;
            reply(&mut reader, hello);
            assert!(matches!(read_command(&mut reader), Command::Snapshot));
            reply(&mut reader, Response::Ok);
            hellos
        });
        let mut client = Client { restart_suppressed: true, observer: true, ..Client::base(&repo) };
        let wait = Duration::from_secs(5);
        for _ in 0..2 {
            let got = client.snapshot_detached().recv_timeout(wait).unwrap().unwrap();
            assert!(matches!(got, Response::Ok), "{got:?}");
        }
        // The peer closed the first connection; the lane finds out on this
        // ask and dials once more, with the reply still an answer.
        let deadline = Instant::now() + wait;
        let got = loop {
            match client.snapshot_detached().recv_timeout(wait).unwrap() {
                Ok(r) => break r,
                Err(e) => assert!(Instant::now() < deadline, "lane never came back: {e}"),
            }
        };
        assert!(matches!(got, Response::Ok), "{got:?}");
        assert_eq!(peer.join().unwrap(), 2, "one dial per daemon, none per ask");
        drop(scratch);
    }
}
