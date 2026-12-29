//! A tmux-owned supervisor for the native Codex UI and its dedicated server.
//!
//! Native observations follow the existing relay. The board's authorized
//! input uses the same connection and the same observation ledger. The
//! independent audit connection remains read-only.

mod board_input;

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use mesimon_core::board::{SessionState, UnknownReason};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use signal_hook::iterator::{backend::SignalDelivery, exfiltrator::SignalOnly};
use tungstenite::protocol::{Message, WebSocketConfig};
use tungstenite::WebSocket;

use super::observation::{Ledger, Update};
use super::{write_json, LaunchPhase, RuntimeConfig, Snapshot};
use crate::agents::{AgentActivity, AgentPreview};

const MAX_MESSAGE: usize = 32 * 1024 * 1024;
const MAX_BUFFERED: usize = 256;
const START_TIMEOUT: Duration = Duration::from_secs(20);
// The daemon holds a seat whose last heartbeat is over fifteen seconds old.
const MTIME_HEARTBEAT: Duration = Duration::from_secs(3);
const _: () = assert!(MTIME_HEARTBEAT.as_millis() as u64 * 5 <= super::Snapshot::STALE_MS);
// Older daemons read heartbeat_ms from JSON and time it out after five seconds.
const JSON_HEARTBEAT: Duration = Duration::from_secs(1);
const DESCENDANT_SAMPLE_INTERVAL: Duration = Duration::from_secs(1);
const BOARD_INPUT_POLL_INTERVAL: Duration = Duration::from_millis(125);
const PUBLISH_INTERVAL: Duration = Duration::from_millis(250);

struct Signals {
    pending: SignalDelivery<UnixStream, SignalOnly>,
    // An audit result also wakes the relay, even if neither peer sends another frame.
    wake: UnixStream,
    /// The outside signal that ended the run (T-1975), SIGTERM or SIGHUP; an
    /// interrupt is the person's way out.
    ended_by: Option<i32>,
}
impl Signals {
    fn install() -> io::Result<Self> {
        let (read, wake) = UnixStream::pair()?;
        mesimon_backend_tmux::set_clofork(&read)?;
        mesimon_backend_tmux::set_clofork(&wake)?;
        wake.set_nonblocking(true)?;
        let pending = SignalDelivery::with_pipe(
            read,
            mesimon_backend_tmux::try_clone_clofork(&wake)?,
            SignalOnly,
            [libc::SIGTERM, libc::SIGHUP, libc::SIGINT, libc::SIGCHLD],
        )?;
        Ok(Self { pending, wake, ended_by: None })
    }

    fn terminated(&mut self) -> bool {
        let mut terminated = false;
        for signal in self.pending.pending().filter(|signal| *signal != libc::SIGCHLD) {
            terminated = true;
            if matches!(signal, libc::SIGTERM | libc::SIGHUP) {
                self.ended_by.get_or_insert(signal);
            }
        }
        terminated
    }
}

/// PID reuse cannot turn an unrelated process into a cleanup target. Parent
/// and group can change during exec/detach; the kernel start identity cannot.
#[derive(Clone, Debug)]
struct ProcessIdentity {
    pid: libc::pid_t,
    parent: libc::pid_t,
    group: libc::pid_t,
    started: (u64, u64),
    zombie: bool,
    stopped: bool,
}
impl ProcessIdentity {
    fn same(&self, other: &Self) -> bool {
        self.pid == other.pid && self.started == other.started
    }
}

fn process_identity(pid: libc::pid_t) -> Result<Option<ProcessIdentity>> {
    #[cfg(test)]
    let result =
        tests::identity_fault(pid).map_or_else(|| read_identity(pid), |err| Err(err.into()));
    #[cfg(not(test))]
    let result = read_identity(pid);
    match result {
        Err(err)
            if err
                .downcast_ref::<io::Error>()
                .is_some_and(|e| matches!(e.raw_os_error(), Some(libc::ESRCH | libc::ENOENT))) =>
        {
            Ok(None)
        }
        result => result.map(Some).with_context(|| format!("cannot identify process {pid}")),
    }
}

#[cfg(target_os = "macos")]
fn read_identity(pid: libc::pid_t) -> Result<ProcessIdentity> {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let read = unsafe {
        libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, info.as_mut_ptr().cast(), size)
    };
    if read <= 0 {
        return Err(io::Error::last_os_error().into());
    }
    if read != size {
        bail!("incomplete process identity ({read} of {size} bytes)");
    }
    let info = unsafe { info.assume_init() };
    Ok(ProcessIdentity {
        pid,
        parent: info.pbi_ppid as i32,
        group: info.pbi_pgid as i32,
        started: (info.pbi_start_tvsec, info.pbi_start_tvusec),
        zombie: info.pbi_status == libc::SZOMB,
        stopped: info.pbi_status == libc::SSTOP,
    })
}

#[cfg(target_os = "linux")]
fn read_identity(pid: libc::pid_t) -> Result<ProcessIdentity> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/stat"))?;
    // comm is parenthesized and may itself contain spaces/parentheses.
    let tail = text.rsplit_once(')').context("malformed process stat")?.1;
    let fields: Vec<_> = tail.split_whitespace().collect();
    if fields.len() < 20 {
        bail!("truncated process stat");
    }
    Ok(ProcessIdentity {
        pid,
        parent: fields[1].parse()?,
        group: fields[2].parse()?,
        started: (fields[19].parse()?, 0),
        zombie: fields[0] == "Z",
        stopped: matches!(fields[0], "T" | "t"),
    })
}

fn process_table() -> Result<BTreeMap<libc::pid_t, ProcessIdentity>> {
    #[cfg(target_os = "macos")]
    let pids = {
        let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
        if count <= 0 || count > 65_280 {
            bail!("process enumeration unavailable or exceeds bound");
        }
        let mut pids = vec![0i32; count as usize + 256];
        let length = unsafe {
            libc::proc_listallpids(
                pids.as_mut_ptr().cast(),
                (pids.len() * std::mem::size_of::<i32>()) as libc::c_int,
            )
        };
        if length <= 0 || length as usize >= pids.len() {
            bail!("process enumeration was incomplete");
        }
        pids.truncate(length as usize);
        pids
    };
    #[cfg(target_os = "linux")]
    let pids = {
        let mut pids = Vec::new();
        for entry in std::fs::read_dir("/proc")? {
            if let Ok(pid) = entry?.file_name().to_string_lossy().parse::<i32>() {
                pids.push(pid);
            }
            if pids.len() > 65_536 {
                bail!("process enumeration exceeds bound");
            }
        }
        pids
    };
    let mut table = BTreeMap::new();
    for pid in pids {
        if pid <= 0 {
            continue;
        }
        // Other users' metadata may be private. A known owned PID is checked
        // separately below; inability to read it is never evidence of exit.
        if let Ok(Some(identity)) = process_identity(pid) {
            table.insert(pid, identity);
        }
    }
    Ok(table)
}

#[derive(Default)]
struct ProcessTree {
    known: BTreeMap<libc::pid_t, ProcessIdentity>,
    // Last verified identities only. These cannot seed ancestry or receive a
    // signal until a fresh read matches the saved start time.
    unverified: BTreeMap<libc::pid_t, ProcessIdentity>,
    log: Option<File>,
    server: Option<ProcessIdentity>,
    uncertain: bool,
    next_sample: Option<Instant>,
}
impl ProcessTree {
    fn inspect(&mut self, pid: libc::pid_t) -> Result<Option<ProcessIdentity>> {
        match process_identity(pid) {
            Err(error)
                if error
                    .downcast_ref::<io::Error>()
                    .is_some_and(|e| e.kind() == ErrorKind::PermissionDenied) =>
            {
                // A hidden process could fork and reparent a tool between
                // samples. Even a later identity match cannot close that gap.
                self.uncertain = true;
                if !self.unverified.contains_key(&pid) {
                    if let Some(log) = &mut self.log {
                        let _ = writeln!(log, "Codex runtime ownership check: {error:#}");
                    }
                }
                if let Some(before) = self.known.remove(&pid) {
                    self.unverified.insert(pid, before);
                }
                Ok(None)
            }
            Ok(None) => {
                self.unverified.remove(&pid);
                Ok(None)
            }
            result => result,
        }
    }

    fn root(&mut self, pid: u32, server: bool) -> Result<()> {
        let Some(identity) = self.inspect(pid as i32).inspect_err(|_| self.uncertain = true)?
        else {
            // Child::try_wait still watches the direct child. Without a
            // starting identity it cannot establish ownership of descendants.
            self.uncertain = true;
            return Ok(());
        };
        if server {
            self.server = Some(identity.clone());
        }
        self.known.insert(pid as i32, identity);
        Ok(())
    }

    fn extend(&mut self, table: &BTreeMap<libc::pid_t, ProcessIdentity>) -> Result<()> {
        loop {
            let children: Vec<_> = table
                .values()
                .filter(|entry| {
                    !entry.zombie
                        && !self.known.contains_key(&entry.pid)
                        && self.known.get(&entry.parent).is_some_and(|parent| {
                            table.get(&parent.pid).is_some_and(|current| parent.same(current))
                        })
                })
                .cloned()
                .collect();
            if children.is_empty() {
                break;
            }
            if self.known.len() + self.unverified.len() + children.len() > 4096 {
                self.uncertain = true;
                bail!("owned descendant bound exceeded");
            }
            self.known.extend(children.into_iter().map(|entry| (entry.pid, entry)));
        }
        Ok(())
    }

    fn refresh(&mut self, closing: bool) -> Result<()> {
        let mut table = process_table()?;
        let missing: Vec<_> = self
            .known
            .keys()
            .chain(self.unverified.keys())
            .filter(|pid| !table.contains_key(pid))
            .copied()
            .collect();
        for pid in missing {
            if let Some(current) = self.inspect(pid)? {
                table.insert(pid, current);
            }
        }
        self.unverified.retain(|pid, before| {
            let Some(current) = table.get(pid) else { return true };
            if before.same(current) && !current.zombie {
                self.known.insert(*pid, before.clone());
            }
            false
        });
        if !closing
            && self.server.as_ref().is_some_and(|server| {
                !table
                    .get(&server.pid)
                    .is_some_and(|current| server.same(current) && !current.zombie)
            })
        {
            // An unexpectedly lost ancestor may have reparented a new child
            // before a sample. Never claim a complete cleanup audit in that gap.
            self.uncertain = true;
        }
        self.known.retain(|pid, before| {
            let Some(current) = table.get(pid) else { return false };
            if !before.same(current) || current.zombie {
                return false;
            }
            *before = current.clone();
            true
        });
        self.extend(&table)?;
        Ok(())
    }

    /// Remember tools while their ancestry is visible, even if their launching
    /// shell exits before cleanup. Socket traffic must never postpone this scan.
    fn sample(&mut self) -> Result<Instant> {
        if let Some(next) = self.next_sample {
            if Instant::now() < next {
                return Ok(next);
            }
        }
        self.refresh(false).inspect_err(|_| self.uncertain = true)?;
        let next = Instant::now() + DESCENDANT_SAMPLE_INTERVAL;
        self.next_sample = Some(next);
        Ok(next)
    }

    fn relay_ended(&mut self, result: &Result<()>) {
        if result.is_err() && self.server.is_some() {
            // The launched CLI can be a live Node wrapper around the native
            // server. A broken relay may mean that an inner ancestor already
            // exited and reparented children before the next process sample.
            // Cleaning every remembered PID cannot close that observation gap.
            self.uncertain = true;
        }
    }

    fn signal(&mut self, signal: libc::c_int) -> Result<()> {
        let targets: Vec<_> = self.known.keys().copied().collect();
        for pid in targets {
            if self
                .inspect(pid)?
                .is_some_and(|current| self.known[&pid].same(&current) && !current.zombie)
            {
                signal_owned(pid, signal)?;
            } else {
                self.known.remove(&pid);
            }
        }
        Ok(())
    }

    fn stop(&mut self) -> Result<()> {
        // Capture and freeze ancestry before the server can exit/reparent its
        // tools. Repeat until every descendant, including its own groups, is
        // frozen. This also catches forks racing the first snapshot.
        self.refresh(false)?;
        let freeze_deadline = Instant::now() + Duration::from_secs(1);
        loop {
            self.signal(libc::SIGSTOP)?;
            let before: Vec<_> =
                self.known.values().map(|entry| (entry.pid, entry.started)).collect();
            self.refresh(true)?;
            let after: Vec<_> =
                self.known.values().map(|entry| (entry.pid, entry.started)).collect();
            if after == before && self.known.values().all(|entry| entry.stopped) {
                break;
            }
            if Instant::now() >= freeze_deadline {
                self.uncertain = true;
                break;
            }
        }
        // SIGCONT lets queued SIGTERM handlers run. All later signals recheck
        // start identities, including descendants now reparented to init.
        for signal in [libc::SIGTERM, libc::SIGKILL] {
            self.signal(signal)?;
            self.signal(libc::SIGCONT)?;
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                self.refresh(true)?;
                if self.known.is_empty() {
                    if self.uncertain {
                        bail!("descendant ownership had an observation gap");
                    }
                    return Ok(());
                }
                // Newly discovered descendants receive the same rung.
                self.signal(signal)?;
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        bail!(
            "owned descendants survived cleanup: {:?}",
            self.known.values().map(|entry| (entry.pid, entry.group)).collect::<Vec<_>>()
        )
    }
}

/// Own only processes and paths created by this supervisor. Cleanup follows
/// exact descendant ancestry even when a tool creates a separate process group.
#[derive(Default)]
struct Owned {
    server: Option<Child>,
    native: Option<Child>,
    sockets: Vec<PathBuf>,
    tree: ProcessTree,
}
impl Owned {
    fn cleanup(&mut self) -> Result<()> {
        let mut failures = Vec::new();
        if self.server.is_some() || self.native.is_some() || !self.tree.known.is_empty() {
            if let Err(error) = self.tree.stop() {
                // Never strand a process we froze if inspection fails.
                let _ = self.tree.signal(libc::SIGCONT);
                failures.push(format!("descendant cleanup: {error}"));
            }
        }
        // Stop checkout-mutating tools before the display process. Each
        // successful stop consumes its handle so Drop cannot signal a reused
        // PID after cleanup has already been acknowledged.
        if let Some(child) = &mut self.server {
            match stop(child) {
                Ok(()) => {
                    self.server.take();
                }
                Err(error) => failures.push(format!("app-server cleanup: {error}")),
            }
        }
        if let Some(child) = &mut self.native {
            match stop(child) {
                Ok(()) => {
                    self.native.take();
                }
                Err(error) => failures.push(format!("native terminal cleanup: {error}")),
            }
        }
        self.sockets.retain(|path| match std::fs::remove_file(path) {
            Ok(()) => false,
            Err(error) if error.kind() == ErrorKind::NotFound => false,
            Err(error) => {
                failures.push(format!("socket cleanup {}: {error}", path.display()));
                true
            }
        });
        if !failures.is_empty() {
            bail!("{}", failures.join("; "));
        }
        Ok(())
    }
}
impl Drop for Owned {
    fn drop(&mut self) {
        // A panic or early return still tries bounded cleanup, but only the
        // explicit successful cleanup path may emit a stopped acknowledgement.
        if let Err(error) = self.cleanup() {
            eprintln!("Codex runtime cleanup failed: {error}");
        }
    }
}

fn signal_owned(target: libc::pid_t, signal: libc::c_int) -> Result<()> {
    if unsafe { libc::kill(target, signal) } == 0 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH) {
        Ok(())
    } else {
        Err(error.into())
    }
}

fn stop(child: &mut Child) -> Result<()> {
    let pid = child.id() as libc::pid_t;
    let target = pid;
    if child.try_wait()?.is_some() {
        return Ok(());
    }
    signal_owned(target, libc::SIGTERM)?;
    for (signal, grace) in
        [(libc::SIGTERM, Duration::from_secs(2)), (libc::SIGKILL, Duration::from_secs(2))]
    {
        if signal == libc::SIGKILL {
            if child.try_wait()?.is_some() {
                return Ok(());
            }
            eprintln!("Codex runtime: force-stopping owned child {target}");
            signal_owned(target, signal)?;
        }
        let deadline = Instant::now() + grace;
        while Instant::now() < deadline {
            let reaped = child.try_wait()?.is_some();
            // Descendants were checked separately; this reaps only the
            // exact direct child whose handle this supervisor owns.
            if reaped {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    bail!("owned child {target} still exists after cleanup deadline")
}

/// The exit code: 128 and the signal where SIGTERM or SIGHUP ended the run
/// (T-1975), as if this process had not caught it to clean up. At 0 the
/// board read a seat somebody killed as one a person had quit.
pub fn run(config_path: &Path) -> Result<i32> {
    let mut bytes = Vec::new();
    File::open(config_path)?.take(65_537).read_to_end(&mut bytes)?;
    if bytes.len() > 65_536 {
        bail!("Codex runtime configuration exceeds 64 KiB");
    }
    let config: RuntimeConfig = serde_json::from_slice(&bytes)?;
    let mut signals = Signals::install()?;
    let mut observation = Observation::new(&config);
    observation.publish(&config)?;
    let result = supervise(&config, &mut observation, &mut signals);
    // The native half can take a group's signal and be gone before the relay
    // looks.
    signals.terminated();
    if observation.snapshot.stopped && observation.snapshot.turn_id.is_none() {
        observation.snapshot.turn_id =
            observation.ledger.as_ref().and_then(|ledger| ledger.last_turn.clone());
    }
    observation.snapshot.observation_hold = true;
    observation.snapshot.state = SessionState::Unknown { reason: UnknownReason::ObservationLost };
    observation.snapshot.compacting = false;
    observation.preview.activity = None;
    // A terminal pane exit is interpreted by the daemon's normal pane reaper.
    // Loss of the observation stream must never manufacture a completion.
    let publish_result = observation.publish(&config);
    let result = result.and(publish_result);
    if let Err(error) = &result {
        // The pane may disappear before a person can inspect its stderr.
        // Preserve a bounded diagnostic beside the owned app-server log.
        use std::io::Write;
        let path = config.snapshot_path.with_extension("app-server.log");
        if let Ok(mut log) = OpenOptions::new().create(true).append(true).mode(0o600).open(path) {
            let diagnostic = bound_text(format!("{error:#}"), 4096);
            let _ = writeln!(log, "{}", super::failure_line(config.generation, &diagnostic));
        }
    }
    result.map(|()| signals.ended_by.map_or(0, |signal| 128 + signal))
}

fn socket_config() -> WebSocketConfig {
    WebSocketConfig::default().max_message_size(Some(MAX_MESSAGE)).max_frame_size(Some(MAX_MESSAGE))
}

/// Handshakes and writes retain their blocking deadlines, including automatic
/// WebSocket replies. After upgrade, reads drain just the bytes available now.
#[derive(Debug)]
struct RelayStream {
    socket: UnixStream,
    upgraded: bool,
}
impl RelayStream {
    fn new(socket: UnixStream) -> io::Result<Self> {
        mesimon_backend_tmux::set_clofork(&socket)?;
        // macOS can inherit the proxy listener's O_NONBLOCK across accept.
        socket.set_nonblocking(false)?;
        socket.set_read_timeout(Some(Duration::from_secs(2)))?;
        socket.set_write_timeout(Some(Duration::from_secs(2)))?;
        Ok(Self { socket, upgraded: false })
    }
}
impl Read for RelayStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if !self.upgraded {
            return self.socket.read(buf);
        }
        loop {
            let n = unsafe {
                libc::recv(
                    self.socket.as_raw_fd(),
                    buf.as_mut_ptr().cast(),
                    buf.len(),
                    libc::MSG_DONTWAIT,
                )
            };
            if n >= 0 {
                return Ok(n as usize);
            }
            let error = io::Error::last_os_error();
            if error.kind() != ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }
}
impl Write for RelayStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.socket.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.socket.flush()
    }
}

fn wait_for_relay(fds: [RawFd; 3], deadline: Instant) -> io::Result<()> {
    let mut fds = fds.map(|fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 });
    let remaining = deadline.saturating_duration_since(Instant::now());
    let millis = remaining.as_nanos().div_ceil(1_000_000) as i32;
    let result = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, millis) };
    if result < 0 {
        let error = io::Error::last_os_error();
        if error.kind() != ErrorKind::Interrupted {
            return Err(error);
        }
    }
    Ok(())
}

fn supervise(
    config: &RuntimeConfig,
    observation: &mut Observation,
    signals: &mut Signals,
) -> Result<()> {
    let mut owned = Owned::default();
    let result = relay(config, observation, &mut owned, signals);
    owned.tree.relay_ended(&result);
    let cleanup = owned.cleanup();
    observation.snapshot.stopped = cleanup.is_ok() && !owned.tree.uncertain;
    if let Err(error) = &cleanup {
        eprintln!("Codex runtime cleanup failed: {error}");
    }
    result.and(cleanup)
}

/// Native success/Close can be a reaction to an inner server crash while its
/// CLI wrapper is still alive. Require a live private listener before accepting
/// that as an intentional quit. This nonblocking connect sends no RPC or data.
fn verify_upstream_listener(path: &Path) -> Result<()> {
    use super::ProbeFail;
    match super::connect_probe(path) {
        Err(ProbeFail::Path) => bail!("Codex upstream endpoint cannot be verified on native quit"),
        Err(ProbeFail::Socket(e)) => Err(e).context("create Codex quit liveness probe"),
        Err(ProbeFail::NonBlock(e)) => Err(e).context("bound Codex quit liveness probe"),
        Ok(connected) => connected
            .context("Codex app-server listener is unavailable or unverified on native quit"),
    }
}

