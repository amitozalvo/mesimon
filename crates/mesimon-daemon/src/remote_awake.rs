//! Daemon-owned, AC-power-gated keep-awake for interactive Remote Control (T-1527).
//!
//! Each paired board's daemon drives a small dedicated worker thread — never
//! forking on the writer tick (T-857) — that holds a platform sleep assertion
//! when:
//! 1. The global machine preference `keep_awake_remote` is enabled in
//!    `~/.local/state/mesimon/prefs.json`.
//! 2. Remote Control is enabled on this board with at least one paired device.
//! 3. Interactive Remote Control has been used within `IDLE_GRACE` (15 minutes),
//!    with that countdown paused/extended while any agent on this board works
//!    so the owner always gets a full 15 minutes after work finishes.
//! 4. The host is on AC power (or has no internal battery).

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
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
/// passive background polling by an open browser tab.
///
/// Exhaustive match over [`Request`] so new ops must explicitly choose.
pub fn is_interactive_request(req: &Request, prev_foreground: Option<&str>) -> bool {
    match req {
        // Automatic / background polling traffic from an open tab.
        Request::Snapshot
        | Request::Status { .. }
        | Request::Preview { .. }
        | Request::Notes { .. } => false,
        // Tail polls (`before: None`) are automatic; scrolling into older
        // conversation history (`before: Some(_)`) is deliberate interaction.
        Request::Transcript { before, .. } => before.is_some(),
        // Navigating to a different ticket is interactive; repeating the same
        // ticket or clearing on tab hide is not.
        Request::Foreground { ticket } => {
            ticket.is_some() && ticket.as_deref() != prev_foreground
        }
        // Opening a specific note body and all mutating/control actions.
        Request::Note { .. }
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
        | Request::WriteNote { .. }
        | Request::Upload { .. }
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
    } else if !power.allows_ac_hold() {
        RemoteAwake::Battery
    } else if holding {
        RemoteAwake::Holding
    } else {
        RemoteAwake::Unavailable
    }
}

/// Read the global `keep_awake_remote` boolean from `prefs.json`.
/// Missing, unreadable, or non-boolean values read as `false` (off by default).
pub fn read_global_pref(path: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| v.get(PrefKey::KeepAwakeRemote.name())?.as_bool())
        .unwrap_or(false)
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

struct Shared {
    keeper: Caffeine,
    paired: bool,
    engaged: bool,
    shutdown: bool,
}

/// Daemon handle for the Remote Control keep-awake worker thread.
///
/// Dropping or calling `shutdown()` releases any held assertion synchronously
/// without waiting for the worker thread.
pub struct Handle {
    shared: Arc<Mutex<Shared>>,
    wake: Option<Sender<()>>,
}

impl Handle {
    pub fn start(
        board_name: &str,
        prefs_path: Option<PathBuf>,
        on_state: impl Fn(RemoteAwake) + Send + 'static,
    ) -> Self {
        Self::start_with(
            crate::caffeine::find(),
            crate::caffeine::remote_why(board_name),
            prefs_path,
            crate::caffeine::power_source,
            on_state,
        )
    }

    pub fn start_with(
        hold: Hold,
        why: String,
        prefs_path: Option<PathBuf>,
        power_probe: impl Fn() -> PowerSource + Send + 'static,
        on_state: impl Fn(RemoteAwake) + Send + 'static,
    ) -> Self {
        let shared = Arc::new(Mutex::new(Shared {
            keeper: Caffeine::new_with_why(hold, why),
            paired: false,
            engaged: false,
            shutdown: false,
        }));
        let (tx, rx) = channel();
        let worker_shared = Arc::clone(&shared);
        let spawned = std::thread::Builder::new()
            .name("mesimon-remote-awake".into())
            .spawn(move || {
                let mut worker = Worker {
                    shared: worker_shared,
                    prefs_path,
                    power_probe,
                    on_state,
                    pref_stamp: None,
                    pref_checked: false,
                    pref_on: false,
                    last_power: PowerSource::Unknown,
                    last_power_at: None,
                    last_reported: None,
                };
                worker.run(&rx);
            });
        let wake = spawned.ok().map(|_| tx);
        Self { shared, wake }
    }

    /// Update the board's paired / engaged flags. Wakes the worker on changes.
    pub fn update(&self, paired: bool, engaged: bool) {
        let changed = {
            let mut s = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            if s.shutdown || (s.paired == paired && s.engaged == engaged) {
                false
            } else {
                s.paired = paired;
                s.engaged = engaged;
                if !paired || !engaged {
                    // Release synchronously on drop-out edges.
                    s.keeper.drive(false);
                }
                true
            }
        };
        if changed {
            if let Some(tx) = &self.wake {
                let _ = tx.send(());
            }
        }
    }

