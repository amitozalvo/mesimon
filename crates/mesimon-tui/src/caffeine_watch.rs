//! Board-owned sleep inhibition, observed independently of terminal handovers.
//!
//! The observer never starts or restarts a daemon. A disconnected daemon
//! leaves the last activity level in place until a fresh snapshot arrives.
//! A held assertion gets a short grace period when activity stops.
//! The holder's lock is never held across daemon I/O: disabling the preference
//! or dropping the board releases it immediately, even if a request is stuck.
//!
//! While the board is on screen the main loop absorbs every push the daemon
//! makes, so `App::absorb` tells this monitor what it read off the board
//! (T-686) and the observer asks the daemon for nothing: it drains its own
//! connection's pushes unanswered. The observer dials a snapshot of its own
//! only while the board is handed away, which is the case it exists for.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use mesimon_core::board::Board;
use mesimon_core::command::{Command, Pending, PendingAction, Response};

use crate::caffeine::{Caffeine, Hold};
use crate::client::{Client, Transport};

const BEAT: Duration = Duration::from_millis(100);
const DIAL_EVERY: Duration = Duration::from_secs(2);
const RELEASE_GRACE: Duration = Duration::from_secs(60);

fn mid_turn(board: &Board, pending: &[Pending]) -> bool {
    board.sessions.iter().any(mesimon_core::quiet::is_mid_turn)
        || pending.iter().any(|p| {
            // A row with a `delivery` was sent already (T-2077): nothing is going in.
            p.delivery.is_none()
                && (p.in_flight
                    || match p.action {
                        // Owed wakes can sit after failed delivery, and timed-out
                        // sends can remain visible as "unconfirmed" indefinitely.
                        PendingAction::CrownWake => p.held.as_deref() == Some("sending"),
                        _ => {
                            p.is_queued_ask()
                                && !p.is_held()
                                && p.person.is_none()
                                && p.waits_on.is_empty()
                        }
                    })
        })
}

struct State {
    keeper: Caffeine,
    enabled: bool,
    mid_turn: bool,
    release_at: Option<Instant>,
    generation: u64,
    /// Whether the board is what the terminal shows (T-686). On screen the
    /// main loop is the observer's source; handed away, the daemon is.
    on_screen: bool,
}

impl State {
    fn observe(&mut self, mid_turn: bool, now: Instant) {
        if mid_turn {
            self.release_at = None;
        } else if self.mid_turn && self.keeper.holding() {
            self.release_at = Some(now + RELEASE_GRACE);
        }
        self.mid_turn = mid_turn;
        self.drive(now);
    }

    fn drive(&mut self, now: Instant) {
        if self.release_at.is_some_and(|at| now >= at) {
            self.release_at = None;
        }
        self.keeper.drive(self.enabled && (self.mid_turn || self.release_at.is_some()));
    }

    fn reset_activity(&mut self) {
        self.mid_turn = false;
        self.release_at = None;
        self.keeper.drive(false);
    }
}

/// The TUI's handle; the worker owns observation, while this handle owns the
/// permission to hold. Dropping it revokes that permission synchronously.
pub struct Monitor {
    shared: Arc<Mutex<State>>,
    wake: Sender<()>,
}

impl Monitor {
    pub fn start(
        repo: &Path,
        hold: Hold,
        enabled: bool,
        board: &Board,
        pending: &[Pending],
    ) -> Self {
        let (monitor, wake) = Self::channel(hold, enabled, mid_turn(board, pending));
        let mut worker = Worker::new(repo.to_path_buf(), monitor.shared.clone());
        if let Err(error) = std::thread::Builder::new()
            .name("mesimon-awake".into())
            .spawn(move || worker.run(&wake))
        {
            let mut state = monitor.state();
            state.enabled = false;
            state.reset_activity();
            state.keeper = Caffeine::new(Hold::None);
            // Keep the failure visible through the same status channel as
            // holder failures; no unobserved assertion survives startup.
            state.keeper.report_trouble(format!("keep awake: observer did not start ∙ {error}"));
        }
        monitor
    }

