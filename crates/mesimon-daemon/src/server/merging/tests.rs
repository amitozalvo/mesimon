use super::*;
use queued_person_push_tests::{daemon, worker_ticket};
use std::sync::mpsc::Receiver;

/// A crown (`T-2`) and its worker (`T-1`) on a branch one commit ahead.
struct Bed {
    d: Daemon,
    _rx: Receiver<Msg>,
    _dir: tempfile::TempDir,
    repo: std::path::PathBuf,
    id: ulid::Ulid,
    worker: uuid::Uuid,
    crown: uuid::Uuid,
    base: String,
    tip: String,
}

fn bed() -> Bed {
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
    Bed { d, _rx: rx, _dir: dir, repo, id, worker, crown, base, tip }
}

impl Bed {
    fn main(&self) -> String {
        worktree::branch_tip(&self.repo, "main")
    }

    /// Run the trip that is due and hand it back, not yet heard.
    fn trip(&mut self) -> Step {
        self.d.merges.take_due().expect("a trip is due").run()
    }

    fn hear(&mut self, step: Step) -> Option<Response> {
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
    b.d.prompt_session(b.id, "go on".into(), false, false, false, false, None);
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
        assert_eq!(b.d.check_seen(b.id, Some(&seen)).is_err(), changed, "the old one too");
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
    let heard = serde_json::to_value(b.d.crown_heard.get(&b.id)).unwrap();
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