/// A remote Codex terminal rejects permission overrides on its resume CLI.
/// The server still needs every launch flag. The terminal takes the remaining
/// flags. Carry the explicit column defaults whenever that terminal starts,
/// resumes or forks a person's conversation, including a temporary side chat.
struct NativeLaunch<'a> {
    flags: Vec<&'a String>,
    resume_permissions: serde_json::Map<String, Value>,
}

impl<'a> NativeLaunch<'a> {
    fn from_config(config: &'a RuntimeConfig) -> Result<Self> {
        let mut launch = Self { flags: Vec::new(), resume_permissions: Default::default() };
        for pair in config.config_flags.chunks(2) {
            let permission = match pair {
                [flag, setting] if config.resume.is_some() && flag == "-c" => {
                    setting.split_once('=')
                }
                _ => None,
            };
            let (field, value) = match permission {
                Some(("approval_policy", value)) => ("approvalPolicy", value),
                Some(("sandbox_mode", value)) => ("sandbox", value),
                _ => {
                    launch.flags.extend(pair);
                    continue;
                }
            };
            let value =
                serde_json::from_str::<String>(value).context("invalid Codex launch permission")?;
            launch.resume_permissions.insert(field.into(), Value::String(value));
        }
        Ok(launch)
    }

    fn apply_permissions(&self, frame: &mut Value) -> bool {
        let conversation = match frame["method"].as_str() {
            Some("thread/fork") => true,
            Some("thread/start" | "thread/resume") => frame["params"]["ephemeral"] != true,
            _ => false,
        };
        if self.resume_permissions.is_empty() || !conversation {
            return false;
        }
        let Some(params) = frame["params"].as_object_mut() else { return false };
        if self.resume_permissions.contains_key("sandbox") {
            // The named profile and an explicit sandbox are mutually exclusive.
            params.remove("permissions");
        }
        params.extend(self.resume_permissions.clone());
        true
    }
}

fn relay(
    config: &RuntimeConfig,
    observation: &mut Observation,
    owned: &mut Owned,
    signals: &mut Signals,
) -> Result<()> {
    let listener = UnixListener::bind(&config.proxy_socket).context("bind native Codex relay")?;
    mesimon_backend_tmux::set_clofork(&listener).context("protect native Codex relay")?;
    owned.sockets.push(config.proxy_socket.clone());
    listener.set_nonblocking(true)?;
    if config.upstream_socket.exists() {
        bail!("Codex upstream socket already exists: {}", config.upstream_socket.display());
    }
    let log_path = config.snapshot_path.with_extension("app-server.log");
    let log = OpenOptions::new().create(true).append(true).mode(0o600).open(&log_path)?;
    owned.tree.log = Some(log.try_clone()?);
    let mut server = Command::new(&config.executable);
    server
        .args(&config.config_flags)
        .args(["app-server", "--listen"])
        .arg(format!("unix://{}", config.upstream_socket.display()))
        .current_dir(&config.cwd)
        .envs(config.env.iter().cloned())
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .process_group(0);
    owned.server = Some(server.spawn().context("start Codex app-server")?);
    owned.tree.root(owned.server.as_ref().expect("spawned server").id(), true)?;
    owned.sockets.push(config.upstream_socket.clone());
    let deadline = Instant::now() + START_TIMEOUT;
    while !config.upstream_socket.exists() {
        owned.tree.sample()?;
        check_children(owned)?;
        if signals.terminated() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            bail!("Codex app-server startup timed out; see {}", log_path.display());
        }
        observation.publish(config)?;
        std::thread::sleep(Duration::from_millis(50));
    }
    let launch = NativeLaunch::from_config(config)?;
    let mut native = Command::new(&config.executable);
    native
        .arg("--remote")
        .arg(format!("unix://{}", config.proxy_socket.display()))
        .arg("-C")
        .arg(&config.cwd)
        .args(&launch.flags)
        .current_dir(&config.cwd)
        .envs(config.env.iter().cloned())
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    if let Some(thread) = &config.resume {
        native.args(["resume", thread]);
    }
    owned.native = Some(native.spawn().context("start native Codex terminal")?);
    owned.tree.root(owned.native.as_ref().expect("spawned terminal").id(), false)?;
    let stream = loop {
        owned.tree.sample()?;
        check_children(owned)?;
        if signals.terminated() {
            return Ok(());
        }
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(e) if e.kind() == ErrorKind::WouldBlock => {}
            Err(e) => return Err(e.into()),
        }
        if Instant::now() >= deadline {
            bail!("native Codex connection timed out");
        }
        observation.publish(config)?;
        std::thread::sleep(Duration::from_millis(20));
    };
    let stream = RelayStream::new(stream)?;
    let mut native = tungstenite::accept_with_config(stream, Some(socket_config()))
        .map_err(|e| anyhow!("native Codex handshake: {e}"))?;
    let upstream = RelayStream::new(UnixStream::connect(&config.upstream_socket)?)?;
    let (mut upstream, _) =
        tungstenite::client::client_with_config("ws://localhost/", upstream, Some(socket_config()))
            .map_err(|e| anyhow!("Codex app-server handshake: {e}"))?;
    native.get_mut().upgraded = true;
    upstream.get_mut().upgraded = true;
    relay_connected(config, observation, owned, signals, native, upstream, &launch)
}

fn relay_connected(
    config: &RuntimeConfig,
    observation: &mut Observation,
    owned: &mut Owned,
    signals: &mut Signals,
    mut native: WebSocket<RelayStream>,
    mut upstream: WebSocket<RelayStream>,
    launch: &NativeLaunch<'_>,
) -> Result<()> {
    let fds = [
        native.get_ref().socket.as_raw_fd(),
        upstream.get_ref().socket.as_raw_fd(),
        signals.pending.get_read().as_raw_fd(),
    ];
    let mut publish_by = None;
    let heartbeat_interval = observation.heartbeat_interval();
    let mut board_input = board_input::BoardInput::default();
    loop {
        if signals.terminated() {
            return Ok(());
        }
        // Server loss can also make the native client exit successfully.
        // Preserve the upstream failure instead of misclassifying that as quit.
        if let Some(child) = &mut owned.server {
            if let Some(status) = child.try_wait()? {
                bail!("Codex app-server exited ({status})");
            }
        }
        if let Some(child) = &mut owned.native {
            if let Some(status) = child.try_wait()? {
                if !status.success() {
                    bail!("native Codex exited ({status})");
                }
                verify_upstream_listener(&config.upstream_socket)?;
                return Ok(());
            }
        }
        // Small fair batches keep UI traffic and heartbeats moving even during
        // streamed replies. No additional initialize/subscription is injected.
        let mut native_drained = false;
        for _ in 0..32 {
            let next = match board_input.take_native() {
                Some(frame) => Some(Message::Text(frame.to_string().into())),
                None => receive(&mut native).context("read native Codex")?,
            };
            let Some(mut message) = next else {
                native_drained = true;
                break;
            };
            if matches!(message, Message::Ping(_) | Message::Pong(_)) {
                continue;
            }
            if let Message::Text(text) = &message {
                publish_by.get_or_insert_with(|| Instant::now() + PUBLISH_INTERVAL);
                let mut frame = serde_json::from_str::<Value>(text)?;
                let original_id = frame["id"].clone();
                if !board_input.native(&mut frame, observation)? {
                    continue;
                }
                let permissions_set = launch.apply_permissions(&mut frame);
                observation.before_native_forward(config, &frame)?;
                if permissions_set || original_id != frame["id"] {
                    message = Message::Text(frame.to_string().into());
                }
            }
            let closed = matches!(message, Message::Close(_));
            upstream.send(message).context("forward native Codex message")?;
            if closed {
                if let Some(child) = &mut owned.server {
                    if let Some(status) = child.try_wait()? {
                        bail!("Codex app-server exited while native client closed ({status})");
                    }
                }
                verify_upstream_listener(&config.upstream_socket)?;
                return Ok(());
            }
        }
        let mut upstream_drained = false;
        for _ in 0..32 {
            let Some(mut message) = receive(&mut upstream).context("read Codex app-server")? else {
                upstream_drained = true;
                break;
            };
            if matches!(message, Message::Ping(_) | Message::Pong(_)) {
                continue;
            }
            if let Message::Text(text) = &message {
                publish_by.get_or_insert_with(|| Instant::now() + PUBLISH_INTERVAL);
                let mut frame = serde_json::from_str::<Value>(text)?;
                let original_id = frame["id"].clone();
                if !board_input.server(config, observation, &mut frame)? {
                    continue;
                }
                if original_id != frame["id"] {
                    message = Message::Text(frame.to_string().into());
                }
            }
            let closed = matches!(message, Message::Close(_));
            native.send(message).context("forward Codex app-server message")?;
            if closed {
                bail!("Codex app-server disconnected");
            }
        }
        if native_drained && upstream_drained {
            // A fair-batch boundary is not proof that the observation queue
            // is empty. Do not apply an audit ahead of already queued work.
            if let Some(frame) = board_input.next(config, observation)? {
                upstream
                    .send(Message::Text(frame.to_string().into()))
                    .context("forward board Codex input")?;
            }
            if observation.poll_audit(config, &signals.wake)? {
                publish_by = Some(Instant::now());
            }
        }
        let next_sample = owned.tree.sample()?;
        let heartbeat = observation.last_write + heartbeat_interval;
        let mut deadline = publish_by.unwrap_or(heartbeat).min(heartbeat);
        if Instant::now() >= deadline {
            observation.publish(config)?;
            publish_by = None;
            deadline = observation.last_write + heartbeat_interval;
        }
        if native_drained && upstream_drained {
            // A full batch can leave complete frames inside tungstenite even
            // when the kernel buffers are empty. Only park after WouldBlock.
            let deadline = deadline.min(next_sample);
            let deadline = if observation.snapshot.bound_input {
                deadline.min(Instant::now() + BOARD_INPUT_POLL_INTERVAL)
            } else {
                deadline
            };
            wait_for_relay(fds, deadline)?;
        }
    }
}

fn check_children(owned: &mut Owned) -> Result<()> {
    if let Some(child) = &mut owned.server {
        if let Some(status) = child.try_wait()? {
            bail!("Codex app-server exited ({status})");
        }
    }
    if let Some(child) = &mut owned.native {
        if let Some(status) = child.try_wait()? {
            bail!("native Codex exited during startup ({status})");
        }
    }
    Ok(())
}

fn receive(socket: &mut WebSocket<RelayStream>) -> Result<Option<Message>> {
    match socket.read() {
        Ok(message @ (Message::Ping(_) | Message::Pong(_))) => {
            socket.flush()?;
            Ok(Some(message))
        }
        Ok(message @ (Message::Text(_) | Message::Close(_))) => Ok(Some(message)),
        Ok(_) => bail!("unsupported native Codex WebSocket message"),
        Err(tungstenite::Error::Io(error)) if error.kind() == ErrorKind::WouldBlock => Ok(None),
        Err(error) => Err(error.into()),
    }
}

#[derive(Debug)]
struct Selection {
    method: String,
    thread: Option<String>,
    role: Role,
}

/// Whose conversation a native selection request, or a request on a thread,
/// concerns (T-1571). Codex 0.171's workspace opens side chats beside the
/// seat's conversation in the same pane: a `thread/fork` with
/// `attachToSource` (or `ephemeral` for a temporary one), reopened later by
/// `thread/resume`. They share the checkout, so their work holds it, but they
/// never become the seat's conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    /// Selects the seat's conversation, or mutates it.
    Foreground,
    /// A side chat, or work on one.
    Side,
    /// A resume of a conversation this runtime has not seen: a saved side
    /// chat being reopened looks the same as a person's `/resume` until its
    /// result says which. Pending selection for the phase; side work for the
    /// hold, so a finished seat is never projected `Running` meanwhile.
    Unresolved,
    /// Native bookkeeping: system threads, reads.
    Neutral,
}

struct InFlight {
    role: Role,
    // Shell and settings RPCs still enter the target's ledger and fence
    // audits, but their replies are not evidence of a new task turn.
    task: bool,
}

/// A thread result that is a side chat: an attached fork of another
/// conversation (`attachedToThreadId`, an experimental field the native TUI
/// receives), or the TUI's own side-chat source (Codex 0.171 and 0.172,
/// `tui/src/app_server_session.rs` `ATTACHED_SIDE_CHAT_SOURCE`).
fn side_thread(thread: &Value) -> bool {
    thread["attachedToThreadId"].as_str().is_some_and(|parent| !parent.is_empty())
        || thread["threadSource"] == "tui_side_chat"
}

/// At most this many side chats are tracked per runtime; one more fails closed.
const MAX_SIDE_THREADS: usize = 1024;
struct Audit {
    revision: u64,
    threads: BTreeMap<String, Value>,
}
type StateEvidence = (
    Option<String>,
    Option<String>,
    SessionState,
    bool,
    Option<String>,
    bool,
    Option<String>,
    Option<String>,
    LaunchPhase,
    bool,
);

struct Observation {
    last_counted_turn: Option<String>,
    published_snapshot: Option<Snapshot>,
    last_write: Instant,
    published_state: Option<StateEvidence>,
    published_completions: BTreeSet<(String, String)>,
    revoked_completions: BTreeSet<(String, String)>,
    snapshot: Snapshot,
    ledger: Option<Ledger>,
    retired: BTreeMap<String, Ledger>,
    owned_threads: BTreeSet<String>,
    pending: BTreeMap<String, Selection>,
    /// The launch's phase before any selection answered, which a phase falls
    /// back to when nothing is selected and nothing is pending.
    initial_phase: LaunchPhase,
    /// A foreground selection failed explicitly before any conversation was
    /// selected: no proof either way that none was created, so the phase
    /// stays `SelectionPending`, as it always did.
    selection_unconfirmed: bool,
    /// Unanswered native requests by role. A `Foreground` one is a mutation
    /// of the seat; a `Side` or `Unresolved` one holds the checkout as side
    /// work.
    native_requests: BTreeMap<String, InFlight>,
    /// Side chats this runtime has seen (T-1571), bounded by
    /// `MAX_SIDE_THREADS`. Never in `owned_threads`, never the seat.
    side_threads: BTreeSet<String>,
    /// Ledgers of side chats with observed activity since the last clean
    /// audit.
    side_work: BTreeMap<String, Ledger>,
    /// Side work was forwarded or observed and no audit has proved it ended.
    side_unobserved: bool,
    /// The native client's `turn/steer` requests on the foreground thread
    /// still unanswered (T-845); an answer without an error is a steer the
    /// running turn took, counted on the snapshot.
    steers: BTreeSet<String>,
    system_threads: BTreeSet<String>,
    mutation_unobserved: bool,
    buffered: Vec<Value>,
    buffered_bytes: usize,
    preview: AgentPreview,
    published_preview: Option<AgentPreview>,
    revision: u64,
    needs_audit: bool,
    audit: Option<Receiver<Result<Audit>>>,
    next_audit: Instant,
    /// When the published hold began, and when its turn closed under it
    /// (T-843); 0 while nothing holds, or while the turn runs.
    hold_since_ms: u64,
    closed_since_ms: u64,
}
impl Observation {
    fn new(config: &RuntimeConfig) -> Self {
        let initial_phase = if config.resume.is_none() {
            LaunchPhase::BeforeSelection
        } else {
            LaunchPhase::SelectionPending
        };
        Self {
            last_counted_turn: None,
            published_snapshot: None,
            last_write: Instant::now(),
            published_state: None,
            published_completions: BTreeSet::new(),
            revoked_completions: BTreeSet::new(),
            snapshot: Snapshot {
                session: config.session,
                generation: config.generation,
                sequence: 0,
                last_tool_ns: Some(0),
                heartbeat_ms: 0,
                mtime_heartbeat: config.mtime_heartbeat,
                thread_id: None,
                thread_before_first_turn: None,
                launch_phase: initial_phase,
                turn_id: None,
                state: SessionState::Spawning,
                observation_hold: true,
                history_path: None,
                title: None,
                plan: None,
                plan_key: None,
                request: None,
                stopped: false,
                rate_limits: None,
                rate_limits_at_ms: 0,
                hold: None,
                releases: 0,
                last_release: None,
                turn_number: Some(0),
                steers: 0,
                compactions: 0,
                last_compaction: None,
                compacting: false,
                compaction_completed: false,
                collaboration_mode: None,
                side_work_hold: false,
                has_side_chats: false,
                bound_input: false,
                paired_hand_permit: true,
                receipt: None,
                answer_offer: None,
                resumed_side_parent: None,
            },
            ledger: None,
            retired: BTreeMap::new(),
            owned_threads: BTreeSet::new(),
            pending: BTreeMap::new(),
            initial_phase,
            selection_unconfirmed: false,
            native_requests: BTreeMap::new(),
            side_threads: BTreeSet::new(),
            side_work: BTreeMap::new(),
            side_unobserved: false,
            steers: BTreeSet::new(),
            system_threads: BTreeSet::new(),
            mutation_unobserved: false,
            buffered: Vec::new(),
            buffered_bytes: 0,
            preview: AgentPreview::default(),
            published_preview: None,
            revision: 0,
            needs_audit: false,
            audit: None,
            next_audit: Instant::now(),
            hold_since_ms: 0,
            closed_since_ms: 0,
        }
    }

    fn before_native_forward(&mut self, config: &RuntimeConfig, frame: &Value) -> Result<()> {
        let before = (self.snapshot.launch_phase, self.snapshot.has_side_chats);
        self.outgoing(frame)?;
        if before != (self.snapshot.launch_phase, self.snapshot.has_side_chats) {
            self.publish(config)?;
        }
        Ok(())
    }

    fn before_server_forward(&mut self, config: &RuntimeConfig, frame: Value) -> Result<()> {
        let (phase, thread, side) = (
            self.snapshot.launch_phase,
            self.snapshot.thread_id.clone(),
            self.snapshot.has_side_chats,
        );
        self.incoming(config, frame)?;
        if phase != self.snapshot.launch_phase
            || thread != self.snapshot.thread_id
            || side != self.snapshot.has_side_chats
        {
            self.publish(config)?;
        }
        Ok(())
    }

    fn outgoing(&mut self, frame: &Value) -> Result<()> {
        self.record_outgoing(frame, false)
    }

    fn record_outgoing(&mut self, frame: &Value, board: bool) -> Result<()> {
        // Native input is part of continuity too. An audit which raced a
        // forwarded turn/approval must not release the checkout before its
        // server-side effects become observable.
        self.revision = self.revision.wrapping_add(1);
        let Some(method) = frame["method"].as_str() else { return Ok(()) };
        let params = &frame["params"];
        let role = self.request_role(method, params);
        if let Some(id) = frame.get("id") {
            if self.native_requests.len() >= 1024 {
                bail!("too many pending native Codex requests");
            }
            let task = !matches!(method, "thread/shellCommand" | "thread/settings/update");
            self.native_requests.insert(id.to_string(), InFlight { role, task });
            match role {
                Role::Foreground if task && !board => self.mutation_unobserved = true,
                Role::Side | Role::Unresolved => self.side_unobserved = true,
                _ => {}
            }
            if method == "turn/steer"
                && params["threadId"].as_str().is_some()
                && params["threadId"].as_str() == self.snapshot.thread_id.as_deref()
            {
                self.steers.insert(id.to_string());
            }
        }
        // Each turn names the mode it runs in (T-847): an accepted plan's
        // implementation goes back to `default` with no settings notice.
        if method == "turn/start" {
            self.note_mode(params, &params["collaborationMode"]);
        }
        if !matches!(method, "thread/start" | "thread/resume" | "thread/fork") {
            return Ok(());
        }
        // An ephemeral start is native system work (titles, predictions) and
        // selects nothing. An ephemeral fork is a temporary side chat: its
        // result is remembered as one, and holds nothing until it works.
        let selection = match (params["ephemeral"] == true, method) {
            (true, "thread/fork") => Role::Side,
            (true, _) => return Ok(()),
            (false, _) => role,
        };
        let Some(id) = frame.get("id") else {
            // A selection nothing can answer: no proof either way.
            if matches!(selection, Role::Foreground | Role::Unresolved) {
                self.selection_unconfirmed = true;
                self.derive_phase();
            }
            return Ok(());
        };
        if self.pending.len() >= 128 {
            bail!("too many pending Codex thread selections");
        }
        self.pending.insert(
            id.to_string(),
            Selection {
                method: method.into(),
                thread: params["threadId"].as_str().map(str::to_owned),
                role: selection,
            },
        );
        // Published by the relay before it forwards this native selection
        // (`before_native_forward`): a later missing response cannot be
        // mistaken for proof that no conversation was ever created.
        self.derive_phase();
        Ok(())
    }