    fn channel(hold: Hold, enabled: bool, mid_turn: bool) -> (Self, Receiver<()>) {
        let (wake, rx) = channel();
        let mut state = State {
            keeper: Caffeine::new(hold),
            enabled,
            mid_turn,
            release_at: None,
            generation: 0,
            on_screen: true,
        };
        state.drive(Instant::now());
        (Self { shared: Arc::new(Mutex::new(state)), wake }, rx)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.shared.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// True when the switch moved. A caller that turned it on owes the
    /// monitor what the board says now (`observe`): on screen nothing else
    /// will say it before the next push.
    pub fn set_enabled(&self, enabled: bool) -> bool {
        let mut state = self.state();
        if state.enabled == enabled {
            return false;
        }
        state.enabled = enabled;
        state.generation += 1;
        // Re-enabling must fetch current activity, not resurrect a snapshot
        // from before the observer was disabled.
        state.reset_activity();
        let _ = self.wake.send(());
        true
    }

    /// What the main loop read off the board it just absorbed (T-686): the
    /// one fact the hold turns on, taken from the snapshot the board
    /// already paid for.
    pub fn observe(&self, board: &Board, pending: &[Pending]) {
        let mut state = self.state();
        if !state.enabled {
            return;
        }
        state.observe(mid_turn(board, pending), Instant::now());
    }

    /// The board gave its terminal away, or took it back (T-686). Away, the
    /// observer dials its own snapshots, starting with one now: the pushes
    /// it drained while the board was on screen were the main loop's.
    pub fn saw_board(&self, on_screen: bool) {
        let mut state = self.state();
        if state.on_screen == on_screen {
            return;
        }
        state.on_screen = on_screen;
        state.generation += 1;
        let _ = self.wake.send(());
    }

    pub fn possible(&self) -> bool {
        self.state().keeper.possible()
    }

    pub fn status(&self) -> (bool, Option<String>) {
        let mut state = self.state();
        (state.keeper.holding(), state.keeper.trouble())
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.set_enabled(false);
        // Dropping the sender stops the worker. Do not join a worker that
        // could be waiting on a daemon response; it can no longer acquire.
    }
}

struct Worker {
    repo: PathBuf,
    shared: Arc<Mutex<State>>,
    client: Option<Box<dyn Transport + Send>>,
    last_dial: Option<Instant>,
    generation: Option<u64>,
    owes_look: bool,
}

impl Drop for Worker {
    fn drop(&mut self) {
        let mut state = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        if state.enabled {
            // An unexpected observer exit must not leave an unobserved
            // assertion alive in the board process.
            state.enabled = false;
            state.reset_activity();
            state.keeper = Caffeine::new(Hold::None);
            state.keeper.report_trouble("keep awake: observer stopped".into());
        }
    }
}

impl Worker {
    fn new(repo: PathBuf, shared: Arc<Mutex<State>>) -> Self {
        Self { repo, shared, client: None, last_dial: None, generation: None, owes_look: true }
    }

