//! Daemon-owned, AC-power-gated keep-awake for interactive Remote Control (T-1527).
//!
//! Each paired board's daemon drives a dedicated off-writer worker thread —
//! never forking, probing PATH/IOKit, or waiting on child processes on the
//! writer tick (T-857). The worker holds a platform sleep assertion when:
//! 1. The global machine preference `keep_awake_remote` is enabled in
//!    `~/.local/state/mesimon/prefs.json`.
//! 2. Remote Control is enabled on this board with at least one paired device.
//! 3. Interactive Remote Control has been used within `IDLE_GRACE` (15 minutes),
//!    with that countdown paused/extended while any agent on this board works
//!    (including live `!` foreground commands) so the owner always gets a full
//!    15 minutes after work finishes.
//! 4. The host is on AC power (or has no internal battery).

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use mesimon_core::mesophon::{RemoteAwake, Request};
use mesimon_core::prefs::PrefKey;

use crate::caffeine::{Caffeine, Hold, PowerSource};

/// How long after the last interactive Remote Control action (and after any
/// active agent work finishes) the daemon keeps holding the machine awake.
pub const IDLE_GRACE: Duration = Duration::from_secs(15 * 60);

const WORKER_BEAT_IDLE: Duration = Duration::from_secs(1);
const WORKER_BEAT_ACTIVE: Duration = Duration::from_millis(250);
const POWER_POLL_EVERY: Duration = Duration::from_secs(5);

/// Whether a Remote Control request reflects interactive human use rather than
/// passive background polling or automatic tab prefetches.
///
/// `prev_foreground` distinguishes a brand-new peer before its first
/// `Foreground` frame (`None`), a peer already on the board list (`Some(None)`),
/// and a peer viewing ticket `T` (and optional session `S`, `Some(Some((T, S)))`).
///
/// Exhaustive match over [`Request`] so new ops must explicitly choose.
pub fn is_interactive_request(
    req: &Request,
    prev_foreground: Option<Option<(&str, Option<&str>)>>,
) -> bool {
    match req {
        // Automatic / background polling traffic and prefetches from an open tab
        // (`Store.tick` + `NoteBook` automatically prefetch `Note` bodies).
        Request::PushConfigure { .. }
        | Request::PushDisable { .. }
        | Request::PushStatus
        | Request::PushTest { .. }
        | Request::BoardSnapshot { .. }
        | Request::ReviewHand { .. }
        | Request::HandDetail { .. }
        | Request::TicketDetail { .. }
        // A proposal's sheet loads by itself as its hand is drawn (T-1573 S4).
        | Request::Proposal { .. }
        | Request::Status { .. }
        | Request::Preview { .. }
        | Request::Notes { .. }
        | Request::Note { .. } => false,
        // Tail polls (`before: None`) are automatic; scrolling into older
        // conversation history (`before: Some(_)`) is deliberate interaction.
        Request::Transcript { before, .. } => before.is_some(),
        // Initial `None -> Some(_)` on connect/reconnect is passive. Once the
        // peer's prior foreground is known, tapping a ticket from the board
        // list (`Some(None) -> Some(Some(T))`), switching between tickets
        // (`Some(Some((T1, _))) -> Some((T2, _))`), or switching between two
        // known agent sessions on the same ticket (`(T, Some(S1)) -> (T, Some(S2))`)
        // is interactive; repeats, initial session hydration (`None -> Some(S)`),
        // and clearing to `None` are passive.
        Request::Foreground { ticket, session, .. } => match (prev_foreground, ticket.as_deref()) {
            (Some(Some((prev_t, prev_s))), Some(next_t)) => {
                prev_t != next_t
                    || (prev_s.is_some()
                        && session.as_deref().is_some()
                        && prev_s != session.as_deref())
            }
            (Some(None), Some(_)) => true,
            _ => false,
        },
        // All mutating and control actions, and a hand's Details, opened
        // by a tap (T-1884).
        Request::HandText { .. }
        | Request::ProposalDiff { .. }
        | Request::ProposalSkips { .. }
        | Request::ApplyProposal { .. }
        | Request::RejectProposal { .. }
        | Request::UndoProposal { .. }
        | Request::DismissProposal { .. }
        | Request::ReplyHand { .. }
        | Request::AnswerHand { .. }
        | Request::AnswerDecision { .. }
        | Request::LowerHandById { .. }
        | Request::Dialog { .. }
        | Request::Permission { .. }
        | Request::Prompt { .. }
        | Request::SendNow { .. }
        | Request::TakeBack { .. }
        | Request::Create { .. }
        | Request::Start { .. }
        | Request::Rename { .. }
        | Request::Move { .. }
        | Request::Tag { .. }
        | Request::Workspace { .. }
        | Request::Archive { .. }
        | Request::Park { .. }
        | Request::Crown { .. }
        | Request::Restart { .. }
        | Request::WriteNote { .. }
        | Request::Upload { .. }
        | Request::DiscardUploads { .. }
        | Request::TellAgent { .. }
        | Request::Keys { .. }
        | Request::Resume { .. } => true,
    }
}

