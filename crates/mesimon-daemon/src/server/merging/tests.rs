use super::*;
use queued_person_push_tests::{daemon, worker_ticket};
use std::sync::mpsc::Receiver;

/// A crown (`T-2`) and its worker (`T-1`) on a branch one commit ahead.
pub(in crate::server) struct Bed {
    pub(in crate::server) d: Daemon,
    rx: Receiver<Msg>,
    _dir: tempfile::TempDir,
    repo: std::path::PathBuf,
    pub(in crate::server) id: ulid::Ulid,
    pub(in crate::server) worker: uuid::Uuid,
    crown: uuid::Uuid,
    base: String,
    tip: String,
}

pub(in crate::server) fn bed() -> Bed {
    let dir = tempfile::tempdir().unwrap();
    let (mut d, _, rx) = daemon(dir.path());
    let repo = d.paths.repo_root.clone();
    crate::testrepo::init(&repo, "a", "one");
    let base = worktree::branch_tip(&repo, "main");
    crate::testrepo::run(&repo, &["checkout", "-qb", "topic"]);
    crate::testrepo::commit(&repo, "b", "two", "deliver");
    let tip = worktree::branch_tip(&repo, "topic");
    crate::testrepo::run(&repo, &["checkout", "-q", "main"]);
    d.queued.clear();
    // No notice: these tests are the merge's own turns, not its paste.
    std::fs::write(d.paths.prefs_file(), r#"{"merge_train_notice": false}"#).unwrap();
    let owner = ulid::Ulid::new();
    let seat = &mut d.board.sessions[0];
    seat.confidence = Confidence::High;
    seat.started_by = Some(owner);
    let (id, worker) = (seat.ticket, seat.id);
    let mut crown_seat = seat.clone();
    crown_seat.id = uuid::Uuid::new_v4();
    crown_seat.ticket = owner;
    let crown = crown_seat.id;
    d.board.sessions.push(crown_seat);
    let mut card = worker_ticket(owner, "IN PROGRESS", "b");
    card.short_key = "T-2".into();
    d.board.tickets.extend([card, worker_ticket(id, "REVIEW", "a")]);
    d.board.crown = Some(owner);
    d.board.merge_into = MergeInto::Main;
    let path = dir.path().join("worker");
    let binding =
        Binding::new(path, "topic".into(), base.clone(), tip.clone(), BindingStatus::Attached);
    d.worktrees.insert(id, binding);
    d.wt_agg.insert(
        id,
        worktree::Aggregate {
            ahead: 1,
            tip: tip.clone(),
            base_tip: base.clone(),
            ..Default::default()
        },
    );
    Bed { d, rx, _dir: dir, repo, id, worker, crown, base, tip }
}

impl Bed {
    fn main(&self) -> String {
        worktree::branch_tip(&self.repo, "main")
    }

    /// Run the trip that is due and hand it back, not yet heard.
    fn trip(&mut self) -> Step {
        self.d.merges.take_due().expect("a trip is due").run()
    }

    pub(in crate::server) fn hear(&mut self, step: Step) -> Option<Response> {
        let done = self.d.merge_step(step)?;
        self.d.after_merge(done.id, done.landed, done.next);
        done.response
    }

    fn crown_merges(&mut self) -> Response {
        let seen = Some(self.d.seen_token(self.id));
        self.d.handle_agent(self.crown, Command::AgentMergeTicket { key: "T-1".into(), seen })
    }

    fn arm(&mut self) -> Arc<Mutex<UnixStream>> {
        let client = Arc::new(Mutex::new(UnixStream::pair().unwrap().0));
        self.d.train.arm(&client, false);
        client
    }

    /// The merge begun, git's part made, and the board not told.
    pub(in crate::server) fn landing(&mut self) -> Step {
        assert!(matches!(self.d.hand_merge(self.id), Response::Provisioning));
        let looked = self.trip();
        assert!(self.hear(looked).is_none());
        self.trip()
    }

    pub(in crate::server) fn hear_all(&mut self, step: Step) {
        self.hear(step);
        self.d.type_notices();
    }

    /// The daemon is killed: what it knew of a merge is gone, and the next
    /// one has the disk.
    fn killed(&mut self) {
        self.d.merges = Merges::default();
        if let Some(frame) = self.d.owed.get(&self.worker).and_then(|o| o.frame.clone()) {
            self.d.mod_unqueue(self.worker, &frame);
        }
        self.d.owed.clear();
        self.d.steer_effects.clear();
        self.d.wt_agg.clear();
        self.d.wt_answered.clear();
        let (records, notices, barred) = load_merges(&self.d.paths);
        assert!(notices.is_empty() && barred.is_empty());
        self.d.restore_merges(records, barred);
    }

    /// The board tells an agent of its merge, and this one is a mod's.
    pub(in crate::server) fn notices(&mut self) {
        std::fs::write(self.d.paths.prefs_file(), r#"{"merge_train_notice": true}"#).unwrap();
        self.d.board.sessions[0].road = Road::Mod;
        self.d.board.sessions[0].pane_key = Some("100:%1".into());
        self.poll(None);
    }

    /// The mod's bridge polls: what it is handed.
    pub(in crate::server) fn poll(&mut self, ack: Option<String>) -> Vec<String> {
        let speaks = vec!["submit".into()];
        let r = self.d.mod_next(self.worker, ack, Some("100:%1".into()), speaks);
        self.d.mod_park = None;
        let Response::ModFrames { frames } = r else { return Vec::new() };
        frames.iter().map(|f| f["text"].as_str().unwrap_or_default().to_owned()).collect()
    }

    fn records(&self) -> usize {
        std::fs::read_dir(self.d.paths.merges_dir()).map_or(0, |d| d.count())
    }

    fn fed(&mut self, word: &str) -> usize {
        self.d.feed.flush().unwrap();
        let log = std::fs::read_to_string(self.d.paths.activity_log()).unwrap_or_default();
        log.lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .filter(|r| r["cmd"] == word)
            .count()
    }

    /// The notices its mod is handed at `now`, and once more after.
    fn told_at(&mut self, now: u64) -> Vec<String> {
        self.d.tick_merge_notices(now);
        self.d.merge_to_end(Response::Ok);
        self.d.tick_merge_notices(now);
        let mut told = self.poll(None);
        let taken = self.d.owed.get(&self.worker).and_then(|o| o.frame.clone());
        told.extend(self.poll(taken));
        if !told.is_empty() {
            self.report("entered");
        }
        told
    }

    /// The mod says how the submit it was handed ended.
    pub(in crate::server) fn report(&mut self, outcome: &str) {
        let frame = HookFrame {
            session: self.worker.to_string(),
            pane: Some("100:%1".into()),
            road: Road::Mod,
            event: "ModSubmit".into(),
            reason: self.d.owed[&self.worker].frame.clone(),
            payload: serde_json::json!({ "outcome": outcome }),
        };
        self.d.on_mod_submit(self.worker, &frame);
    }

    /// Whether the merge's record on the disk says its notice has left.
    pub(in crate::server) fn left(&self) -> bool {
        load_merges(&self.d.paths).0.pop().expect("a record").phase == Phase::Dispatched
    }

    /// The worker that was asked to lock the tree has.
    fn hear_lock(&mut self) {
        loop {
            let msg = self.rx.recv_timeout(Duration::from_secs(10)).unwrap();
            if let Msg::WorktreeLocked(ticket, taken) = msg {
                assert!(taken);
                return self.d.worktree_locked(ticket, taken);
            }
        }
    }

    fn column(&self) -> &str {
        &self.d.board.ticket(self.id).unwrap().column
    }

    fn state(&mut self, state: SessionState) {
        self.d.board.sessions[0].set_state(state);
    }
}

fn envelope(principal: Principal, command: Command) -> Envelope {
    Envelope { principal, command }
}

fn detail(r: Option<Response>) -> String {
    match r {
        Some(Response::Merge { outcome: MergeOutcome::Refused, detail, .. }) => detail,
        other => panic!("not a refusal: {other:?}"),
    }
}

/// A kill of the worker, a change of the merge target, and a phone's write.
fn colliding(b: &Bed) -> (Envelope, Envelope, mesimon_core::mesophon::Command) {
    let kill = envelope(Principal::Local, Command::KillSession { id: b.worker });
    let import = envelope(
        Principal::Local,
        Command::ImportBoard {
            folder: "/elsewhere".into(),
            parts: Default::default(),
            digest: String::new(),
            read: None,
        },
    );
    let ticket = b.id.to_string();
    let phone = mesimon_core::mesophon::Command {
        operation: None,
        incarnation: String::new(),
        id: 1,
        request: mesimon_core::mesophon::Request::Archive { ticket, restore: false },
    };
    (kill, import, phone)
}

#[test]
fn setup_accepted_during_a_merge_starts_once_after_it() {
    use mesimon_core::command::{ProjectSetup, SetupChoice};
    let mut b = bed();
    let ticket = b.id;
    let tree = b.d.worktrees[&ticket].path.clone();
    crate::testrepo::run(&b.repo, &["worktree", "add", "-q", tree.to_str().unwrap(), "topic"]);
    b.d.board.sessions.retain(|s| s.id != b.worker);
    b.d.board.ticket_mut(ticket).unwrap().workspace = Some(WorkspaceStrategy::Worktree);
    let attempt = ulid::Ulid::new();
    b.d.worktrees.get_mut(&ticket).unwrap().setup =
        Some(ProjectSetup { attempt, failed: vec![String::new()], ..Default::default() });
    assert!(b.d.resolve_spawn_cwd(ticket).is_err(), "automatic start stays blocked");
    b.d.hand_merge(ticket);
    let looked = b.trip();
    assert!(b.hear(looked).is_none() && b.d.merging(ticket));
    let client = b.arm();
    let cmd = Command::ResolveSetup {
        ticket,
        attempt,
        choice: SetupChoice::StartAnyway,
        start: Box::new(Command::SpawnSession {
            ticket,
            kind: SessionKind::Claude,
            submit_prompt: false,
            plan: false,
        }),
    };
    let r = b.d.handle(envelope(Principal::Local, cmd), &client);
    assert!(matches!(r, Response::Provisioning), "{r:?}");
    assert!(b.d.worktrees[&ticket].setup.is_none());
    assert_eq!(b.d.pending_spawns.len(), 1);
    let landed = b.trip();
    b.hear(landed);
    assert!(b.d.pending_spawns.is_empty());
    assert_eq!(b.d.board.sessions.iter().filter(|s| s.ticket == ticket).count(), 1);
    let _ = b.d.backend.kill_server();
}

/// The writer's turn that begins a merge moves nothing, the look only reads,
/// and the card goes on with the landing.
#[test]
fn a_merge_is_two_trips_and_only_the_second_moves_the_base() {
    let mut b = bed();
    assert!(matches!(b.d.hand_merge(b.id), Response::Provisioning));
    assert!(b.d.merges.unanswered(), "the reply waits");
    let looked = b.trip();
    assert_eq!(b.main(), b.base, "the look only read");
    assert!(b.hear(looked).is_none());
    assert!(b.d.merging(b.id));
    let landed = b.trip();
    assert_eq!(b.main(), b.tip);
    assert_eq!(b.d.board.ticket(b.id).unwrap().column, "REVIEW", "the board has not heard");
    let r = b.hear(landed);
    assert!(matches!(r, Some(Response::Merge { outcome: MergeOutcome::Merged, .. })), "{r:?}");
    assert!(!b.d.merges.running());
    assert!(b.d.wt_agg[&b.id].merged);
    // Through REVIEW's `on_merged` and DONE's `requires_merge`.
    assert_eq!(b.d.board.ticket(b.id).unwrap().column, "DONE");
}

/// What was true as the merge began is asked again before anything moves.
#[test]
fn an_agent_that_starts_during_the_look_stops_the_merge() {
    let mut b = bed();
    b.d.hand_merge(b.id);
    let looked = b.trip();
    b.state(SessionState::Running);
    let why = detail(b.hear(looked));
    assert_eq!(why, "sessions still working — wait for them to finish");
    assert!(b.d.merges.take_due().is_none());
    assert_eq!(b.main(), b.base);
    b.state(SessionState::Idle { stop_reason: StopReason::EndTurn });
    let begun = b.d.hand_merge(b.id);
    let r = b.d.merge_to_end(begun);
    assert!(matches!(r, Response::Merge { outcome: MergeOutcome::Merged, .. }), "{r:?}");
}

/// The base moved under the look: nothing is minted, and the crown hears the
/// step that is next.
#[test]
fn a_base_that_moves_during_the_look_asks_for_a_rebase() {
    let mut b = bed();
    assert!(matches!(b.crown_merges(), Response::Provisioning));
    let looked = b.trip();
    crate::testrepo::commit(&b.repo, "c", "three", "main moves");
    let moved = b.main();
    assert!(b.hear(looked).is_none());
    let landed = b.trip();
    let r = b.hear(landed);
    assert!(
        matches!(&r, Some(Response::Err { message }) if message.contains("main moved — rebase first")),
        "{r:?}"
    );
    assert_eq!(b.main(), moved);
}

#[test]
fn a_merge_target_changed_during_the_look_lands_nothing() {
    let mut b = bed();
    b.d.hand_merge(b.id);
    let looked = b.trip();
    b.d.merge_into_moved();
    let r = b.hear(looked);
    assert!(
        matches!(&r, Some(Response::Err { message }) if message.contains("merge target changed")),
        "{r:?}"
    );
    assert_eq!(b.main(), b.base);
}

/// The crown came off its session while the branch was read.
#[test]
fn a_session_that_lost_the_crown_during_the_look_merges_nothing() {
    let mut b = bed();
    b.crown_merges();
    let looked = b.trip();
    b.d.board.crown = None;
    let r = b.hear(looked);
    assert!(matches!(r, Some(Response::Err { .. })), "{r:?}");
    assert_eq!(b.main(), b.base);
}

/// Words for the ticket wait for the merge, which would otherwise land under
/// the turn they begin.
#[test]
fn words_sent_during_a_merge_wait_in_the_queue() {
    let mut b = bed();
    b.d.hand_merge(b.id);
    let looked = b.trip();
    b.d.prompt_session(SeatKey::primary(b.id), "go on".into(), false, false, false, false, None);
    b.d.drain_queue();
    assert!(b.d.owed.is_empty(), "nothing typed");
    assert_eq!(b.d.queued.len(), 1);
    assert!(b.hear(looked).is_none(), "and they do not stop it");
    assert!(!b.d.standing_admission(b.id), "nor is its tree re-cut");
}

/// Requests keep the order they had while the writer made the merge, where
/// they would meet it; the rest of the board does not wait.
#[test]
fn only_what_would_meet_the_merge_waits_for_it() {
    let mut b = bed();
    let (id, other) = (b.id, b.d.board.crown.unwrap());
    let local = |command| envelope(Principal::Local, command);
    let crown = |command| envelope(Principal::Agent { session: b.crown }, command);
    let rename =
        |key: &str| Command::AgentRenameTicket { key: key.into(), title: "t".into(), seen: None };
    let waits = [
        local(Command::Shutdown),
        local(Command::PromoteMain),
        local(Command::MergeTicket { id: other }),
        local(Command::DeleteTicket { id, discard_worktree: false }),
        local(Command::MoveTicket { id, column: "TODO".into(), before: None }),
        // What can move the merge target under it (Setup, an import, and a
        // proposal that carries one).
        local(Command::ApplySetupLike {
            template: Default::default(),
            noun: "ticket".into(),
            merge_into: MergeInto::Branch("release".into()),
            workspace: WorkspaceStrategy::Worktree,
            agent_tools: Default::default(),
            like: mesimon_core::structure::Like {
                folder: "/elsewhere".into(),
                parts: Default::default(),
                digest: String::new(),
            },
            read: None,
        }),
        local(Command::ImportBoard {
            folder: "/elsewhere".into(),
            parts: Default::default(),
            digest: String::new(),
            read: None,
        }),
        // By its agent's session, and the sweeps that reach every ticket.
        local(Command::KillSession { id: b.worker }),
        local(Command::SleepSession { id: b.worker }),
        local(Command::ArchiveAll),
        local(Command::ReclaimAll),
        crown(Command::AgentMergeTicket { key: "T-9".into(), seen: None }),
        crown(rename("T-1")),
        envelope(
            Principal::Agent { session: b.worker },
            Command::AgentLowerHand {
                revision: None,
                operation: None,
                reason: None,
                id: "h".into(),
            },
        ),
    ];
    let goes = [
        local(Command::Snapshot),
        local(Command::OpenedTicket { id }),
        local(Command::KillSession { id: b.crown }),
        local(Command::RenameTicket { id: other, title: "t".into() }),
        local(Command::MoveTicket { id: other, column: "TODO".into(), before: None }),
        crown(Command::AgentListBoard),
        crown(rename("T-2")),
    ];
    assert!(!waits.iter().any(|e| b.d.waits_for_merge(e)), "no merge, no wait");
    b.d.hand_merge(id);
    for e in &waits {
        assert!(b.d.waits_for_merge(e), "{:?}", e.command);
    }
    for e in &goes {
        assert!(!b.d.waits_for_merge(e), "{:?}", e.command);
    }
}

/// A stamp minted after someone else changed the ticket would pass for a read
/// of that change.
#[test]
fn a_ticket_changed_under_the_merge_gives_the_crown_no_fresh_stamp() {
    for changed in [false, true] {
        let mut b = bed();
        let seen = b.d.seen_token(b.id);
        b.crown_merges();
        let looked = b.trip();
        assert!(b.hear(looked).is_none());
        let landed = b.trip();
        if changed {
            b.d.board.ticket_mut(b.id).unwrap().title = "a person's words".into();
        }
        let r = b.hear(landed);
        let Some(Response::AgentMerged { seen: fresh, .. }) = r else { panic!("{r:?}") };
        assert_eq!(fresh.is_none(), changed);
        assert_eq!(
            b.d.check_seen(SeatKey::primary(b.id), Some(&seen)).is_err(),
            changed,
            "the old one too"
        );
    }
}

/// The last sample had the branch behind and it no longer is (T-1183): the
/// crown's merge reads it again before it refuses, on the worker too.
#[test]
fn a_crown_s_merge_reads_a_branch_last_seen_behind_before_refusing_it() {
    for behind in [false, true] {
        let mut b = bed();
        b.d.wt_agg.get_mut(&b.id).unwrap().needs_rebase = true;
        if behind {
            crate::testrepo::commit(&b.repo, "c", "three", "main moves");
        }
        let main = b.main();
        let begun = b.crown_merges();
        assert!(matches!(begun, Response::Provisioning), "{begun:?}");
        let r = b.d.merge_to_end(begun);
        assert_eq!(matches!(r, Response::AgentMerged { seen: Some(_), .. }), !behind, "{r:?}");
        assert_eq!(b.main(), if behind { main } else { b.tip.clone() });
    }
}

/// The crown moved while git was landing: the merge stands, and it is not
/// marked as heard by a crown that did not make it.
#[test]
fn a_crown_that_moved_during_the_landing_has_not_heard_of_the_merge() {
    let mut b = bed();
    b.crown_merges();
    let looked = b.trip();
    assert!(b.hear(looked).is_none());
    let landed = b.trip();
    b.d.board.crown = None;
    let r = b.hear(landed);
    assert!(matches!(r, Some(Response::AgentMerged { seen: None, .. })), "{r:?}");
    assert_eq!(b.main(), b.tip);
    let heard = serde_json::to_value(b.d.crown_heard.get(SeatKey::primary(b.id))).unwrap();
    assert!(heard["told"].is_null(), "{heard}");
}

/// The board's sample can start after the fast-forward and land before the
/// merge does. Heard from it, the merge would be news to the crown that made it.
#[test]
fn a_flags_sample_beside_the_merge_does_not_tell_of_it_first() {
    let mut b = bed();
    b.d.hand_merge(b.id);
    let looked = b.trip();
    assert!(b.hear(looked).is_none());
    let queries = b.d.wt_queries(false, None);
    let landed = b.trip();
    let samples = worktree::compute_repo_flags(&queries);
    b.d.absorb_worktree_flags(samples, u64::MAX / 2, None);
    assert!(!b.d.wt_agg[&b.id].merged);
    b.hear(landed);
    assert!(b.d.wt_agg[&b.id].merged);
}

/// The train's candidate is judged again too, by its own rules: a person who
/// takes it off the train during the look keeps it off, and no refusal is
/// remembered against its tip.
#[test]
fn the_train_lets_a_candidate_go_that_is_no_longer_one() {
    let mut b = bed();
    // A pass waits until the board knows its default branch.
    b.d.base_branch = Some("main".into());
    let _client = b.arm();
    assert!(b.d.train_pass());
    assert!(!b.d.train_pass(), "one at a time");
    let looked = b.trip();
    b.d.board.ticket_mut(b.id).unwrap().manual_merge = true;
    assert!(b.hear(looked).is_none());
    assert!(!b.d.merges.running() && b.d.merges.take_due().is_none());
    assert_eq!(b.main(), b.base);
    assert!(b.d.train.refusal(b.id, &b.tip, &b.base).is_none());
    b.d.board.ticket_mut(b.id).unwrap().manual_merge = false;
    assert!(b.d.train_pass());
    b.d.merge_to_end(Response::Ok);
    assert_eq!(b.main(), b.tip);
}

/// A worker that died says nothing of its merge; the ticket and the merges
/// behind it are let go.
#[test]
fn a_worker_that_panics_ends_its_merge() {
    let mut b = bed();
    b.d.hand_merge(b.id);
    b.d.merges.take_due();
    assert!(detail(b.hear(Step::Failed)).contains("before it could say"));
    assert!(!b.d.merges.running());
    let begun = b.d.hand_merge(b.id);
    let r = b.d.merge_to_end(begun);
    assert!(matches!(r, Response::Merge { outcome: MergeOutcome::Merged, .. }), "{r:?}");
}

/// The barrier holds every road to the target, and a landing still does not
/// take one that moved for its own: the branch is on `main`, `release` lacks
/// it, and the card is not done.
#[test]
fn a_merge_target_changed_as_git_landed_leaves_the_card_where_it_was() {
    let mut b = bed();
    crate::testrepo::run(&b.repo, &["branch", "release"]);
    let landed = b.landing();
    let mut next = b.d.board.clone();
    next.merge_into = MergeInto::Branch("release".into());
    assert!(matches!(b.d.commit_structure(next), Response::Ok));
    let why = detail(b.hear(landed));
    assert!(why.contains("merged into main, and the merge target has changed"), "{why}");
    assert_eq!(b.main(), b.tip);
    assert_eq!(b.column(), "REVIEW");
    assert_eq!(b.records(), 0);
}

/// A daemon killed after git moved the base: the next one moves the card and
/// tells the agent, once, however often it is started again.
#[test]
fn a_merge_the_last_daemon_was_killed_in_is_finished_once() {
    let mut b = bed();
    b.notices();
    b.landing();
    assert_eq!((b.main(), b.column(), b.records()), (b.tip.clone(), "REVIEW", 1));
    b.killed();
    // It is a merge in hand again until git has been asked.
    let kill = envelope(Principal::Local, Command::KillSession { id: b.worker });
    assert!(b.d.merging(b.id) && b.d.waits_for_merge(&kill));
    b.d.merge_to_end(Response::Ok);
    assert_eq!(b.column(), "DONE");
    assert!(b.d.wt_agg[&b.id].merged);
    // Killed again before the notice went: it is still owed, the card not
    // moved a second time.
    b.d.board.ticket_mut(b.id).unwrap().column = "REVIEW".into();
    b.killed();
    assert!(!b.d.merges.running());
    b.poll(None);
    b.d.tick_merge_notices(now_ms());
    assert_eq!(b.records(), 1, "on disk until the bridge has it");
    let told = b.poll(None);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("has been merged into main"), "{told:?}");
    assert_eq!((b.column(), b.records()), ("REVIEW", 1), "until its receipt");
    b.killed();
    b.d.tick_merge_notices(now_ms());
    assert!(b.d.owed.is_empty(), "never a second");
    assert_eq!((b.records(), b.fed("merge_notice_unconfirmed")), (0, 1));
}

/// Killed before git moved anything: there is nothing to finish, and the
/// merge can be asked for again.
#[test]
fn a_merge_git_never_made_is_let_go_after_a_kill() {
    let mut b = bed();
    b.d.hand_merge(b.id);
    let looked = b.trip();
    assert!(b.hear(looked).is_none());
    let Some(Work::Land { legs, mut record, paths, .. }) = b.d.merges.take_due() else {
        panic!("a landing with its record")
    };
    record.aim(&legs);
    record.save(&paths).unwrap();
    b.killed();
    b.d.merge_to_end(Response::Ok);
    assert_eq!((b.main(), b.column(), b.records()), (b.base.clone(), "REVIEW", 0));
    b.d.wt_agg.insert(b.id, worktree::Aggregate { ahead: 1, ..Default::default() });
    let begun = b.d.hand_merge(b.id);
    let r = b.d.merge_to_end(begun);
    assert!(matches!(r, Response::Merge { outcome: MergeOutcome::Merged, .. }), "{r:?}");
    assert_eq!(b.records(), 0);
}

/// Without its record a merge is not made.
#[test]
fn a_merge_that_cannot_be_noted_moves_nothing() {
    let mut b = bed();
    std::fs::create_dir_all(&b.d.paths.state_dir).unwrap();
    std::fs::write(b.d.paths.merges_dir(), "in the way").unwrap();
    let begun = b.d.hand_merge(b.id);
    let r = b.d.merge_to_end(begun);
    assert!(detail(Some(r)).contains("could not note the merge"));
    assert_eq!((b.main(), b.column()), (b.base.clone(), "REVIEW"));
}

/// The hook set's notice is typed by a worker, and the merge stays in hand
/// until it is: a kill that waited for the merge must not beat the words.
#[test]
fn a_merge_is_in_hand_until_its_notice_is_typed_or_refused() {
    let mut b = bed();
    b.notices();
    b.d.board.sessions[0].road = Road::Hooks;
    let landed = b.landing();
    let r = b.hear(landed);
    assert!(matches!(r, Some(Response::Merge { notified: true, .. })), "{r:?}");
    let owed = &b.d.owed[&b.worker];
    assert!(owed.notice && owed.sent_at.is_none(), "owed, and no key yet");
    let kill = envelope(Principal::Local, Command::KillSession { id: b.worker });
    let stop = envelope(Principal::Local, Command::Shutdown);
    assert!(!b.d.merges.running());
    assert!(b.d.waits_for_merge(&kill) && b.d.waits_for_merge(&stop));
    // The bed's pane is no pane: the worker finds none, and that settles it.
    b.d.type_notices();
    assert!(b.d.owed.is_empty() && !b.d.waits_for_merge(&kill));
    b.d.forget_settled_notices();
    assert_eq!(b.records(), 0);
}

/// Down the mod a notice is its agent's when the mod reports it, and neither
/// as its frame is queued or handed out nor as the bridge asks for the next:
/// a kill waits, and the feed says nothing, until then.
#[test]
fn a_notice_down_the_mod_holds_a_kill_until_the_mod_reports_it() {
    // Queued before its bridge asks, or handed to one already waiting.
    for waiting in [false, true] {
        for (outcome, told, failed) in [("entered", 1, 0), ("dropped", 0, 1)] {
            let mut b = bed();
            b.notices();
            let landed = b.landing();
            let (tx, _rx) = channel();
            if waiting {
                let _ = b.d.mod_park_reply(bridge::Park::Next { session: b.worker }, tx);
            }
            let r = b.hear(landed);
            assert!(matches!(r, Some(Response::Merge { notified: true, .. })), "{r:?}");
            let kill = envelope(Principal::Local, Command::KillSession { id: b.worker });
            let stop = envelope(Principal::Local, Command::Shutdown);
            assert_eq!(b.left(), waiting, "left only where handed");
            assert!(b.d.waits_for_merge(&kill) && !b.d.waits_for_merge(&stop));
            if !waiting {
                assert_eq!(b.poll(None).len(), 1);
                assert!(b.left());
            }
            let frame = b.d.owed[&b.worker].frame.clone();
            assert!(b.poll(frame).is_empty());
            assert!(b.d.owed[&b.worker].taken && b.d.waits_for_merge(&kill), "not on its ack");
            assert_eq!((b.fed("merge_notified"), b.fed("merge_notice_failed")), (0, 0));
            b.report(outcome);
            assert!(!b.d.waits_for_merge(&kill));
            assert_eq!((b.fed("merge_notified"), b.fed("merge_notice_failed")), (told, failed));
        }
    }
}

/// A mod that took the frame and never reports holds a kill no longer than
/// the words' own window, and the feed does not say its agent was told.
#[test]
fn a_mod_that_never_reports_holds_a_kill_for_a_bounded_while() {
    let mut b = bed();
    b.notices();
    let landed = b.landing();
    b.hear(landed);
    assert_eq!(b.poll(None).len(), 1);
    let now = now_ms();
    let kept = &b.d.merges.kept[&b.id];
    assert!(kept.holds(now) && !kept.holds(now + INFLIGHT_MS + 1));
    // The kill that waited takes the pane, and the words owed to it.
    b.d.drop_owed(b.worker);
    b.d.tick_merge_notices(now);
    assert_eq!((b.fed("merge_notified"), b.fed("merge_notice_failed")), (0, 1));
    assert_eq!(b.records(), 0);
}

/// On a bound Codex the words leave with their own request, not with the
/// `/plan` ahead of them, and nothing waits for Codex's receipt.
#[test]
fn a_notice_to_a_bound_codex_leaves_with_its_own_request() {
    use crate::agents::codex::dispatch::{Action, Outcome};
    let mut b = bed();
    b.notices();
    let seat = &mut b.d.board.sessions[0];
    (seat.kind, seat.road, seat.codex_generation) = (SessionKind::Codex, Road::Hooks, Some(7));
    let bound = codex_input::Seat { generation: 7, thread: "thread".into(), ..Default::default() };
    b.d.codex_bound.insert(b.worker, bound);
    let landed = b.landing();
    b.hear(landed);
    let kill = envelope(Principal::Local, Command::KillSession { id: b.worker });

    assert!(b.d.dispatch_codex(b.worker, Action::Plan));
    assert!(!b.left(), "the words are still the board's");
    let plan = b.d.board.session(b.worker).unwrap().codex_dispatch.unwrap();
    b.d.board.sessions[0].codex_plan_owed = true;
    b.d.finish_codex_dispatch(b.worker, plan, Outcome::Planning);

    let start = Action::Start { text: "merged".into(), plan: false, expected_turn: None };
    assert!(b.d.waits_for_merge(&kill));
    assert!(b.d.dispatch_codex(b.worker, start));
    assert!(b.left() && !b.d.waits_for_merge(&kill));
}

/// The lock a tree had for its last session comes off on a worker, and one
/// that starts meanwhile is locked for again.
#[test]
fn a_tree_is_unlocked_off_the_writer() {
    for started in [false, true] {
        let mut b = bed();
        let tree = b.d.worktrees[&b.id].path.clone();
        crate::testrepo::run(&b.repo, &["worktree", "add", "-q", tree.to_str().unwrap(), "topic"]);
        let locked = |b: &Bed| b.repo.join(".git/worktrees/worker/locked").exists();
        b.d.lock_worktree(b.id, b.worker);
        assert!(!b.d.worktrees[&b.id].locked && b.d.locking.contains(&b.id), "a worker has it");
        b.hear_lock();
        assert!(locked(&b) && b.d.worktrees[&b.id].locked);
        b.state(SessionState::Exited { reason: ExitReason::Killed });
        let queries = b.d.wt_queries(false, None);
        b.d.absorb_worktree_flags(worktree::compute_repo_flags(&queries), u64::MAX / 2, None);
        assert!(b.d.worktrees[&b.id].locked && b.d.unlocking.contains(&b.id), "a worker has it");
        let released = loop {
            match b.rx.recv_timeout(Duration::from_secs(10)).unwrap() {
                Msg::WorktreeUnlocked(_, released) => break released,
                _ => continue,
            }
        };
        assert!(released == worktree::Unlocked::Whole && !locked(&b));
        if started {
            b.state(SessionState::Running);
        }
        b.d.board.ticket_mut(b.id).unwrap().workspace = Some(WorkspaceStrategy::Worktree);
        // A start waits: it would trust the lock that is coming off.
        assert_eq!(b.d.resolve_spawn_cwd(b.id), Ok(None));
        b.d.worktree_unlocked(b.id, released);
        assert!(!b.d.worktrees[&b.id].locked, "not on this thread");
        if started {
            b.hear_lock();
        }
        assert_eq!(b.d.resolve_spawn_cwd(b.id), Ok(Some(tree)));
        assert_eq!((b.d.worktrees[&b.id].locked, locked(&b)), (started, started));
        assert!(b.d.unlocking.is_empty());
    }
}

/// A start that waited for the lock to come off goes with the tree recorded
/// as it is, and its own lock is a worker's: also where git let go of some
/// repositories only, which is tried again where nothing started.
#[test]
fn a_start_after_an_unlock_is_locked_for_off_the_writer() {
    use worktree::Unlocked::{Torn, Whole};
    for end in [Whole, Torn] {
        let mut b = bed();
        let tree = b.d.worktrees[&b.id].path.clone();
        crate::testrepo::run(&b.repo, &["worktree", "add", "-q", tree.to_str().unwrap(), "topic"]);
        let locked = b.repo.join(".git/worktrees/worker/locked");
        b.state(SessionState::Exited { reason: ExitReason::Killed });
        b.d.board.ticket_mut(b.id).unwrap().workspace = Some(WorkspaceStrategy::Worktree);
        b.d.worktrees.get_mut(&b.id).unwrap().locked = true;
        b.d.unlocking.insert(b.id);
        b.d.worktree_unlocked(b.id, end);
        assert!(!b.d.worktrees[&b.id].locked, "{end:?}: what git left is what is recorded");
        let queries = b.d.wt_queries(false, None);
        b.d.absorb_worktree_flags(worktree::compute_repo_flags(&queries), u64::MAX / 2, None);
        assert_eq!(b.d.unlocking.contains(&b.id), end == Torn, "tried again");

        b.d.unlocking.insert(b.id);
        b.d.pending_spawns.push(PendingSpawn {
            ticket: b.id,
            helper: None,
            kind: SessionKind::Bash,
            submit_prompt: false,
            prompt: None,
            source: SpawnSource::Ordinary,
            plan: false,
        });
        b.d.worktree_unlocked(b.id, end);
        let started = b.d.board.sessions.last().unwrap();
        assert!(started.kind == SessionKind::Bash && started.state.is_live());
        assert!(!b.d.worktrees[&b.id].locked && b.d.locking.contains(&b.id), "a worker's");
        b.hear_lock();
        assert!(b.d.worktrees[&b.id].locked && locked.exists());
        assert!(b.d.locking.is_empty() && b.d.torn_locks.is_empty());
        let _ = b.d.backend.kill_server();
    }
}

fn writable(dir: &std::path::Path, yes: bool) {
    use std::os::unix::fs::PermissionsExt;
    let mode = if yes { 0o755 } else { 0o555 };
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// The branch goes on inside git's own `post-merge`: the gate answers by the
/// worker's reading, and with no repository left there it asks git nothing.
#[test]
fn a_branch_that_goes_on_during_the_landing_is_judged_without_git() {
    use std::os::unix::fs::PermissionsExt;
    let mut b = bed();
    let hook = b.repo.join(".git/hooks/post-merge");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    let script = "#!/bin/sh\ngit update-ref refs/heads/topic \
                  $(git commit-tree -p topic -m more topic^{tree})\n";
    std::fs::write(&hook, script).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let landed = b.landing();
    assert_eq!(b.main(), b.tip);
    assert_ne!(worktree::branch_tip(&b.repo, "topic"), b.tip, "it went on");
    std::fs::rename(b.repo.join(".git"), b.repo.join("gone")).unwrap();
    let r = b.hear(landed);
    assert!(matches!(r, Some(Response::Merge { outcome: MergeOutcome::Merged, .. })), "{r:?}");
    assert_eq!(b.column(), "REVIEW");
    let why = b.d.column_gate(b.id, "DONE");
    b.d.feed.flush().unwrap();
    let log = std::fs::read_to_string(b.d.paths.activity_log()).unwrap();
    assert!(log.contains("it has commits since that merge"), "{why:?} {log}");
}

/// A box not drawn yet is the worker's to read again: the words are never
/// parked for the tick, which would type them on the writer.
#[test]
fn a_young_pane_s_notice_stays_with_its_worker() {
    for drawn in [true, false] {
        let mut b = bed();
        b.notices();
        let seat = &mut b.d.board.sessions[0];
        (seat.road, seat.launched_at) = (Road::Hooks, Some(now_ms()));
        b.state(SessionState::Idle { stop_reason: StopReason::Unknown });
        let landed = b.landing();
        b.hear(landed);
        let (id, receipt) = b.d.merges.take_notices().pop().unwrap().names();
        let read = |lines: &[&str]| PaneRead {
            clients: PaneClients::Away,
            screen: Some(mesimon_backend_tmux::InputScreen {
                lines: lines.iter().map(|l| l.to_string()).collect(),
                cursor: (lines.len() > 1).then_some((2, 1)),
            }),
        };
        let kill = envelope(Principal::Local, Command::KillSession { id });
        assert_eq!(b.d.notice_seen(id, receipt, read(&["starting"])), Permit::ReadAgain);
        let later = now_ms() + INFLIGHT_MS + 1;
        b.d.settle_owed(later);
        b.d.tick_merge_notices(later);
        let owed = &b.d.owed[&id];
        assert!(owed.parked.is_none() && owed.next_press.is_none() && owed.sent_at.is_none());
        assert!(b.d.waits_for_merge(&kill), "however long it takes");
        assert_eq!(b.fed("merge_notified"), 0, "not said to be in");
        if drawn {
            let rule = "─".repeat(40);
            let screen = read(&[&rule, "❯ ", &rule]);
            assert_eq!(b.d.notice_seen(id, receipt, screen), Permit::Type);
            assert!(b.d.owed[&id].sent_at.is_some());
            b.d.notice_pasted(id, receipt, Ok(()));
            assert_eq!(b.fed("merge_notified"), 1);
        } else {
            b.d.owed.get_mut(&id).unwrap().ready_by = Some(1);
            assert_eq!(b.d.notice_seen(id, receipt, read(&["starting"])), Permit::Leave);
            assert!(b.d.board.session(id).unwrap().unsent.is_some());
            assert_eq!(b.fed("merge_notified"), 0);
        }
        assert!(!b.d.waits_for_merge(&kill));
    }
}

/// With an earlier record it cannot read, the board has no way to finish a
/// merge it is killed in, so it makes none until the file is gone.
#[test]
fn a_record_that_cannot_be_read_stops_its_ticket_s_merges() {
    for text in [r#"{"schema_version": 999}"#, "{\"schema_ver"] {
        let mut b = bed();
        std::fs::create_dir_all(b.d.paths.merges_dir()).unwrap();
        let file = b.d.paths.merges_dir().join(format!("{}.json", b.id));
        std::fs::write(&file, text).unwrap();
        // Set aside by one daemon, it stands in the way of the next too.
        load_merges(&b.d.paths);
        let (records, _, barred) = load_merges(&b.d.paths);
        assert!(records.is_empty());
        let left = barred[&b.id].clone();
        b.d.restore_merges(records, barred);
        let begun = b.d.hand_merge(b.id);
        let why = detail(Some(b.d.merge_to_end(begun)));
        assert!(why.contains(left.to_str().unwrap()), "{why}");
        assert_eq!((b.main(), b.column()), (b.base.clone(), "REVIEW"));
        std::fs::remove_file(left).unwrap();
        let begun = b.d.hand_merge(b.id);
        let r = b.d.merge_to_end(begun);
        assert!(matches!(r, Response::Merge { outcome: MergeOutcome::Merged, .. }), "{r:?}");
    }
}

/// The disk stops taking records once git has landed: nothing is said to the
/// agent before one stands, and then it is said once, by this daemon or by
/// the next.
#[test]
fn a_merge_whose_record_cannot_be_saved_tells_its_agent_once_and_later() {
    for killed in [false, true] {
        let mut b = bed();
        b.notices();
        let landed = b.landing();
        let merges = b.d.paths.merges_dir();
        writable(&merges, false);
        let r = b.hear(landed);
        assert!(
            matches!(&r, Some(Response::Merge { outcome: MergeOutcome::Merged, notified: false, detail })
                if detail.contains("once its disk takes it")),
            "{r:?}"
        );
        assert_eq!(b.column(), "DONE");
        let now = now_ms();
        assert!(b.told_at(now + 2 * 5_001).is_empty(), "still no record");
        assert_eq!(b.records(), 1);
        writable(&merges, true);
        if killed {
            b.killed();
            b.poll(None);
        }
        let told = b.told_at(now + 4 * 5_001);
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(b.fed("merge_ticket"), 1);
        b.killed();
        assert!(b.told_at(now + 8 * 5_001).is_empty());
        assert_eq!(b.fed("merge_ticket"), 1);
    }
}

/// The same for the record's last step, as the words are about to leave.
#[test]
fn a_notice_leaves_only_once_its_record_says_so() {
    let mut b = bed();
    b.notices();
    let landed = b.landing();
    b.hear(landed);
    let merges = b.d.paths.merges_dir();
    writable(&merges, false);
    assert!(b.poll(None).is_empty());
    assert!(b.d.owed.is_empty(), "taken back");
    let now = now_ms();
    assert!(b.told_at(now + 5_001).is_empty());
    writable(&merges, true);
    let told = b.told_at(now + 3 * 5_001);
    assert_eq!(told.len(), 1, "{told:?}");
}

/// The disk refuses the record as the worker is about to type: the ticket is
/// held until it takes it, so a kill cannot take the pane the words are for.
#[test]
fn a_notice_the_disk_holds_up_holds_its_ticket() {
    let mut b = bed();
    b.notices();
    b.d.board.sessions[0].road = Road::Hooks;
    b.state(SessionState::Idle { stop_reason: StopReason::EndTurn });
    let landed = b.landing();
    b.hear(landed);
    let rule = "─".repeat(40);
    let read = || PaneRead {
        clients: PaneClients::Away,
        screen: Some(mesimon_backend_tmux::InputScreen {
            lines: vec![rule.clone(), "❯ ".into(), rule.clone()],
            cursor: Some((2, 1)),
        }),
    };
    let kill = envelope(Principal::Local, Command::KillSession { id: b.worker });
    let stop = envelope(Principal::Local, Command::Shutdown);
    let merges = b.d.paths.merges_dir();
    writable(&merges, false);
    let (id, receipt) = b.d.merges.take_notices().pop().unwrap().names();
    assert_eq!(b.d.notice_seen(id, receipt, read()), Permit::Leave);
    assert!(b.d.owed.is_empty() && b.d.waits_for_merge(&kill));
    assert!(!b.d.waits_for_merge(&stop), "the next daemon has the record");
    let now = now_ms();
    // At a turn or not, for as long as the disk takes nothing.
    b.state(SessionState::Running);
    b.d.tick_merge_notices(now + 5_001);
    assert!(b.d.waits_for_merge(&kill));
    b.state(SessionState::Idle { stop_reason: StopReason::EndTurn });
    b.d.tick_merge_notices(now + 2 * 5_001);
    assert!(b.d.waits_for_merge(&kill) && b.d.merges.take_notices().is_empty());

    writable(&merges, true);
    b.d.tick_merge_notices(now + 4 * 5_001);
    let (id, receipt) = b.d.merges.take_notices().pop().expect("the notice").names();
    assert!(b.d.waits_for_merge(&kill));
    assert_eq!(b.d.notice_seen(id, receipt, read()), Permit::Type);
    b.d.notice_pasted(id, receipt, Ok(()));
    assert!(!b.d.waits_for_merge(&kill));
    assert_eq!(b.fed("merge_notified"), 1);
}

/// Git fails as the landed branch is read for the card's move: that is no
/// refusal, so the card, the record and the notice wait for its answer.
#[test]
fn a_git_that_fails_after_the_landing_leaves_the_move_owed() {
    let mut b = bed();
    b.notices();
    let Step::Landed { outcome, samples, took, record, .. } = b.landing() else { panic!() };
    let (git, gone) = (b.repo.join(".git"), b.repo.join("gone"));
    std::fs::rename(&git, &gone).unwrap();
    let reads = b.d.branch_query(b.id).unwrap().read(true);
    std::fs::rename(&gone, &git).unwrap();
    b.hear(Step::Landed { outcome, reads, samples, took, record });
    assert_eq!((b.column(), b.records()), ("REVIEW", 1));
    assert!(b.d.owed.is_empty());
    let told = b.told_at(now_ms() + 5_001);
    assert_eq!((b.column(), told.len()), ("DONE", 1), "{told:?}");
}

/// Recovery's notice is still owed when git has been asked: what would meet
/// the merge goes on waiting, and the words name the base it went into.
#[test]
fn a_recovered_merge_holds_its_ticket_until_its_agent_has_heard() {
    let mut b = bed();
    b.notices();
    crate::testrepo::run(&b.repo, &["branch", "release"]);
    b.landing();
    b.killed();
    b.d.merge_to_end(Response::Ok);
    assert_eq!(b.column(), "DONE");
    let (kill, import, phone) = colliding(&b);
    assert!(!b.d.merges.running());
    assert!(b.d.waits_for_merge(&kill) && b.d.waits_for_merge(&import));
    assert!(b.d.phone_waits_for_merge("p", &phone));
    let stop = envelope(Principal::Local, Command::Shutdown);
    assert!(!b.d.waits_for_merge(&stop), "the next daemon has the record");
    let mut next = b.d.board.clone();
    next.merge_into = MergeInto::Branch("release".into());
    assert!(matches!(b.d.commit_structure(next), Response::Ok));
    b.poll(None);
    let told = b.told_at(now_ms());
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("has been merged into main"), "{told:?}");
    assert!(!b.d.waits_for_merge(&kill) && !b.d.phone_waits_for_merge("p", &phone));
}

/// An agent at a turn hears of the merge after it, and is not kept from a
/// person's hand until then.
#[test]
fn an_agent_at_work_after_a_restart_is_not_held_for_its_notice() {
    let mut b = bed();
    b.notices();
    b.landing();
    b.killed();
    b.d.merge_to_end(Response::Ok);
    b.state(SessionState::Running);
    b.d.tick_merge_notices(now_ms());
    let kill = envelope(Principal::Local, Command::KillSession { id: b.worker });
    assert!(!b.d.waits_for_merge(&kill));
    assert_eq!(b.records(), 1, "still owed");
}

/// The card's own move is refused by the disk: the merge is not over, and is
/// finished once the disk takes it, by this daemon or by the next.
#[test]
fn a_card_that_cannot_be_saved_keeps_its_merge_until_it_can() {
    for killed in [false, true] {
        let mut b = bed();
        b.notices();
        let ticket = b.d.board.ticket(b.id).unwrap().clone();
        store::save_ticket(&b.d.paths, &ticket).unwrap();
        let dir = store::ticket_path(&b.d.paths, "T-1").parent().unwrap().to_owned();
        let landed = b.landing();
        writable(&dir, false);
        let r = b.hear(landed);
        assert!(matches!(r, Some(Response::Merge { notified: false, .. })), "{r:?}");
        let now = now_ms();
        assert!(b.told_at(now + 5_001).is_empty());
        assert_eq!((b.column(), b.records()), ("REVIEW", 1));
        // It is a merge in hand all that while, for all but a stop, and the
        // base it went into is the one on record.
        let (kill, import, phone) = colliding(&b);
        assert!(!b.d.merges.running());
        assert!(b.d.waits_for_merge(&kill) && b.d.waits_for_merge(&import));
        assert!(b.d.phone_waits_for_merge("p", &phone));
        assert!(!b.d.waits_for_merge(&envelope(Principal::Local, Command::Shutdown)));
        crate::testrepo::run(&b.repo, &["branch", "release", &b.base]);
        b.d.board.merge_into = MergeInto::Branch("release".into());
        writable(&dir, true);
        if killed {
            b.killed();
            b.poll(None);
        }
        let told = b.told_at(now + 3 * 5_001);
        assert_eq!((b.column(), told.len()), ("DONE", 1), "{told:?}");
        assert!(told[0].contains("has been merged into main"), "{told:?}");
        assert!(!b.d.waits_for_merge(&kill) && !b.d.phone_waits_for_merge("p", &phone));
        assert_eq!(b.fed("merge_ticket"), 1);
    }
}

/// A git that fails is not a git that says no: the record stays, and its
/// merge is finished, or let go, once git answers.
#[test]
fn a_merge_git_cannot_be_asked_about_is_asked_again() {
    for made in [true, false] {
        let mut b = bed();
        b.notices();
        b.landing();
        if !made {
            crate::testrepo::run(&b.repo, &["reset", "-q", "--hard", &b.base]);
        }
        b.killed();
        let (git, gone) = (b.repo.join(".git"), b.repo.join("gone"));
        std::fs::rename(&git, &gone).unwrap();
        b.d.merge_to_end(Response::Ok);
        assert_eq!((b.column(), b.records()), ("REVIEW", 1), "kept");
        let (kill, ..) = colliding(&b);
        assert!(!b.d.merges.running() && b.d.waits_for_merge(&kill));
        // It may be long: the ticket is not held for good.
        *b.d.merges.unread.get_mut(&b.id).unwrap() = 1;
        assert!(!b.d.waits_for_merge(&kill));
        std::fs::rename(&gone, &git).unwrap();
        let told = b.told_at(now_ms() + 5_001);
        assert_eq!(told.len(), usize::from(made), "{told:?}");
        assert_eq!(b.column(), if made { "DONE" } else { "REVIEW" });
        assert_eq!(b.records(), usize::from(made), "until its receipt");
        assert!(b.d.merges.unread.is_empty());
    }
}

/// The notice turned on or off while git was in it: the record and the
/// delivery go by one answer, so a kill finds a record for every notice due.
#[test]
fn a_notice_switched_during_the_landing_is_decided_once() {
    for on in [true, false] {
        let mut b = bed();
        b.notices();
        let pref = |b: &Bed, on: bool| {
            let text = format!(r#"{{"merge_train_notice": {on}}}"#);
            std::fs::write(b.d.paths.prefs_file(), text).unwrap();
        };
        pref(&b, !on);
        let landed = b.landing();
        pref(&b, on);
        let r = b.hear(landed);
        assert!(matches!(&r, Some(Response::Merge { notified, .. }) if *notified == on), "{r:?}");
        assert_eq!((b.records(), b.d.owed.len()), (usize::from(on), usize::from(on)));
        b.killed();
        assert_eq!(b.told_at(now_ms()).len(), usize::from(on));
    }
}