    /// What a native request concerns (T-1571). Only mutations hold: a turn
    /// method, a selection, a compaction, a review, shell input or settings.
    fn request_role(&self, method: &str, params: &Value) -> Role {
        let thread = params["threadId"].as_str();
        if params["ephemeral"] == true || thread.is_some_and(|t| self.system_threads.contains(t)) {
            return Role::Neutral;
        }
        let mutation = method.starts_with("turn/")
            || matches!(
                method,
                "thread/start"
                    | "thread/resume"
                    | "thread/fork"
                    | "thread/compact/start"
                    | "thread/shellCommand"
                    | "thread/settings/update"
                    | "review/start"
            );
        if !mutation {
            return Role::Neutral;
        }
        if thread.is_some_and(|t| self.side_threads.contains(t)) {
            // A plain fork of a side chat may stand on its own: its result
            // decides, as a reopen's does.
            return if method == "thread/fork" && params["attachToSource"] != true {
                Role::Unresolved
            } else {
                Role::Side
            };
        }
        match method {
            "thread/fork" if params["attachToSource"] == true => Role::Side,
            // The seat's own conversation, the launch's first selection, or
            // one this pane already owned: a foreground resume. Anything else
            // may be a saved side chat until its result says otherwise.
            "thread/resume"
                if !thread.is_some_and(|t| {
                    self.snapshot.thread_id.as_deref() == Some(t)
                        || self.owned_threads.contains(t)
                        || self.retired.contains_key(t)
                }) && self.snapshot.thread_id.is_some() =>
            {
                Role::Unresolved
            }
            _ => Role::Foreground,
        }
    }

    /// The launch phase follows the selections themselves (T-1571): pending
    /// while a foreground selection, or one not yet known to be a side chat,
    /// is unanswered; else selected once a conversation is; else the
    /// launch's own starting phase.
    fn derive_phase(&mut self) {
        self.snapshot.has_side_chats = !self.side_threads.is_empty()
            || self
                .pending
                .values()
                .any(|selection| matches!(selection.role, Role::Side | Role::Unresolved));
        self.snapshot.launch_phase = if self.selection_unconfirmed
            || self
                .pending
                .values()
                .any(|selection| matches!(selection.role, Role::Foreground | Role::Unresolved))
        {
            LaunchPhase::SelectionPending
        } else if self.snapshot.thread_id.is_some() {
            LaunchPhase::Selected
        } else {
            self.initial_phase
        };
    }

    /// Remember a side chat (T-1571). Never the seat, never `owned_threads`.
    fn remember_side(&mut self, id: &str) -> Result<()> {
        if !self.side_threads.contains(id) {
            if self.side_threads.len() >= MAX_SIDE_THREADS {
                bail!("too many native Codex side chats");
            }
            self.side_threads.insert(id.into());
        }
        self.owned_threads.remove(id);
        Ok(())
    }

    fn incoming(&mut self, config: &RuntimeConfig, frame: Value) -> Result<()> {
        self.note_rate_limits(&frame);
        // The seat's own compactions only (T-1571): a side chat's is no
        // context the crown's rules may have lost.
        if matches!(frame["method"].as_str(), Some("item/started" | "item/completed"))
            && frame["params"]["item"]["type"] == "contextCompaction"
            && frame["params"]["threadId"].as_str().is_some()
            && frame["params"]["threadId"].as_str() == self.snapshot.thread_id.as_deref()
        {
            self.snapshot.compactions = self.snapshot.compactions.saturating_add(1);
        }
        if frame.get("method").is_none() {
            if let Some(id) = frame.get("id") {
                self.native_requests.remove(&id.to_string());
                if self.steers.remove(&id.to_string()) && frame.get("error").is_none() {
                    self.snapshot.steers = self.snapshot.steers.saturating_add(1);
                }
            }
            let returned_thread = &frame["result"]["thread"];
            if returned_thread["ephemeral"] == true && returned_thread["threadSource"] == "system" {
                if let Some(id) = returned_thread["id"].as_str() {
                    if self.system_threads.len() >= 1024 {
                        bail!("too many native Codex system threads");
                    }
                    self.system_threads.insert(id.into());
                }
            }
            if let Some(selection) =
                frame.get("id").and_then(|id| self.pending.remove(&id.to_string()))
            {
                self.answered(config, &selection, &frame)?;
                self.derive_phase();
            }
        }
        if self.ledger.is_some() {
            self.observe(config, &frame);
        } else if frame["params"].get("threadId").is_some() {
            self.buffered_bytes += serde_json::to_vec(&frame)?.len();
            if self.buffered.len() >= MAX_BUFFERED || self.buffered_bytes > MAX_MESSAGE {
                bail!("Codex observation exceeded the pre-thread event bound");
            }
            self.buffered.push(frame);
        }
        Ok(())
    }

    /// A native selection's answer, matched to its own request (T-1571).
    fn answered(
        &mut self,
        config: &RuntimeConfig,
        selection: &Selection,
        frame: &Value,
    ) -> Result<()> {
        if frame.get("error").is_some() {
            // An explicit refusal created nothing for a side chat, and left a
            // selected seat where it was; before any selection it proves
            // nothing either way.
            if matches!(selection.role, Role::Foreground | Role::Unresolved)
                && self.snapshot.thread_id.is_none()
            {
                self.selection_unconfirmed = true;
            }
            return Ok(());
        }
        let thread = &frame["result"]["thread"];
        let id = thread["id"].as_str();
        // The exact conversation asked for, whatever it turns out to be.
        if selection.method == "thread/resume" && id.is_some() && selection.thread.as_deref() != id
        {
            bail!("Codex resumed a different conversation than requested");
        }
        if thread["threadSource"] == "system" {
            return Ok(());
        }
        if thread["ephemeral"] == true {
            // A temporary side chat (an ephemeral fork); other ephemeral
            // threads are native system work.
            if selection.role == Role::Side {
                self.remember_side(id.context("Codex thread response lacks identity")?)?;
            }
            return Ok(());
        }
        let id = id.context("Codex thread response lacks identity")?;
        let side = selection.role == Role::Side || side_thread(thread);
        // A seat whose stored conversation is a side chat (an older runtime
        // adopted it): the launch resumes exactly what it was told to
        // (`ResumePolicy::ExactOnly`), and says whose side chat it is.
        let exact_launch = selection.role == Role::Foreground
            && selection.method == "thread/resume"
            && self.snapshot.thread_id.is_none()
            && config.resume.as_deref() == Some(id);
        if side && !exact_launch {
            return self.remember_side(id);
        }
        self.adopt(config, selection, thread, id)?;
        if side {
            self.snapshot.resumed_side_parent = Some(bound_text(
                thread["attachedToThreadId"].as_str().unwrap_or_default().into(),
                512,
            ));
        }
        Ok(())
    }

    /// The seat's conversation is now `id`.
    fn adopt(
        &mut self,
        config: &RuntimeConfig,
        selection: &Selection,
        thread: &Value,
        id: &str,
    ) -> Result<()> {
        if self.snapshot.thread_id.is_none()
            && config.resume.as_deref().is_some_and(|expected| expected != id)
        {
            bail!("native Codex did not resume the captured conversation");
        }
        if self.snapshot.thread_id.as_deref() != Some(id) {
            if let (Some(previous), Some(ledger)) =
                (self.snapshot.thread_id.clone(), self.ledger.take())
            {
                if self.retired.len() >= 128 {
                    bail!("too many owned Codex foreground conversations");
                }
                self.retired.insert(previous, ledger);
            }
            self.preview = AgentPreview::default();
            self.snapshot.plan = None;
            self.snapshot.plan_key = None;
            self.snapshot.collaboration_mode = None;
            self.snapshot.history_path = None;
            // What a launch said of its stored conversation is no longer
            // this seat's once it moves on (T-1571).
            self.snapshot.resumed_side_parent = None;
            self.snapshot.last_compaction = None;
            self.snapshot.last_tool_ns = Some(0);
        }
        self.snapshot.thread_id = Some(id.into());
        self.selection_unconfirmed = false;
        self.side_threads.remove(id);
        self.side_work.remove(id);
        self.owned_threads.insert(id.into());
        // This is the app-server's selection path. The daemon
        // resolves its continuation files on the cost worker.
        if let Some(path) = thread["path"].as_str() {
            self.snapshot.history_path = Some(path.into());
        }
        self.snapshot.thread_before_first_turn = Some(
            selection.method == "thread/start"
                && self
                    .snapshot
                    .history_path
                    .as_deref()
                    .is_none_or(super::recovery::rollout_missing),
        );
        self.snapshot.title = thread["name"].as_str().map(|name| bound_text(name.into(), 512));
        let existing = self.ledger.take().or_else(|| self.retired.remove(id));
        let retained = existing.is_some();
        let mut ledger = existing.unwrap_or_else(|| Ledger::new(id.into(), config.generation));
        self.needs_audit =
            retained || selection.method != "thread/start" || !self.retired.is_empty();
        self.mutation_unobserved = false;
        let update = if retained {
            // Re-selecting a conversation cannot erase locally
            // observed requests or unfinished descendant work.
            ledger.observe(config.generation, &json!({}))
        } else {
            ledger.reconcile(config.generation, thread, !self.needs_audit)
        };
        self.ledger = Some(ledger);
        self.apply(update);
        let buffered = std::mem::take(&mut self.buffered);
        self.buffered_bytes = 0;
        for event in buffered {
            self.observe(config, &event);
        }
        Ok(())
    }

    /// The foreground thread's collaboration mode (T-847), off a frame's
    /// `collaborationMode` when the frame is that thread's: what the daemon
    /// waits on between typing `/plan` and sending a planned launch's words.
    fn note_mode(&mut self, params: &Value, mode: &Value) {
        if params["threadId"].as_str().is_none()
            || params["threadId"].as_str() != self.snapshot.thread_id.as_deref()
        {
            return;
        }
        if let Some(mode) = mode["mode"].as_str() {
            self.snapshot.collaboration_mode = Some(bound_text(mode.into(), 32));
        }
    }

    /// The account's quota as this app-server last told it (T-327): the
    /// `account/rateLimits/updated` notification after a turn, or the answer
    /// to a client's own `account/rateLimits/read`. Not a thread's — every
    /// report is the sign-in's — so it is taken before any thread is chosen,
    /// and bounded like every other carried value.
    fn note_rate_limits(&mut self, frame: &Value) {
        let limits = if frame["method"] == "account/rateLimits/updated" {
            &frame["params"]
        } else if frame.get("method").is_none() && frame["result"]["rateLimits"].is_object() {
            &frame["result"]
        } else {
            return;
        };
        if limits.is_object() && limits.to_string().len() <= 8192 {
            self.snapshot.rate_limits = Some(limits.clone());
            self.snapshot.rate_limits_at_ms = mesimon_core::clock::now_ms();
        }
    }

    fn observe(&mut self, config: &RuntimeConfig, frame: &Value) {
        if let Some(thread) = frame["params"]["threadId"].as_str() {
            if self.side_threads.contains(thread) {
                self.observe_side(config, thread, frame);
            }
        }
        if let Some(thread) = frame["params"]["threadId"].as_str() {
            if self.owned_threads.contains(thread)
                && self.snapshot.thread_id.as_deref() != Some(thread)
                && !self.retired.contains_key(thread)
                && frame["method"].as_str().is_some_and(|method| {
                    method.starts_with("turn/")
                        || method.starts_with("item/")
                        || method.starts_with("hook/")
                        || method == "serverRequest/resolved"
                        || method == "thread/status/changed"
                })
            {
                // An audited idle conversation can become active again after
                // native foreground selection changes. Keep its identity,
                // even after discarding its quiescent historical ledger.
                self.retired.insert(thread.into(), Ledger::new(thread.into(), config.generation));
                self.needs_audit = true;
            }
        }
        if frame["method"] == "thread/settings/updated" {
            let params = &frame["params"];
            self.note_mode(params, &params["threadSettings"]["collaborationMode"]);
        }
        if frame["method"] == "thread/name/updated"
            && frame["params"]["threadId"].as_str() == self.snapshot.thread_id.as_deref()
        {
            if let Some(name) = frame["params"]["threadName"].as_str() {
                self.snapshot.title = Some(bound_text(name.into(), 512));
            }
        }
        if frame.get("method").is_some() {
            // Conservatively invalidate an in-flight audit on every event,
            // including descendant changes which may lack the parent ID.
            self.revision = self.revision.wrapping_add(1);
        }
        if frame["method"] == "turn/started"
            && frame["params"]["threadId"].as_str() == self.snapshot.thread_id.as_deref()
        {
            self.mutation_unobserved = false;
        }
        for ledger in self.retired.values_mut() {
            ledger.observe(config.generation, frame);
        }
        if let Some(ledger) = &mut self.ledger {
            let update = ledger.observe(config.generation, frame);
            self.owned_threads.extend(ledger.known_children());
            self.apply(update);
        }
        for ledger in self.retired.values() {
            self.owned_threads.extend(ledger.known_children());
        }
    }

    /// A side chat's frame (T-1571): its work is the checkout's, never the
    /// seat's. Activity holds until a clean audit; the server closing the
    /// thread ends what it was doing.
    fn observe_side(&mut self, config: &RuntimeConfig, thread: &str, frame: &Value) {
        let Some(method) = frame["method"].as_str() else { return };
        if method == "thread/closed" {
            self.side_work.remove(thread);
            return;
        }
        let activity = method.starts_with("turn/")
            || method.starts_with("item/")
            || method.starts_with("hook/")
            || method == "serverRequest/resolved"
            || (method == "thread/status/changed"
                && frame["params"]["status"]["type"] != "idle"
                && frame["params"]["status"]["type"] != "notLoaded")
            || frame.get("id").is_some();
        if !activity && !self.side_work.contains_key(thread) {
            return;
        }
        if activity {
            self.side_unobserved = true;
        }
        self.side_work
            .entry(thread.into())
            .or_insert_with(|| Ledger::new(thread.into(), config.generation))
            .observe(config.generation, frame);
    }

    /// Side work holds the checkout (T-1571): a side request in flight, side
    /// activity no clean audit has yet seen end, or a side ledger with work.
    fn side_held(&self) -> bool {
        self.side_unobserved
            || self
                .native_requests
                .values()
                .any(|req| matches!(req.role, Role::Side | Role::Unresolved))
            || !self.side_work.values().all(Ledger::can_reconcile_work)
    }

    fn apply(&mut self, update: Update) {
        if let Some(item) = update.compaction_item {
            self.snapshot.last_compaction = Some(item);
        }
        self.snapshot.state = update.state;
        self.snapshot.observation_hold = update.observation_hold;
        if self.ledger.as_ref().is_some_and(|ledger| ledger.last_turn.is_some()) {
            self.snapshot.thread_before_first_turn = Some(false);
        }
        if let Some(turn) = &update.turn_id {
            if self.last_counted_turn.as_ref() != Some(turn) {
                self.snapshot.turn_number =
                    Some(self.snapshot.turn_number.unwrap_or_default().saturating_add(1));
                self.last_counted_turn = Some(turn.clone());
            }
        }
        if update.tool_work {
            self.snapshot.last_tool_ns = Some(super::monotonic_ns());
        } else if self.snapshot.turn_id != update.turn_id {
            self.snapshot.last_tool_ns = Some(0);
        }
        self.snapshot.turn_id = update.turn_id;
        // The request a card may answer (T-846), while it stands.
        self.snapshot.request = update.ask;
        if let Some(plan) = &update.plan {
            // The key is the whole plan's: a revision past the cut is new.
            self.snapshot.plan_key = Some(format!("{:x}", Sha256::digest(plan.as_bytes())));
            // Bounded, never scrubbed: this is the dialog's text too.
            self.snapshot.plan = Some(mesimon_core::board::cap_plan(plan));
        }
        if let Some(text) = update.reply.or(update.plan) {
            self.preview.text = Some(bound_text(text, 40_000));
            self.preview.reply_key = update.reply_key.map(|id| {
                let hash = Sha256::digest(id.as_bytes());
                u64::from_be_bytes(hash[..8].try_into().expect("eight hash bytes"))
            });
        }
        if let Some(released) = update.released {
            self.snapshot.releases = self.snapshot.releases.saturating_add(1);
            self.snapshot.last_release = Some(bound_text(released, 512));
        }
        if let Some(activity) = update.activity {
            self.preview.activity = Some(AgentActivity::Tool(bound_text(activity, 512)));
            self.preview.step = update.step;
        } else if !matches!(self.snapshot.state, SessionState::Running) {
            self.preview.activity = None;
            self.preview.step = None;
        } else if update.settled || self.preview.activity.is_none() {
            // A completed message or plan (T-1996) ends its descriptive
            // activity: the words are the newest thing, not "replying".
            self.preview.activity = Some(AgentActivity::Thinking);
            self.preview.step = None;
        }
        if self.snapshot.state
            == (SessionState::Idle { stop_reason: mesimon_core::board::StopReason::EndTurn })
        {
            if let (Some(thread), Some(turn)) = (&self.snapshot.thread_id, &self.snapshot.turn_id) {
                let identity = (thread.clone(), turn.clone());
                if self.transport_held() && self.published_completions.contains(&identity) {
                    self.revoked_completions.insert(identity.clone());
                }
                if self.revoked_completions.contains(&identity) {
                    self.snapshot.state = SessionState::Idle {
                        stop_reason: mesimon_core::board::StopReason::Unknown,
                    };
                } else if self.transport_held()
                    || (self.side_held() && !self.published_completions.contains(&identity))
                {
                    // Side work defers a completion never yet published, once,
                    // until it ends; one already published stays as it was.
                    if let Some(ledger) = &mut self.ledger {
                        ledger.defer_terminal_projection();
                    }
                }
            }
        }
        self.apply_transport_hold();
        self.snapshot.compacting = self.ledger.as_ref().is_some_and(Ledger::compacting);
        self.snapshot.compaction_completed = !self.snapshot.observation_hold
            && self.ledger.as_ref().is_some_and(Ledger::compaction_completed);
    }

    fn transport_held(&self) -> bool {
        self.needs_audit
            || self.mutation_unobserved
            || !self.retired.is_empty()
            || self.native_requests.values().any(|req| req.role == Role::Foreground && req.task)
    }

    fn apply_transport_hold(&mut self) {
        if self.transport_held() {
            self.snapshot.observation_hold = true;
            if matches!(
                self.snapshot.state,
                SessionState::Idle { .. }
                    | SessionState::RequiresAction { reason: mesimon_core::board::Reason::Plan }
            ) {
                self.snapshot.state = SessionState::Running;
            }
        }
        if self.native_requests.values().any(|req| req.role == Role::Foreground && !req.task) {
            self.snapshot.observation_hold = true;
        }
        // Side work holds the checkout on its own field (T-1571). The seat's
        // state moves only for a completion it has not published yet: that
        // one waits, `Running`, until the side work ends.
        self.snapshot.side_work_hold = self.side_held();
        if self.snapshot.side_work_hold
            && self.snapshot.state
                == (SessionState::Idle { stop_reason: mesimon_core::board::StopReason::EndTurn })
            && !self.completion_published()
        {
            self.snapshot.state = SessionState::Running;
        }
    }

    /// The seat's current turn's completion was already published.
    fn completion_published(&self) -> bool {
        match (&self.snapshot.thread_id, &self.snapshot.turn_id) {
            (Some(thread), Some(turn)) => {
                self.published_completions.contains(&(thread.clone(), turn.clone()))
            }
            _ => false,
        }
    }