    /// Synchronously release any active hold and stop the worker thread.
    pub fn shutdown(&mut self) {
        {
            let mut s = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            s.shutdown = true;
            s.paired = false;
            s.engaged = false;
            s.keeper.drive(false);
        }
        self.wake.take();
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct Worker<P, F> {
    shared: Arc<Mutex<Shared>>,
    prefs_path: Option<PathBuf>,
    power_probe: P,
    on_state: F,
    pref_stamp: Option<FileStamp>,
    pref_checked: bool,
    pref_on: bool,
    last_power: PowerSource,
    last_power_at: Option<Instant>,
    last_reported: Option<RemoteAwake>,
}

impl<P, F> Worker<P, F>
where
    P: Fn() -> PowerSource,
    F: Fn(RemoteAwake),
{
    fn run(&mut self, rx: &Receiver<()>) {
        loop {
            let active = self.pass();
            let beat = if active { WORKER_BEAT_ACTIVE } else { WORKER_BEAT_IDLE };
            match rx.recv_timeout(beat) {
                Ok(()) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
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

    fn pass(&mut self) -> bool {
        self.refresh_pref();
        let (paired, engaged, shutdown) = {
            let s = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            (s.paired, s.engaged, s.shutdown)
        };
        if shutdown {
            return false;
        }
        let needs_power_check = self.pref_on && paired && engaged;
        if needs_power_check {
            let stale = self.last_power_at.is_none_or(|t| t.elapsed() >= POWER_POLL_EVERY);
            if stale {
                self.last_power = (self.power_probe)();
                self.last_power_at = Some(Instant::now());
            }
        } else {
            // Re-probe fresh the next time engagement starts.
            self.last_power_at = None;
        }
        let want = needs_power_check && self.last_power.allows_ac_hold();
        let (possible, holding, shutdown_now) = {
            let mut s = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            if s.shutdown {
                return false;
            }
            let effective_want = want && s.paired && s.engaged;
            s.keeper.drive(effective_want);
            (s.keeper.possible(), s.keeper.holding(), s.shutdown)
        };
        if shutdown_now {
            return false;
        }
        let state = classify_state(
            self.pref_on,
            possible,
            paired,
            engaged,
            self.last_power,
            holding,
        );
        if self.last_reported != Some(state) {
            self.last_reported = Some(state);
            (self.on_state)(state);
        }
        want
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU8, Ordering};

    #[test]
    fn interactive_request_classifier_filters_background_polls() {
        assert!(!is_interactive_request(&Request::Snapshot, None));
        assert!(!is_interactive_request(&Request::Status { command: 1 }, None));
        assert!(!is_interactive_request(
            &Request::Preview { ticket: "t".into(), session: "s".into() },
            None
        ));
        assert!(!is_interactive_request(&Request::Notes { ticket: "t".into() }, None));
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
        // Foreground: changing ticket is interactive; same ticket or None is not.
        assert!(is_interactive_request(
            &Request::Foreground { ticket: Some("t1".into()) },
            None
        ));
        assert!(!is_interactive_request(
            &Request::Foreground { ticket: Some("t1".into()) },
            Some("t1")
        ));
        assert!(is_interactive_request(
            &Request::Foreground { ticket: Some("t2".into()) },
            Some("t1")
        ));
        assert!(!is_interactive_request(&Request::Foreground { ticket: None }, Some("t1")));
        // Actions and opening a note are interactive.
        assert!(is_interactive_request(
            &Request::Note { ticket: "t".into(), note: "n".into() },
            None
        ));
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
            RemoteAwake::Battery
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

    #[test]
    fn worker_holds_on_ac_pauses_on_battery_and_releases_on_shutdown() {
        let dir = tempfile::tempdir().unwrap();
        let prefs = dir.path().join("prefs.json");
        std::fs::write(&prefs, r#"{"keep_awake_remote": true}"#).unwrap();

        let power = Arc::new(AtomicU8::new(0)); // 0 = Ac, 1 = Battery
        let power_for_probe = Arc::clone(&power);
        let (tx, rx) = channel();
        let mut handle = Handle::start_with(
            Hold::program("cat"),
            "mesimon: Remote Control (test)".into(),
            Some(prefs.clone()),
            move || match power_for_probe.load(Ordering::Relaxed) {
                0 => PowerSource::Ac,
                _ => PowerSource::Battery,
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

        wait_state(RemoteAwake::Idle);
        handle.update(true, true);
        wait_state(RemoteAwake::Holding);
        assert!(handle.shared.lock().unwrap().keeper.holding());

        // Switching to battery pauses and releases the holder.
        power.store(1, Ordering::Relaxed);
        // Trigger a fresh power probe by toggling engaged off/on or waiting;
        // disengaging releases synchronously, re-engaging probes immediately.
        handle.update(true, false);
        assert!(!handle.shared.lock().unwrap().keeper.holding());
        wait_state(RemoteAwake::Idle);
        handle.update(true, true);
        wait_state(RemoteAwake::Battery);
        assert!(!handle.shared.lock().unwrap().keeper.holding());

        // Turning global pref off reports Off.
        std::fs::write(&prefs, r#"{"keep_awake_remote": false}"#).unwrap();
        wait_state(RemoteAwake::Off);

        handle.shutdown();
        assert!(!handle.shared.lock().unwrap().keeper.holding());
    }
}