    fn run(&mut self, wake: &Receiver<()>) {
        loop {
            self.pass(Instant::now);
            match wake.recv_timeout(BEAT) {
                Ok(()) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn pass(&mut self, now: impl Fn() -> Instant) {
        let (enabled, generation, on_screen) = {
            let mut state = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            // Poll child liveness and expire the grace even without a new snapshot.
            state.drive(now());
            (state.enabled, state.generation, state.on_screen)
        };
        if !enabled {
            self.client = None;
            self.last_dial = None;
            self.owes_look = true;
            return;
        }
        if self.generation != Some(generation) {
            self.generation = Some(generation);
            self.owes_look = true;
        }
        if !self.client.as_mut().is_some_and(|c| c.healthy()) {
            let dial_at = now();
            if self.last_dial.is_some_and(|t| dial_at.duration_since(t) < DIAL_EVERY) {
                return;
            }
            self.last_dial = Some(dial_at);
            self.client = Client::connect_observer(&self.repo)
                .ok()
                .map(|c| Box::new(c) as Box<dyn Transport + Send>);
            self.owes_look = true;
        }
        let Some(client) = self.client.as_mut() else { return };
        while client.poll_event() {
            self.owes_look = true;
        }
        // On screen the push is the main loop's to absorb, and `observe` is
        // how it reaches here: drained, and the daemon builds nothing.
        if on_screen || !self.owes_look {
            return;
        }
        if let Ok(Response::Board { board, pending, .. }) = client.request(Command::Snapshot) {
            let mut state = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            // A response begun before a disable/re-enable cannot authorize
            // a new hold. The next pass will request a fresh snapshot.
            if state.enabled && state.generation == generation {
                state.observe(mid_turn(&board, &pending), now());
                self.owes_look = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesimon_core::board::{Reason, SessionKind, SessionRecord, SessionState, StopReason};

    struct FakeDaemon {
        snapshots: Receiver<Response>,
        current: Response,
    }

    impl Transport for FakeDaemon {
        fn request(&mut self, command: Command) -> anyhow::Result<Response> {
            assert!(matches!(command, Command::Snapshot), "observer only reads snapshots");
            Ok(self.current.clone())
        }

        fn poll_event(&mut self) -> bool {
            if let Ok(snapshot) = self.snapshots.try_recv() {
                self.current = snapshot;
                true
            } else {
                false
            }
        }
    }

    fn pending_ask(in_flight: bool) -> Pending {
        Pending {
            ticket: ulid::Ulid(1),
            action: PendingAction::Ask,
            waits_on: vec![],
            asking: Vec::new(),
            text: None,
            in_flight,
            by: None,
            sends: false,
            accept_plan: false,
            held: None,
            plan: false,
            deliver: mesimon_core::command::Deliver::Idle,
            person: None,
            from_board: None,
            news_from: Vec::new(),
            entry: 0,
            helper: None,
            boards: false,
            delivery: None,
            behind_helper: false,
        }
    }

    #[test]
    fn words_already_sent_hold_no_idle_board_awake() {
        use mesimon_core::command::{DELIVERY_IN_TURN, DELIVERY_UNCONFIRMED};
        let board = Board::default();
        assert!(mid_turn(&board, &[pending_ask(true)]), "going in now");
        for delivery in [DELIVERY_IN_TURN, DELIVERY_UNCONFIRMED] {
            let row = Pending { delivery: Some(delivery.into()), ..pending_ask(true) };
            assert!(!mid_turn(&board, &[row]), "{delivery}");
        }
    }

    fn snapshot(kind: SessionKind, state: SessionState, in_flight: bool) -> Response {
        let mut board = Board::default();
        board.sessions.push(SessionRecord::new(
            uuid::Uuid::from_u128(1),
            kind,
            ulid::Ulid(1),
            vec![],
            "/repo".into(),
            state,
        ));
        Response::Board {
            board,
            archived: 0,
            archive_generation: None,
            crown_touches: Vec::new(),
            crown_said: Vec::new(),
            machine_tiers: Default::default(),
            usage: Default::default(),
            board_cost: None,
            costs: Default::default(),
            pending: if in_flight { vec![pending_ask(true)] } else { vec![] },
            grace: vec![],
            external: vec![],
            external_scanning: false,
            resources: Default::default(),
            worktrees: vec![],
            notices: vec![],
            rechecks: Vec::new(),
            shell_env: Default::default(),
            agy_models: Default::default(),
            git: Default::default(),
            automation: Default::default(),
            links: Vec::new(),
            crown_docs: Vec::new(),
            restarting: false,
            board_touches: Vec::new(),
            claude_md: Default::default(),
            claude_default_mode: None,
            status_top: false,
            worn_theme: None,
            team: Default::default(),
            mesophon: Default::default(),
            terminals: Vec::new(),
            prs: Vec::new(),
            forge: Default::default(),
        }
    }

    fn idle() -> SessionState {
        SessionState::Idle { stop_reason: StopReason::EndTurn }
    }

    fn daemon(worker: &mut Worker, initial: Response) -> Sender<Response> {
        let (tx, snapshots) = channel();
        worker.client = Some(Box::new(FakeDaemon { snapshots, current: initial }));
        worker.owes_look = true;
        tx
    }

    /// A snapshot's two slices, as `App::absorb` hands them to `observe`.
    fn slices(snapshot: &Response) -> (&Board, &[Pending]) {
        match snapshot {
            Response::Board { board, pending, .. } => (board, pending),
            _ => unreachable!("a board"),
        }
    }

    /// A counting daemon: a request is a snapshot the daemon built (T-686).
    struct Counting {
        asked: Arc<Mutex<usize>>,
        events: Receiver<()>,
        current: Response,
    }

    impl Transport for Counting {
        fn request(&mut self, _: Command) -> anyhow::Result<Response> {
            *self.asked.lock().unwrap() += 1;
            Ok(self.current.clone())
        }
        fn poll_event(&mut self) -> bool {
            self.events.try_recv().is_ok()
        }
    }

    #[test]
    fn observes_work_permission_and_completion_without_any_app_ticks() {
        let (monitor, _wake) = Monitor::channel(Hold::program("cat"), true, false);
        let mut worker = Worker::new("/repo".into(), monitor.shared.clone());
        let tx = daemon(&mut worker, snapshot(SessionKind::Claude, idle(), false));
        monitor.saw_board(false);
        let mut now = Instant::now();
        // Only observer passes see the snapshots while the terminal is away.
        let mut push = |snapshot, active: bool| {
            tx.send(snapshot).unwrap();
            worker.pass(|| now);
            assert!(monitor.status().0, "hold stays up through a new idle snapshot");
            assert_eq!(monitor.state().mid_turn, active);
            if !active {
                now += RELEASE_GRACE;
                worker.pass(|| now);
                assert!(!monitor.status().0, "idle past the grace releases the hold");
            }
        };
        for kind in [SessionKind::Claude, SessionKind::Codex] {
            push(snapshot(kind, SessionState::Running, false), true);
            push(
                snapshot(kind, SessionState::RequiresAction { reason: Reason::Permission }, false),
                false,
            );
            push(snapshot(kind, SessionState::Running, false), true);
            // A finished Claude record is provably quiet; unobserved Codex
            // intentionally holds, as quiet::is_mid_turn already tests.
            push(snapshot(SessionKind::Claude, idle(), false), false);
        }
        push(snapshot(SessionKind::Bash, SessionState::Running, true), true);
        push(snapshot(SessionKind::Bash, SessionState::Running, false), false);
        // T-357: a Codex record whose runtime died before confirming cleanup
        // keeps `codex_stopping` (the checkout is still owned), but with no
        // pane there is nothing to keep the machine awake for.
        push(snapshot(SessionKind::Codex, SessionState::Running, false), true);
        let mut dismissed = snapshot(
            SessionKind::Codex,
            SessionState::Exited { reason: mesimon_core::board::ExitReason::Dismissed },
            false,
        );
        if let Response::Board { board, .. } = &mut dismissed {
            board.sessions[0].codex_stopping = true;
            board.sessions[0].observation_hold = true;
            assert!(mesimon_core::quiet::is_working(&board.sessions[0]));
        }
        push(dismissed, false);
    }

    /// T-939: an agent idle while its watch or background command runs
    /// still holds the machine — a rig run slept ten hours when its park
    /// went stale to `Idle{Monitoring}`.
    #[test]
    fn a_monitoring_idle_holds_and_a_finished_turn_releases_after_grace() {
        let (monitor, _wake) = Monitor::channel(Hold::program("cat"), true, false);
        let mut worker = Worker::new("/repo".into(), monitor.shared.clone());
        daemon(&mut worker, snapshot(SessionKind::Claude, idle(), false));
        let monitoring = SessionState::Idle { stop_reason: StopReason::Monitoring };
        let snap = snapshot(SessionKind::Claude, monitoring, false);
        let (board, pending) = slices(&snap);
        monitor.observe(board, pending);
        assert!(monitor.status().0, "its tasks are the machine's work");
        let snap = snapshot(SessionKind::Claude, idle(), false);
        let (board, pending) = slices(&snap);
        monitor.observe(board, pending);
        let release_at = monitor.state().release_at.unwrap();
        let just_before = release_at - BEAT;
        monitor.state().observe(false, just_before);
        worker.pass(|| just_before);
        assert!(monitor.status().0, "the hold survives until the deadline");
        worker.pass(|| release_at);
        assert!(!monitor.status().0, "another idle snapshot never extends the grace");
        assert!(monitor.state().release_at.is_none());
        worker.pass(|| release_at + BEAT);
        assert!(!monitor.status().0);
    }

    #[test]
    fn idle_startup_never_arms_grace() {
        let (monitor, _wake) = Monitor::channel(Hold::program("cat"), true, false);
        let snap = snapshot(SessionKind::Claude, idle(), false);
        let (board, pending) = slices(&snap);
        monitor.observe(board, pending);
        assert!(!monitor.status().0);
        assert!(monitor.state().release_at.is_none());
    }

    #[test]
    fn the_next_turn_cancels_grace_and_its_end_starts_a_new_one() {
        let (monitor, _wake) = Monitor::channel(Hold::program("cat"), true, true);
        let mut state = monitor.state();
        let first_idle = Instant::now();
        state.observe(false, first_idle);
        assert!(state.keeper.holding());
        let resumed = first_idle + Duration::from_secs(5);
        state.observe(true, resumed);
        assert!(state.keeper.holding());
        assert!(state.release_at.is_none());

        let second_idle = resumed + BEAT;
        state.observe(false, second_idle);
        state.drive(first_idle + RELEASE_GRACE);
        assert!(state.keeper.holding(), "the previous deadline has no effect");
        state.drive(second_idle + RELEASE_GRACE);
        assert!(!state.keeper.holding());
    }

    #[test]
    fn snapshot_handoffs_count_while_ready_or_sending() {
        let board = Board::default();
        let active = |row: &Pending| mid_turn(&board, std::slice::from_ref(row));
        let mut row = pending_ask(false);
        for action in [PendingAction::Ask, PendingAction::Start, PendingAction::Wake] {
            row.action = action;
            assert!(active(&row), "{action:?} is ready for automatic delivery");
        }
        row.action = PendingAction::Ask;
        row.by = Some("T-2".into());
        assert!(!active(&row), "the person must send the crown's held ask");
        row.sends = true;
        assert!(active(&row), "the crown's auto-send goes on the queue's clock");
        row.person = Some("after your draft".into());
        assert!(!active(&row));
        row.person = None;
        row.waits_on.push("T-3".into());
        assert!(!active(&row));
        assert!(active(&pending_ask(true)), "a submitted ask is awaiting its receipt");

        row = pending_ask(false);
        row.action = PendingAction::CrownWake;
        assert!(!active(&row), "owed news need not have a live delivery attempt");
        row.waits_on.push("T-2".into());
        row.held = Some("sending".into());
        assert!(active(&row), "the crown's wake is being sent");
        row.held = Some("unconfirmed".into());
        assert!(!active(&row), "the wake's acknowledgment deadline elapsed");

        row = pending_ask(false);
        for action in [PendingAction::Merge, PendingAction::Rebase] {
            row.action = action;
            assert!(!active(&row), "{action:?} is a plan for the train's next pass");
        }
    }

    #[test]
    fn disabling_releases_and_reenabling_requires_a_fresh_snapshot() {
        let (monitor, _wake) = Monitor::channel(Hold::program("cat"), true, true);
        monitor.saw_board(false);
        let mut worker = Worker::new("/repo".into(), monitor.shared.clone());
        daemon(&mut worker, snapshot(SessionKind::Claude, idle(), false));
        worker.pass(Instant::now);
        assert!(monitor.status().0);
        assert!(monitor.state().release_at.is_some());
        assert!(monitor.set_enabled(false), "the switch moved");
        assert!(!monitor.status().0, "release does not wait for the observer");
        assert!(monitor.state().release_at.is_none());
        worker.pass(Instant::now);
        assert!(worker.client.is_none(), "off drops the subscription");
        assert!(monitor.set_enabled(true));
        assert!(!monitor.set_enabled(true), "and a switch already there says so");
        assert!(!monitor.status().0, "old activity cannot acquire a hold");
        daemon(&mut worker, snapshot(SessionKind::Claude, idle(), false));
        worker.pass(Instant::now);
        assert!(!monitor.status().0);
    }

    #[test]
    fn disconnect_holds_last_activity_and_reconnect_refreshes_it() {
        let (monitor, _wake) = Monitor::channel(Hold::program("cat"), true, true);
        monitor.saw_board(false);
        let mut worker = Worker::new("/repo".into(), monitor.shared.clone());
        worker.last_dial = Some(Instant::now());
        worker.pass(Instant::now);
        assert!(monitor.status().0, "a reconnect blip must not interrupt a turn");
        daemon(&mut worker, snapshot(SessionKind::Claude, idle(), false));
        worker.pass(Instant::now);
        assert!(monitor.status().0, "the fresh idle snapshot starts the grace");
        let release_at = monitor.state().release_at.unwrap();
        worker.pass(|| release_at);
        assert!(!monitor.status().0);
    }

    /// T-686: on screen the main loop's `observe` is the whole source, and
    /// the daemon builds no snapshot for the observer however many pushes
    /// it drains; handed away the observer asks once on the edge and once
    /// per push, as it always did.
    #[test]
    fn on_screen_observe_drives_the_hold_and_the_daemon_builds_nothing() {
        let (monitor, _wake) = Monitor::channel(Hold::program("cat"), true, false);
        let mut worker = Worker::new("/repo".into(), monitor.shared.clone());
        let asked: Arc<Mutex<usize>> = Default::default();
        let (pushed, events) = channel();
        worker.client = Some(Box::new(Counting {
            asked: asked.clone(),
            events,
            current: snapshot(SessionKind::Claude, SessionState::Running, false),
        }));
        assert!(!monitor.status().0);
        let running = snapshot(SessionKind::Claude, SessionState::Running, false);
        let (board, pending) = slices(&running);
        monitor.observe(board, pending);
        assert!(monitor.status().0, "what the main loop read is the hold");
        pushed.send(()).unwrap();
        worker.pass(Instant::now);
        worker.pass(Instant::now);
        assert_eq!(*asked.lock().unwrap(), 0, "the push was drained, not answered");
        let idle = snapshot(SessionKind::Claude, idle(), false);
        let (board, pending) = slices(&idle);
        monitor.observe(board, pending);
        assert!(monitor.status().0);

        // Re-enabling on screen: the caller is told the switch moved and
        // observes at once, so the hold does not wait for the next push.
        assert!(monitor.set_enabled(false));
        assert!(monitor.set_enabled(true));
        let (board, pending) = slices(&running);
        monitor.observe(board, pending);
        assert!(monitor.status().0);
        worker.pass(Instant::now);
        assert_eq!(*asked.lock().unwrap(), 0);

        // Handed away: the edge is one look, a push one more, and the
        // daemon's answer drives the hold.
        monitor.saw_board(false);
        worker.pass(Instant::now);
        assert_eq!(*asked.lock().unwrap(), 1);
        pushed.send(()).unwrap();
        worker.pass(Instant::now);
        assert_eq!(*asked.lock().unwrap(), 2);
        worker.pass(Instant::now);
        assert_eq!(*asked.lock().unwrap(), 2, "a quiet daemon is not asked");
        // Back on screen: `observe` is the source again, and a daemon's
        // answer that is still in flight cannot overrule it.
        monitor.saw_board(true);
        let (board, pending) = slices(&idle);
        monitor.observe(board, pending);
        assert!(monitor.status().0);
        pushed.send(()).unwrap();
        let release_at = monitor.state().release_at.unwrap();
        worker.pass(|| release_at);
        assert_eq!(*asked.lock().unwrap(), 2);
        assert!(!monitor.status().0);
    }

    #[test]
    fn drop_releases_during_a_blocked_request_and_its_reply_cannot_reacquire() {
        struct Blocked {
            entered: Sender<()>,
            resume: Receiver<()>,
        }
        impl Transport for Blocked {
            fn request(&mut self, _: Command) -> anyhow::Result<Response> {
                self.entered.send(()).unwrap();
                self.resume.recv_timeout(Duration::from_secs(3)).unwrap();
                Ok(snapshot(SessionKind::Claude, SessionState::Running, false))
            }
            fn poll_event(&mut self) -> bool {
                false
            }
        }
        let (monitor, _wake) = Monitor::channel(Hold::program("cat"), true, true);
        let snap = snapshot(SessionKind::Claude, idle(), false);
        let (board, pending) = slices(&snap);
        monitor.observe(board, pending);
        assert!(monitor.state().release_at.is_some());
        monitor.saw_board(false);
        let shared = monitor.shared.clone();
        let mut worker = Worker::new("/repo".into(), shared.clone());
        let (entered, waiting) = channel();
        let (resume, paused) = channel();
        worker.client = Some(Box::new(Blocked { entered, resume: paused }));
        let thread = std::thread::spawn(move || worker.pass(Instant::now));
        waiting.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(monitor.status().0);
        drop(monitor);
        assert!(!shared.lock().unwrap().keeper.holding());
        assert!(shared.lock().unwrap().release_at.is_none());
        resume.send(()).unwrap();
        thread.join().unwrap();
        assert!(!shared.lock().unwrap().keeper.holding(), "late reply cannot revive the hold");
    }

    #[test]
    fn unexpected_worker_drop_releases_during_grace() {
        let (monitor, _wake) = Monitor::channel(Hold::program("cat"), true, true);
        let worker = Worker::new("/repo".into(), monitor.shared.clone());
        monitor.state().observe(false, Instant::now());
        assert!(monitor.status().0);
        assert!(monitor.state().release_at.is_some());
        drop(worker);
        assert!(monitor.state().release_at.is_none());
        let (holding, trouble) = monitor.status();
        assert!(!holding);
        assert!(trouble.unwrap().contains("observer stopped"));
    }
}