/// Deterministic clock-driven policy for whether interactive Remote Control
/// currently wants the machine held awake.
#[derive(Debug, Default)]
pub struct Policy {
    engaged_until: Option<Instant>,
}

impl Policy {
    pub fn new() -> Self {
        Self { engaged_until: None }
    }

    /// Record an interactive Remote Control action on this board.
    pub fn on_interactive(&mut self, now: Instant, paired: bool) {
        if paired {
            self.engaged_until = Some(now + IDLE_GRACE);
        }
    }

    /// Advance the policy on each tick and return whether interactive Remote
    /// Control is currently engaged.
    ///
    /// While already engaged, active agent work extends the 15-minute idle
    /// grace so a long agent turn does not burn out the window before finishing.
    /// Local-only turns with no prior interactive remote use never engage.
    pub fn tick(&mut self, now: Instant, paired: bool, agents_working: bool) -> bool {
        if !paired {
            self.engaged_until = None;
            return false;
        }
        let Some(until) = self.engaged_until else {
            return false;
        };
        if agents_working {
            self.engaged_until = Some(now + IDLE_GRACE);
            return true;
        }
        if now < until {
            true
        } else {
            self.engaged_until = None;
            false
        }
    }

    pub fn clear(&mut self) {
        self.engaged_until = None;
    }

    pub fn is_engaged(&self, now: Instant) -> bool {
        self.engaged_until.is_some_and(|until| now < until)
    }
}

/// Pure projection from worker facts to the TUI-visible `RemoteAwake` state.
pub fn classify_state(
    pref_on: bool,
    possible: bool,
    paired: bool,
    engaged: bool,
    power: PowerSource,
    holding: bool,
) -> RemoteAwake {
    if !pref_on {
        RemoteAwake::Off
    } else if !possible {
        RemoteAwake::Unavailable
    } else if !paired || !engaged {
        RemoteAwake::Idle
    } else {
        match power {
            PowerSource::Battery => RemoteAwake::Battery,
            PowerSource::Unknown => RemoteAwake::PowerUnknown,
            PowerSource::Ac | PowerSource::Desktop => {
                if holding {
                    RemoteAwake::Holding
                } else {
                    RemoteAwake::Unavailable
                }
            }
        }
    }
}

/// Read the global `keep_awake_remote` boolean from `prefs.json`.
/// Missing, unreadable, or non-boolean values read as `false` (off by default).
pub fn read_global_pref(path: &Path) -> bool {
    crate::server::pref_flag(path, PrefKey::KeepAwakeRemote.name()).unwrap_or(false)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    modified: Option<SystemTime>,
    len: u64,
}

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let md = std::fs::metadata(path).ok()?;
    Some(FileStamp { modified: md.modified().ok(), len: md.len() })
}

enum WorkerCmd {
    Update { paired: bool, engaged: bool },
    Shutdown,
}

/// Daemon handle for the Remote Control keep-awake worker thread.
///
/// All backend discovery (`caffeine::find()`), power probing, subprocess
/// spawning, and child reaping happen strictly on the worker thread; `update`
/// and `stop_async` are non-blocking channel sends with zero shared locks.
pub struct Handle {
    tx: Option<Sender<WorkerCmd>>,
    thread: Option<JoinHandle<()>>,
    /// The `(paired, engaged)` last sent, none before the first.
    last_sent: Option<(bool, bool)>,
}