    fn poll_audit(&mut self, config: &RuntimeConfig, wake: &UnixStream) -> Result<bool> {
        let mut changed = false;
        if let Some(receiver) = &self.audit {
            match receiver.try_recv() {
                Ok(result) => {
                    self.audit = None;
                    self.next_audit = Instant::now() + Duration::from_secs(2);
                    if let Ok(audit) = result {
                        changed = self.apply_audit(config, audit);
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.audit = None;
                    self.next_audit = Instant::now() + Duration::from_secs(2);
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let Some(ledger) = &self.ledger else { return Ok(changed) };
        let required = self.needs_audit
            || self.mutation_unobserved
            || !self.retired.is_empty()
            || ledger.needs_work_audit()
            || self.side_held();
        if !required
            || self.audit.is_some()
            || Instant::now() < self.next_audit
            || !self.native_requests.is_empty()
            || !ledger.audit_may_release()
            || !self.retired.values().all(Ledger::can_reconcile_work)
            // As the seat's own ledger: a side turn the server closed over a
            // stale local item is the idle audit's to release; an ask still
            // open on a person is not.
            || !self.side_work.values().all(Ledger::audit_may_release)
        {
            return Ok(changed);
        }
        let Some(thread) = self.snapshot.thread_id.clone() else { return Ok(changed) };
        let mut known: BTreeSet<String> = ledger.known_children().into_iter().collect();
        for (id, retired) in &self.retired {
            known.insert(id.clone());
            known.extend(retired.known_children());
        }
        let socket = config.upstream_socket.clone();
        let revision = self.revision;
        let (sender, receiver) = mpsc::sync_channel(1);
        let mut wake = mesimon_backend_tmux::try_clone_clofork(wake)?;
        self.audit = Some(receiver);
        std::thread::spawn(move || {
            let _ = sender.send(audit_idle(&socket, &thread, &known, revision));
            let _ = wake.write(&[1]);
        });
        Ok(changed)
    }

    fn apply_audit(&mut self, config: &RuntimeConfig, audit: Audit) -> bool {
        if audit.revision != self.revision
            || !self.native_requests.is_empty()
            || !self.retired.values().all(Ledger::can_reconcile_work)
            || !self.side_work.values().all(Ledger::audit_may_release)
        {
            return false;
        }
        let Some(ledger) = &mut self.ledger else { return false };
        if !ledger.audit_may_release() {
            return false;
        }
        let Some(thread) = self.snapshot.thread_id.as_ref().and_then(|id| audit.threads.get(id))
        else {
            return false;
        };
        let covered = ledger.known_children().into_iter().chain(
            self.retired
                .iter()
                .flat_map(|(id, old)| std::iter::once(id.clone()).chain(old.known_children())),
        );
        if covered.into_iter().any(|id| !audit.threads.contains_key(&id)) {
            return false;
        }
        let update = ledger.reconcile_work(config.generation, thread);
        self.retired.clear();
        self.mutation_unobserved = false;
        self.needs_audit = false;
        // Every loaded thread was idle (`audit_idle`), side chats included.
        self.side_work.clear();
        self.side_unobserved = false;
        self.apply(update);
        true
    }

    fn advance_evidence(&mut self) {
        if !self.snapshot.observation_hold
            && self.snapshot.state
                == (SessionState::Idle { stop_reason: mesimon_core::board::StopReason::EndTurn })
        {
            if let (Some(thread), Some(turn)) = (&self.snapshot.thread_id, &self.snapshot.turn_id) {
                self.published_completions.insert((thread.clone(), turn.clone()));
            }
        }
        let evidence = (
            self.snapshot.thread_id.clone(),
            self.snapshot.turn_id.clone(),
            self.snapshot.state.clone(),
            self.snapshot.observation_hold,
            self.snapshot.history_path.clone(),
            self.snapshot.stopped,
            self.snapshot.plan_key.clone(),
            self.snapshot.title.clone(),
            self.snapshot.launch_phase,
            self.snapshot.compaction_completed,
        );
        if self.published_state.as_ref() != Some(&evidence) {
            self.snapshot.sequence = self.snapshot.sequence.saturating_add(1);
            self.published_state = Some(evidence);
        }
    }

    /// The hold's reasons for the snapshot (T-843): the ledger's buckets
    /// plus the native requests the audit waits on, dated from the hold's
    /// first publish. `None` while nothing holds.
    fn current_hold(&mut self) -> Option<super::Hold> {
        if !self.snapshot.observation_hold {
            self.hold_since_ms = 0;
            self.closed_since_ms = 0;
            return None;
        }
        let now = mesimon_core::clock::now_ms();
        if self.hold_since_ms == 0 {
            self.hold_since_ms = now;
        }
        let mut hold = self.ledger.as_ref()?.hold(self.native_requests.len());
        if !hold.turn_closed {
            self.closed_since_ms = 0;
        } else if self.closed_since_ms == 0 {
            self.closed_since_ms = now;
        }
        hold.since_ms = self.hold_since_ms;
        hold.closed_since_ms = self.closed_since_ms;
        Some(hold)
    }

    fn heartbeat_interval(&self) -> Duration {
        if self.snapshot.mtime_heartbeat {
            MTIME_HEARTBEAT
        } else {
            JSON_HEARTBEAT
        }
    }

    fn publish(&mut self, config: &RuntimeConfig) -> Result<()> {
        if self.owned_threads.len() > 1024
            || self.side_threads.len() > MAX_SIDE_THREADS
            || self.retired.len() > 1024
            || self.published_completions.len() > 1024
        {
            bail!("owned Codex conversation tracking exceeded its bound");
        }
        self.apply_transport_hold();
        self.advance_evidence();
        self.snapshot.hold = self.current_hold();
        let content_changed = !self
            .published_snapshot
            .as_ref()
            .is_some_and(|published| published.same_content(&self.snapshot));
        let heartbeat_due = self.last_write.elapsed() >= self.heartbeat_interval();
        if content_changed || (heartbeat_due && !self.snapshot.mtime_heartbeat) {
            let now = std::time::SystemTime::now();
            self.snapshot.heartbeat_ms = mesimon_core::clock::epoch_ms(now).unwrap_or(0);
            write_json(&config.snapshot_path, &self.snapshot)?;
            self.published_snapshot = Some(self.snapshot.clone());
            self.last_write = Instant::now();
        } else if heartbeat_due {
            let now = std::time::SystemTime::now();
            let touched = OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&config.snapshot_path)
                .and_then(|file| file.set_modified(now));
            match touched {
                Ok(()) => {
                    let heartbeat_ms = mesimon_core::clock::epoch_ms(now).unwrap_or(0);
                    self.snapshot.heartbeat_ms = heartbeat_ms;
                    if let Some(published) = &mut self.published_snapshot {
                        published.heartbeat_ms = heartbeat_ms;
                    }
                    self.last_write = Instant::now();
                }
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    self.snapshot.heartbeat_ms = mesimon_core::clock::epoch_ms(now).unwrap_or(0);
                    write_json(&config.snapshot_path, &self.snapshot)?;
                    self.published_snapshot = Some(self.snapshot.clone());
                    self.last_write = Instant::now();
                }
                Err(error) => return Err(error.into()),
            }
        }
        if self.published_preview.as_ref() != Some(&self.preview) {
            // JSON escaping may expand text; bound the serialized artifact too.
            while serde_json::to_vec(&self.preview)?.len() > 65_536 {
                if let Some(text) = &mut self.preview.text {
                    let limit = text.len() / 2;
                    *text = bound_text(std::mem::take(text), limit);
                } else {
                    bail!("Codex preview exceeds its bound");
                }
            }
            write_json(&config.preview_path, &self.preview)?;
            self.published_preview = Some(self.preview.clone());
        }
        Ok(())
    }
}

fn bound_text(mut text: String, bytes: usize) -> String {
    text.truncate(mesimon_core::text::cap_bytes(&text, bytes).len());
    text
}

/// No subscription is created: this connection cannot claim native approvals.
/// The relay remains active on the calling thread throughout these reads.
fn audit_idle(
    socket: &Path,
    thread_id: &str,
    known: &BTreeSet<String>,
    revision: u64,
) -> Result<Audit> {
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut client = super::rpc::Client::connect(socket)?;
    let mut unexpected_request = false;
    let mut activity_changed = false;
    let mut observe = |frame: Value| {
        if frame.get("method").is_some() && frame.get("id").is_some() {
            unexpected_request = true;
        }
        if matches!(
            frame["method"].as_str(),
            Some("thread/status/changed" | "thread/started" | "thread/closed")
        ) {
            activity_changed = true;
        }
    };
    let loaded = client.call("thread/loaded/list", json!({"limit": 1000}), &mut observe)?;
    if !complete_page(&loaded) {
        bail!("loaded Codex threads exceed audit bound");
    }
    let loaded_ids = loaded["data"].as_array().context("invalid loaded Codex thread list")?;
    if !loaded_ids.iter().any(|id| id.as_str() == Some(thread_id)) {
        bail!("Codex parent is not loaded");
    }
    let descendants = client.call("thread/list", json!({"ancestorThreadId": thread_id, "limit": 1000,
        "sourceKinds": ["cli", "vscode", "exec", "appServer", "subAgent", "subAgentReview", "subAgentCompact", "subAgentThreadSpawn", "subAgentOther", "unknown"]}), &mut observe)?;
    if !complete_page(&descendants) {
        bail!("Codex descendants exceed audit bound");
    }
    // The persistent ancestor index may lag. Inspect *every* loaded thread
    // in this dedicated server; absence from the descendant list is no proof
    // that it cannot still mutate the checkout.
    let mut ids = known.clone();
    for id in loaded_ids {
        ids.insert(id.as_str().context("loaded Codex thread lacks identity")?.into());
    }
    for child in descendants["data"].as_array().context("invalid Codex descendants")? {
        ids.insert(child["id"].as_str().context("Codex descendant lacks identity")?.into());
    }
    if ids.len() > 1024 {
        bail!("owned Codex threads exceed audit bound");
    }
    let mut threads = BTreeMap::new();
    for id in ids {
        if Instant::now() >= deadline {
            bail!("Codex reconciliation audit timed out");
        }
        let loaded_here = loaded_ids.iter().any(|entry| entry.as_str() == Some(id.as_str()));
        let current = client.call(
            "thread/read",
            json!({"threadId": id, "includeTurns": false}),
            &mut observe,
        )?;
        let thread = &current["thread"];
        if thread["id"] != id {
            bail!("Codex audit returned the wrong loaded thread");
        }
        // Native title generation was measured as ephemeral system work; it
        // does not own a ticket turn or a checkout seat.
        let title_thread = thread["ephemeral"] == true && thread["threadSource"] == "system";
        let closed_here = !loaded_here && thread["status"]["type"] == "notLoaded";
        if !title_thread && thread["status"]["type"] != "idle" && !closed_here {
            bail!("a loaded Codex thread is not idle");
        }
        threads.insert(id, thread.clone());
    }
    if Instant::now() >= deadline {
        bail!("Codex reconciliation audit timed out");
    }
    let loaded_after = client.call("thread/loaded/list", json!({"limit": 1000}), &mut observe)?;
    if loaded_after != loaded {
        bail!("loaded Codex threads changed during reconciliation");
    }
    let parent = client.call(
        "thread/read",
        json!({"threadId": thread_id, "includeTurns": false}),
        &mut observe,
    )?;
    // Status notifications are global on the initialized read-only client.
    // Drain ones queued around the last read; an active child changing while
    // the metadata walk runs invalidates the walk even if its native UI was
    // not subscribed to that child's item stream.
    let mut drained = false;
    for _ in 0..64 {
        match client.receive(Duration::from_millis(1))? {
            Some(frame) => observe(frame),
            None => {
                drained = true;
                break;
            }
        }
    }
    if unexpected_request {
        bail!("read-only Codex audit received a server request");
    }
    if activity_changed || !drained {
        bail!("Codex activity changed during reconciliation");
    }
    let thread = parent.get("thread").context("Codex audit lacks thread")?;
    if thread["id"] != thread_id || thread["status"]["type"] != "idle" {
        bail!("Codex parent is not idle");
    }
    threads.insert(thread_id.into(), thread.clone());
    Ok(Audit { revision, threads })
}

fn complete_page(page: &Value) -> bool {
    page.get("nextCursor").is_some_and(Value::is_null) && page["data"].is_array()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::AskKind;
    use super::*;

    thread_local! {
        static IDENTITY_FAULT: std::cell::Cell<Option<(i32, i32)>> = const { std::cell::Cell::new(None) };
    }

    pub(super) fn identity_fault(pid: i32) -> Option<io::Error> {
        IDENTITY_FAULT
            .get()
            .filter(|(target, _)| *target == pid)
            .map(|(_, errno)| io::Error::from_raw_os_error(errno))
    }

    pub(super) fn config() -> RuntimeConfig {
        RuntimeConfig {
            session: uuid::Uuid::nil(),
            generation: 1,
            cwd: PathBuf::new(),
            executable: String::new(),
            upstream_socket: PathBuf::new(),
            proxy_socket: PathBuf::new(),
            snapshot_path: PathBuf::new(),
            preview_path: PathBuf::new(),
            resume: None,
            config_flags: vec![],
            env: vec![],
            mtime_heartbeat: true,
        }
    }

    #[test]
    fn resumed_terminal_carries_only_explicit_column_permissions() {
        let mut config = config();
        config.config_flags = ["-c", r#"model="test""#, "-c", r#"approval_policy="never""#]
            .map(str::to_owned)
            .to_vec();
        let fresh = NativeLaunch::from_config(&config).unwrap();
        assert!(fresh.flags.into_iter().eq(&config.config_flags));
        assert!(fresh.resume_permissions.is_empty());

        config.resume = Some("old".into());
        let request = json!({"id":7,"method":"thread/resume","params":{
            "threadId":"old","permissions":"profile","excludeTurns":true}});
        let launch = NativeLaunch::from_config(&config).unwrap();
        assert!(launch.flags.iter().copied().eq(&config.config_flags[..2]));
        let mut frame = request;
        assert!(launch.apply_permissions(&mut frame));
        assert_eq!(
            frame["params"],
            json!({"threadId":"old","permissions":"profile",
            "excludeTurns":true,"approvalPolicy":"never"})
        );

        config.config_flags.extend(["-c".into(), r#"sandbox_mode="read-only""#.into()]);
        let launch = NativeLaunch::from_config(&config).unwrap();
        assert!(launch.apply_permissions(&mut frame));
        assert_eq!(
            frame["params"],
            json!({"threadId":"old","excludeTurns":true,
            "approvalPolicy":"never","sandbox":"read-only"})
        );
        for (method, ephemeral) in [
            ("thread/settings/update", false),
            ("turn/start", false),
            ("thread/start", true),
            ("thread/resume", true),
        ] {
            let request =
                json!({"method":method,"params":{"ephemeral":ephemeral,"permissions":"profile"}});
            let mut frame = request.clone();
            assert!(!launch.apply_permissions(&mut frame));
            assert_eq!(frame, request);
        }
    }

    pub(super) fn selected() -> Observation {
        let mut observer = Observation::new(&config());
        observer.outgoing(&json!({"id":1,"method":"thread/start","params":{}})).unwrap();
        observer
            .incoming(
                &config(),
                json!({"id":1,"result":{"thread":{
            "id":"main","status":{"type":"idle"},"turns":[]}}}),
            )
            .unwrap();
        observer
    }

    /// The snapshot of a selected thread whose turn completed `plan`.
    pub(crate) fn completed_plan(plan: &str) -> Snapshot {
        let mut observer = selected();
        event(&mut observer, "main", "turn/started", json!({"turn":{"id":"turn"}}));
        let item = json!({"turnId":"turn","item":{"id":"plan","type":"plan","text":plan}});
        event(&mut observer, "main", "item/completed", item);
        observer.snapshot
    }

    fn event(observer: &mut Observation, thread: &str, method: &str, mut params: Value) {
        params["threadId"] = json!(thread);
        observer.incoming(&config(), json!({"method":method,"params":params})).unwrap();
    }

    /// T-1996, the review's input: a message written while a command runs
    /// leaves the command's label on the preview, through the message's
    /// deltas and its completion; once nothing runs, a completed message
    /// settles to thinking, its words the newest thing.
    #[test]
    fn a_running_call_keeps_its_label_through_an_overlapping_message() {
        let mut observer = selected();
        event(&mut observer, "main", "turn/started", json!({"turn":{"id":"turn-1"}}));
        let command = json!({"id":"c1","type":"commandExecution","status":"inProgress","command":"cargo test"});
        event(&mut observer, "main", "item/started", json!({"turnId":"turn-1","item":command}));
        let running = observer.preview.clone();
        assert!(
            matches!(&running.activity, Some(AgentActivity::Tool(label)) if label != "replying"),
            "{running:?}"
        );
        assert!(running.step.is_some(), "{running:?}");
        event(
            &mut observer,
            "main",
            "item/agentMessage/delta",
            json!({"turnId":"turn-1","itemId":"m2","delta":"While"}),
        );
        assert_eq!(observer.preview.activity, running.activity, "the delta keeps the call");
        assert_eq!(observer.preview.step, running.step);
        let message = json!({"id":"m2","type":"agentMessage","text":"While it runs."});
        event(&mut observer, "main", "item/completed", json!({"turnId":"turn-1","item":message}));
        assert_eq!(observer.preview.activity, running.activity, "the completion keeps the call");
        assert_eq!(observer.preview.step, running.step);
        assert_eq!(observer.preview.text.as_deref(), Some("While it runs."));
        // The call ends; a message written with nothing running is the
        // newest thing once it completes.
        let done = json!({"id":"c1","type":"commandExecution","status":"completed","command":"cargo test"});
        event(&mut observer, "main", "item/completed", json!({"turnId":"turn-1","item":done}));
        event(
            &mut observer,
            "main",
            "item/agentMessage/delta",
            json!({"turnId":"turn-1","itemId":"m3","delta":"Tests"}),
        );
        assert_eq!(observer.preview.activity, Some(AgentActivity::Tool("replying".into())));
        let message = json!({"id":"m3","type":"agentMessage","text":"Tests pass."});
        event(&mut observer, "main", "item/completed", json!({"turnId":"turn-1","item":message}));
        assert_eq!(observer.preview.activity, Some(AgentActivity::Thinking));
        assert_eq!(observer.preview.step, None);
        assert_eq!(observer.preview.text.as_deref(), Some("Tests pass."));
    }

    // One poll gap across a real hand receipt. The daemon sees neither
    // tool start until the terminal snapshot arrives.
    pub(crate) fn hand_snapshot(session: uuid::Uuid, work: bool, raise: impl FnOnce()) -> Snapshot {
        let mut observer = selected();
        observer.snapshot.session = session;
        event(&mut observer, "main", "turn/started", json!({"turn":{"id":"turn-1"}}));
        let call = |observer: &mut Observation, id: &str| {
            for method in ["item/started", "item/completed"] {
                event(
                    observer,
                    "main",
                    method,
                    json!({"turnId":"turn-1","item":{
                    "id":id, "type":"commandExecution", "command":"cat file"}}),
                );
            }
        };
        call(&mut observer, "before");
        let before = observer.snapshot.last_tool_ns.unwrap();
        assert!(before > 0);
        raise();
        if work {
            call(&mut observer, "after");
        }
        event(
            &mut observer,
            "main",
            "turn/completed",
            json!({"turn":{
            "id":"turn-1","status":"completed","items":[{"type":"commandExecution","id":"before"}]}}),
        );
        let dir = tempfile::tempdir().unwrap();
        let cfg = RuntimeConfig {
            snapshot_path: dir.path().join("snapshot.json"),
            preview_path: dir.path().join("preview.json"),
            ..config()
        };
        observer.publish(&cfg).unwrap();
        let saved: Snapshot =
            serde_json::from_slice(&std::fs::read(cfg.snapshot_path).unwrap()).unwrap();
        assert_eq!(saved.last_tool_ns.unwrap() > before, work);
        saved
    }

    #[test]
    fn codex_first_pending_side_selection_publishes_before_forward() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = RuntimeConfig {
            snapshot_path: dir.path().join("snapshot.json"),
            preview_path: dir.path().join("preview.json"),
            ..config()
        };
        let mut observer = selected();
        observer.publish(&cfg).unwrap();
        let sequence = observer.snapshot.sequence;
        let read = || -> Snapshot {
            serde_json::from_slice(&std::fs::read(&cfg.snapshot_path).unwrap()).unwrap()
        };
        assert!(!read().has_side_chats);
        observer.before_native_forward(&cfg, &json!({
            "id":"fork","method":"thread/fork","params":{"threadId":"main","attachToSource":true}
        })).unwrap();
        assert_eq!(read().launch_phase, LaunchPhase::Selected);
        assert!(read().has_side_chats);
        assert_eq!(read().sequence, sequence);
        observer.before_server_forward(&cfg, json!({"id":"fork","error":{"code":-32600}})).unwrap();
        assert!(!read().has_side_chats);

        observer.before_native_forward(&cfg, &json!({
            "id":"retained-fork","method":"thread/fork","params":{"threadId":"main","attachToSource":true}
        })).unwrap();
        observer
            .before_server_forward(
                &cfg,
                json!({"id":"retained-fork","result":{
                    "thread":{"id":"side","attachedToThreadId":"main","status":{"type":"idle"}}
                }}),
            )
            .unwrap();
        for (id, result) in [
            ("failed-close", json!({"id":"failed-close","error":{"code":-32600}})),
            ("discard", json!({"id":"discard","result":{"status":"unsubscribed"}})),
        ] {
            observer
                .before_native_forward(
                    &cfg,
                    &json!({
                        "id":id,"method":"thread/unsubscribe","params":{"threadId":"side"}
                    }),
                )
                .unwrap();
            observer.before_server_forward(&cfg, result).unwrap();
            observer.publish(&cfg).unwrap();
            assert!(read().has_side_chats, "{id} is lifecycle evidence, not keyboard focus");
            assert_eq!(read().thread_id.as_deref(), Some("main"));
        }
    }

    fn idle_audit(observer: &Observation, ids: &[&str]) -> Audit {
        Audit {
            revision: observer.revision,
            threads: ids
                .iter()
                .map(|id| ((*id).into(), json!({"id":id,"status":{"type":"idle"},"turns":[]})))
                .collect(),
        }
    }

    /// The quota report rides the snapshot from before a thread is chosen
    /// (T-327): the notification's params, or a client's own read's answer.
    #[test]
    fn rate_limit_reports_are_carried_whichever_road_they_came() {
        let mut observer = Observation::new(&config());
        let limits = json!({"rateLimits":{"limitId":"codex",
            "primary":{"usedPercent":38,"windowDurationMins":300,"resetsAt":1_790_880_000}}});
        observer
            .incoming(&config(), json!({"method":"account/rateLimits/updated","params":limits}))
            .unwrap();
        assert_eq!(observer.snapshot.rate_limits.as_ref(), Some(&limits));
        assert!(observer.snapshot.rate_limits_at_ms > 0);
        let read = json!({"rateLimits":{"limitId":"codex"},"rateLimitsByLimitId":{}});
        observer.incoming(&config(), json!({"id":9,"result":read})).unwrap();
        assert_eq!(observer.snapshot.rate_limits.as_ref(), Some(&read));
        observer.incoming(&config(), json!({"method":"thread/started","params":{}})).unwrap();
        assert_eq!(observer.snapshot.rate_limits.as_ref(), Some(&read), "nothing else moves it");
        let huge = json!({"rateLimits":{"pad":"x".repeat(9000)}});
        observer
            .incoming(&config(), json!({"method":"account/rateLimits/updated","params":huge}))
            .unwrap();
        assert_eq!(observer.snapshot.rate_limits.as_ref(), Some(&read), "bounded");
    }

    /// T-847: the mode the server says the foreground thread is in after
    /// `/plan`, and the one each turn the native client starts names; any
    /// other thread's says nothing.
    #[test]
    fn the_foreground_threads_collaboration_mode_rides_the_snapshot() {
        let mut observer = selected();
        assert_eq!(observer.snapshot.collaboration_mode, None, "a thread starts unsaid");
        let settings = |thread: &str, mode: &str| {
            json!({"method":"thread/settings/updated","params":{"threadId":thread,
                "threadSettings":{"model":"m","collaborationMode":{"mode":mode,"settings":{}}}}})
        };
        observer.incoming(&config(), settings("main", "plan")).unwrap();
        assert_eq!(observer.snapshot.collaboration_mode.as_deref(), Some("plan"));
        observer.incoming(&config(), settings("elsewhere", "default")).unwrap();
        assert_eq!(observer.snapshot.collaboration_mode.as_deref(), Some("plan"));
        let start = json!({"id":9,"method":"turn/start","params":{"threadId":"main",
            "input":[],"collaborationMode":{"mode":"default","settings":{}}}});
        observer.outgoing(&start).unwrap();
        assert_eq!(observer.snapshot.collaboration_mode.as_deref(), Some("default"));
    }

    #[test]
    fn foreground_turns_are_counted_even_between_snapshot_reads() {
        let mut observer = selected();
        for (thread, turn) in
            [("main", "notice"), ("main", "notice"), ("child", "other"), ("main", "person")]
        {
            event(&mut observer, thread, "turn/started", json!({"turn":{"id":turn}}));
        }
        assert_eq!(observer.snapshot.turn_number, Some(2));
        assert_eq!(observer.snapshot.turn_id.as_deref(), Some("person"));
    }

    /// A steer counts once the server takes it on the foreground thread
    /// (T-845): a refused one (the turn ended under it) and another
    /// thread's never do.
    #[test]
    fn a_steer_counts_when_the_server_takes_it_on_the_foreground_thread() {
        let mut observer = selected();
        event(&mut observer, "main", "turn/started", json!({"turn":{"id":"turn"}}));
        let steer = |id: u64, thread: &str| {
            json!({"id":id,"method":"turn/steer","params":{"threadId":thread,
                "input":[{"type":"text","text":"also this"}],"expectedTurnId":"turn"}})
        };
        observer.outgoing(&steer(2, "main")).unwrap();
        assert_eq!(observer.snapshot.steers, 0, "asked, not taken");
        observer.incoming(&config(), json!({"id":2,"result":{"turnId":"turn"}})).unwrap();
        assert_eq!(observer.snapshot.steers, 1);
        observer.outgoing(&steer(3, "main")).unwrap();
        observer
            .incoming(&config(), json!({"id":3,"error":{"code":-32600,"message":"no active turn"}}))
            .unwrap();
        observer.outgoing(&steer(4, "elsewhere")).unwrap();
        observer.incoming(&config(), json!({"id":4,"result":{"turnId":"other"}})).unwrap();
        observer.incoming(&config(), json!({"id":2,"result":{"turnId":"turn"}})).unwrap();
        assert_eq!(observer.snapshot.steers, 1);
    }

    #[test]
    fn pending_native_mutation_and_later_input_reject_an_idle_audit() {
        let mut observer = selected();
        let stale = idle_audit(&observer, &["main"]);
        observer
            .outgoing(&json!({"id":2,"method":"turn/start","params":{"threadId":"main"}}))
            .unwrap();
        observer.apply_transport_hold();
        assert!(observer.snapshot.observation_hold);
        assert_eq!(observer.snapshot.state, SessionState::Running);
        assert!(!observer.apply_audit(&config(), stale));
        assert!(!observer.apply_audit(&config(), idle_audit(&observer, &["main"])));
        observer
            .incoming(&config(), json!({"id":2,"error":{"message":"fixture refusal"}}))
            .unwrap();
        assert!(observer.snapshot.observation_hold, "an RPC response alone is not a work audit");
        let audit = idle_audit(&observer, &["main"]);
        observer.outgoing(&json!({"id":"approval","result":{"decision":"cancel"}})).unwrap();
        assert!(
            !observer.apply_audit(&config(), audit),
            "approval input also invalidates an audit"
        );
        assert!(observer.apply_audit(&config(), idle_audit(&observer, &["main"])));
        assert!(!observer.snapshot.observation_hold);
        assert_eq!(
            observer.snapshot.state,
            SessionState::Idle { stop_reason: mesimon_core::board::StopReason::Unknown }
        );
    }

    #[test]
    fn foreground_switch_retains_old_tools_and_the_unpublished_new_completion() {
        let mut observer = selected();
        event(&mut observer, "main", "turn/started", json!({"turn":{"id":"old-turn"}}));
        event(
            &mut observer,
            "main",
            "item/started",
            json!({"turnId":"old-turn",
            "item":{"id":"old-tool","type":"commandExecution","status":"inProgress"}}),
        );
        observer.outgoing(&json!({"id":2,"method":"thread/start","params":{}})).unwrap();
        observer
            .incoming(
                &config(),
                json!({"id":2,"result":{"thread":{
            "id":"new","status":{"type":"idle"},"turns":[]}}}),
            )
            .unwrap();
        assert!(observer.retired.contains_key("main"));
        assert!(observer.snapshot.observation_hold);
        assert!(!observer.apply_audit(&config(), idle_audit(&observer, &["main", "new"])));
        event(&mut observer, "new", "turn/started", json!({"turn":{"id":"new-turn"}}));
        event(
            &mut observer,
            "new",
            "turn/completed",
            json!({"turn":{"id":"new-turn","status":"completed","items":[]}}),
        );
        assert!(observer.snapshot.observation_hold);
        event(
            &mut observer,
            "main",
            "item/completed",
            json!({"turnId":"old-turn",
            "item":{"id":"old-tool","type":"commandExecution","status":"completed"}}),
        );
        event(
            &mut observer,
            "main",
            "turn/completed",
            json!({"turn":{"id":"old-turn","status":"completed","items":[]}}),
        );
        assert!(
            !observer.apply_audit(&config(), idle_audit(&observer, &["new"])),
            "audit must cover old foreground"
        );
        assert!(observer.apply_audit(&config(), idle_audit(&observer, &["main", "new"])));
        assert!(!observer.snapshot.observation_hold);
        assert_eq!(
            observer.snapshot.state,
            SessionState::Idle { stop_reason: mesimon_core::board::StopReason::EndTurn }
        );
        assert!(
            observer.owned_threads.contains("main"),
            "retain identity after discarding idle history"
        );
    }

    /// T-846: the snapshot carries the open request's content, by its id,
    /// and clears it on `serverRequest/resolved`.
    #[test]
    fn the_snapshot_carries_the_open_request_and_clears_it_when_resolved() {
        let mut observer = selected();
        event(&mut observer, "main", "turn/started", json!({"turn":{"id":"turn"}}));
        assert_eq!(observer.snapshot.request, None);
        observer
            .incoming(
                &config(),
                json!({"id":"q1","method":"item/tool/requestUserInput","params":{
                    "threadId":"main","turnId":"turn","isBlocking":true,
                    "questions":[{"question":"Choose fixture color?",
                        "options":[{"label":"Blue","description":""},{"label":"Green","description":""}]}]
                }}),
            )
            .unwrap();
        assert_eq!(
            observer.snapshot.state,
            SessionState::RequiresAction { reason: mesimon_core::board::Reason::Question }
        );
        let ask = observer.snapshot.request.clone().expect("the request rides the snapshot");
        assert!(matches!(&ask.kind, AskKind::Question { questions }
            if questions.len() == 1 && questions[0].options.len() == 2));
        let json = serde_json::to_value(&observer.snapshot).unwrap();
        assert_eq!(json["request"]["kind"], "question");
        assert_eq!(json["request"]["questions"][0]["options"][1]["label"], "Green");
        event(&mut observer, "main", "serverRequest/resolved", json!({"requestId":"q1"}));
        assert_eq!(observer.snapshot.request, None);
        assert_eq!(observer.snapshot.state, SessionState::Running);
    }

    #[test]
    fn reselecting_the_same_thread_does_not_erase_a_native_request() {
        let mut observer = selected();
        observer
            .incoming(
                &config(),
                json!({"id":"approval","method":"item/commandExecution/requestApproval",
            "params":{"threadId":"main","turnId":"turn"}}),
            )
            .unwrap();
        observer
            .outgoing(&json!({"id":2,"method":"thread/resume","params":{"threadId":"main"}}))
            .unwrap();
        observer
            .incoming(
                &config(),
                json!({"id":2,"result":{"thread":{
            "id":"main","status":{"type":"idle"},"turns":[]}}}),
            )
            .unwrap();
        assert!(!observer.apply_audit(&config(), idle_audit(&observer, &["main"])));
        event(&mut observer, "main", "serverRequest/resolved", json!({"requestId":"approval"}));
        assert!(observer.apply_audit(&config(), idle_audit(&observer, &["main"])));
        assert!(!observer.snapshot.observation_hold);
    }

    #[test]
    fn transport_work_cannot_be_hidden_by_a_dismissible_plan_state() {
        let mut observer = selected();
        event(&mut observer, "main", "turn/started", json!({"turn":{"id":"turn"}}));
        event(
            &mut observer,
            "main",
            "item/completed",
            json!({"turnId":"turn",
            "item":{"id":"plan","type":"plan","text":"fixture plan"}}),
        );
        event(
            &mut observer,
            "main",
            "turn/completed",
            json!({"turn":{"id":"turn","status":"completed","items":[]}}),
        );
        assert!(matches!(
            observer.snapshot.state,
            SessionState::RequiresAction { reason: mesimon_core::board::Reason::Plan }
        ));
        observer
            .outgoing(&json!({"id":2,"method":"thread/compact/start","params":{"threadId":"main"}}))
            .unwrap();
        observer.apply_transport_hold();
        assert_eq!(observer.snapshot.state, SessionState::Running);
        assert!(observer.snapshot.observation_hold);
    }

    #[test]
    fn transport_audit_releases_hidden_completion_once_but_not_published_completion() {
        for published in [false, true] {
            let mut observer = selected();
            event(&mut observer, "main", "turn/started", json!({"turn":{"id":"turn"}}));
            if !published {
                observer.mutation_unobserved = true;
            }
            event(
                &mut observer,
                "main",
                "turn/completed",
                json!({"turn":{"id":"turn","status":"completed","items":[]}}),
            );
            if published {
                observer.advance_evidence();
                observer.owned_threads.insert("old".into());
                event(&mut observer, "old", "turn/started", json!({"turn":{"id":"old-turn"}}));
                event(
                    &mut observer,
                    "old",
                    "turn/completed",
                    json!({"turn":{"id":"old-turn","status":"completed","items":[]}}),
                );
            }
            assert!(observer.snapshot.observation_hold);
            assert!(observer.apply_audit(&config(), idle_audit(&observer, &["main", "old"])));
            assert_eq!(
                observer.snapshot.state,
                SessionState::Idle {
                    stop_reason: if published {
                        mesimon_core::board::StopReason::Unknown
                    } else {
                        mesimon_core::board::StopReason::EndTurn
                    }
                }
            );
            if published {
                event(&mut observer, "main", "thread/name/updated", json!({"threadName":"title"}));
                assert_eq!(
                    observer.snapshot.state,
                    SessionState::Idle { stop_reason: mesimon_core::board::StopReason::Unknown }
                );
            }
        }
    }

    #[test]
    fn overlapping_compaction_items_publish_both_paint_edges() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = config();
        config.snapshot_path = dir.path().join("snapshot.json");
        config.preview_path = dir.path().join("preview.json");
        let mut observer = selected();
        let item = |id| json!({"turnId":"task","item":{"id":id,"type":"contextCompaction"}});
        let publish = |observer: &mut Observation| {
            observer.publish(&config).unwrap();
            serde_json::from_slice::<Snapshot>(&std::fs::read(&config.snapshot_path).unwrap())
                .unwrap()
        };

        event(&mut observer, "main", "turn/started", json!({"turn":{"id":"task"}}));
        // Keep a separate item pending so the turn's projected state and
        // observation hold stay the same across both paint edges.
        event(
            &mut observer,
            "main",
            "item/started",
            json!({"turnId":"task","item":{"id":"tool","type":"commandExecution"}}),
        );
        let before = publish(&mut observer);
        assert!(!before.compacting);
        event(&mut observer, "main", "item/started", item("first"));
        let during = publish(&mut observer);
        assert!(during.compacting);
        assert_eq!(during.sequence, before.sequence);
        let mut without_paint = during.clone();
        without_paint.compacting = false;
        assert!(!during.same_content(&without_paint));
        event(&mut observer, "main", "item/started", item("second"));
        event(&mut observer, "main", "item/completed", item("first"));
        assert!(publish(&mut observer).compacting, "the second item is still open");
        event(&mut observer, "main", "item/completed", item("second"));
        let after = publish(&mut observer);
        assert!(!after.compacting);
        assert_eq!(after.sequence, before.sequence);
        assert_eq!(after.state, SessionState::Running);
    }

    #[test]
    fn only_the_owning_turn_ends_a_compaction_window_without_item_completion() {
        for (method, params) in [
            ("turn/completed", json!({"turn":{"id":"task","status":"completed","items":[]}})),
            ("turn/completed", json!({"turn":{"id":"task","status":"failed","items":[]}})),
            ("turn/interrupted", json!({"turnId":"task"})),
        ] {
            let mut observer = selected();
            let item = |turn_id| json!({"turnId":turn_id,"item":{"id":"compact","type":"contextCompaction"}});
            // A scoped start may precede turn/started.
            event(&mut observer, "main", "item/started", item("task"));
            assert!(observer.snapshot.compacting);
            event(&mut observer, "main", "item/completed", item("older"));
            event(&mut observer, "main", "turn/interrupted", json!({"turnId":"older"}));
            event(
                &mut observer,
                "main",
                "turn/completed",
                json!({"turn":{"id":"older","status":"interrupted","items":[]}}),
            );
            assert!(observer.snapshot.compacting);
            event(&mut observer, "main", method, params);
            assert!(!observer.snapshot.compacting, "{method}");
            event(&mut observer, "main", "turn/started", json!({"turn":{"id":"next"}}));
            event(&mut observer, "main", "item/started", item("task"));
            assert!(!observer.snapshot.compacting, "no retired compaction on the new turn");
        }
    }

    #[test]
    fn interrupted_native_compaction_releases_after_the_interrupt_audit() {
        use mesimon_core::board::StopReason;
        let mut observer = selected();
        observer
            .outgoing(&json!({"id":2,"method":"thread/compact/start",
            "params":{"threadId":"main"}}))
            .unwrap();
        observer.incoming(&config(), json!({"id":2,"result":{}})).unwrap();
        event(&mut observer, "main", "turn/started", json!({"turn":{"id":"compact"}}));
        event(
            &mut observer,
            "main",
            "item/started",
            json!({"turnId":"compact",
            "item":{"id":"compact-item","type":"contextCompaction"}}),
        );
        assert!(observer.snapshot.compacting);
        observer
            .outgoing(&json!({"id":3,"method":"turn/interrupt",
            "params":{"threadId":"main","turnId":"compact"}}))
            .unwrap();
        observer.incoming(&config(), json!({"id":3,"result":{}})).unwrap();
        // Cancellation does not send item/completed for contextCompaction.
        event(
            &mut observer,
            "main",
            "turn/completed",
            json!({"turn":{"id":"compact","status":"interrupted","items":[]}}),
        );
        assert!(!observer.snapshot.compacting);
        event(&mut observer, "main", "thread/status/changed", json!({"status":{"type":"idle"}}));
        assert!(observer.snapshot.observation_hold, "interrupt still requires the transport audit");
        assert!(observer.apply_audit(&config(), idle_audit(&observer, &["main"])));
        observer.advance_evidence();
        assert_eq!(
            observer.snapshot.state,
            SessionState::Idle { stop_reason: StopReason::Interrupted }
        );
        assert!(!observer.snapshot.observation_hold);
        assert!(
            observer.published_completions.is_empty(),
            "interruption cannot complete the ticket"
        );
    }

    #[test]
    fn native_compact_maintenance_never_publishes_a_ticket_completion() {
        use mesimon_core::board::StopReason;
        let mut observer = selected();
        event(&mut observer, "main", "turn/started", json!({"turn":{"id":"task"}}));
        event(
            &mut observer,
            "main",
            "turn/completed",
            json!({"turn":{"id":"task","status":"completed","items":[]}}),
        );
        observer.advance_evidence();
        assert!(observer.published_completions.contains(&("main".into(), "task".into())));
        observer
            .outgoing(&json!({"id":2,"method":"thread/compact/start","params":{"threadId":"main"}}))
            .unwrap();
        observer.incoming(&config(), json!({"id":2,"result":{}})).unwrap();
        event(&mut observer, "main", "turn/started", json!({"turn":{"id":"compact"}}));
        event(
            &mut observer,
            "main",
            "item/completed",
            json!({"turnId":"compact","item":{"id":"compact-item","type":"contextCompaction"}}),
        );
        assert!(!observer.snapshot.compaction_completed, "an item is only part of the turn");
        event(
            &mut observer,
            "main",
            "turn/completed",
            json!({"turn":{"id":"compact","status":"completed","items":[]}}),
        );
        observer.advance_evidence();
        assert_eq!(
            observer.snapshot.state,
            SessionState::Idle { stop_reason: StopReason::Unknown }
        );
        // T-930: the compaction is counted, a context the crown's rules may
        // not be in, and no other item is.
        assert_eq!(observer.snapshot.compactions, 1);
        assert!(observer.snapshot.compaction_completed);
        assert!(!observer.snapshot.observation_hold);
        assert!(!observer.published_completions.contains(&("main".into(), "compact".into())));
        assert!(observer.apply_audit(&config(), idle_audit(&observer, &["main"])));
        observer.advance_evidence();
        assert_eq!(
            observer.snapshot.state,
            SessionState::Idle { stop_reason: StopReason::Unknown }
        );
        assert!(!observer.published_completions.contains(&("main".into(), "compact".into())));
        event(&mut observer, "main", "turn/started", json!({"turn":{"id":"next-task"}}));
        assert!(!observer.snapshot.compaction_completed);
        event(
            &mut observer,
            "main",
            "item/completed",
            json!({"turnId":"next-task","item":{"id":"user","type":"userMessage"}}),
        );
        event(
            &mut observer,
            "main",
            "item/completed",
            json!({"turnId":"next-task","item":{"id":"auto-compact","type":"contextCompaction"}}),
        );
        event(
            &mut observer,
            "main",
            "turn/completed",
            json!({"turn":{"id":"next-task","status":"completed","items":[]}}),
        );
        observer.advance_evidence();
        assert_eq!(
            observer.snapshot.state,
            SessionState::Idle { stop_reason: StopReason::EndTurn }
        );
        assert!(observer.published_completions.contains(&("main".into(), "next-task".into())));
        assert!(!observer.snapshot.compaction_completed);
    }

    fn mock_audit(
        child_status: &str,
        unrelated_active: bool,
        inject: Option<&str>,
    ) -> (Result<Audit>, Vec<Value>) {
        struct SocketDir(PathBuf);
        impl Drop for SocketDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(self.0.join("rpc.sock"));
                let _ = std::fs::remove_dir(&self.0);
            }
        }
        let directory = SocketDir(PathBuf::from(format!(
            "/tmp/msmn-cdx-audit-{}",
            &uuid::Uuid::new_v4().simple().to_string()[..12]
        )));
        std::fs::create_dir(&directory.0).unwrap();
        let path = directory.0.join("rpc.sock");
        let listener = UnixListener::bind(&path).unwrap();
        listener.set_nonblocking(true).unwrap();
        let status = child_status.to_string();
        let inject = inject.map(str::to_owned);
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let stream = loop {
                assert!(Instant::now() < deadline, "audit client did not connect");
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(1))
                    }
                    Err(error) => panic!("audit listener: {error}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
            stream.set_write_timeout(Some(Duration::from_secs(1))).unwrap();
            let mut socket = tungstenite::accept(stream).unwrap();
            let mut requests = Vec::new();
            let mut main_reads = 0;
            while Instant::now() < deadline {
                let text = match socket.read() {
                    Ok(Message::Text(text)) => text,
                    Ok(Message::Close(_)) => break,
                    Err(tungstenite::Error::Io(error))
                        if matches!(error.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) =>
                    {
                        continue
                    }
                    Err(_) => break,
                    other => panic!("unexpected audit frame: {other:?}"),
                };
                let request: Value = serde_json::from_str(&text).unwrap();
                requests.push(request.clone());
                let method =
                    request["method"].as_str().expect("audit must not answer server requests");
                let result = match method {
                    "initialized" => continue,
                    "initialize" => json!({}),
                    "thread/loaded/list" => {
                        let mut ids = vec!["main"];
                        if status != "notLoaded" {
                            ids.push("child");
                        }
                        if unrelated_active {
                            ids.push("unrelated");
                        }
                        json!({"data":ids,"nextCursor":null})
                    }
                    "thread/list" => {
                        json!({"data":[{"id":"child","parentThreadId":"main"}],"nextCursor":null})
                    }
                    "thread/read" => {
                        assert_eq!(request["params"]["includeTurns"], false);
                        let id = request["params"]["threadId"].as_str().unwrap();
                        if id == "main" {
                            main_reads += 1;
                        }
                        if id == "main" && main_reads == 2 {
                            let notification = match inject.as_deref() {
                                Some("activity") => Some(
                                    json!({"method":"thread/status/changed","params":{"threadId":"child","status":{"type":"active","activeFlags":[]}}}),
                                ),
                                Some("request") => Some(
                                    json!({"id":"approval","method":"item/commandExecution/requestApproval","params":{"threadId":"child"}}),
                                ),
                                _ => None,
                            };
                            if let Some(frame) = notification {
                                socket.send(Message::Text(frame.to_string().into())).unwrap();
                            }
                        }
                        let state = if id == "child" {
                            status.as_str()
                        } else if id == "unrelated" {
                            "active"
                        } else {
                            "idle"
                        };
                        json!({"thread":{"id":id,"status":{"type":state,"activeFlags":[]},"turns":[]}})
                    }
                    other => panic!("audit attempted mutating/subscribing RPC: {other}"),
                };
                if socket
                    .send(Message::Text(
                        json!({"id":request["id"],"result":result}).to_string().into(),
                    ))
                    .is_err()
                {
                    break;
                }
            }
            requests
        });
        let result = audit_idle(&path, "main", &BTreeSet::from(["child".into()]), 7);
        (result, server.join().unwrap())
    }

    #[test]
    fn read_only_audit_reads_closed_known_children_and_rejects_other_owned_active_threads() {
        let (closed, requests) = mock_audit("notLoaded", false, None);
        assert_eq!(closed.unwrap().threads["child"]["status"]["type"], "notLoaded");
        assert!(requests
            .iter()
            .any(|r| r["method"] == "thread/read" && r["params"]["threadId"] == "child"));
        assert!(mock_audit("active", false, None).0.is_err());
        assert!(mock_audit("idle", true, None).0.is_err());
    }

    #[test]
    fn read_only_audit_rejects_late_child_activity_and_never_answers_native_approvals() {
        for injected in ["activity", "request"] {
            let (result, requests) = mock_audit("idle", false, Some(injected));
            assert!(result.is_err());
            assert!(requests.iter().all(|r| r.get("method").is_some()));
            assert!(!requests
                .iter()
                .any(|r| matches!(r["method"].as_str(), Some("thread/resume" | "turn/start"))));
        }
    }

    fn relay_socket(
        stream: UnixStream,
        role: tungstenite::protocol::Role,
    ) -> WebSocket<RelayStream> {
        let mut stream = RelayStream::new(stream).unwrap();
        stream.upgraded = true;
        WebSocket::from_raw_socket(stream, role, Some(socket_config()))
    }

    fn forwarded_on_resumed_seat(request: Value, after_selection: bool) -> Value {
        use tungstenite::protocol::Role;

        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let mut config = config();
        config.resume = Some("parked".into());
        config.config_flags =
            ["-c", r#"sandbox_mode="read-only""#, "-c", r#"approval_policy="never""#]
                .map(str::to_owned)
                .to_vec();
        config.snapshot_path = dir.path().join("snapshot");
        config.preview_path = dir.path().join("preview");
        config.upstream_socket = dir.path().join("upstream");
        let _listener = UnixListener::bind(&config.upstream_socket).unwrap();
        let (native, relay_in) = UnixStream::pair().unwrap();
        let (relay_out, server) = UnixStream::pair().unwrap();
        let mut native = WebSocket::from_raw_socket(native, Role::Client, None);
        native.send(Message::Text(request.to_string().into())).unwrap();
        native.close(None).unwrap();

        let mut observer = if after_selection { selected() } else { Observation::new(&config) };
        relay_connected(
            &config,
            &mut observer,
            &mut Owned::default(),
            &mut Signals::install().unwrap(),
            relay_socket(relay_in, Role::Server),
            relay_socket(relay_out, Role::Client),
            &NativeLaunch::from_config(&config).unwrap(),
        )
        .unwrap();
        let mut server = WebSocket::from_raw_socket(server, Role::Server, None);
        serde_json::from_str(server.read().unwrap().to_text().unwrap()).unwrap()
    }

    #[test]
    fn relay_forwards_column_permissions_on_resume() {
        let request = json!({"id":7,"method":"thread/resume","params":{"threadId":"parked"}});
        assert_eq!(
            forwarded_on_resumed_seat(request, false),
            json!({"id":7,"method":"thread/resume","params":{
            "threadId":"parked","sandbox":"read-only","approvalPolicy":"never"}})
        );
    }

    #[test]
    fn relay_forwards_column_permissions_on_new_thread_after_resume() {
        let request = json!({"id":8,"method":"thread/start","params":{"permissions":":workspace","cwd":"/work"}});
        assert_eq!(
            forwarded_on_resumed_seat(request, true),
            json!({"id":8,"method":"thread/start","params":{
                "cwd":"/work","sandbox":"read-only","approvalPolicy":"never"}})
        );
    }

    #[test]
    fn relay_forwards_column_permissions_on_later_resume() {
        let request = json!({"id":9,"method":"thread/resume","params":{
            "threadId":"another","sandbox":"workspace-write","approvalPolicy":"on-request"}});
        assert_eq!(
            forwarded_on_resumed_seat(request, true),
            json!({"id":9,"method":"thread/resume","params":{
                "threadId":"another","sandbox":"read-only","approvalPolicy":"never"}})
        );
    }

    #[test]
    fn relay_forwards_column_permissions_on_fork() {
        let request = json!({"id":10,"method":"thread/fork","params":{
            "threadId":"main","permissions":":workspace","approvalPolicy":"on-request"}});
        assert_eq!(
            forwarded_on_resumed_seat(request, true),
            json!({"id":10,"method":"thread/fork","params":{
                "threadId":"main","sandbox":"read-only","approvalPolicy":"never"}})
        );
    }

    #[test]
    fn relay_forwards_column_permissions_on_ephemeral_fork() {
        let request = json!({"id":11,"method":"thread/fork","params":{
            "threadId":"main","ephemeral":true,"permissions":":workspace","approvalPolicy":"on-request"}});
        assert_eq!(
            forwarded_on_resumed_seat(request, true),
            json!({"id":11,"method":"thread/fork","params":{
                "threadId":"main","ephemeral":true,"sandbox":"read-only","approvalPolicy":"never"}})
        );
    }

    fn working_relay_loses_a_descendant(errno: i32) {
        use std::io::{BufRead, BufReader};
        use tungstenite::protocol::Role;

        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let mut config = config();
        config.snapshot_path = dir.path().join("snapshot");
        config.preview_path = dir.path().join("preview");
        config.upstream_socket = dir.path().join("upstream");
        let _listener = UnixListener::bind(&config.upstream_socket).unwrap();

        // The server waits for its tool. Closing stdin also ends the tool on
        // an assertion failure, independently of the ownership sampler.
        let mut owned = Owned::default();
        let log = config.snapshot_path.with_extension("app-server.log");
        owned.tree.log = Some(File::create(&log).unwrap());
        let mut server = Command::new("sh")
            .args(["-c", "exec 3<&0; cat <&3 >/dev/null & echo $!; wait"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(server.stdout.take().unwrap()).read_line(&mut line).unwrap();
        let tool: i32 = line.trim().parse().unwrap();
        owned.tree.root(server.id(), true).unwrap();
        owned.server = Some(server);
        owned.tree.refresh(false).unwrap();
        assert!(owned.tree.known.contains_key(&tool));

        let mut observer = selected();
        event(&mut observer, "main", "turn/started", json!({"turn":{"id":"working"}}));
        observer.publish(&config).unwrap();
        // Force the first write to cross a millisecond after the JSON stamp.
        let initial_mtime =
            std::time::UNIX_EPOCH + Duration::from_millis(observer.snapshot.heartbeat_ms + 1);
        File::options()
            .write(true)
            .open(&config.snapshot_path)
            .unwrap()
            .set_modified(initial_mtime)
            .unwrap();
        let (native, relay_in) = UnixStream::pair().unwrap();
        let (relay_out, _server_peer) = UnixStream::pair().unwrap();
        let path = config.snapshot_path.clone();
        let read_snapshot = move || {
            let file = File::open(&path).unwrap();
            let modified = file.metadata().unwrap().modified().unwrap();
            let mut snapshot: Snapshot = serde_json::from_reader(BufReader::new(file)).unwrap();
            snapshot.apply_mtime(Some(modified), mesimon_core::clock::now_ms());
            snapshot
        };
        let heartbeat = read_snapshot().heartbeat_ms;
        let next_heartbeat = move || {
            let snapshot = read_snapshot();
            (snapshot.heartbeat_ms > heartbeat).then_some(snapshot)
        };
        assert!(next_heartbeat().is_none(), "the initial write counted as a second heartbeat");
        let quit = std::thread::spawn(move || {
            let mut native = WebSocket::from_raw_socket(native, Role::Client, None);
            let deadline = Instant::now() + MTIME_HEARTBEAT + Duration::from_secs(4);
            while Instant::now() < deadline {
                if let Some(snapshot) = next_heartbeat() {
                    assert_eq!(snapshot.state, SessionState::Running);
                    assert_eq!(snapshot.turn_id.as_deref(), Some("working"));
                    native.close(None).unwrap();
                    return true;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            false
        });
        let mut signals = Signals::install().unwrap();
        IDENTITY_FAULT.set(Some((tool, errno)));
        let result = relay_connected(
            &config,
            &mut observer,
            &mut owned,
            &mut signals,
            relay_socket(relay_in, Role::Server),
            relay_socket(relay_out, Role::Client),
            &NativeLaunch::from_config(&config).unwrap(),
        );
        let continued = quit.join().unwrap();
        result.unwrap();
        assert!(continued, "no working heartbeat after the identity check");
        assert!(!owned.tree.known.contains_key(&tool));
        assert_eq!(owned.tree.uncertain, errno == libc::EPERM);
        owned.tree.refresh(false).unwrap();
        assert!(owned.tree.known.contains_key(&(owned.server.as_ref().unwrap().id() as i32)));
        assert_eq!(owned.tree.unverified.contains_key(&tool), errno == libc::EPERM);
        let logged = std::fs::read_to_string(log).unwrap();
        if errno == libc::EPERM {
            assert_eq!(logged.lines().count(), 1, "{logged}");
            assert!(logged.contains(&format!("cannot identify process {tool}")), "{logged}");
        } else {
            assert!(logged.is_empty());
        }
        IDENTITY_FAULT.set(None);
        owned.tree.refresh(false).unwrap();
        assert!(owned.tree.known.contains_key(&tool));
        // A denial between the cleanup scan and its signal has the same rule.
        IDENTITY_FAULT.set(Some((tool, errno)));
        owned.tree.signal(libc::SIGCONT).unwrap();
        assert!(!owned.tree.known.contains_key(&tool));
        IDENTITY_FAULT.set(None);
        owned.server.as_mut().unwrap().stdin.take();
    }

    #[test]
    fn working_relay_survives_descendant_eperm() {
        working_relay_loses_a_descendant(libc::EPERM);
    }

    #[test]
    fn working_relay_survives_descendant_esrch() {
        working_relay_loses_a_descendant(libc::ESRCH);
    }

    #[test]
    fn descendant_ancestry_ignores_group_changes_but_rejects_reused_parent_pids() {
        let process = |pid, parent, group, start| ProcessIdentity {
            pid,
            parent,
            group,
            started: (start, 0),
            zombie: false,
            stopped: false,
        };
        let root = process(10, 1, 10, 1);
        let detached = process(20, 10, 20, 2);
        let grandchild = process(30, 20, 30, 3);
        let unrelated = process(40, 1, 40, 4);
        let table = [root.clone(), detached, grandchild, unrelated]
            .into_iter()
            .map(|entry| (entry.pid, entry))
            .collect();
        let mut tree = ProcessTree::default();
        tree.known.insert(root.pid, root.clone());
        tree.extend(&table).unwrap();
        assert_eq!(tree.known.keys().copied().collect::<Vec<_>>(), vec![10, 20, 30]);
        let mut recycled = ProcessTree::default();
        recycled.known.insert(root.pid, process(10, 1, 10, 99));
        recycled.extend(&table).unwrap();
        assert_eq!(recycled.known.len(), 1, "a reused PID is not an ancestor we own");
    }

    #[test]
    fn launch_evidence_is_saved_before_native_selection_is_forwarded() {
        struct Directory(PathBuf);
        impl Drop for Directory {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(self.0.join("snapshot.json"));
                let _ = std::fs::remove_file(self.0.join("preview.json"));
                let _ = std::fs::remove_dir(&self.0);
            }
        }
        let directory = Directory(PathBuf::from(format!(
            "/tmp/msmn-cdx-launch-{}",
            uuid::Uuid::new_v4().simple()
        )));
        let mut config = config();
        config.snapshot_path = directory.0.join("snapshot.json");
        config.preview_path = directory.0.join("preview.json");
        let mut observer = Observation::new(&config);
        observer.publish(&config).unwrap();
        let saved = || {
            serde_json::from_slice::<Snapshot>(&std::fs::read(&config.snapshot_path).unwrap())
                .unwrap()
        };
        assert_eq!(saved().launch_phase, LaunchPhase::BeforeSelection);
        let initial_sequence = saved().sequence;
        observer
            .before_native_forward(&config, &json!({"id": 1, "method":"thread/start", "params":{}}))
            .unwrap();
        assert_eq!(saved().launch_phase, LaunchPhase::SelectionPending);
        assert!(saved().sequence > initial_sequence);
        assert!(saved().thread_id.is_none());
        observer.before_server_forward(&config, json!({"id":1,"result":{"thread":{"id":"generated-history", "status":{"type":"idle"}, "turns":[]}}})).unwrap();
        assert_eq!(saved().launch_phase, LaunchPhase::Selected);
        assert_eq!(saved().thread_id.as_deref(), Some("generated-history"));
        observer
            .before_native_forward(
                &config,
                &json!({"id":2,"method":"thread/fork","params":{"threadId":"generated-history"}}),
            )
            .unwrap();
        assert_eq!(saved().launch_phase, LaunchPhase::SelectionPending);
        assert_eq!(saved().thread_id.as_deref(), Some("generated-history"));
        config.resume = Some("existing-history".into());
        assert_eq!(Observation::new(&config).snapshot.launch_phase, LaunchPhase::SelectionPending);
    }

    #[test]
    fn lost_inner_server_cannot_be_audited_by_its_surviving_cli_wrapper() {
        let wrapper = ProcessIdentity {
            pid: 10,
            parent: 1,
            group: 10,
            started: (1, 0),
            zombie: false,
            stopped: false,
        };
        let inner = ProcessIdentity {
            pid: 20,
            parent: 10,
            group: 10,
            started: (2, 0),
            zombie: false,
            stopped: false,
        };
        let mut tree = ProcessTree {
            server: Some(wrapper.clone()),
            known: [(10, wrapper.clone())].into(),
            ..Default::default()
        };
        tree.extend(&[(10, wrapper), (20, inner)].into()).unwrap();
        // Between samples the inner server dies and a newly created tool can
        // reparent without ever entering known. Root-wrapper liveness remains
        // true, just as in captured native app-server SIGKILL 15fa686e.
        tree.known.remove(&20);
        assert!(tree.known.contains_key(&tree.server.as_ref().unwrap().pid));
        tree.relay_ended(&Err(anyhow!("app-server connection reset without closing handshake")));
        assert!(tree.uncertain, "wrapper liveness cannot prove descendant cleanup");
        tree.known.clear();
        tree.relay_ended(&Ok(()));
        assert!(tree.uncertain, "later cleanup or quit cannot erase the ownership gap");

        let mut graceful = ProcessTree { server: tree.server.clone(), ..Default::default() };
        graceful.relay_ended(&Ok(()));
        assert!(
            !graceful.uncertain,
            "verified native quit and controlled TERM retain normal cleanup"
        );
        let mut unlaunched = ProcessTree::default();
        unlaunched.relay_ended(&Err(anyhow!("configuration refused before any child launch")));
        assert!(!unlaunched.uncertain, "no spawned owner means no lost descendants");
    }

    #[test]
    fn native_quit_requires_live_listener_not_a_stale_wrapper_socket() {
        struct SocketPath(PathBuf);
        impl Drop for SocketPath {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let socket = SocketPath(PathBuf::from(format!(
            "/tmp/msmn-cdx-quit-{}.sock",
            &uuid::Uuid::new_v4().simple().to_string()[..12]
        )));
        let path = &socket.0;
        let listener = UnixListener::bind(path).unwrap();
        assert!(verify_upstream_listener(path).is_ok());
        drop(listener);
        assert!(path.exists(), "a stale socket alone is not evidence of a live server");
        // Measured 2026-09-12 (T-357): for a few hundred microseconds after
        // `close()` returns, XNU still routes a `connect()` on the path into
        // the closed listener's backlog and reports success. Under the load
        // of the whole `agents::codex` group that window is hit reliably. The
        // probe is right to call that "live" — a false live errs towards not
        // trusting a native quit — so the test waits the kernel out, bounded.
        let deadline = Instant::now() + Duration::from_secs(1);
        while verify_upstream_listener(path).is_ok() {
            assert!(Instant::now() < deadline, "a closed listener kept accepting connections");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(verify_upstream_listener(path).is_err());
        std::fs::remove_file(path).unwrap();
        assert!(verify_upstream_listener(path).is_err());
    }

    #[test]
    fn supervised_cleanup_reaps_a_sampled_tool_after_its_parent_exits() {
        use std::io::{BufRead, BufReader, Write};
        struct Guard {
            child: Child,
        }
        impl Drop for Guard {
            fn drop(&mut self) {
                // EOF invokes the existing guard's exact-resource cleanup on
                // assertion failures too; its own 15-second deadline bounds it.
                self.child.stdin.take();
                let _ = self.child.wait();
            }
        }
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ci/test_guard.py");
        let mut guard = Guard {
            child: Command::new("python3")
                .arg("-B")
                .arg(script)
                .args(["--name", "codex-descendants", "--tmux"])
                .arg(mesimon_backend_tmux::tmux_bin())
                .args(["--timeout", "15"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .spawn()
                .unwrap(),
        };
        let mut output = BufReader::new(guard.child.stdout.take().unwrap());
        let reply = |output: &mut BufReader<std::process::ChildStdout>| -> Value {
            let mut line = String::new();
            assert!(output.read_line(&mut line).unwrap() > 0, "fixture guard exited");
            let value: Value = serde_json::from_str(&line).unwrap();
            assert!(value.get("error").is_none(), "fixture guard refused: {value}");
            value["ok"].clone()
        };
        let root = PathBuf::from(reply(&mut output).as_str().unwrap());
        let ready = root.join("tool.pid");
        // The server stays live. Its launcher exits only after the runtime
        // has sampled the tool, which has also left the server's process group.
        let code = r#"
import os, pathlib, sys, time
ready = pathlib.Path(sys.argv[1])
if os.fork():
    os.wait()
    time.sleep(60)
elif os.fork():
    while not ready.with_suffix('.release').exists():
        time.sleep(.01)
else:
    os.setsid()
    ready.write_text(str(os.getpid()))
    while ready.exists():
        time.sleep(.05)
"#;
        let request = json!({"op":"spawn", "argv":["python3", "-c", code, ready],
            "env":{"PATH":std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into())}});
        writeln!(guard.child.stdin.as_mut().unwrap(), "{request}").unwrap();
        guard.child.stdin.as_mut().unwrap().flush().unwrap();
        let server = reply(&mut output).as_u64().unwrap() as u32;
        let mut tree = ProcessTree::default();
        tree.root(server, true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let tool = loop {
            assert!(
                Instant::now() < deadline,
                "fixture tool did not detach: {}",
                std::fs::read_to_string(root.join("child-0.log")).unwrap_or_default()
            );
            if let Ok(text) = std::fs::read_to_string(&ready) {
                if let Ok(pid) = text.parse::<i32>() {
                    if process_identity(pid).unwrap().is_some_and(|entry| entry.group == pid) {
                        break pid;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        tree.sample().unwrap();
        let sampled = tree.known.get(&tool).expect("sample missed the tool").clone();
        assert_eq!(tree.known[&sampled.parent].parent, server as i32);
        std::fs::write(ready.with_extension("release"), "").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let current = process_identity(tool).unwrap().expect("tool exited with its parent");
            assert!(sampled.same(&current) && !current.zombie);
            if current.parent != sampled.parent {
                assert!(
                    !tree.known.contains_key(&current.parent),
                    "tool still has an owned parent"
                );
                break;
            }
            assert!(Instant::now() < deadline, "tool was never reparented");
            std::thread::sleep(Duration::from_millis(10));
        }
        tree.stop().unwrap();
        assert!(
            process_identity(tool).unwrap().is_none_or(|entry| entry.zombie),
            "detached tool survived runtime cleanup"
        );
        writeln!(guard.child.stdin.as_mut().unwrap(), "{}", json!({"op":"finish"})).unwrap();
        guard.child.stdin.as_mut().unwrap().flush().unwrap();
        guard.child.stdin.take();
        assert!(guard.child.wait().unwrap().success(), "supervised fixture cleanup failed");
    }

    #[test]
    fn utf8_preview_and_page_bounds_are_conservative() {
        assert_eq!(bound_text("a😀b".into(), 4), "a");
        assert_eq!(bound_text("a😀b".into(), 5), "a😀");
        assert!(complete_page(&json!({"data": [], "nextCursor": null})));
        assert!(!complete_page(&json!({"data": []})));
        assert!(!complete_page(&json!({"data": [], "nextCursor": "more"})));
    }

    #[test]
    fn relay_deadlines_clear_inherited_nonblocking_mode() {
        let (stream, _peer) = UnixStream::pair().unwrap();
        stream.set_nonblocking(true).unwrap();
        let stream = RelayStream::new(stream).unwrap();
        let flags = unsafe { libc::fcntl(stream.socket.as_raw_fd(), libc::F_GETFL) };
        assert!(flags >= 0);
        assert_eq!(flags & libc::O_NONBLOCK, 0);
    }

    #[test]
    fn native_json_is_forwarded_without_reserialization_or_approval_answers() {
        use tungstenite::protocol::Role;
        let (native_end, relay_in) = UnixStream::pair().unwrap();
        let (relay_out, server_end) = UnixStream::pair().unwrap();
        let socket = |stream, role| {
            let mut stream = RelayStream::new(stream).unwrap();
            stream.upgraded = true;
            WebSocket::from_raw_socket(stream, role, Some(socket_config()))
        };
        let mut native = socket(native_end, Role::Client);
        let mut incoming = socket(relay_in, Role::Server);
        let mut outgoing = socket(relay_out, Role::Client);
        let mut server = socket(server_end, Role::Server);
        let original =
            r#"{ "id" : "approval-7", "result": { "decision": "cancel" }, "unicode": "✓" }"#;
        native.send(Message::Text(original.into())).unwrap();
        outgoing.send(receive(&mut incoming).unwrap().unwrap()).unwrap();
        assert_eq!(receive(&mut server).unwrap(), Some(Message::Text(original.into())));
        assert!(receive(&mut server).unwrap().is_none());
    }

    #[test]
    fn snapshot_writes_follow_content_and_the_liveness_deadline() {
        use std::os::unix::fs::MetadataExt;
        use std::time::SystemTime;

        let dir = tempfile::tempdir().unwrap();
        let paths = crate::paths::Paths {
            repo_root: "/repo".into(),
            proj16: "fixture".into(),
            rt_dir: dir.path().join("rt"),
            state_dir: dir.path().join("state"),
            board_dir: "/repo/.mesimon".into(),
        };
        let mut config = config();
        config.snapshot_path = super::super::snapshot_path(&paths, config.session);
        config.preview_path = super::super::preview_path(&paths, config.session);
        let stem = format!(
            "cdx-{}-{:08x}",
            &config.session.simple().to_string()[..16],
            config.generation as u32
        );
        config.upstream_socket = paths.rt_dir.join(format!("{stem}-up.sock"));
        config.proxy_socket = paths.rt_dir.join(format!("{stem}-ui.sock"));
        write_json(&paths.hooks_dir().join(format!("{}.codex.json", config.session)), &config)
            .unwrap();
        let mut record = mesimon_core::board::SessionRecord::new(
            config.session,
            mesimon_core::board::SessionKind::Codex,
            ulid::Ulid::new(),
            vec![],
            "/repo".into(),
            SessionState::Spawning,
        );
        record.codex_generation = Some(config.generation);

        let mut observer = Observation::new(&config);
        assert_eq!(observer.heartbeat_interval(), Duration::from_secs(3));
        observer.publish(&config).unwrap();
        let inode = || std::fs::metadata(&config.snapshot_path).unwrap().ino();
        let mtime = || std::fs::metadata(&config.snapshot_path).unwrap().modified().unwrap();
        let first = inode();

        observer.preview.text = Some("reply".into());
        observer.publish(&config).unwrap();
        assert_eq!(inode(), first, "a preview alone must leave the snapshot cached");
        assert_eq!(
            serde_json::from_slice::<AgentPreview>(&std::fs::read(&config.preview_path).unwrap())
                .unwrap(),
            observer.preview
        );

        observer.snapshot.steers += 1;
        observer.publish(&config).unwrap();
        let steer = inode();
        assert_ne!(steer, first, "steers change without advancing the evidence sequence");
        let saved = || {
            serde_json::from_slice::<Snapshot>(&std::fs::read(&config.snapshot_path).unwrap())
                .unwrap()
        };
        assert_eq!(saved().steers, 1);
        assert!(saved().mtime_heartbeat);
        let sequence = saved().sequence;

        // Age both the JSON payload's heartbeat_ms and the file's mtime past
        // STALE_MS, then verify an idle heartbeat keeps the exact same inode
        // while advancing mtime and refreshing both spawn_observer and recovery.
        let mut stale_disk = saved();
        stale_disk.heartbeat_ms =
            mesimon_core::clock::now_ms().saturating_sub(Snapshot::STALE_MS + 5_000);
        write_json(&config.snapshot_path, &stale_disk).unwrap();
        let aged_inode = inode();
        let aged_time = SystemTime::now() - Duration::from_secs(30);
        File::options()
            .write(true)
            .open(&config.snapshot_path)
            .unwrap()
            .set_modified(aged_time)
            .unwrap();
        let (tx, rx) = mpsc::channel();
        let ask = super::super::spawn_observer(move |s| tx.send(s).is_ok());
        let poll_observer = || {
            ask.send(vec![(config.session, config.snapshot_path.clone())]).unwrap();
            rx.recv_timeout(Duration::from_secs(5)).unwrap().remove(0).1.unwrap()
        };
        assert!(!poll_observer().fresh(mesimon_core::clock::now_ms()));

        observer.last_write -= Duration::from_secs(3);
        observer.publish(&config).unwrap();
        assert_eq!(inode(), aged_inode, "an idle heartbeat touches mtime without rewriting JSON");
        assert!(mtime() > aged_time, "idle heartbeat advances mtime");
        assert_eq!(
            saved().heartbeat_ms,
            stale_disk.heartbeat_ms,
            "on-disk JSON bytes are not rewritten on an idle heartbeat"
        );
        assert_eq!(saved().sequence, sequence);
        let now = mesimon_core::clock::now_ms();
        assert!(poll_observer().fresh(now), "spawn_observer sees fresh mtime heartbeat");
        let retained = super::super::retain_unverified_cleanup(&paths, &record).unwrap();
        let retained_json: Value =
            serde_json::from_slice(&std::fs::read(&retained).unwrap()).unwrap();
        let retained_snap: Snapshot =
            serde_json::from_value(retained_json["snapshot"].clone()).unwrap();
        assert!(retained_snap.fresh(now), "recovery reads fresh mtime heartbeat");

        // If a tmp sweep deleted the snapshot file while idle, the next
        // heartbeat falls back cleanly to write_json.
        std::fs::remove_file(&config.snapshot_path).unwrap();
        observer.last_write -= Duration::from_secs(3);
        observer.publish(&config).unwrap();
        let recreated = inode();
        assert!(saved().fresh(mesimon_core::clock::now_ms()));
        assert_eq!(saved().steers, 1);

        // Subsequent content change swaps the inode via write_json.
        observer.snapshot.steers += 1;
        observer.publish(&config).unwrap();
        assert_ne!(inode(), recreated, "content change writes and renames a fresh file");
        assert_eq!(saved().steers, 2);
    }

    #[test]
    fn legacy_idle_heartbeat_rewrites_the_json_at_one_second() {
        use std::os::unix::fs::MetadataExt;

        let dir = tempfile::tempdir().unwrap();
        let config = RuntimeConfig {
            snapshot_path: dir.path().join("snapshot"),
            preview_path: dir.path().join("preview"),
            mtime_heartbeat: false,
            ..config()
        };
        let mut observer = Observation::new(&config);
        assert_eq!(observer.heartbeat_interval(), Duration::from_secs(1));
        observer.publish(&config).unwrap();
        let read_snapshot = || -> Snapshot {
            serde_json::from_slice(&std::fs::read(&config.snapshot_path).unwrap()).unwrap()
        };
        let mut stale = read_snapshot();
        assert!(!stale.mtime_heartbeat);
        stale.heartbeat_ms = 1_000;
        write_json(&config.snapshot_path, &stale).unwrap();
        let old_inode = std::fs::metadata(&config.snapshot_path).unwrap().ino();

        observer.last_write -= Duration::from_secs(1);
        observer.publish(&config).unwrap();

        let saved = read_snapshot();
        assert_ne!(std::fs::metadata(&config.snapshot_path).unwrap().ino(), old_inode);
        assert!(!saved.mtime_heartbeat);
        assert_eq!(saved.sequence, stale.sequence);
        assert!(mesimon_core::clock::now_ms().abs_diff(saved.heartbeat_ms) < 5_000);
    }

    #[test]
    fn ephemeral_native_thread_requests_do_not_select_foreground() {
        let config = config();
        let mut observer = Observation::new(&config);
        observer
            .outgoing(&json!({"id": 1, "method":"thread/start", "params":{"ephemeral":true}}))
            .unwrap();
        observer.outgoing(&json!({"id": 2, "method":"thread/start", "params":{}})).unwrap();
        assert_eq!(observer.pending.len(), 1);
        observer
            .incoming(&config, json!({"id":1,"result":{"thread":{"id":"system","ephemeral":true}}}))
            .unwrap();
        assert!(observer.snapshot.thread_id.is_none());
        observer.incoming(&config, json!({"id":2,"result":{"thread":{"id":"main","status":{"type":"idle"},"turns":[]}}})).unwrap();
        assert_eq!(observer.snapshot.thread_id.as_deref(), Some("main"));
        assert!(!observer.snapshot.observation_hold);
    }

    #[test]
    fn a_new_foreground_thread_has_its_own_first_turn_evidence() {
        let config = RuntimeConfig { resume: Some("old".into()), ..config() };
        let mut observer = Observation::new(&config);
        observer
            .outgoing(&json!({"id":1,"method":"thread/resume","params":{"threadId":"old"}}))
            .unwrap();
        observer
            .incoming(
                &config,
                json!({"id":1,"result":{"thread":{
            "id":"old","status":{"type":"idle"},"turns":[{"id":"past","status":"completed"}]}}}),
            )
            .unwrap();
        assert_eq!(observer.snapshot.thread_before_first_turn, Some(false));
        event(&mut observer, "old", "turn/started", json!({"turn":{"id":"old-generation-turn"}}));
        assert_eq!(observer.snapshot.turn_number, Some(1));

        observer.outgoing(&json!({"id":2,"method":"thread/start","params":{}})).unwrap();
        observer
            .incoming(
                &config,
                json!({"id":2,"result":{"thread":{
            "id":"new","status":{"type":"idle"},"turns":[]}}}),
            )
            .unwrap();
        assert_eq!(observer.snapshot.thread_id.as_deref(), Some("new"));
        assert_eq!(observer.snapshot.thread_before_first_turn, Some(true));
        assert_eq!(observer.snapshot.turn_number, Some(1));
        event(&mut observer, "new", "turn/started", json!({"turn":{"id":"new-generation-turn"}}));
        assert_eq!(observer.snapshot.thread_before_first_turn, Some(false));
        assert_eq!(observer.snapshot.turn_number, Some(2));
    }

    #[test]
    fn heartbeat_and_preview_do_not_repeat_terminal_evidence() {
        let mut observation = Observation::new(&config());
        observation.advance_evidence();
        assert_eq!(observation.snapshot.sequence, 1);
        observation.snapshot.heartbeat_ms = 123;
        observation.preview.text = Some("finished".into());
        observation.advance_evidence();
        assert_eq!(observation.snapshot.sequence, 1);
        observation.snapshot.state =
            SessionState::Idle { stop_reason: mesimon_core::board::StopReason::EndTurn };
        observation.advance_evidence();
        assert_eq!(observation.snapshot.sequence, 2);
        observation.advance_evidence();
        assert_eq!(observation.snapshot.sequence, 2);
    }

    #[test]
    fn native_title_tracks_only_selected_thread_and_advances_metadata_sequence() {
        let config = config();
        let mut observation = Observation::new(&config);
        observation.outgoing(&json!({"id":1,"method":"thread/start","params":{}})).unwrap();
        // A notification can precede the selecting response on the native wire.
        observation
            .incoming(
                &config,
                json!({"method":"thread/name/updated",
            "params":{"threadId":"main","threadName":"Buffered native title"}}),
            )
            .unwrap();
        observation
            .incoming(
                &config,
                json!({"id":1,"result":{"thread":{
            "id":"main","name":null,"status":{"type":"idle"},"turns":[]}}}),
            )
            .unwrap();
        assert_eq!(observation.snapshot.title.as_deref(), Some("Buffered native title"));
        observation.advance_evidence();
        let sequence = observation.snapshot.sequence;
        let state = observation.snapshot.state.clone();
        observation
            .incoming(
                &config,
                json!({"method":"thread/name/updated",
            "params":{"threadId":"system","threadName":"Unrelated title generator"}}),
            )
            .unwrap();
        observation.advance_evidence();
        assert_eq!(observation.snapshot.sequence, sequence);
        assert_eq!(observation.snapshot.title.as_deref(), Some("Buffered native title"));
        let name = "🙂".repeat(200);
        observation
            .incoming(
                &config,
                json!({"method":"thread/name/updated",
            "params":{"threadId":"main","threadName":name}}),
            )
            .unwrap();
        observation.advance_evidence();
        assert_eq!(observation.snapshot.sequence, sequence + 1);
        assert_eq!(observation.snapshot.title.as_ref().unwrap().len(), 512);
        assert_eq!(observation.snapshot.state, state);
        observation
            .incoming(
                &config,
                json!({"method":"thread/name/updated",
            "params":{"threadId":"main","threadName":name}}),
            )
            .unwrap();
        observation.advance_evidence();
        assert_eq!(observation.snapshot.sequence, sequence + 1);
        observation.preview.text = Some("Previous conversation reply".into());
        observation.snapshot.plan = Some("Previous plan".into());
        observation.snapshot.plan_key = Some("previous-plan-key".into());
        observation
            .outgoing(&json!({"id":2,"method":"thread/resume","params":{"threadId":"another"}}))
            .unwrap();
        observation
            .incoming(
                &config,
                json!({"id":2,"result":{"thread":{
            "id":"another","name":"Resumed name","status":{"type":"idle"},"turns":[]}}}),
            )
            .unwrap();
        assert_eq!(observation.snapshot.title.as_deref(), Some("Resumed name"));
        assert_eq!(observation.preview, AgentPreview::default());
        assert!(observation.snapshot.plan.is_none());
        assert!(observation.snapshot.plan_key.is_none());
    }

    #[test]
    fn exact_resume_rejects_different_thread_and_never_clears_hold_from_idle_alone() {
        let mut config = config();
        config.resume = Some("expected".into());
        let mut observation = Observation::new(&config);
        observation
            .outgoing(&json!({"id":1,"method":"thread/resume","params":{"threadId":"expected"}}))
            .unwrap();
        assert!(observation.incoming(&config,json!({"id":1,"result":{"thread":{"id":"wrong","status":{"type":"idle"},"turns":[]}}})).is_err());
        assert!(observation.snapshot.thread_id.is_none());
        observation
            .outgoing(&json!({"id":2,"method":"thread/resume","params":{"threadId":"expected"}}))
            .unwrap();
        observation.incoming(&config,json!({"id":2,"result":{"thread":{"id":"expected","status":{"type":"idle"},"turns":[]}}})).unwrap();
        assert_eq!(observation.snapshot.thread_id.as_deref(), Some("expected"));
        assert!(observation.snapshot.observation_hold);
        assert!(observation.needs_audit);
    }

    #[test]
    fn plan_and_reply_artifacts_preserve_markdown_links_and_stable_item_identity() {
        let config = config();
        let mut observation = Observation::new(&config);
        observation.outgoing(&json!({"id":1,"method":"thread/start","params":{}})).unwrap();
        observation
            .incoming(
                &config,
                json!({"id":1,"result":{"thread":{
            "id":"main","status":{"type":"idle"},"turns":[]}}}),
            )
            .unwrap();
        observation
            .incoming(
                &config,
                json!({"method":"turn/started","params":{
            "threadId":"main","turn":{"id":"turn","status":"inProgress","items":[]}}}),
            )
            .unwrap();
        let plan = "1. Review [the fixture](https://example.com/fixture).\n2. Verify.";
        observation.incoming(&config, json!({"method":"item/completed","params":{
            "threadId":"main","turnId":"turn","item":{"id":"opaque-plan","type":"plan","text":plan}}})).unwrap();
        assert_eq!(observation.snapshot.plan.as_deref(), Some(plan));
        let plan_key = observation.snapshot.plan_key.clone();
        assert!(plan_key.is_some());
        let reply = "Verified [the fixture](https://example.com/fixture).";
        let frame = json!({"method":"item/completed","params":{
            "threadId":"main","turnId":"turn","item":{"id":"opaque-reply","type":"agentMessage","text":reply}}});
        observation.incoming(&config, frame.clone()).unwrap();
        assert_eq!(observation.preview.text.as_deref(), Some(reply));
        let reply_key = observation.preview.reply_key;
        assert!(reply_key.is_some());
        observation.incoming(&config, frame).unwrap();
        assert_eq!(observation.preview.reply_key, reply_key);
        assert_eq!(observation.snapshot.plan_key, plan_key);
        assert_eq!(observation.snapshot.plan.as_deref(), Some(plan));
    }

    /// T-1886: a plan past the old 8,000-byte cut reaches the board whole,
    /// one past the note cap says how much of it is there, and a revision
    /// that differs only past the cut is a plan of its own.
    #[test]
    fn a_long_plan_is_published_whole_to_the_note_cap_and_a_longer_one_says_its_cut() {
        use mesimon_core::board::NOTE_MAX_BYTES;
        let mut observer = selected();
        event(&mut observer, "main", "turn/started", json!({"turn":{"id":"turn"}}));
        let mut complete = |id: &str, plan: &str| {
            let item = json!({"turnId":"turn","item":{"id":id,"type":"plan","text":plan}});
            event(&mut observer, "main", "item/completed", item);
            (observer.snapshot.plan.clone().unwrap(), observer.snapshot.plan_key.clone().unwrap())
        };
        let just_over = format!("# Plan\n\n{}\nNo implementation yet.", "a step\n".repeat(1_140));
        assert!((8_001..8_100).contains(&just_over.len()), "{}", just_over.len());
        assert_eq!(complete("over", &just_over).0, just_over);
        // Two bytes a character: the cap is bytes, never characters.
        let full = "ש".repeat(NOTE_MAX_BYTES / 2);
        assert_eq!(complete("full", &full).0, full);
        let long = format!("{full}{full}{full}");
        let (cut, key) = complete("long", &long);
        assert!(cut.len() <= NOTE_MAX_BYTES, "{}", cut.len());
        let (head, mark) = cut.split_once("\n\n… the plan is cut here: ").expect("marked");
        assert!(long.starts_with(head));
        assert_eq!(mark, format!("its first {} bytes of {}", head.len(), long.len()));
        let (_, revised) = complete("revised", &format!("{long}!"));
        assert_ne!(revised, key, "a change past the cut is a new plan");
    }

    /// T-843: the runtime's audit releases a closed turn that stale
    /// bookkeeping holds, publishes the turn's end, and counts the release
    /// with its reasons for the daemon's journal.
    #[test]
    fn a_closed_turn_held_by_a_stale_item_is_released_by_the_idle_audit_and_counted() {
        let mut observer = selected();
        event(&mut observer, "main", "turn/started", json!({"turn":{"id":"turn"}}));
        event(
            &mut observer,
            "main",
            "item/started",
            json!({"turnId":"turn","item":{"id":"exec-1","type":"commandExecution","status":"inProgress"}}),
        );
        event(
            &mut observer,
            "main",
            "turn/completed",
            json!({"turn":{"id":"turn","status":"completed","items":[]}}),
        );
        assert!(observer.snapshot.observation_hold);
        assert_eq!(observer.snapshot.state, SessionState::Running);
        let hold = observer.current_hold().expect("a held seat says why");
        assert_eq!(hold.items, vec!["commandExecution".to_string()]);
        assert!(hold.turn_closed && hold.since_ms > 0 && hold.closed_since_ms >= hold.since_ms);
        assert_eq!(observer.snapshot.releases, 0);
        assert!(observer.apply_audit(&config(), idle_audit(&observer, &["main"])));
        assert!(!observer.snapshot.observation_hold);
        assert_eq!(
            observer.snapshot.state,
            SessionState::Idle { stop_reason: mesimon_core::board::StopReason::EndTurn }
        );
        assert_eq!(observer.snapshot.releases, 1);
        assert_eq!(observer.snapshot.last_release.as_deref(), Some("items commandExecution"));
        assert!(observer.current_hold().is_none());
        assert_eq!((observer.hold_since_ms, observer.closed_since_ms), (0, 0));
        observer.advance_evidence();
        assert!(observer.published_completions.contains(&("main".into(), "turn".into())));
    }

    /// A Codex 0.163 child (`subAgentActivity`, T-848) outliving the turn
    /// holds the seat, says so, and only an audit that read it idle frees it.
    #[test]
    fn a_sub_agent_outliving_its_parents_turn_holds_until_the_audit_reads_it_idle() {
        let mut observer = selected();
        event(&mut observer, "main", "turn/started", json!({"turn":{"id":"turn"}}));
        event(
            &mut observer,
            "main",
            "item/completed",
            json!({"turnId":"turn","item":{"id":"call_1","type":"subAgentActivity",
                "kind":"started","agentThreadId":"child","agentPath":"/root/child"}}),
        );
        event(&mut observer, "child", "turn/started", json!({"turn":{"id":"child-turn"}}));
        event(
            &mut observer,
            "main",
            "turn/completed",
            json!({"turn":{"id":"turn","status":"completed","items":[]}}),
        );
        assert!(observer.snapshot.observation_hold);
        assert_eq!(observer.snapshot.state, SessionState::Running);
        let hold = observer.current_hold().expect("a held seat says why");
        assert_eq!((hold.children, hold.turn_closed), (1, true));
        assert!(observer.ledger.as_ref().is_some_and(Ledger::needs_work_audit));
        assert!(
            !observer.apply_audit(&config(), idle_audit(&observer, &["main"])),
            "an audit that never read the child cannot release it"
        );
        assert!(observer.snapshot.observation_hold);
        assert!(observer.apply_audit(&config(), idle_audit(&observer, &["main", "child"])));
        assert!(!observer.snapshot.observation_hold);
        assert_eq!(
            observer.snapshot.state,
            SessionState::Idle { stop_reason: mesimon_core::board::StopReason::EndTurn }
        );
    }

    // T-1571: Codex 0.171's workspace side chats share the pane and the
    // checkout, never the seat.

    fn end_turn() -> SessionState {
        SessionState::Idle { stop_reason: mesimon_core::board::StopReason::EndTurn }
    }

    fn answer(observer: &mut Observation, id: u64, thread: Value) -> Result<()> {
        observer.incoming(&config(), json!({"id":id,"result":{"thread":thread}}))
    }

    fn side_result(id: &str) -> Value {
        json!({"id":id,"status":{"type":"idle"},"turns":[],"ephemeral":false,
            "attachedToThreadId":"main","threadSource":"tui_side_chat"})
    }

    /// The seat on `main`, its turn finished and published; side chat `b`
    /// opened beside it.
    fn finished_with_side() -> Observation {
        let mut observer = selected();
        event(&mut observer, "main", "turn/started", json!({"turn":{"id":"turn"}}));
        event(
            &mut observer,
            "main",
            "turn/completed",
            json!({"turn":{"id":"turn","status":"completed","items":[]}}),
        );
        observer.apply_transport_hold();
        observer.advance_evidence();
        assert!(observer.completion_published());
        observer
            .outgoing(&json!({"id":7,"method":"thread/fork",
                "params":{"threadId":"main","attachToSource":true}}))
            .unwrap();
        answer(&mut observer, 7, side_result("b")).unwrap();
        assert!(observer.side_threads.contains("b"));
        observer
    }

    #[test]
    fn selection_phase_follows_its_own_request_in_either_order() {
        for side_first in [true, false] {
            let mut observer = selected();
            observer
                .outgoing(&json!({"id":2,"method":"thread/resume","params":{"threadId":"a"}}))
                .unwrap();
            observer
                .outgoing(&json!({"id":3,"method":"thread/fork",
                    "params":{"threadId":"main","attachToSource":true}}))
                .unwrap();
            assert_eq!(observer.snapshot.launch_phase, LaunchPhase::SelectionPending);
            let foreground = json!({"id":"a","status":{"type":"idle"},"turns":[]});
            if side_first {
                answer(&mut observer, 3, side_result("b")).unwrap();
                assert_eq!(
                    observer.snapshot.launch_phase,
                    LaunchPhase::SelectionPending,
                    "resume `a` is still unanswered"
                );
                assert_eq!(observer.snapshot.thread_id.as_deref(), Some("main"));
                answer(&mut observer, 2, foreground).unwrap();
            } else {
                answer(&mut observer, 2, foreground).unwrap();
                assert_eq!(observer.snapshot.launch_phase, LaunchPhase::Selected);
                answer(&mut observer, 3, side_result("b")).unwrap();
            }
            assert_eq!(observer.snapshot.launch_phase, LaunchPhase::Selected, "{side_first}");
            assert_eq!(observer.snapshot.thread_id.as_deref(), Some("a"), "{side_first}");
            assert!(observer.side_threads.contains("b"));
            assert!(!observer.owned_threads.contains("b"));
            assert!(observer.retired.contains_key("main"));
        }
    }

    #[test]
    fn a_resume_must_return_the_conversation_asked_for_whatever_it_is() {
        let mut observer = selected();
        observer
            .outgoing(&json!({"id":2,"method":"thread/resume","params":{"threadId":"a"}}))
            .unwrap();
        let other = json!({"id":"b","status":{"type":"idle"},"attachedToThreadId":"main"});
        assert!(answer(&mut observer, 2, other).is_err(), "an unknown resume");
        let mut observer = finished_with_side();
        observer
            .outgoing(&json!({"id":8,"method":"thread/resume","params":{"threadId":"b"}}))
            .unwrap();
        assert!(answer(&mut observer, 8, side_result("c")).is_err(), "a known side chat's");
    }

    #[test]
    fn a_side_error_keeps_selected_and_a_lost_foreground_stays_pending() {
        let mut observer = finished_with_side();
        observer
            .outgoing(&json!({"id":8,"method":"thread/resume","params":{"threadId":"b"}}))
            .unwrap();
        assert_eq!(observer.snapshot.launch_phase, LaunchPhase::Selected, "a side reopen");
        observer
            .incoming(&config(), json!({"id":8,"error":{"code":-32600,"message":"gone"}}))
            .unwrap();
        assert_eq!(observer.snapshot.launch_phase, LaunchPhase::Selected);
        observer
            .outgoing(&json!({"id":9,"method":"thread/resume","params":{"threadId":"q"}}))
            .unwrap();
        assert_eq!(observer.snapshot.launch_phase, LaunchPhase::SelectionPending, "lost");
        observer
            .incoming(&config(), json!({"id":9,"error":{"code":-32600,"message":"no"}}))
            .unwrap();
        assert_eq!(observer.snapshot.launch_phase, LaunchPhase::Selected, "refused, seat kept");

        let mut fresh = Observation::new(&config());
        fresh
            .outgoing(&json!({"id":1,"method":"thread/start","params":{"ephemeral":true}}))
            .unwrap();
        assert_eq!(fresh.snapshot.launch_phase, LaunchPhase::BeforeSelection, "system work");
        assert!(fresh.pending.is_empty());
        fresh.outgoing(&json!({"id":2,"method":"thread/start","params":{}})).unwrap();
        fresh.incoming(&config(), json!({"id":2,"error":{"message":"refused"}})).unwrap();
        assert_eq!(
            fresh.snapshot.launch_phase,
            LaunchPhase::SelectionPending,
            "before any selection a refusal proves nothing"
        );
    }

    #[test]
    fn a_side_reply_neither_satisfies_nor_defeats_config_resume() {
        let config = RuntimeConfig { resume: Some("main".into()), ..config() };
        let mut observer = Observation::new(&config);
        observer
            .outgoing(&json!({"id":1,"method":"thread/resume","params":{"threadId":"main"}}))
            .unwrap();
        observer
            .outgoing(&json!({"id":2,"method":"thread/fork",
                "params":{"threadId":"main","attachToSource":true}}))
            .unwrap();
        observer.incoming(&config, json!({"id":2,"result":{"thread":side_result("b")}})).unwrap();
        assert_eq!(observer.snapshot.thread_id, None);
        assert_eq!(observer.snapshot.launch_phase, LaunchPhase::SelectionPending);
        observer
            .incoming(
                &config,
                json!({"id":1,"result":{"thread":{"id":"main","status":{"type":"idle"},"turns":[]}}}),
            )
            .unwrap();
        assert_eq!(observer.snapshot.thread_id.as_deref(), Some("main"));
        assert_eq!(observer.snapshot.launch_phase, LaunchPhase::Selected);
        assert_eq!(observer.snapshot.resumed_side_parent, None);
    }

    #[test]
    fn an_old_side_resume_target_is_resumed_exactly_and_named() {
        let config = RuntimeConfig { resume: Some("b".into()), ..config() };
        let mut observer = Observation::new(&config);
        observer
            .outgoing(&json!({"id":1,"method":"thread/resume","params":{"threadId":"b"}}))
            .unwrap();
        observer.incoming(&config, json!({"id":1,"result":{"thread":side_result("b")}})).unwrap();
        assert_eq!(observer.snapshot.thread_id.as_deref(), Some("b"), "ExactOnly");
        assert_eq!(observer.snapshot.resumed_side_parent.as_deref(), Some("main"));
        assert_eq!(observer.snapshot.launch_phase, LaunchPhase::Selected);
    }

    /// A saved side chat reopened by `thread/resume` looks like a person's
    /// `/resume` until it answers: the finished seat is held, never shown
    /// `Running`, and its published completion stands.
    #[test]
    fn an_unknown_reopen_holds_a_finished_seat_without_running_it() {
        let mut observer = selected();
        event(&mut observer, "main", "turn/started", json!({"turn":{"id":"turn"}}));
        event(
            &mut observer,
            "main",
            "turn/completed",
            json!({"turn":{"id":"turn","status":"completed","items":[]}}),
        );
        observer.apply_transport_hold();
        observer.advance_evidence();
        observer
            .outgoing(&json!({"id":2,"method":"thread/resume","params":{"threadId":"saved"}}))
            .unwrap();
        observer.apply_transport_hold();
        observer.advance_evidence();
        assert_eq!(observer.snapshot.state, end_turn(), "REVIEW stays where it is");
        assert!(!observer.snapshot.observation_hold);
        assert!(observer.snapshot.side_work_hold, "the checkout is held meanwhile");
        assert_eq!(observer.snapshot.launch_phase, LaunchPhase::SelectionPending);
        answer(&mut observer, 2, side_result("saved")).unwrap();
        observer.apply_transport_hold();
        assert_eq!(observer.snapshot.thread_id.as_deref(), Some("main"));
        assert_eq!(observer.snapshot.launch_phase, LaunchPhase::Selected);
        assert_eq!(observer.snapshot.state, end_turn());
        assert!(observer.snapshot.side_work_hold, "until an audit proves it quiet");
        assert!(observer.apply_audit(&config(), idle_audit(&observer, &["main"])));
        assert!(!observer.snapshot.side_work_hold);
        assert_eq!(observer.snapshot.state, end_turn());
        assert!(observer.revoked_completions.is_empty());
    }

    #[test]
    fn side_work_holds_without_touching_a_published_seat() {
        let mut observer = finished_with_side();
        // The attached fork itself is side work: it held until answered.
        observer.apply_transport_hold();
        assert!(observer.snapshot.side_work_hold);
        assert!(observer.apply_audit(&config(), idle_audit(&observer, &["main", "b"])));
        assert!(!observer.snapshot.side_work_hold);
        event(&mut observer, "b", "turn/started", json!({"turn":{"id":"side-turn"}}));
        event(
            &mut observer,
            "b",
            "item/started",
            json!({"turnId":"side-turn",
                "item":{"id":"side-tool","type":"commandExecution","status":"inProgress"}}),
        );
        observer.apply_transport_hold();
        assert!(observer.snapshot.side_work_hold);
        assert!(!observer.snapshot.observation_hold);
        assert_eq!(observer.snapshot.state, end_turn());
        assert!(!observer.apply_audit(&config(), idle_audit(&observer, &["main", "b"])), "tool");
        event(
            &mut observer,
            "b",
            "item/completed",
            json!({"turnId":"side-turn",
                "item":{"id":"side-tool","type":"commandExecution","status":"completed"}}),
        );
        event(
            &mut observer,
            "b",
            "turn/completed",
            json!({"turn":{"id":"side-turn","status":"completed","items":[]}}),
        );
        let stale = idle_audit(&observer, &["main", "b"]);
        event(&mut observer, "b", "thread/status/changed", json!({"status":{"type":"idle"}}));
        assert!(!observer.apply_audit(&config(), stale), "a stale audit releases nothing");
        assert!(!observer.apply_audit(&config(), idle_audit(&observer, &["b"])), "no seat read");
        assert!(observer.snapshot.side_work_hold);
        assert!(observer.apply_audit(&config(), idle_audit(&observer, &["main", "b"])));
        assert!(!observer.snapshot.side_work_hold);
        assert_eq!(observer.snapshot.state, end_turn());
        assert_eq!(observer.snapshot.thread_id.as_deref(), Some("main"));
        assert!(observer.revoked_completions.is_empty(), "no completion was revoked");
    }

    #[test]
    fn a_seat_completion_under_side_work_waits_and_publishes_once() {
        let mut observer = finished_with_side();
        assert!(observer.apply_audit(&config(), idle_audit(&observer, &["main", "b"])));
        event(&mut observer, "main", "turn/started", json!({"turn":{"id":"next"}}));
        event(&mut observer, "b", "turn/started", json!({"turn":{"id":"side-turn"}}));
        event(
            &mut observer,
            "main",
            "turn/completed",
            json!({"turn":{"id":"next","status":"completed","items":[]}}),
        );
        observer.apply_transport_hold();
        observer.advance_evidence();
        assert_eq!(observer.snapshot.state, SessionState::Running, "deferred under side work");
        assert!(!observer.published_completions.contains(&("main".into(), "next".into())));
        event(
            &mut observer,
            "b",
            "turn/completed",
            json!({"turn":{"id":"side-turn","status":"completed","items":[]}}),
        );
        assert!(observer.apply_audit(&config(), idle_audit(&observer, &["main", "b"])));
        observer.apply_transport_hold();
        observer.advance_evidence();
        assert_eq!(observer.snapshot.state, end_turn());
        assert!(observer.published_completions.contains(&("main".into(), "next".into())));
        assert!(!observer.snapshot.side_work_hold);
    }

    #[test]
    fn side_frames_never_reach_the_seat() {
        let mut observer = Observation::new(&config());
        observer.outgoing(&json!({"id":1,"method":"thread/start","params":{}})).unwrap();
        answer(
            &mut observer,
            1,
            json!({"id":"main","status":{"type":"idle"},"turns":[],
                "path":"/sessions/main.jsonl","name":"Main title"}),
        )
        .unwrap();
        observer
            .outgoing(&json!({"id":2,"method":"thread/fork",
                "params":{"threadId":"main","attachToSource":true}}))
            .unwrap();
        answer(
            &mut observer,
            2,
            json!({"id":"b","status":{"type":"idle"},"turns":[],"attachedToThreadId":"main",
                "threadSource":"tui_side_chat","path":"/sessions/side.jsonl","name":"Side"}),
        )
        .unwrap();
        event(&mut observer, "b", "turn/started", json!({"turn":{"id":"side-turn"}}));
        event(&mut observer, "b", "thread/name/updated", json!({"threadName":"Side title"}));
        event(&mut observer, "b", "turn/plan/updated", json!({"turnId":"side-turn","plan":[]}));
        let side_compaction =
            json!({"turnId":"side-turn","item":{"id":"side-compact","type":"contextCompaction"}});
        event(&mut observer, "b", "item/started", side_compaction.clone());
        assert!(!observer.snapshot.compacting, "a side start cannot light the seat");
        event(
            &mut observer,
            "b",
            "item/completed",
            json!({"turnId":"side-turn",
                "item":{"id":"side-reply","type":"agentMessage","text":"side words"}}),
        );
        event(&mut observer, "b", "item/completed", side_compaction.clone());
        assert_eq!(observer.snapshot.thread_id.as_deref(), Some("main"));
        assert_eq!(observer.snapshot.title.as_deref(), Some("Main title"));
        assert_eq!(observer.snapshot.history_path.as_deref(), Some("/sessions/main.jsonl"));
        assert_eq!(observer.snapshot.plan, None);
        assert_eq!(observer.preview.text, None);
        assert_eq!(observer.snapshot.compactions, 0, "a side compaction is not the seat's");
        assert_eq!(observer.snapshot.turn_id, None);
        let main_compaction =
            json!({"turnId":"main-turn","item":{"id":"main-compact","type":"contextCompaction"}});
        event(&mut observer, "main", "item/started", main_compaction.clone());
        event(&mut observer, "b", "item/completed", side_compaction);
        assert!(observer.snapshot.compacting, "a side close cannot clear the seat");
        assert_eq!(observer.snapshot.compactions, 1);
        assert_eq!(observer.snapshot.last_compaction, None, "side completion and foreground start");
        event(&mut observer, "main", "item/completed", main_compaction);
        assert!(!observer.snapshot.compacting);
        assert_eq!(observer.snapshot.compactions, 2);
        assert_eq!(observer.snapshot.last_compaction.as_deref(), Some("main-compact"));
    }

    #[test]
    fn side_chats_are_bounded_and_a_known_one_is_read_again() {
        let mut observer = selected();
        for n in 0..MAX_SIDE_THREADS {
            observer.remember_side(&format!("side-{n}")).unwrap();
        }
        observer.remember_side("side-0").unwrap();
        assert!(observer.remember_side("one-too-many").is_err());
        assert_eq!(observer.side_threads.len(), MAX_SIDE_THREADS);
    }

    #[test]
    fn an_ordinary_native_fork_still_moves_the_seat() {
        let mut observer = selected();
        event(
            &mut observer,
            "main",
            "item/started",
            json!({"turnId":"task","item":{"id":"compact","type":"contextCompaction"}}),
        );
        assert!(observer.snapshot.compacting);
        observer
            .outgoing(&json!({"id":2,"method":"thread/fork","params":{"threadId":"main"}}))
            .unwrap();
        assert!(observer.native_requests.values().any(|req| req.role == Role::Foreground));
        answer(
            &mut observer,
            2,
            json!({"id":"fork","status":{"type":"idle"},"turns":[],"forkedFromId":"main",
                "threadSource":"user"}),
        )
        .unwrap();
        assert_eq!(observer.snapshot.thread_id.as_deref(), Some("fork"));
        assert!(!observer.snapshot.compacting, "the old ledger still owns its pending item");
        assert!(observer.retired.contains_key("main"));
        assert!(observer.side_threads.is_empty());
    }

    /// A side turn the server closed over a command whose completion never
    /// reached this connection (T-1493's replay of the seat's stale-item
    /// case on a side chat): a complete fresh audit releases it as it
    /// releases the seat's; an approval still open on a person does not.
    #[test]
    fn a_closed_side_turn_over_a_stale_item_is_released_but_an_open_ask_is_not() {
        for ask in [false, true] {
            let mut observer = finished_with_side();
            event(&mut observer, "b", "turn/started", json!({"turn":{"id":"side-turn"}}));
            event(
                &mut observer,
                "b",
                "item/started",
                json!({"turnId":"side-turn",
                    "item":{"id":"exec-1","type":"commandExecution","status":"inProgress"}}),
            );
            if ask {
                observer
                    .incoming(
                        &config(),
                        json!({"id":"side-ask","method":"item/commandExecution/requestApproval",
                            "params":{"threadId":"b","turnId":"side-turn","itemId":"exec-1",
                                "command":"rm -rf build"}}),
                    )
                    .unwrap();
            }
            event(
                &mut observer,
                "b",
                "turn/completed",
                json!({"turn":{"id":"side-turn","status":"completed","items":[]}}),
            );
            observer.apply_transport_hold();
            assert!(observer.snapshot.side_work_hold);
            let released = observer.apply_audit(&config(), idle_audit(&observer, &["main", "b"]));
            observer.apply_transport_hold();
            assert_eq!(released, !ask, "ask {ask}");
            assert_eq!(observer.snapshot.side_work_hold, ask, "ask {ask}");
            assert_eq!(observer.snapshot.state, end_turn());
        }
    }

    #[test]
    fn a_later_foreground_switch_forgets_the_resumed_side_parent() {
        let config = RuntimeConfig { resume: Some("b".into()), ..config() };
        let mut observer = Observation::new(&config);
        observer
            .outgoing(&json!({"id":1,"method":"thread/resume","params":{"threadId":"b"}}))
            .unwrap();
        observer.incoming(&config, json!({"id":1,"result":{"thread":side_result("b")}})).unwrap();
        assert_eq!(observer.snapshot.resumed_side_parent.as_deref(), Some("main"));
        observer
            .outgoing(&json!({"id":2,"method":"thread/resume","params":{"threadId":"main"}}))
            .unwrap();
        observer
            .incoming(
                &config,
                json!({"id":2,"result":{"thread":{"id":"main","status":{"type":"idle"},"turns":[]}}}),
            )
            .unwrap();
        assert_eq!(observer.snapshot.thread_id.as_deref(), Some("main"));
        assert_eq!(observer.snapshot.resumed_side_parent, None, "re-pointed: nothing to tell");
    }

    /// A plain fork taken from a side chat is decided by its result: a
    /// standalone conversation is no side chat; an attached one still is.
    #[test]
    fn a_plain_fork_of_a_side_chat_is_decided_by_its_result() {
        for attached in [false, true] {
            let mut observer = finished_with_side();
            observer
                .outgoing(&json!({"id":9,"method":"thread/fork","params":{"threadId":"b"}}))
                .unwrap();
            assert!(observer.native_requests.values().any(|req| req.role == Role::Unresolved));
            let result = if attached {
                side_result("c")
            } else {
                json!({"id":"c","status":{"type":"idle"},"turns":[],"forkedFromId":"b",
                    "threadSource":"user"})
            };
            answer(&mut observer, 9, result).unwrap();
            assert_eq!(observer.side_threads.contains("c"), attached, "attached {attached}");
            let seat = if attached { "main" } else { "c" };
            assert_eq!(observer.snapshot.thread_id.as_deref(), Some(seat), "attached {attached}");
        }
    }
}