impl Handle {
    pub fn start(
        board_name: &str,
        prefs_path: Option<PathBuf>,
        on_state: impl Fn(RemoteAwake) + Send + 'static,
    ) -> Self {
        Self::start_with(
            crate::caffeine::find,
            crate::caffeine::remote_why(board_name),
            prefs_path,
            POWER_POLL_EVERY,
            WORKER_BEAT_ACTIVE,
            WORKER_BEAT_IDLE,
            crate::caffeine::power_source,
            on_state,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start_with(
        find_hold: impl FnOnce() -> Hold + Send + 'static,
        why: String,
        prefs_path: Option<PathBuf>,
        power_poll_every: Duration,
        beat_active: Duration,
        beat_idle: Duration,
        power_probe: impl Fn() -> PowerSource + Send + 'static,
        on_state: impl Fn(RemoteAwake) + Send + 'static,
    ) -> Self {
        let (tx, rx) = channel();
        let thread = std::thread::Builder::new()
            .name("mesimon-remote-awake".into())
            .spawn(move || {
                let mut worker = Worker {
                    keeper: Caffeine::new_with_why(find_hold(), why),
                    prefs_path,
                    power_poll_every,
                    beat_active,
                    beat_idle,
                    power_probe,
                    on_state,
                    paired: false,
                    engaged: false,
                    pref_stamp: None,
                    pref_checked: false,
                    pref_on: false,
                    last_power: PowerSource::Unknown,
                    last_power_at: None,
                    last_reported: None,
                };
                worker.run(&rx);
            })
            .ok();
        let tx = thread.as_ref().map(|_| tx);
        Self { tx, thread, last_sent: None }
    }

    /// Non-blocking state update for the worker thread.
    pub fn update(&mut self, paired: bool, engaged: bool) {
        if self.last_sent == Some((paired, engaged)) {
            return;
        }
        self.last_sent = Some((paired, engaged));
        if let Some(tx) = &self.tx {
            let _ = tx.send(WorkerCmd::Update { paired, engaged });
        }
    }

    /// Ask the worker to release its hold and exit without blocking the writer
    /// thread (used when Remote Control is disabled live).
    pub fn stop_async(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(WorkerCmd::Shutdown);
        }
        // Detach: the worker exits immediately on `Shutdown` and releases its
        // `Caffeine` hold on drop without stalling the daemon main loop.
        self.thread.take();
    }

    /// Stop the worker thread and wait for it to release any active hold
    /// synchronously (used during daemon shutdown and handle drop).
    pub fn shutdown(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(WorkerCmd::Shutdown);
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct Worker<P, F> {
    keeper: Caffeine,
    prefs_path: Option<PathBuf>,
    power_poll_every: Duration,
    beat_active: Duration,
    beat_idle: Duration,
    power_probe: P,
    on_state: F,
    paired: bool,
    engaged: bool,
    pref_stamp: Option<FileStamp>,
    pref_checked: bool,
    pref_on: bool,
    last_power: PowerSource,
    last_power_at: Option<Instant>,
    last_reported: Option<RemoteAwake>,
}

enum PassOutcome {
    Active,
    Idle,
    Stop,
}

impl<P, F> Worker<P, F>
where
    P: Fn() -> PowerSource,
    F: Fn(RemoteAwake),
{
    /// Runs until a `Shutdown`, a dropped handle or a pass that stops, then
    /// releases the hold.
    fn run(&mut self, rx: &Receiver<WorkerCmd>) {
        while self.drain(rx) {
            let beat = match self.pass(rx) {
                PassOutcome::Active => self.beat_active,
                PassOutcome::Idle => self.beat_idle,
                PassOutcome::Stop => break,
            };
            let go = match rx.recv_timeout(beat) {
                Ok(cmd) => self.apply_cmd(cmd),
                Err(RecvTimeoutError::Timeout) => true,
                Err(RecvTimeoutError::Disconnected) => false,
            };
            if !go {
                break;
            }
        }
        self.keeper.drive(false);
    }

    fn drain(&mut self, rx: &Receiver<WorkerCmd>) -> bool {
        loop {
            match rx.try_recv() {
                Ok(cmd) => {
                    if !self.apply_cmd(cmd) {
                        return false;
                    }
                }
                Err(TryRecvError::Empty) => return true,
                Err(TryRecvError::Disconnected) => return false,
            }
        }
    }

    fn apply_cmd(&mut self, cmd: WorkerCmd) -> bool {
        match cmd {
            WorkerCmd::Update { paired, engaged } => {
                self.paired = paired;
                self.engaged = engaged;
                true
            }
            WorkerCmd::Shutdown => false,
        }
    }

    fn refresh_pref(&mut self) {
        let Some(path) = self.prefs_path.as_deref() else {
            self.pref_on = false;
            return;
        };
        let stamp = file_stamp(path);
        if !self.pref_checked || stamp != self.pref_stamp {
            self.pref_checked = true;
            self.pref_stamp = stamp;
            self.pref_on = stamp.is_some() && read_global_pref(path);
        }
    }

    fn pass(&mut self, rx: &Receiver<WorkerCmd>) -> PassOutcome {
        self.refresh_pref();
        let needs_power_check = self.pref_on && self.paired && self.engaged;
        if needs_power_check {
            let stale = self.last_power_at.is_none_or(|t| t.elapsed() >= self.power_poll_every);
            if stale {
                self.last_power = (self.power_probe)();
                self.last_power_at = Some(Instant::now());
            }
        } else {
            // Re-probe fresh the next time engagement starts.
            self.last_power_at = None;
        }
        // Check for a pending Shutdown or disengage that arrived during the
        // power probe before acquiring any hold.
        if !self.drain(rx) {
            return PassOutcome::Stop;
        }
        let active = self.pref_on && self.paired && self.engaged;
        let want = active && self.last_power.allows_ac_hold();
        self.keeper.drive(want);
        let state = classify_state(
            self.pref_on,
            self.keeper.possible(),
            self.paired,
            self.engaged,
            self.last_power,
            self.keeper.holding(),
        );
        if self.last_reported != Some(state) {
            self.last_reported = Some(state);
            (self.on_state)(state);
        }
        if active {
            PassOutcome::Active
        } else {
            PassOutcome::Idle
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU8, Ordering};
    use std::sync::Arc;

    #[test]
    fn interactive_request_classifier_filters_background_polls_notes_and_reconnect_foreground() {
        assert!(!is_interactive_request(&Request::Snapshot, None));
        assert!(!is_interactive_request(
            &Request::Status { command: Some(1), operation: None },
            None
        ));
        assert!(!is_interactive_request(
            &Request::Preview { ticket: "t".into(), session: "s".into() },
            None
        ));
        assert!(!is_interactive_request(&Request::Notes { ticket: "t".into() }, None));
        let sheet = Request::Proposal { ticket: "t".into(), hand: "h".into() };
        assert!(!is_interactive_request(&sheet, None));
        // Note body reads are auto-prefetched by NoteBook and must not renew.
        assert!(!is_interactive_request(
            &Request::Note { ticket: "t".into(), note: "n".into() },
            None
        ));
        assert!(!is_interactive_request(
            &Request::Transcript {
                ticket: "t".into(),
                session: "s".into(),
                before: None,
                after: Some(10),
                conversation: None,
                limit: None,
            },
            None
        ));
        assert!(is_interactive_request(
            &Request::Transcript {
                ticket: "t".into(),
                session: "s".into(),
                before: Some(100),
                after: None,
                conversation: None,
                limit: None,
            },
            None
        ));
        // Foreground: initial connect/reconnect (`None -> Some(_)`), same
        // value repeated, and clearing to `None` are passive; tapping a ticket
        // from the board list (`Some(None) -> Some(Some(t1))`) or switching
        // tickets (`Some(Some(t1)) -> Some(Some(t2))`) is interactive.
        assert!(!is_interactive_request(
            &Request::Foreground { visible: None, ticket: None, session: None },
            None
        ));
        assert!(!is_interactive_request(
            &Request::Foreground { visible: None, ticket: Some("t1".into()), session: None },
            None
        ));
        assert!(!is_interactive_request(
            &Request::Foreground { visible: None, ticket: None, session: None },
            Some(None)
        ));
        assert!(is_interactive_request(
            &Request::Foreground { visible: None, ticket: Some("t1".into()), session: None },
            Some(None)
        ));
        assert!(!is_interactive_request(
            &Request::Foreground { visible: None, ticket: Some("t1".into()), session: None },
            Some(Some(("t1", None)))
        ));
        assert!(!is_interactive_request(
            &Request::Foreground {
                visible: None,
                ticket: Some("t1".into()),
                session: Some("s1".into()),
            },
            Some(Some(("t1", None)))
        ));
        assert!(is_interactive_request(
            &Request::Foreground {
                visible: None,
                ticket: Some("t1".into()),
                session: Some("s2".into()),
            },
            Some(Some(("t1", Some("s1"))))
        ));
        assert!(is_interactive_request(
            &Request::Foreground { visible: None, ticket: Some("t2".into()), session: None },
            Some(Some(("t1", None)))
        ));
        assert!(!is_interactive_request(
            &Request::Foreground { visible: None, ticket: None, session: None },
            Some(Some(("t1", None)))
        ));
        // Mutating actions are interactive.
        assert!(is_interactive_request(
            &Request::Prompt {
                ticket: "t".into(),
                session: "s".into(),
                text: "hi".into(),
                queued: true,
                tier: None,
                uploads: vec![],
            },
            None
        ));
    }

    #[test]
    fn policy_engages_for_fifteen_minutes_and_extends_while_agents_work() {
        let t0 = Instant::now();
        let mut p = Policy::new();
        // Local work without prior interactive remote use never engages.
        assert!(!p.tick(t0, true, true));
        assert!(!p.is_engaged(t0));

        // Interactive remote command while paired engages for 15 minutes.
        p.on_interactive(t0, true);
        assert!(p.tick(t0 + Duration::from_secs(60), true, false));
        assert!(p.tick(t0 + IDLE_GRACE - Duration::from_secs(1), true, false));

        // Agent starts working before expiry and runs for 25 minutes: window
        // stays alive through work and grants a full 15 minutes after work ends.
        let t_work_end = t0 + Duration::from_secs(25 * 60);
        assert!(p.tick(t0 + Duration::from_secs(10 * 60), true, true));
        assert!(p.tick(t_work_end, true, true));
        assert!(p.tick(t_work_end + Duration::from_secs(14 * 60), true, false));
        assert!(!p.tick(t_work_end + IDLE_GRACE, true, false));
        assert!(!p.is_engaged(t_work_end + IDLE_GRACE));
    }

    #[test]
    fn policy_clears_when_unpaired() {
        let t0 = Instant::now();
        let mut p = Policy::new();
        p.on_interactive(t0, false);
        assert!(!p.is_engaged(t0));

        p.on_interactive(t0, true);
        assert!(p.tick(t0, true, false));
        assert!(!p.tick(t0 + Duration::from_secs(1), false, false));
        assert!(!p.tick(t0 + Duration::from_secs(2), true, false));
    }

    #[test]
    fn classify_state_covers_every_variant() {
        assert_eq!(
            classify_state(false, true, true, true, PowerSource::Ac, true),
            RemoteAwake::Off
        );
        assert_eq!(
            classify_state(true, false, true, true, PowerSource::Ac, false),
            RemoteAwake::Unavailable
        );
        assert_eq!(
            classify_state(true, true, false, false, PowerSource::Ac, false),
            RemoteAwake::Idle
        );
        assert_eq!(
            classify_state(true, true, true, false, PowerSource::Ac, false),
            RemoteAwake::Idle
        );
        assert_eq!(
            classify_state(true, true, true, true, PowerSource::Battery, false),
            RemoteAwake::Battery
        );
        assert_eq!(
            classify_state(true, true, true, true, PowerSource::Unknown, false),
            RemoteAwake::PowerUnknown
        );
        assert_eq!(
            classify_state(true, true, true, true, PowerSource::Ac, true),
            RemoteAwake::Holding
        );
        assert_eq!(
            classify_state(true, true, true, true, PowerSource::Desktop, true),
            RemoteAwake::Holding
        );
        assert_eq!(
            classify_state(true, true, true, true, PowerSource::Ac, false),
            RemoteAwake::Unavailable
        );
    }

    #[test]
    fn read_global_pref_defaults_off_and_reads_boolean() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("prefs.json");
        assert!(!read_global_pref(&path));
        std::fs::write(&path, r#"{"keep_awake_remote": false}"#).unwrap();
        assert!(!read_global_pref(&path));
        std::fs::write(&path, r#"{"keep_awake_remote": true}"#).unwrap();
        assert!(read_global_pref(&path));
        std::fs::write(&path, "not json").unwrap();
        assert!(!read_global_pref(&path));
    }

    /// Exercises direct AC -> Battery -> Unknown -> AC transitions while
    /// actively engaged, plus synchronous child release on `shutdown()` while
    /// actively holding (using a real helper script that writes its pid).
    #[test]
    fn worker_transitions_ac_to_battery_and_releases_active_hold_on_shutdown() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let prefs = dir.path().join("prefs.json");
        std::fs::write(&prefs, r#"{"keep_awake_remote": true}"#).unwrap();

        let pid_file = dir.path().join("holder.pid");
        let holder_script = dir.path().join("holder.sh");
        std::fs::write(
            &holder_script,
            format!("#!/bin/sh\necho $$ > \"{}\"\nexec cat\n", pid_file.display()),
        )
        .unwrap();
        std::fs::set_permissions(&holder_script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let power = Arc::new(AtomicU8::new(0)); // 0 = Ac, 1 = Battery, 2 = Unknown
        let power_for_probe = Arc::clone(&power);
        let (tx, rx) = channel();
        let script_str = holder_script.to_string_lossy().into_owned();
        let mut handle = Handle::start_with(
            move || Hold::program(&script_str),
            "mesimon: Remote Control (test)".into(),
            Some(prefs.clone()),
            Duration::from_millis(30),
            Duration::from_millis(20),
            Duration::from_millis(50),
            move || match power_for_probe.load(Ordering::Relaxed) {
                0 => PowerSource::Ac,
                1 => PowerSource::Battery,
                _ => PowerSource::Unknown,
            },
            move |state| {
                let _ = tx.send(state);
            },
        );

        let wait_state = |want: RemoteAwake| {
            let deadline = Instant::now() + Duration::from_secs(4);
            loop {
                let rem = deadline.saturating_duration_since(Instant::now());
                assert!(!rem.is_zero(), "timed out waiting for {want:?}");
                match rx.recv_timeout(rem) {
                    Ok(got) if got == want => return,
                    Ok(_) => continue,
                    Err(_) => panic!("timed out waiting for {want:?}"),
                }
            }
        };

        let read_pid = || -> Option<i32> {
            std::fs::read_to_string(&pid_file).ok()?.trim().parse::<i32>().ok()
        };
        let wait_pid = || -> i32 {
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                if let Some(pid) = read_pid() {
                    return pid;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("holder script never wrote pid");
        };

        wait_state(RemoteAwake::Idle);
        handle.update(true, true);
        wait_state(RemoteAwake::Holding);
        let pid1 = wait_pid();
        assert_eq!(unsafe { libc::kill(pid1, 0) }, 0, "holder should be alive on AC");

        // Direct AC -> Battery while still engaged (no disengage in between).
        power.store(1, Ordering::Relaxed);
        wait_state(RemoteAwake::Battery);
        assert_eq!(
            unsafe { libc::kill(pid1, 0) },
            -1,
            "holder must exit when switching to battery"
        );

        // Direct Battery -> Unknown reports PowerUnknown (not Battery).
        power.store(2, Ordering::Relaxed);
        wait_state(RemoteAwake::PowerUnknown);

        // Direct Unknown -> AC re-acquires a fresh holder.
        let _ = std::fs::remove_file(&pid_file);
        power.store(0, Ordering::Relaxed);
        wait_state(RemoteAwake::Holding);
        let pid2 = wait_pid();
        assert_eq!(unsafe { libc::kill(pid2, 0) }, 0, "re-acquired holder alive on AC");

        // Shutdown while actively holding releases and reaps the child synchronously.
        handle.shutdown();
        assert_eq!(unsafe { libc::kill(pid2, 0) }, -1, "shutdown must kill & reap active holder");
    }
}
