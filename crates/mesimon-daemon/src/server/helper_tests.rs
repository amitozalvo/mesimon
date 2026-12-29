//! One ticket with its primary agent and named helpers (T-2032): each keeps
//! its own turns, words, hands, tier and reservations, and only the primary's
//! turn edges move the ticket.

use super::crownask::ledger_tests::{bed, Bed};
use super::crownwake::{Said, ToldHand, WakeCause};
use super::*;
use mesimon_core::helper::HelperDef;
use mesimon_core::tier::Tier;

mod authority;
mod bound;
mod crown;
mod outside;
mod settings;
mod starts;
mod words;

const REVIEW: uuid::Uuid = uuid::Uuid::from_u128(0x2032);
const AUDIT: uuid::Uuid = uuid::Uuid::from_u128(0x2033);

fn end_turn() -> SessionState {
    SessionState::Idle { stop_reason: StopReason::EndTurn }
}

fn edge(from: SessionState, to: SessionState) -> Change {
    Change {
        from,
        to,
        attention_added: false,
        automatic_prompt: false,
        confidence: Confidence::High,
    }
}

/// `bed` with the machine's tiers `opus` and `fable`, the ticket on `opus`,
/// the board's helpers Review and Audit, and the crown having started the
/// primary.
fn helper_bed(name: &str) -> Bed {
    let mut b = bed(name);
    b.d.machine_tiers.value.tiers = ["opus", "fable"]
        .map(|id| Tier {
            id: id.into(),
            name: id.into(),
            model: id.into(),
            ..Tier::builtin(AgentProvider::ClaudeCode)
        })
        .into();
    b.d.board.helpers = ["Review", "Audit"]
        .map(|name| HelperDef { id: name.into(), name: name.into(), text: "Look.".into() })
        .into();
    b.d.board.ticket_mut(b.worker).unwrap().tier = Some("opus".into());
    b.d.board.sessions[0].started_by = Some(b.crown);
    b.d.board.sessions[0].tier = "opus".into();
    // The daemon saves them off the writer, through the temp file `save_board`
    // uses: only the test writes them here.
    b.d.sessions_barred = true;
    b
}

fn slot(session: uuid::Uuid, role: &str, tier: &str) -> HelperSlot {
    HelperSlot { session, role: role.into(), tier: tier.into(), def: None }
}

/// The crown's helper `role` on the worker's ticket, on `fable`, listed
/// before the primary.
fn seat_helper(b: &mut Bed, id: uuid::Uuid, role: &str, state: SessionState) -> SeatKey {
    let mut rec = b.d.board.sessions[0].clone();
    rec.id = id;
    rec.role = Some(role.into());
    rec.tier = "fable".into();
    rec.active_tier = b.d.tier_book().get("fable").as_ref().map(Into::into);
    rec.pane_key = Some(format!("100:%{}", id.as_u128()));
    rec.set_state(state);
    let key = rec.seat_key();
    b.d.board.sessions.insert(0, rec);
    key
}

fn queued(b: &Bed, session: uuid::Uuid, seat: QueuedSeat) -> QueuedAsk {
    let rec = b.d.board.session(session);
    let helper = match &seat {
        QueuedSeat::Start(_, slot) => slot.clone(),
        _ => rec.and_then(HelperSlot::of),
    };
    QueuedAsk {
        recipient: None,
        staged_at: None,
        ticket: b.worker,
        helper,
        seat,
        cwd: b.d.board.sessions[0].cwd.clone(),
        text: "look again".into(),
        queued_at: now_ms(),
        queued_order: next_delivery_order(),
        by: None,
        wakes_for: None,
        sends: false,
        accept_plan: false,
        send_on_accept: false,
        held: None,
        plan: false,
        deliver: Deliver::Idle,
        from_board: None,
        board_relaunch: false,
    }
}

/// Words waiting for the primary and for the reviewer.
fn queue_for_both(b: &mut Bed) {
    for id in [b.seat, REVIEW] {
        let q = queued(b, id, QueuedSeat::Pane(id));
        b.d.queued.push(q);
    }
}

fn mark(by: uuid::Uuid, reason: &str) -> mesimon_core::board::Raised {
    let by = format!("agent:{by}");
    mesimon_core::board::Raised { at: now_iso(), by, reason: reason.into(), for_crown: true }
}

fn causes(b: &Bed, seat: impl Into<SeatKey>) -> Vec<WakeCause> {
    let seat = seat.into();
    b.d.crown_wakes.iter().filter(|w| w.worker == seat).map(|w| w.cause).collect()
}

/// Row 1. The helper's turn ends while the primary is mid-turn on the
/// crown's ask: the helper's answer is told and everything of the primary's,
/// the card included, stays as it was until the primary's own end.
#[test]
fn a_helpers_turn_end_settles_only_the_helper() {
    let mut b = helper_bed("turn-end");
    b.d.board.column_mut("TODO").unwrap().settings.on_done = Some("REVIEW".into());
    let helper = seat_helper(&mut b, REVIEW, "Review", SessionState::Running);
    let asked = |ask, crown| TurnAsk::Asked { crown, ask: ulid::Ulid(ask), said: Said::Handed };
    let (mine, theirs) = (asked(71, b.crown), asked(72, b.crown));
    b.d.turn_asks.insert(SeatKey::primary(b.worker), mine);
    b.d.turn_asks.insert(helper, theirs);
    b.d.turns_open.insert(SeatKey::primary(b.worker));
    b.d.turns_open.insert(helper);
    let told = ToldHand { id: None, reason: "which key?".into(), told_ms: 7 };
    b.d.crown_hands.insert(SeatKey::primary(b.worker), told);
    b.d.open_work_round(b.worker, b.seat);
    let round = b.d.board.ticket(b.worker).unwrap().work_counts.clone();
    b.d.train.record_ask(b.worker, "base".into(), false, 1, true, Instant::now());

    b.d.apply_change(REVIEW, &edge(SessionState::Running, end_turn()), None, None);

    assert!(b.d.turn_asks.get(helper).is_none() && !b.d.turns_open.contains(helper));
    assert_eq!(causes(&b, helper), [WakeCause::Answered], "its answer is told");
    assert_eq!(b.d.turn_asks.get(SeatKey::primary(b.worker)), Some(&mine));
    assert!(
        b.d.turns_open.contains(SeatKey::primary(b.worker))
            && b.d.crown_hands.contains_key(SeatKey::primary(b.worker))
    );
    assert!(causes(&b, SeatKey::primary(b.worker)).is_empty());
    let ticket = b.d.board.ticket(b.worker).unwrap();
    assert_eq!((ticket.column.as_str(), &ticket.work_counts), ("TODO", &round));
    assert!(!b.d.train.asked()[&b.worker].turn_over, "the train still waits for the primary");

    b.d.apply_change(b.seat, &edge(SessionState::Running, end_turn()), None, None);
    assert!(
        b.d.turn_asks.get(SeatKey::primary(b.worker)).is_none()
            && !b.d.turns_open.contains(SeatKey::primary(b.worker))
    );
    assert!(b.d.train.asked()[&b.worker].turn_over);
    assert_eq!(b.d.board.ticket(b.worker).unwrap().column, "REVIEW", "the primary's end moves it");
}

/// Row 1. Every road to a move reads whose work it is: a helper's `!` line
/// arrives by the pane sample, not by a turn's edge.
#[test]
fn a_helpers_work_never_moves_the_ticket() {
    let mut b = helper_bed("moves");
    b.d.board.column_mut("TODO").unwrap().settings.on_working = Some("IN PROGRESS".into());
    seat_helper(&mut b, REVIEW, "Review", SessionState::Running);
    let column = |b: &Bed| b.d.board.ticket(b.worker).unwrap().column.clone();
    b.d.auto_move(b.worker, REVIEW, &SessionState::Running, Confidence::High);
    assert_eq!(column(&b), "TODO");
    b.d.auto_move(b.worker, b.seat, &SessionState::Running, Confidence::High);
    assert_eq!(column(&b), "IN PROGRESS");
}

/// Row 1. The other way round: the primary's end leaves the helper's turn.
#[test]
fn the_primarys_turn_end_leaves_a_helpers_turn_open() {
    let mut b = helper_bed("primary-end");
    let helper = seat_helper(&mut b, REVIEW, "Review", SessionState::Running);
    let ask = TurnAsk::Crown(b.crown);
    b.d.turn_asks.insert(helper, ask);
    b.d.turns_open.insert(helper);
    b.d.turns_open.insert(SeatKey::primary(b.worker));
    b.d.apply_change(b.seat, &edge(SessionState::Running, end_turn()), None, None);
    assert!(!b.d.turns_open.contains(SeatKey::primary(b.worker)));
    assert!(b.d.turns_open.contains(helper));
    assert_eq!(b.d.turn_asks.get(helper), Some(&ask));
    assert!(causes(&b, helper).is_empty());
}

/// Row 1. Parking a helper takes its own turn, mark and words, and none of
/// the primary's.
#[test]
fn parking_a_helper_clears_nothing_of_the_primarys() {
    let mut b = helper_bed("park");
    let helper = seat_helper(&mut b, REVIEW, "Review", end_turn());
    for seat in [SeatKey::primary(b.worker), helper] {
        b.d.turns_open.insert(seat);
    }
    let mark = |session: uuid::Uuid| mesimon_core::board::Raised {
        at: "@1".into(),
        by: format!("agent:{session}"),
        reason: "which key?".into(),
        for_crown: true,
    };
    let t = b.d.board.ticket_mut(b.worker).unwrap();
    t.set_mark(SeatKey::primary(b.worker), Some(mark(b.seat)));
    t.set_mark(helper, Some(mark(REVIEW)));
    queue_for_both(&mut b);

    b.d.park_record(REVIEW, now_ms(), Park::Deliberate);
    b.d.sweep_queue();

    let t = b.d.board.ticket(b.worker).unwrap();
    assert!(t.mark_of(helper).is_none(), "its own hand came down");
    assert!(t.mark_of(SeatKey::primary(b.worker)).is_some(), "the primary's stands");
    assert!(
        !b.d.turns_open.contains(helper) && b.d.turns_open.contains(SeatKey::primary(b.worker))
    );
    let left: Vec<_> = b.d.queued.iter().map(QueuedAsk::key).collect();
    assert_eq!(left, [SeatKey::primary(b.worker)]);
}

/// Row 1. Each agent of a ticket raises its own mark for the crown.
#[test]
fn a_helpers_hand_stands_beside_the_primarys() {
    let mut b = helper_bed("hands");
    let helper = seat_helper(&mut b, REVIEW, "Review", SessionState::Running);
    for (session, words) in [(b.seat, "which key?"), (REVIEW, "which file?")] {
        let raised = b.d.agent_raise_hand(&Principal::Agent { session }, b.worker, words);
        assert!(matches!(raised, Response::AgentRaised { .. }), "{raised:?}");
    }
    let reason = |b: &Bed, seat: SeatKey| {
        b.d.board.ticket(b.worker).unwrap().mark_of(seat).map(|r| r.reason.clone())
    };
    assert_eq!(reason(&b, SeatKey::primary(b.worker)).as_deref(), Some("which key?"));
    assert_eq!(reason(&b, helper).as_deref(), Some("which file?"));
    assert_eq!(causes(&b, helper), [WakeCause::Raised]);
    assert_eq!(causes(&b, SeatKey::primary(b.worker)), [WakeCause::Raised]);
    b.d.lower_hand_of(REVIEW);
    assert_eq!(reason(&b, helper), None);
    assert_eq!(reason(&b, SeatKey::primary(b.worker)).as_deref(), Some("which key?"));
}

/// Row 2. The budget counts seats, not tickets, and spares only the seat
/// being woken.
#[test]
fn a_helper_takes_its_own_place_in_the_crowns_budget() {
    let mut b = helper_bed("budget");
    b.d.board.crown_budget = 1;
    let helper = SeatKey::helper(b.worker, REVIEW);
    let refused = b.d.crown_budget_refusal(helper).unwrap();
    assert!(refused.contains("(T-2)"), "the primary holds the one seat: {refused}");
    assert_eq!(
        b.d.crown_budget_refusal(SeatKey::primary(b.worker)),
        None,
        "waking the primary itself"
    );

    // The primary asleep, a helper's start reserved behind the worktree.
    b.d.board.sessions[0].set_state(SessionState::Sleeping);
    assert_eq!(b.d.crown_budget_refusal(helper), None);
    b.d.pending_spawns.push(PendingSpawn {
        ticket: b.worker,
        helper: Some(slot(REVIEW, "Review", "fable")),
        kind: SessionKind::Claude,
        submit_prompt: true,
        prompt: None,
        source: SpawnSource::Crown(b.crown),
        plan: false,
    });
    let refused = b.d.crown_budget_refusal(SeatKey::primary(b.worker)).unwrap();
    assert!(refused.contains("(T-2 Review ∙ fable)"), "{refused}");
    assert_eq!(b.d.crown_budget_refusal(helper), None, "the reservation's own start");
    assert!(b.d.crown_budget_refusal(SeatKey::helper(b.worker, AUDIT)).is_some());

    // Two awake on one ticket are two.
    b.d.pending_spawns.clear();
    b.d.board.sessions[0].set_state(SessionState::Running);
    seat_helper(&mut b, REVIEW, "Review", SessionState::Running);
    b.d.board.crown_budget = 2;
    assert!(b.d.crown_budget_refusal(SeatKey::primary(ulid::Ulid(3))).is_some());
}

/// Row 3. A helper launches on its own record's tier, a removed one as it
/// last ran; the ticket's pick is the primary's alone.
#[test]
fn a_helper_wakes_on_its_own_tier() {
    let mut b = helper_bed("tier");
    seat_helper(&mut b, REVIEW, "Review", SessionState::Sleeping);
    let model = |b: &Bed, id| {
        let pick = bridge::Pick {
            road: Road::Hooks,
            folder: None,
            hook_set: crate::hook_settings::HookSet::Full,
        };
        let cwd = std::path::Path::new("/r");
        b.d.launch_context(id, b.worker, SessionKind::Claude, cwd, false, &pick).tier.model
    };
    assert_eq!((model(&b, REVIEW).as_str(), model(&b, b.seat).as_str()), ("fable", "opus"));
    b.d.apply_ticket_tier(b.worker, None).unwrap();
    assert_eq!(model(&b, REVIEW), "fable");

    b.d.machine_tiers.value.tiers.retain(|t| t.id != "fable");
    assert_eq!(model(&b, REVIEW), "fable", "removed: what it last ran");
    b.d.stamp_tier(REVIEW);
    assert_eq!(b.d.board.session(REVIEW).unwrap().tier, "fable", "and the same slot");
}

/// Row 3. A switch moves the helper's record, never the ticket's pick, and
/// never onto a slot taken or reserved.
#[test]
fn a_helpers_tier_switch_refuses_a_taken_slot() {
    let mut b = helper_bed("tier-switch");
    seat_helper(&mut b, REVIEW, "Review", end_turn());
    let twin = uuid::Uuid::from_u128(0x2034);
    seat_helper(&mut b, twin, "Review", end_turn());
    b.d.board.sessions[0].tier = "opus".into();
    seat_helper(&mut b, AUDIT, "Audit", end_turn());

    let taken = b.d.apply_helper_tier(REVIEW, "opus").unwrap_err();
    assert_eq!(taken, "this ticket already has Review (opus)");
    assert_eq!(b.d.board.session(REVIEW).unwrap().tier, "fable");
    b.d.board.sessions.retain(|s| s.id != twin);

    let reserved = slot(twin, "Review", "opus");
    let ask = queued(&b, twin, QueuedSeat::Start(AgentProvider::ClaudeCode, Some(reserved)));
    b.d.queued.push(ask);
    assert!(b.d.apply_helper_tier(REVIEW, "opus").is_err(), "a queued start holds it too");
    b.d.queued.clear();

    // Another helper's slot on that tier, and the primary's tier, are free.
    b.d.apply_helper_tier(AUDIT, "opus").unwrap();
    b.d.apply_helper_tier(REVIEW, "opus").unwrap();
    let rec = b.d.board.session(REVIEW).unwrap();
    assert!(rec.tier == "opus" && rec.tier_owed, "its pane still runs fable");
    assert!(b.d.tier_set_at.contains_key(rec.seat_key()));
    assert!(!b.d.tier_set_at.contains_key(SeatKey::primary(b.worker)));
    assert_eq!(b.d.board.ticket(b.worker).unwrap().tier.as_deref(), Some("opus"));
    b.d.apply_helper_tier(REVIEW, "fable").unwrap();
    assert!(!b.d.board.session(REVIEW).unwrap().tier_owed, "back on what it runs");
    assert!(b.d.apply_helper_tier(b.seat, "fable").is_err(), "a primary's is the ticket's");
}

/// A worktree still being cut, so a start is parked.
fn provisioning(b: &mut Bed) {
    b.d.board.ticket_mut(b.worker).unwrap().workspace = Some(WorkspaceStrategy::Worktree);
    let blank = String::new;
    let binding = worktree::Binding::new(
        std::path::PathBuf::new(),
        blank(),
        blank(),
        blank(),
        BindingStatus::Provisioning,
    );
    b.d.worktrees.insert(b.worker, binding);
}

fn start(b: &mut Bed, helper: Option<HelperSlot>) -> Response {
    let source = SpawnSource::Ordinary;
    b.d.spawn_in_seat(b.worker, helper, SessionKind::Claude, true, None, source, false)
}

/// Rows 4 and 6. A crashed helper is nobody's exited agent, and a primary's
/// start and helpers' starts wait side by side for one worktree.
#[test]
fn starts_on_one_ticket_never_stand_in_for_each_other() {
    let mut b = helper_bed("starts");
    provisioning(&mut b);
    b.d.board.sessions.clear();
    b.d.board.sessions.push(SessionRecord::new(
        AUDIT,
        SessionKind::Claude,
        b.worker,
        vec!["claude".into()],
        "/r".into(),
        SessionState::Exited { reason: ExitReason::Crashed },
    ));
    b.d.board.sessions[0].role = Some("Audit".into());
    b.d.board.sessions[0].tier = "fable".into();

    let review = || Some(slot(REVIEW, "Review", "fable"));
    for helper in [review(), None, review(), None] {
        let answer = start(&mut b, helper);
        assert!(matches!(answer, Response::Provisioning), "{answer:?}");
    }
    let waiting: Vec<_> = b.d.pending_spawns.iter().map(PendingSpawn::key).collect();
    assert_eq!(
        waiting,
        [SeatKey::helper(b.worker, REVIEW), SeatKey::primary(b.worker)],
        "one each"
    );

    let again = slot(uuid::Uuid::new_v4(), "Review", "fable");
    assert!(message(start(&mut b, Some(again))).contains("already starting"));
    let corpse = slot(uuid::Uuid::new_v4(), "Audit", "fable");
    assert!(message(start(&mut b, Some(corpse))).contains("resume it instead"));
    let unknown = slot(uuid::Uuid::new_v4(), "Nobody", "fable");
    assert!(message(start(&mut b, Some(unknown))).contains("no helper Nobody"));
    let other_tier = slot(uuid::Uuid::new_v4(), "Review", "opus");
    assert!(matches!(start(&mut b, Some(other_tier)), Response::Provisioning));
}

/// Row 6. A start or wake under way for one agent holds that agent alone.
#[test]
fn a_resume_waits_only_for_its_own_seat() {
    let mut b = helper_bed("resume");
    seat_helper(&mut b, REVIEW, "Review", SessionState::Sleeping);
    b.d.board.sessions[1].set_state(SessionState::Sleeping);
    let guard = |b: &Bed, id| b.d.resume_board_guard(b.d.board.session(id).unwrap());
    let start = |helper| PendingSpawn {
        ticket: ulid::Ulid(2),
        helper,
        kind: SessionKind::Claude,
        submit_prompt: true,
        prompt: None,
        source: SpawnSource::Ordinary,
        plan: false,
    };
    assert_eq!((guard(&b, REVIEW), guard(&b, b.seat)), (None, None));
    b.d.pending_spawns.push(start(None));
    assert!(guard(&b, REVIEW).is_none() && guard(&b, b.seat).is_some());
    b.d.pending_spawns[0] = start(Some(slot(AUDIT, "Audit", "fable")));
    assert_eq!((guard(&b, REVIEW), guard(&b, b.seat)), (None, None));
    b.d.pending_spawns[0] = start(Some(slot(AUDIT, "Review", "fable")));
    assert!(guard(&b, REVIEW).is_some() && guard(&b, b.seat).is_none());
}

/// Row 6. Words wait at one agent's seat: dropping, sweeping or delivering
/// them leaves the other's, and an empty primary seat is empty whoever helps.
#[test]
fn queued_words_belong_to_one_seat() {
    let mut b = helper_bed("queue");
    let helper = seat_helper(&mut b, REVIEW, "Review", end_turn());
    queue_for_both(&mut b);
    assert!(!b.d.sweep_queue(), "both seats stand");
    assert!(b.d.forget_queued(helper, "why", "local", "person"));
    let left: Vec<_> = b.d.queued.iter().map(QueuedAsk::key).collect();
    assert_eq!(left, [SeatKey::primary(b.worker)]);

    let words = Parked { text: "go".into(), brief: false, title: false };
    b.d.owed.insert(REVIEW, Owed::launch(helper, words, Ack::PROMPT));
    assert!(b.d.owed_on(helper) && !b.d.owed_on(SeatKey::primary(b.worker)));

    let empty = QueuedSeat::Start(AgentProvider::ClaudeCode, None);
    assert!(!b.d.seat_stands(SeatKey::primary(b.worker), &empty), "the primary is there");
    b.d.board.sessions.retain(|s| s.id == REVIEW);
    assert!(b.d.seat_stands(SeatKey::primary(b.worker), &empty), "a helper does not fill its seat");
    let reserved =
        QueuedSeat::Start(AgentProvider::ClaudeCode, Some(slot(AUDIT, "Audit", "fable")));
    assert!(b.d.seat_stands(SeatKey::helper(b.worker, AUDIT), &reserved));
}

/// Row 6. A deleted ticket takes every agent's queued words with it, those of
/// a start that has no record yet included, so an undo before the next sweep
/// sends none of them. Another ticket's stay.
#[test]
fn a_deleted_tickets_queued_words_are_gone_after_an_undo() {
    let mut b = helper_bed("queue-delete");
    seat_helper(&mut b, REVIEW, "Review", end_turn());
    b.d.board.sessions.iter_mut().find(|s| s.id == b.seat).unwrap().set_state(end_turn());
    queue_for_both(&mut b);
    let start = QueuedSeat::Start(AgentProvider::ClaudeCode, Some(slot(AUDIT, "Audit", "fable")));
    let start = queued(&b, AUDIT, start);
    b.d.queued.push(start);
    let other = ulid::Ulid(3);
    let mut unrelated = queued(&b, b.seat, QueuedSeat::Start(AgentProvider::ClaudeCode, None));
    unrelated.ticket = other;
    // A person's to send, so the drain leaves it where it is.
    (unrelated.by, unrelated.sends) = (Some(b.crown), false);
    b.d.queued.push(unrelated);

    // The start's words alone are kept in the file.
    let saved = |b: &Bed| {
        let (entries, _, barred) = crate::askqueue::load_or_recover(&b.d.paths);
        (barred, entries.len())
    };
    b.d.persist_queue();
    assert_eq!(saved(&b), (false, 1));

    assert!(matches!(b.d.delete_ticket(b.worker, false), Response::Ok));
    let left = |b: &Bed| b.d.queued.iter().map(QueuedAsk::key).collect::<Vec<_>>();
    assert_eq!(left(&b), [SeatKey::primary(other)]);
    assert!(matches!(b.d.restore_ticket(b.worker), Response::Ok));
    b.d.drain_queue();
    assert_eq!(left(&b), [SeatKey::primary(other)]);
    assert!(b.d.owed.is_empty() && b.d.pending_spawns.is_empty(), "nothing went out");
    assert_eq!(saved(&b), (false, 0), "nor after a restart");
}

/// Row 6 (D2). Its own background task holds no agent's words; another
/// agent's in the checkout does, the primary's a helper's on the same ticket
/// too. A helper's holds the primary's shell line, not its words (T-2114).
#[test]
fn an_agents_tasks_hold_the_other_agents_words() {
    let mut b = helper_bed("holders");
    seat_helper(&mut b, REVIEW, "Review", end_turn());
    let tasks = SessionState::Idle { stop_reason: StopReason::Background };
    b.d.board.sessions[0].set_state(tasks.clone());
    b.d.board.sessions[1].set_state(end_turn());
    if !mesimon_core::quiet::is_working(&b.d.board.sessions[0]) {
        panic!("the bed's helper has no background work");
    }
    let to_helper = queued(&b, REVIEW, QueuedSeat::Pane(REVIEW));
    let to_primary = queued(&b, b.seat, QueuedSeat::Pane(b.seat));
    assert!(b.d.ask_holders(&to_helper).is_empty(), "its own task");
    assert!(b.d.ask_holders(&to_primary).is_empty(), "the helper's task");
    let shell = QueuedAsk { text: "!git commit".into(), ..to_primary.clone() };
    assert_eq!(b.d.ask_holders(&shell), [b.worker], "the helper's task");
    b.d.board.sessions[0].set_state(end_turn());
    b.d.board.sessions[1].set_state(tasks);
    assert_eq!(b.d.ask_holders(&to_helper), [b.worker]);
    assert!(b.d.ask_holders(&to_primary).is_empty());
}

/// Row 6. Autosleep reads one agent's own words and wakes.
#[test]
fn autosleep_waits_for_an_agents_own_words() {
    let mut b = helper_bed("autosleep");
    seat_helper(&mut b, REVIEW, "Review", end_turn());
    b.d.board.sessions[1].set_state(end_turn());
    b.d.board.column_mut("TODO").unwrap().settings.sleep_after_minutes = 1;
    let now = now_ms();
    for i in 0..2 {
        let rec = &mut b.d.board.sessions[i];
        rec.confidence = Confidence::High;
        rec.state_changed_at = Some(now.saturating_sub(inactivity_minute_ms()));
        rec.claude_session_id = Some(rec.id);
        let id = rec.id;
        b.d.machines.insert(id, Machine::restore(end_turn(), Confidence::High, now));
    }
    let due = |b: &Bed, id| b.d.inactive_candidate(b.d.board.session(id).unwrap(), now).is_some();
    assert!(due(&b, REVIEW) && due(&b, b.seat));
    let q = queued(&b, REVIEW, QueuedSeat::Pane(REVIEW));
    b.d.queued.push(q);
    assert!(!due(&b, REVIEW) && due(&b, b.seat));
    let q = queued(&b, b.seat, QueuedSeat::Pane(b.seat));
    b.d.queued[0] = q;
    assert!(due(&b, REVIEW) && !due(&b, b.seat));
}

/// Row 6. `queue.json` carries a helper's reserved start, under a stamp an
/// older build refuses; without one the file is as it was.
#[test]
fn a_helpers_queued_start_rides_the_queue_file() {
    let mut b = helper_bed("queue-file");
    b.d.board.sessions.clear();
    let file = b.d.paths.queue_file();
    let mut rec = SessionRecord::new(
        b.seat,
        SessionKind::Claude,
        b.worker,
        Vec::new(),
        "/r".into(),
        SessionState::Sleeping,
    );
    rec.tier = "opus".into();
    b.d.board.sessions.push(rec);
    let primary = queued(&b, b.seat, QueuedSeat::Wake(b.seat));
    b.d.queued.push(primary);
    b.d.persist_queue();
    let plain = std::fs::read_to_string(&file).unwrap();
    assert!(!plain.contains("helper"), "{plain}");

    let reserved = slot(REVIEW, "Review", "fable");
    let start = QueuedSeat::Start(AgentProvider::ClaudeCode, Some(reserved.clone()));
    let start = queued(&b, REVIEW, start);
    b.d.queued.push(start);
    b.d.persist_queue();
    let (entries, _, barred) = crate::askqueue::load_or_recover(&b.d.paths);
    assert!(!barred && entries.len() == 2);
    let helpers: Vec<_> = entries
        .iter()
        .filter_map(|e| match &e.seat {
            crate::askqueue::PersistedSeat::Start { helper, .. } => helper.clone(),
            _ => None,
        })
        .collect();
    assert_eq!(helpers, [reserved]);
    let stamp = |text: &str| {
        serde_json::from_str::<serde_json::Value>(text).unwrap()["schema_version"].as_u64()
    };
    let with = std::fs::read_to_string(&file).unwrap();
    assert!(stamp(&with) > stamp(&plain), "{with}");
}

/// Row 5. A ledger kept by ticket loads whole and is written back as it was;
/// one that names a helper takes the schema an older build refuses.
#[test]
fn a_ticket_keyed_crown_ledger_loads_and_a_helpers_round_trips() {
    let mut b = helper_bed("ledger");
    let ask = TurnAsk::Crown(b.crown);
    let told = |reason: &str| ToldHand { id: None, reason: reason.into(), told_ms: 7 };
    b.d.board.sessions[0].transcript_path = None;
    b.d.turn_asks.insert(SeatKey::primary(b.worker), ask);
    b.d.turns_open.insert(SeatKey::primary(b.worker));
    b.d.crown_hands.insert(SeatKey::primary(b.worker), told("which key?"));
    b.d.persist_crown();
    let file = b.d.paths.crown_file();
    let legacy = std::fs::read_to_string(&file).unwrap();
    let json: serde_json::Value = serde_json::from_str(&legacy).unwrap();
    assert_eq!(json["schema_version"], 2);
    assert_eq!(json["turns_open"], serde_json::json!([b.worker]), "a bare ticket, as before");
    assert_eq!(json["asks"][b.worker.to_string()], serde_json::json!({ "crown": b.crown }));

    let reopen = |b: &mut Bed| {
        b.d.turn_asks = Default::default();
        b.d.turns_open = Default::default();
        b.d.crown_hands = Default::default();
        let (ledger, notices, barred) = crownledger::load_or_recover(&b.d.paths);
        assert!(!barred && notices.is_empty(), "{notices:?}");
        b.d.restore_crown(ledger);
    };
    reopen(&mut b);
    assert_eq!(b.d.turn_asks.get(SeatKey::primary(b.worker)), Some(&ask));
    assert!(b.d.turns_open.contains(SeatKey::primary(b.worker)));
    assert_eq!(b.d.crown_hands.get(SeatKey::primary(b.worker)).unwrap().reason, "which key?");

    let helper = seat_helper(&mut b, REVIEW, "Review", SessionState::Running);
    b.d.turn_asks.insert(helper, ask);
    b.d.turns_open.insert(helper);
    b.d.crown_hands.insert(helper, told("which file?"));
    for (seat, by) in [(SeatKey::primary(b.worker), b.seat), (helper, REVIEW)] {
        let mark = mark(by, "look");
        b.d.board.ticket_mut(b.worker).unwrap().set_mark(seat, Some(mark.clone()));
        b.d.open_crown_hands.insert(seat, crownwake::HandOccurrence::new(&mark, "look"));
    }
    b.d.persist_crown();
    let text = std::fs::read_to_string(&file).unwrap();
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(json["schema_version"], crownledger::HELPER_SCHEMA);
    reopen(&mut b);
    for seat in [SeatKey::primary(b.worker), helper] {
        assert_eq!(b.d.turn_asks.get(seat), Some(&ask), "{seat}");
        assert!(b.d.turns_open.contains(seat), "{seat}");
    }
    assert_eq!(b.d.crown_hands.get(helper).unwrap().reason, "which file?");
    assert_eq!(b.d.crown_hands.get(SeatKey::primary(b.worker)).unwrap().reason, "which key?");

    // The helper gone from the board takes its part with it.
    b.d.board.sessions.retain(|s| s.id != REVIEW);
    reopen(&mut b);
    assert!(
        b.d.turn_asks.get(helper).is_none()
            && b.d.turn_asks.get(SeatKey::primary(b.worker)).is_some()
    );
    assert!(b.d.crown_hands.get(helper).is_none() && b.d.open_crown_hands.get(helper).is_none());
    assert!(
        b.d.crown_hands.get(SeatKey::primary(b.worker)).is_some()
            && b.d.open_crown_hands.contains_key(SeatKey::primary(b.worker))
    );
    // One removed while the daemon runs is not written either.
    b.d.crown_hands.insert(helper, told("which file?"));
    b.d.persist_crown();
    let text = std::fs::read_to_string(&file).unwrap();
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    for hands in ["hands", "open_hands"] {
        let seats: Vec<&String> = json[hands].as_object().unwrap().keys().collect();
        assert_eq!(seats, [&b.worker.to_string()], "{hands}");
    }
}

/// Row 4. `y` copies the ticket, not who helps on it,
/// and a merge by hand waits for a working helper (D3).
#[test]
fn a_copy_has_no_helpers_and_a_merge_waits_for_one() {
    let mut b = helper_bed("copy");
    b.d.board.sessions[0].set_state(end_turn());
    seat_helper(&mut b, REVIEW, "Review", SessionState::Running);
    let before = b.d.board.tickets.len();
    let answer = b.d.duplicate_ticket(&Principal::Local, b.worker);
    assert_eq!(b.d.board.tickets.len(), before + 1, "{answer:?}");
    let copy = b.d.board.tickets.last().unwrap().id;
    assert!(!b.d.board.sessions.iter().any(|s| s.ticket == copy));
    assert_eq!(b.d.train_seat(b.worker), mesimon_core::train::Seat::Busy);

    provisioning(&mut b);
    b.d.worktrees.get_mut(&b.worker).unwrap().branch = "msmn/T-2".into();
    let merge = b.d.hand_merge(b.worker);
    let Response::Merge { outcome: MergeOutcome::Refused, detail, .. } = merge else {
        panic!("{merge:?}")
    };
    assert_eq!(detail, "sessions still working — wait for them to finish");
}

/// The card's context reading is the ticket's own agent's, whoever is
/// listed first.
#[test]
fn the_cards_context_is_the_primarys() {
    let mut b = helper_bed("context");
    seat_helper(&mut b, REVIEW, "Review", SessionState::Running);
    let dir = tempfile::tempdir().unwrap();
    for (i, tokens) in [(0, 900_000), (1, 100_000)] {
        let path = dir.path().join(format!("{i}.jsonl"));
        let line = serde_json::json!({
            "type": "assistant", "isSidechain": false, "requestId": "r",
            "timestamp": "2026-10-01T16:04:00.000Z",
            "message": { "id": format!("m{i}"), "model": "claude-opus-5-5",
                "usage": { "input_tokens": tokens, "output_tokens": 5 } },
        });
        std::fs::write(&path, format!("{line}\n")).unwrap();
        let path = path.display().to_string();
        b.d.costs.learn(b.worker, &path, crate::cost::Reader::Claude, false);
        b.d.board.sessions[i].transcript_path = Some(path);
    }
    let done = crate::cost::scan(b.d.costs.jobs(), now_ms());
    b.d.costs.apply(done);
    let of = |id| b.d.context_view_of(b.d.board.session(id).unwrap()).unwrap().pct;
    assert!(of(REVIEW) > of(b.seat));
    let Response::Board { costs, .. } = b.d.snapshot() else { panic!("no board") };
    let row = costs.iter().find(|c| c.ticket == b.worker).unwrap();
    assert_eq!(row.context_pct, of(b.seat));
}

/// Stepping into an agent's pane, and out of it, is an answer to that agent
/// alone.
#[test]
fn focus_lowers_the_mark_of_the_agent_stepped_into() {
    for (id, other) in [(None, Some(REVIEW)), (Some(REVIEW), None)] {
        let mut b = helper_bed("focus");
        let helper = seat_helper(&mut b, REVIEW, "Review", SessionState::Running);
        let seat = |id: Option<uuid::Uuid>| id.map_or(SeatKey::primary(b.worker), |_| helper);
        let (mine, theirs, session) = (seat(id), seat(other), id.unwrap_or(b.seat));
        let up = |b: &Bed, seat| b.d.board.ticket(b.worker).unwrap().mark_of(seat).is_some();
        let raise = |b: &mut Bed| {
            for (seat, by) in [(SeatKey::primary(b.worker), b.seat), (helper, REVIEW)] {
                b.d.board.ticket_mut(b.worker).unwrap().set_mark(seat, Some(mark(by, "look")));
            }
        };
        let stream = Arc::new(Mutex::new(UnixStream::pair().unwrap().0));
        for command in [Command::FocusStart { session }, Command::FocusEnd { session }] {
            raise(&mut b);
            let answer = if matches!(command, Command::FocusStart { .. }) {
                b.d.grant_focus(session, Arc::downgrade(&stream), vec![], String::new())
            } else {
                b.d.handle(Envelope { principal: Principal::Local, command }, &stream)
            };
            assert!(matches!(answer, Response::Attach { .. } | Response::Ok), "{answer:?}");
            assert!(!up(&b, mine) && up(&b, theirs), "{session} read, the other still asks");
        }
    }
}

/// A plan's queued accept is one entry's: pressed or given up, and the words
/// that follow it, it is the agent's whose plan it was.
#[test]
fn a_queued_plan_accept_spends_only_its_own_entry() {
    let accept = |b: &mut Bed, words: [&str; 2]| {
        for (i, id) in [b.seat, REVIEW].into_iter().enumerate() {
            let mut q = queued(b, id, QueuedSeat::Pane(id));
            (q.accept_plan, q.text) = (true, words[i].into());
            b.d.queued.push(q);
        }
    };
    let entry = |b: &Bed, id| {
        let q = b.d.queued.iter().find(|q| matches!(q.seat, QueuedSeat::Pane(s) if s == id));
        q.map(|q| (q.accept_plan, q.send_on_accept))
    };
    let plan = SessionState::RequiresAction { reason: Reason::Plan };
    // Given up: the pane never showed the dialog.
    let bed = |words| {
        let mut b = helper_bed("plan");
        let helper = seat_helper(&mut b, REVIEW, "Review", plan.clone());
        b.d.board.sessions[1].set_state(end_turn());
        accept(&mut b, words);
        (b, helper)
    };
    for (words, left) in [(["", ""], None), (["go", "go"], Some((false, false)))] {
        let (mut b, _) = bed(words);
        for _ in 0..PLAN_ACCEPT_TRIES {
            b.d.service_plan_accepts(0);
        }
        assert_eq!(entry(&b, REVIEW), left);
        assert_eq!(entry(&b, b.seat), Some((true, false)), "the primary's waits for its own plan");
    }

    // Pressed: the words ride the turn it starts, to the helper.
    let (mut b, helper) = bed(["", "go"]);
    let order = b.d.queued[1].queued_order;
    b.d.accept_spent(order, true);
    assert_eq!((entry(&b, REVIEW), entry(&b, b.seat)), (Some((false, true)), Some((true, false))));
    for rec in &mut b.d.board.sessions {
        (rec.road, rec.confidence) = (Road::Mod, Confidence::High);
        rec.set_state(SessionState::Running);
    }
    b.d.modroad.seat_bridge(REVIEW, &["submit"]);
    b.d.modroad.seat_bridge(b.seat, &["submit"]);
    assert!(b.d.send_after_accept(REVIEW));
    assert_eq!(b.d.owed.get(&REVIEW).expect("the words went").seat, helper);
    assert!(!b.d.owed.contains_key(&b.seat) && entry(&b, b.seat) == Some((true, false)));
}

/// agy's staged launch and the words queued behind it are charged to the
/// agent they were launched and queued for, in a seat still its own.
#[test]
fn a_helpers_staged_words_are_its_own() {
    use agy_startup::Publication;
    let mut b = helper_bed("staged");
    let helper = seat_helper(&mut b, REVIEW, "Review", end_turn());
    let rec = &mut b.d.board.sessions[0];
    (rec.kind, rec.launched_at) = (SessionKind::Agy, Some(7));
    let mut q = queued(&b, REVIEW, QueuedSeat::Pane(REVIEW));
    q.staged_at = Some(8);
    b.d.queued.push(q);
    b.d.steer_calls = Some(Vec::new());
    assert!(message(b.d.dispatch_staged_queue(0, REVIEW)).contains("original launch unavailable"));
    b.d.queued[0].staged_at = Some(7);
    assert!(message(b.d.dispatch_staged_queue(0, b.seat)).contains("original launch unavailable"));
    let sent = b.d.dispatch_staged_queue(0, REVIEW);
    assert!(matches!(sent, Response::Ok), "{sent:?}");
    assert_eq!(b.d.owed.get(&REVIEW).unwrap().seat, helper);
    assert!(b.d.owed_on(helper) && !b.d.owed_on(SeatKey::primary(b.worker)));

    b.d.owed.clear();
    let token = uuid::Uuid::new_v4();
    let rec = b.d.board.sessions.iter_mut().find(|r| r.id == REVIEW).unwrap();
    rec.set_state(SessionState::Running);
    (rec.agy_startup, rec.pending_submit, rec.pane_key) = (Some(token), true, None);
    rec.unsent = Some(mesimon_core::board::Unsent { brief: true, ..Default::default() });
    b.d.agy_published(REVIEW, token, Ok(("357:%2".into(), Publication::Ready)));
    assert_eq!(b.d.owed.get(&REVIEW).unwrap().seat, helper);
    for wait in b.d.steer_calls.take().unwrap_or_default() {
        let _ = wait.recv_timeout(Duration::from_secs(2));
    }
}

/// A slot is taken whatever case its name is written in: by an agent there,
/// by one that exited, by a start still waiting.
#[test]
fn a_slot_is_one_slot_however_its_name_is_spelled() {
    let other = |role: &str| Some(slot(AUDIT, role, "fable"));
    for (state, verb) in [
        (SessionState::Running, "focus it"),
        (SessionState::Sleeping, "wake it"),
        (SessionState::Exited { reason: ExitReason::Crashed }, "resume it"),
    ] {
        let mut b = helper_bed("case");
        seat_helper(&mut b, REVIEW, "Review", state);
        assert!(message(start(&mut b, other("REVIEW"))).contains(verb));
    }
    let mut b = helper_bed("case-waiting");
    provisioning(&mut b);
    let first = start(&mut b, Some(slot(REVIEW, "Review", "fable")));
    assert!(matches!(first, Response::Provisioning), "{first:?}");
    assert!(message(start(&mut b, other("review"))).contains("already starting"));
    b.d.pending_spawns.clear();
    let start_seat =
        QueuedSeat::Start(AgentProvider::ClaudeCode, Some(slot(REVIEW, "Review", "fable")));
    let q = queued(&b, REVIEW, start_seat);
    b.d.queued.push(q);
    assert!(message(start(&mut b, other("rEVIEW"))).contains("already starting"));
    let elsewhere = start(&mut b, Some(slot(AUDIT, "review", "opus")));
    assert!(matches!(elsewhere, Response::Provisioning), "another tier: {elsewhere:?}");
}

/// The card's row of one agent's words says what holds those words.
#[test]
fn each_agents_queued_row_names_its_own_wait() {
    let mut b = helper_bed("rows");
    seat_helper(&mut b, REVIEW, "Review", end_turn());
    b.d.board.sessions[1].set_state(end_turn());
    queue_for_both(&mut b);
    for (held, waits) in [(b.seat, REVIEW), (REVIEW, b.seat)] {
        for q in &mut b.d.queued {
            q.held = matches!(q.seat, QueuedSeat::Pane(id) if id == held).then_some("held");
        }
        for id in [b.seat, REVIEW] {
            let rec = b.d.board.sessions.iter_mut().find(|s| s.id == id).unwrap();
            rec.set_state(if id == waits { SessionState::Running } else { end_turn() });
        }
        let order = |b: &Bed, id| {
            let q = b.d.queued.iter().find(|q| matches!(q.seat, QueuedSeat::Pane(s) if s == id));
            q.unwrap().queued_order
        };
        let rows = b.d.pending_items();
        let row = |entry| rows.iter().find(|p| p.entry == entry).unwrap();
        assert!(row(order(&b, held)).waits_on.is_empty(), "held for a person");
        assert_eq!(row(order(&b, waits)).waits_on, ["T-2"], "its own turn runs");
    }
}

/// A hand keeps awake the agent that raised it.
#[test]
fn a_hand_holds_only_its_own_agent_awake() {
    let mut b = helper_bed("hand-sleep");
    let helper = seat_helper(&mut b, REVIEW, "Review", end_turn());
    let primary = SeatKey::primary(b.worker);
    b.d.board.sessions[1].set_state(end_turn());
    b.d.board.column_mut("TODO").unwrap().settings.sleep_after_minutes = 1;
    let now = now_ms();
    for rec in &mut b.d.board.sessions {
        rec.confidence = Confidence::High;
        rec.state_changed_at = Some(now.saturating_sub(inactivity_minute_ms()));
        rec.claude_session_id = Some(rec.id);
        b.d.machines.insert(rec.id, Machine::restore(end_turn(), Confidence::High, now));
    }
    let due = |b: &Bed| {
        [b.seat, REVIEW]
            .map(|id| b.d.inactive_candidate(b.d.board.session(id).unwrap(), now).is_some())
    };
    assert_eq!(due(&b), [true, true]);
    for (seat, by, left) in [(primary, b.seat, [false, true]), (helper, REVIEW, [true, false])] {
        let raised = mark(by, "look");
        let ask = mesimon_core::person_hand::OpenHand {
            id: "h".into(),
            by: raised.by.clone(),
            reason: "look".into(),
            ..Default::default()
        };
        b.d.board.ticket_mut(b.worker).unwrap().set_mark(seat, Some(raised));
        assert_eq!(due(&b), left, "the crown's mark");
        b.d.board.ticket_mut(b.worker).unwrap().set_mark(seat, None);
        b.d.board.ticket_mut(b.worker).unwrap().open_hands = vec![ask];
        assert_eq!(due(&b), left, "a hand for the person");
        b.d.board.ticket_mut(b.worker).unwrap().open_hands.clear();
    }
}

/// A pane that never answers, so a reply's worker is the test itself.
fn asker(b: &mut Bed, id: uuid::Uuid) -> (mesimon_core::person_hand::Recipient, String) {
    let rec = b.d.board.sessions.iter_mut().find(|s| s.id == id).unwrap();
    rec.claude_session_id = Some(id);
    rec.set_state(end_turn());
    (rec.prompt_recipient().unwrap(), rec.pane_key.clone().unwrap())
}

fn message(answer: Response) -> String {
    match answer {
        Response::Err { message } => message,
        other => panic!("{other:?}"),
    }
}

/// A direct reply goes to an agent of the ticket it names, the helper that
/// asked included, and to that seat, pane and conversation to its end.
#[test]
fn a_direct_reply_reaches_the_asking_helper_and_no_other_ticket() {
    use mesimon_core::command::ASKER_UNAVAILABLE;
    use steer::{Attempt, Look};
    let mut b = helper_bed("reply");
    let helper = seat_helper(&mut b, REVIEW, "Review", end_turn());
    let seat = b.seat;
    let (primary, _) = asker(&mut b, seat);
    let (dest, key) = asker(&mut b, REVIEW);
    for to in [&primary, &dest] {
        let refused = message(b.d.prompt_asking_session(ulid::Ulid(3), to, "that one"));
        assert_eq!(refused, ASKER_UNAVAILABLE, "it asked on another ticket");
    }
    assert!(b.d.owed.is_empty(), "nothing was sent");

    let send = |b: &mut Bed| {
        let sent = b.d.prompt_asking_session(b.worker, &dest, "that one");
        assert!(matches!(sent, Response::Ok), "{sent:?}");
        assert_eq!(b.d.owed[&REVIEW].seat, helper);
        b.d.owed[&REVIEW].receipt_id
    };
    let receipt = send(&mut b);
    for look in [Look::Before, Look::Paste, Look::After] {
        assert_eq!(b.d.steer_check(REVIEW, receipt, look), Ok(()), "{look:?}");
    }
    let done = |b: &mut Bed, receipt, result| {
        let (tx, rx) = channel();
        b.d.after_paste(helper, move |_, pasted| tx.send(pasted).unwrap());
        let job = Attempt::for_test(REVIEW, receipt);
        b.d.asker_replied(job, helper, (dest.clone(), key.clone()), result);
        rx.recv().unwrap()
    };
    assert!(done(&mut b, receipt, Ok(())));
    assert!(b.d.owed[&REVIEW].sent_at.is_some(), "delivered to the helper");

    // The pane, then the conversation, moves under the worker.
    b.d.owed.clear();
    let receipt = send(&mut b);
    let change = |b: &mut Bed, pane: &str, conversation| {
        let rec = b.d.board.sessions.iter_mut().find(|s| s.id == REVIEW).unwrap();
        (rec.pane_key, rec.claude_session_id) = (Some(pane.into()), Some(conversation));
        b.d.steer_check(REVIEW, receipt, Look::Paste)
    };
    assert_eq!(change(&mut b, "100:%9", REVIEW).unwrap_err(), ASKER_UNAVAILABLE);
    assert_eq!(change(&mut b, &key, AUDIT).unwrap_err(), ASKER_UNAVAILABLE);
    assert_eq!(change(&mut b, &key, REVIEW), Ok(()));
    assert!(!done(&mut b, receipt, Err("refused".into())));
    assert!(!b.d.owed.contains_key(&REVIEW));
}

/// A picture on a reply to a helper is kept once its paste lands, and let go
/// with it when the worker refuses.
#[test]
fn a_refused_reply_to_a_helper_leaves_no_picture() {
    use base64::Engine as _;
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(2, 2).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let data = base64::engine::general_purpose::STANDARD.encode(png.into_inner());
    for lands in [false, true] {
        let mut b = helper_bed("reply-picture");
        let helper = seat_helper(&mut b, REVIEW, "Review", end_turn());
        let to = asker(&mut b, REVIEW);
        let stream = Arc::new(Mutex::new(UnixStream::pair().unwrap().0));
        let owner = crate::attachments::Owner::stream(&stream);
        let id = b.d.uploads.chunk(&owner, None, None, 0, &data, true).unwrap();
        let text = format!("see ![picture](mesimon-attachment:{id})");
        assert_eq!(mesimon_core::attachment::references(&text), [id], "the words name it");
        let command = Command::PromptSession {
            ticket: b.worker,
            text: text.clone(),
            queued: false,
            immediately: false,
            accept_plan: false,
            plan: false,
            tier: None,
            recipient: Some(to.0.clone()),
            resend: false,
            uploads: vec![id],
        };
        let sent = b.d.handle(Envelope { principal: Principal::Local, command }, &stream);
        assert!(matches!(sent, Response::Ok), "{sent:?}");
        let kept = |b: &Bed| crate::attachments::read(&b.d.paths, "T-2", id).is_ok();
        let staged = |b: &Bed| b.d.uploads.prepare(&owner, None, &[id], &text);
        assert!(kept(&b), "there for the agent to read at once");
        assert!(staged(&b).unwrap_err().to_string().contains("pending delivery"));

        let job = steer::Attempt::for_test(REVIEW, b.d.owed[&REVIEW].receipt_id);
        let result = if lands { Ok(()) } else { Err("its composer holds words".into()) };
        b.d.asker_replied(job, helper, to, result);
        assert_eq!(kept(&b), lands);
        assert_eq!(staged(&b).is_ok(), !lands, "a refused one can be sent again");
    }
}

/// Words are queued at one start per slot: a second, or one at a slot an
/// agent has or left, is refused while its sender can still hear it.
#[test]
fn a_queued_start_takes_a_slot_nobody_has() {
    let queue = |b: &mut Bed, session, role: &str, words: &str| {
        let slot = slot(session, role, "fable");
        let key = HelperSlot::key(b.worker, Some(&slot));
        let seat = QueuedSeat::Start(AgentProvider::ClaudeCode, Some(slot));
        b.d.park_ask(key, seat, words.into(), Asker::Person, false, false)
    };
    let mut b = helper_bed("queue-slot");
    b.d.board.ticket_mut(b.worker).unwrap().workspace = Some(WorkspaceStrategy::SharedCheckout);
    queue(&mut b, REVIEW, "Review", "first").unwrap();
    let again = queue(&mut b, AUDIT, "review", "second").unwrap_err();
    assert!(again.contains("already starting"), "{again}");
    queue(&mut b, REVIEW, "Review", "first, edited").unwrap();
    let words = |b: &Bed| b.d.queued.iter().map(|q| q.text.clone()).collect::<Vec<_>>();
    assert_eq!(words(&b), ["first, edited"], "its own words are still its to change");
    queue(&mut b, AUDIT, "Audit", "another helper").unwrap();
    assert_eq!(b.d.queued.len(), 2);

    for (state, verb) in [
        (SessionState::Running, "focus it"),
        (SessionState::Sleeping, "wake it"),
        (SessionState::Exited { reason: ExitReason::Crashed }, "resume it"),
    ] {
        b.d.queued.clear();
        b.d.board.sessions.retain(|s| s.id != REVIEW);
        seat_helper(&mut b, REVIEW, "Review", state);
        let taken = queue(&mut b, AUDIT, "review", "second").unwrap_err();
        assert!(taken.contains(verb) && b.d.queued.is_empty(), "{taken}");
    }
}

/// An answer on its way to one agent holds back that agent's finish alone;
/// the merge still waits for any of them.
#[test]
fn a_pending_answer_holds_only_its_recipients_finish() {
    use mesimon_core::person_hand::{AskSpec, HandResponse, HandStatus, OpenHand};
    let mut b = helper_bed("answer");
    let helper = seat_helper(&mut b, REVIEW, "Review", end_turn());
    b.d.board.sessions[1].set_state(end_turn());
    let primary = SeatKey::primary(b.worker);
    for (id, waits, free) in [(REVIEW, helper, primary), (b.seat, primary, helper)] {
        let (to, _) = asker(&mut b, id);
        // Before its answer has a recipient, the hand's author is who waits.
        for recipient in [None, Some(to)] {
            let mut hand =
                OpenHand { id: "h".into(), by: format!("agent:{id}"), ..Default::default() };
            hand.details.ask = Some(AskSpec {
                kind: "question".into(),
                why: "why".into(),
                options: Vec::new(),
                url: None,
                context_url: None,
                recommend: None,
                forge_target: None,
            });
            hand.details.status = HandStatus::Queued;
            if recipient.is_some() {
                let r = serde_json::json!({ "recipient": recipient });
                hand.details.responses.push(serde_json::from_value::<HandResponse>(r).unwrap());
            }
            b.d.board.ticket_mut(b.worker).unwrap().open_hands = vec![hand];
            assert!(b.d.pending_on(waits, None).words && !b.d.pending_on(free, None).words);
            assert!(b.d.board.ticket(b.worker).unwrap().answer_pending(), "no merge meanwhile");
        }
    }
    // The helper's end, as the crown hears it.
    let finish = |b: &mut Bed| {
        b.d.crown_wakes.clear();
        b.d.turns_open.insert(helper);
        b.d.apply_change(REVIEW, &edge(SessionState::Running, end_turn()), None, None);
        causes(b, helper)
    };
    assert_eq!(finish(&mut b), [WakeCause::Finished], "the primary's answer is not its own");
    b.d.board.ticket_mut(b.worker).unwrap().open_hands[0].by = format!("agent:{REVIEW}");
    b.d.board.ticket_mut(b.worker).unwrap().open_hands[0].details.responses.clear();
    assert!(finish(&mut b).is_empty(), "its own is");
}

/// A removed helper's unread answer or hand holds the merge and silences no
/// agent that is still here.
#[test]
fn a_removed_helpers_answer_silences_nobody() {
    use mesimon_core::person_hand::{HandStatus, OpenHand};
    for status in [HandStatus::Waiting, HandStatus::AskerUnavailable] {
        let mut b = helper_bed("answer-gone");
        seat_helper(&mut b, REVIEW, "Review", end_turn());
        let (to, _) = asker(&mut b, REVIEW);
        let hand: OpenHand = serde_json::from_value(serde_json::json!({
            "id": "h", "by": format!("agent:{REVIEW}"), "status": status,
            "ask": { "kind": "question", "why": "why" },
            "responses": [{ "kind": "clarify", "recipient": to }],
        }))
        .unwrap();
        b.d.board.ticket_mut(b.worker).unwrap().open_hands = vec![hand];
        b.d.board.sessions.retain(|s| s.id != REVIEW);

        let pending = b.d.pending_on(SeatKey::primary(b.worker), None);
        assert!(!pending.words && !pending.hand, "{status:?}");
        assert!(!b.d.seat_hand_raised(SeatKey::primary(b.worker)), "{status:?}");
        assert!(b.d.board.ticket(b.worker).unwrap().answer_pending(), "the merge still waits");

        // The primary's turn ends: the look at its work lands, and is told.
        let (tx, looked) = channel();
        b.d.tx = tx;
        b.d.board.sessions[0].set_state(end_turn());
        b.d.turns_open.insert(SeatKey::primary(b.worker));
        b.d.apply_change(b.seat, &edge(SessionState::Running, end_turn()), None, None);
        let probe = std::iter::from_fn(|| looked.recv_timeout(Duration::from_secs(10)).ok())
            .find_map(|m| if let Msg::TurnProbed(p) = m { Some(p) } else { None })
            .expect("the look at the primary's turn");
        b.d.on_turn_probed(probe);
        assert_eq!(causes(&b, SeatKey::primary(b.worker)), [WakeCause::Finished], "{status:?}");
    }
}

/// A raise the last daemon saved and did not finish comes back for a helper
/// still on the board. One gone takes its own saved mark with it, for good,
/// and no other agent's.
#[test]
fn a_prepared_raise_of_a_removed_helper_is_not_finished() {
    for stands in [true, false] {
        let mut b = helper_bed("prepared");
        let helper = seat_helper(&mut b, REVIEW, "Review", SessionState::Running);
        let audit = seat_helper(&mut b, AUDIT, "Audit", SessionState::Running);
        let raised = mark(REVIEW, "which file?");
        let t = b.d.board.ticket_mut(b.worker).unwrap();
        t.set_mark(SeatKey::primary(b.worker), Some(mark(b.seat, "which key?")));
        t.set_mark(audit, Some(mark(AUDIT, "which test?")));
        t.set_mark(helper, Some(raised.clone()));
        store::save_ticket(&b.d.paths, t).unwrap();
        let hand = crownwake::HandOccurrence::new(&raised, "which file?");
        *b.d.preparing_hand = Some((helper, hand));
        b.d.persist_crown();
        if !stands {
            b.d.board.sessions.retain(|s| s.id != REVIEW);
        }
        let (ledger, ..) = crownledger::load_or_recover(&b.d.paths);
        *b.d.preparing_hand = None;
        b.d.restore_crown(ledger);
        assert_eq!(b.d.open_crown_hands.contains_key(helper), stands);
        assert_eq!(causes(&b, helper).contains(&WakeCause::Raised), stands);
        assert!(!b.d.open_crown_hands.contains_key(SeatKey::primary(b.worker)));
        let reloaded = store::load(&b.d.paths).unwrap().board;
        let t = reloaded.ticket(b.worker).unwrap();
        assert_eq!(t.mark_of(helper).is_some(), stands);
        assert!(t.mark_of(SeatKey::primary(b.worker)).is_some() && t.mark_of(audit).is_some());
        b.d.persist_crown();
        let (ledger, ..) = crownledger::load_or_recover(&b.d.paths);
        assert!(!serde_json::to_string(&ledger).unwrap().contains("preparing_hand"));
    }
}

/// How far a helper's raise had come when its record went.
#[derive(Clone, Copy, Debug, PartialEq)]
enum RaiseAt {
    /// The mark is on the ticket, the raise not finished.
    Prepared,
    /// The crown is owed it.
    Open,
    /// It was being taken down.
    Clearing,
}

const RAISES: [RaiseAt; 3] = [RaiseAt::Prepared, RaiseAt::Open, RaiseAt::Clearing];

/// The helper Review raises its hand as far as `at`, on the ticket and in the
/// ledger's file, beside a hand of the helper Audit.
fn raise_as_far_as(b: &mut Bed, at: RaiseAt) -> (SeatKey, SeatKey) {
    let helper = seat_helper(b, REVIEW, "Review", SessionState::Running);
    let audit = seat_helper(b, AUDIT, "Audit", SessionState::Running);
    raise(b, AUDIT, "which test?");
    if at == RaiseAt::Prepared {
        let raised = mark(REVIEW, "which file?");
        let hand = crownwake::HandOccurrence::new(&raised, "which file?");
        let t = b.d.board.ticket_mut(b.worker).unwrap();
        t.set_mark(helper, Some(raised));
        store::save_ticket(&b.d.paths, t).unwrap();
        *b.d.preparing_hand = Some((helper, hand));
    } else {
        raise(b, REVIEW, "which file?");
        assert!(b.d.open_crown_hands.contains_key(helper));
        assert_eq!(causes(b, helper), [WakeCause::Raised]);
    }
    if at == RaiseAt::Clearing {
        assert!(b.d.prepare_hand_clear(helper));
        assert!(b.d.open_crown_hands.get(helper).unwrap().clearing);
    }
    b.d.persist_crown();
    assert!(b.d.crown_saved());
    (helper, audit)
}

fn raise(b: &mut Bed, session: uuid::Uuid, reason: &str) {
    let raised = b.d.agent_raise_hand(&Principal::Agent { session }, b.worker, reason);
    assert!(matches!(raised, Response::AgentRaised { .. }), "{raised:?}");
}

/// A new daemon knows only what the ledger's file says.
fn restart_ledger(b: &mut Bed) {
    let (ledger, _, barred) = crownledger::load_or_recover(&b.d.paths);
    assert!(!barred);
    b.d.preparing_hand = Default::default();
    b.d.orphan_raises = Default::default();
    b.d.open_crown_hands = Default::default();
    b.d.crown_hands = Default::default();
    b.d.crown_wakes = Default::default();
    b.d.restore_crown(ledger);
    b.d.persist_crown();
}

fn saved_ledger(b: &Bed) -> serde_json::Value {
    let file = std::fs::read_to_string(b.d.paths.crown_file()).unwrap();
    serde_json::from_str(&file).unwrap()
}

/// The reason of the mark `seat` has in the ticket's file.
fn saved_mark(b: &Bed, seat: impl Into<SeatKey>) -> Option<String> {
    let board = store::load(&b.d.paths).unwrap().board;
    board.ticket(b.worker).unwrap().mark_of(seat).map(|r| r.reason.clone())
}

/// A mark raised again since is not the one the ledger kept, and stays.
#[test]
fn only_the_kept_mark_of_a_removed_helper_is_taken_down() {
    for at in RAISES {
        let mut b = helper_bed("raise-other");
        let (helper, audit) = raise_as_far_as(&mut b, at);
        let t = b.d.board.ticket_mut(b.worker).unwrap();
        t.set_mark(helper, Some(mark(REVIEW, "a later one")));
        store::save_ticket(&b.d.paths, t).unwrap();
        b.d.board.sessions.retain(|s| s.id != REVIEW);
        restart_ledger(&mut b);
        assert_eq!(saved_mark(&b, helper).as_deref(), Some("a later one"), "{at:?}");
        assert_eq!(saved_mark(&b, audit).as_deref(), Some("which test?"), "{at:?}");
        assert!(b.d.preparing_hand.is_none() && b.d.orphan_raises.is_empty(), "{at:?}");
        assert!(!b.d.open_crown_hands.contains_key(helper), "{at:?}");
    }
}

/// A mark that cannot be saved off its ticket is tried again at the next start,
/// however far its raise had come, whatever the primary raises before it and
/// whether or not the crown is still worn.
#[test]
fn a_removed_helpers_mark_is_retried_until_its_ticket_saves() {
    for (at, uncrowned) in RAISES.into_iter().flat_map(|at| [(at, false), (at, true)]) {
        let case = format!("{at:?}, uncrowned {uncrowned}");
        let mut b = helper_bed("raise-retry");
        let (helper, audit) = raise_as_far_as(&mut b, at);
        b.d.board.sessions.retain(|s| s.id != REVIEW);
        // A rename under way refuses the ticket's write.
        let aside = b.d.paths.board_dir.join(format!("board/tickets/.rekey-{}", b.worker));
        std::fs::create_dir_all(&aside).unwrap();
        restart_ledger(&mut b);
        assert_eq!(b.d.orphan_raises.len(), 1, "{case}");
        assert!(b.d.board.ticket(b.worker).unwrap().mark_of(helper).is_some(), "{case}");
        assert!(causes(&b, helper).is_empty(), "{case}");
        assert!(!b.d.open_crown_hands.contains_key(helper), "{case}");
        std::fs::remove_dir(&aside).unwrap();

        let primary = b.seat;
        raise(&mut b, primary, "which key?");
        assert!(b.d.open_crown_hands.contains_key(SeatKey::primary(b.worker)), "{case}");
        if uncrowned {
            assert!(matches!(b.d.uncrown(), Response::Ok));
            b.d.persist_crown();
            let left = saved_ledger(&b);
            assert_eq!(left["schema_version"], 5, "an older build would drop it: {case}");
            assert_eq!(left.as_object().unwrap().len(), 2, "nothing else is kept: {case}");
        }
        assert_eq!(saved_mark(&b, helper).as_deref(), Some("which file?"), "{case}");

        restart_ledger(&mut b);
        assert_eq!(saved_mark(&b, helper), None, "the missing helper's is gone: {case}");
        assert_eq!(
            saved_mark(&b, SeatKey::primary(b.worker)).as_deref(),
            Some("which key?"),
            "{case}"
        );
        assert_eq!(saved_mark(&b, audit).as_deref(), Some("which test?"), "{case}");
        assert!(causes(&b, helper).is_empty(), "{case}");
        assert!(b.d.orphan_raises.is_empty(), "{case}");
        assert!(saved_ledger(&b).get("orphan_raises").is_none(), "{case}");
        for seat in [SeatKey::primary(b.worker), audit] {
            assert_eq!(b.d.open_crown_hands.contains_key(seat), !uncrowned, "{case}");
        }
        if uncrowned {
            assert!(b.d.crown_wakes.is_empty(), "{case}");
            assert_eq!(saved_ledger(&b), serde_json::json!({ "schema_version": 2 }), "{case}");
        }
    }
}

/// A whole restart: the board as its files say it, then the ledger.
fn restart_board(b: &mut Bed) {
    let loaded = store::load(&b.d.paths).unwrap();
    b.d.board = loaded.board;
    b.d.sessions_unread = loaded.sessions_unread;
    b.d.team.stranded.clear();
    restart_ledger(b);
    b.d.team_restore_stranded();
    b.d.persist_crown();
}

/// The board and its sessions on disk, as a running daemon keeps them.
fn save_board(b: &mut Bed) {
    b.d.persist_columns();
    store::save_sessions(&b.d.paths, &b.d.board).unwrap();
}

/// Why a load leaves a ticket off the board that has a file.
#[derive(Clone, Copy, Debug, PartialEq)]
enum OffBoard {
    /// A rename left it aside, and its new key is taken.
    Stranded,
    /// The same, and it lands while the daemon runs.
    LandsRunning,
    /// Its file is a newer build's.
    Newer,
}

/// A mark on a ticket the load could not read waits, start after start, until
/// the ticket is back to compare it with, whether or not the crown is worn. The
/// helper still there has its own hand open again, and the crown is owed it.
#[test]
fn a_removed_helpers_mark_waits_for_a_ticket_off_the_board() {
    let whys = [OffBoard::Stranded, OffBoard::LandsRunning, OffBoard::Newer];
    let cases = RAISES.into_iter().flat_map(|at| whys.map(|why| (at, why)));
    for (at, why, uncrowned) in cases.flat_map(|(at, why)| [(at, why, false), (at, why, true)]) {
        let case = format!("{at:?}, {why:?}, uncrowned {uncrowned}");
        let mut b = helper_bed("raise-aside");
        let (helper, audit) = raise_as_far_as(&mut b, at);
        let primary = b.seat;
        raise(&mut b, primary, "which key?");
        if at == RaiseAt::Prepared {
            // The slot the primary's raise took is this one's again.
            let hand = b.d.board.ticket(b.worker).unwrap().mark_of(helper).unwrap().clone();
            let hand = crownwake::HandOccurrence::new(&hand, "which file?");
            *b.d.preparing_hand = Some((helper, hand));
            b.d.persist_crown();
        }
        b.d.board.sessions.retain(|s| s.id != REVIEW);
        save_board(&mut b);
        let base = b.d.paths.board_dir.join("board/tickets");
        let key = b.d.board.ticket(b.worker).unwrap().short_key.clone();
        let taken = base.join("T-99");
        let aside = base.join(format!(".rekey-{}", b.worker));
        let file = base.join(&key).join("ticket.toml");
        let text = std::fs::read_to_string(&file).unwrap();
        if why == OffBoard::Newer {
            let at = text.find('\n').unwrap();
            assert!(text.starts_with("schema_version"), "{text}");
            std::fs::write(&file, format!("schema_version = 99{}", &text[at..])).unwrap();
        } else {
            let moved = text.replace(&format!("\"{key}\""), "\"T-99\"");
            assert_ne!(moved, text);
            std::fs::write(&file, moved).unwrap();
            std::fs::rename(base.join(&key), &aside).unwrap();
            std::fs::create_dir(&taken).unwrap();
        }

        for start in 0..3 {
            restart_board(&mut b);
            assert!(b.d.board.ticket(b.worker).is_none(), "{case}, start {start}");
            assert!(b.d.orphan_raises.iter().any(|(w, _)| *w == helper), "{case}, start {start}");
            assert_eq!(saved_ledger(&b)["schema_version"], 5, "{case}, start {start}");
            assert!(causes(&b, audit).is_empty(), "nothing to tell of yet: {case}, start {start}");
            if start == 0 && uncrowned {
                assert!(matches!(b.d.uncrown(), Response::Ok));
                b.d.persist_crown();
            }
        }

        match why {
            OffBoard::Newer => std::fs::write(&file, &text).unwrap(),
            _ => std::fs::remove_dir(&taken).unwrap(),
        }
        if why == OffBoard::LandsRunning {
            b.d.team_tick();
            b.d.persist_crown();
        } else {
            restart_board(&mut b);
        }
        assert!(b.d.board.ticket(b.worker).is_some(), "{case}");
        assert_eq!(saved_mark(&b, helper), None, "{case}");
        assert_eq!(
            saved_mark(&b, SeatKey::primary(b.worker)).as_deref(),
            Some("which key?"),
            "{case}"
        );
        assert_eq!(saved_mark(&b, audit).as_deref(), Some("which test?"), "{case}");
        assert!(causes(&b, helper).is_empty() && b.d.orphan_raises.is_empty(), "{case}");
        if uncrowned {
            assert_eq!(saved_ledger(&b), serde_json::json!({ "schema_version": 2 }), "{case}");
            continue;
        }
        assert_eq!(b.d.current_crown_hand(audit).unwrap().reason, "which test?", "{case}");
        assert_eq!(causes(&b, audit), [WakeCause::Raised], "{case}");
        assert_eq!(b.d.crown_wakes.iter().filter(|w| w.worker == audit).count(), 1, "{case}");

        // Audit goes too, after the landing.
        b.d.board.sessions.retain(|s| s.id != AUDIT);
        save_board(&mut b);
        restart_board(&mut b);
        assert_eq!(saved_mark(&b, audit), None, "{case}");
        assert_eq!(
            saved_mark(&b, SeatKey::primary(b.worker)).as_deref(),
            Some("which key?"),
            "{case}"
        );
        assert!(causes(&b, audit).is_empty() && b.d.orphan_raises.is_empty(), "{case}");
        assert!(!b.d.open_crown_hands.contains_key(audit), "{case}");
    }
}

/// The crown's own agent, `kind`, in the pane `100:%2`, on the board and in its
/// files.
fn seat_crown(b: &mut Bed, kind: SessionKind) -> uuid::Uuid {
    let id = uuid::Uuid::from_u128(0x2034);
    let mut rec = b.d.board.session(b.seat).unwrap().clone();
    (rec.id, rec.ticket, rec.kind) = (id, b.crown, kind);
    rec.pane_key = Some("100:%2".into());
    rec.set_state(end_turn());
    b.d.board.sessions.push(rec);
    store::save_ticket(&b.d.paths, b.d.board.ticket(b.crown).unwrap()).unwrap();
    id
}

/// A rename leaves the worker's ticket aside, its new key taken, through a
/// restart. `edit` is of its file. The directory that holds the key comes back.
fn restart_aside(b: &mut Bed, edit: impl Fn(String) -> String) -> std::path::PathBuf {
    b.d.persist_crown();
    save_board(b);
    let base = b.d.paths.board_dir.join("board/tickets");
    let key = b.d.board.ticket(b.worker).unwrap().short_key.clone();
    let file = base.join(&key).join("ticket.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, edit(text.replace(&format!("\"{key}\""), "\"T-99\""))).unwrap();
    std::fs::rename(base.join(&key), base.join(format!(".rekey-{}", b.worker))).unwrap();
    let taken = base.join("T-99");
    std::fs::create_dir(&taken).unwrap();
    restart_board(b);
    assert!(b.d.board.ticket(b.worker).is_none());
    taken
}

/// What becomes of a wake's frame.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Settles {
    Entered,
    Refused,
    PaneGone,
}

/// The crown's wake about a helper is in its frame when the daemon restarts
/// with the helper's ticket off the board. The wake stays with the frame: one
/// that enters, before the ticket lands or after, is told once, and one refused
/// or whose pane went is owed again once. A hand told meanwhile comes down as
/// the ticket lands.
#[test]
fn a_wake_in_its_frame_outlives_its_ticket_off_the_board() {
    let settles = [Settles::Entered, Settles::Refused, Settles::PaneGone];
    let cases = settles.into_iter().flat_map(|s| [(s, false), (s, true)]);
    for (settle, before, taken) in cases.flat_map(|(s, b)| [(s, b, false), (s, b, true)]) {
        let case = format!("{settle:?}, before landing {before}, taken {taken}");
        let mut b = helper_bed("frame-aside");
        let audit = seat_helper(&mut b, AUDIT, "Audit", SessionState::Running);
        raise(&mut b, AUDIT, "which test?");
        let telling = b.d.telling();
        let wakes = std::mem::take(&mut *b.d.crown_wakes);
        let seat = seat_crown(&mut b, SessionKind::Claude);
        *b.d.crown_wake_entering = Some(crownwake::Entering {
            crown: b.crown,
            session: seat,
            text: "a hand".into(),
            wakes,
            telling,
            person_came: false,
            frame: Some("submit".into()),
            pane: Some("100:%2".into()),
            expires_ms: None,
            parked: false,
        });
        if taken {
            b.d.take_crown_wake(seat, "submit");
        }
        let blocker = restart_aside(&mut b, |text| text);
        restart_board(&mut b);
        let held = |b: &Bed| {
            let frames = b.d.crown_wake_entering.iter().chain(&*b.d.crown_wakes_taken);
            frames.flat_map(|e| &e.wakes).filter(|w| w.worker == audit).count()
        };
        assert_eq!(held(&b), 1, "{case}");
        assert!(causes(&b, audit).is_empty(), "{case}");

        let report = |b: &mut Bed| {
            let outcome = match settle {
                Settles::Entered => "entered",
                Settles::Refused => "rejected",
                Settles::PaneGone => {
                    let i = b.d.board.sessions.iter().position(|s| s.id == seat).unwrap();
                    b.d.board.sessions[i].pane_key = Some("100:%3".into());
                    assert!(b.d.lose_entering());
                    return;
                }
            };
            let frame = HookFrame {
                session: seat.to_string(),
                pane: Some("100:%2".into()),
                reason: Some("submit".into()),
                event: "ModSubmit".into(),
                road: mesimon_core::road::Road::Mod,
                payload: serde_json::json!({ "outcome": outcome }),
            };
            b.d.on_mod_submit(seat, &frame);
        };
        let land = |b: &mut Bed| {
            std::fs::remove_dir(&blocker).unwrap();
            b.d.team_land_stranded();
            assert!(b.d.board.ticket(b.worker).is_some());
        };
        if before {
            report(&mut b);
            assert_eq!(held(&b), 0, "{case}");
            assert!(causes(&b, audit).is_empty(), "not told of a ticket off the board: {case}");
            b.d.persist_crown();
            land(&mut b);
        } else {
            land(&mut b);
            assert_eq!(held(&b), 1, "{case}");
            assert!(causes(&b, audit).is_empty(), "one copy, in the frame: {case}");
            report(&mut b);
        }
        assert_eq!(held(&b), 0, "{case}");
        let entered = settle == Settles::Entered;
        let owed: &[WakeCause] = if entered { &[] } else { &[WakeCause::Raised] };
        assert_eq!(causes(&b, audit), owed, "{case}");
        // The take is the telling, whatever becomes of the frame after.
        let told = taken || entered;
        assert_eq!(saved_mark(&b, audit).is_none(), told, "{case}");
        assert_eq!(b.d.open_crown_hands.contains_key(audit), !told, "{case}");
        let reason = b.d.crown_hands.get(audit).map(|h| h.reason.as_str());
        assert_eq!(reason, told.then_some("which test?"), "{case}");
        b.d.persist_crown();
        restart_board(&mut b);
        assert_eq!(causes(&b, audit), owed, "{case}");
    }
}

/// Who wears the crown when the ticket lands.
#[derive(Clone, Copy, Debug, PartialEq)]
enum CrownThen {
    Same,
    Nobody,
    Another,
}

/// The ticket `CrownThen::Another` crowns.
const NEXT_CROWN: ulid::Ulid = ulid::Ulid(3);

fn leave_crown(b: &mut Bed, then: CrownThen) {
    let left = match then {
        CrownThen::Same => return,
        CrownThen::Nobody => b.d.uncrown(),
        CrownThen::Another => b.d.crown_ticket(NEXT_CROWN),
    };
    assert!(matches!(left, Response::Ok), "{left:?}");
}

/// The wakes owed are pasted at an `agy` crown, `worker`'s hand among them. The
/// ticket crowned next is on disk, as the crown's is.
fn send_agy_wake(b: &mut Bed, worker: SeatKey) -> uuid::Uuid {
    store::save_ticket(&b.d.paths, b.d.board.ticket(NEXT_CROWN).unwrap()).unwrap();
    let telling = serde_json::to_value(b.d.telling()).unwrap();
    let wakes = std::mem::take(&mut *b.d.crown_wakes);
    let seat = seat_crown(b, SessionKind::Agy);
    let shown = b.d.board.ticket(b.worker).unwrap().mark_of(worker).unwrap().clone();
    let wake = serde_json::json!({
        "delivery": ulid::Ulid::new(), "session": seat, "pane": "100:%2", "text": "a hand",
        "wakes": wakes, "telling": telling, "hands": [[worker, shown]],
    });
    b.d.crown_agy_wakes.push(serde_json::from_value(wake).unwrap());
    seat
}

/// The crown's `agy` says it has them, and the ledger's file says so too.
fn take_agy_wake(b: &mut Bed, seat: uuid::Uuid) {
    ack_agy_wake(b, seat);
    assert!(b.d.crown_saved(), "the receipt is on disk");
}

/// The same, where the hand comes down at once and its record goes with the
/// next write.
fn ack_agy_wake(b: &mut Bed, seat: uuid::Uuid) {
    let frame = HookFrame {
        session: seat.to_string(),
        pane: Some("100:%2".into()),
        reason: None,
        event: crate::agents::agy::PRE_INVOCATION.into(),
        road: mesimon_core::road::Road::Hooks,
        payload: serde_json::json!({ "invocationNum": 0, "lastUserInput": "a hand" }),
    };
    assert!(b.d.ack_agy_crown_wake(seat, &frame).is_some());
    assert!(b.d.crown_agy_wakes.is_empty());
}

/// An `agy` crown's receipt for a helper's hand comes while the ticket is off
/// the board. The hand comes down as the ticket lands, whoever wears the crown
/// by then, and one raised since stays up. Another crown hears nothing of
/// either.
#[test]
fn a_receipt_waits_for_a_ticket_off_the_board() {
    let crowns = [CrownThen::Same, CrownThen::Nobody, CrownThen::Another];
    let cases = crowns.into_iter().flat_map(|then| [(then, false), (then, true)]);
    for (then, replaced, restarted) in cases.flat_map(|(t, r)| [(t, r, false), (t, r, true)]) {
        let case = format!("{then:?}, replaced {replaced}, restarted {restarted}");
        let mut b = helper_bed("receipt-aside");
        let audit = seat_helper(&mut b, AUDIT, "Audit", SessionState::Running);
        raise(&mut b, AUDIT, "which test?");
        let seat = send_agy_wake(&mut b, audit);
        let blocker = restart_aside(&mut b, |text| match replaced {
            true => text.replace("which test?", "a later one"),
            false => text,
        });
        assert_eq!(b.d.crown_agy_wakes.len(), 1, "{case}");

        take_agy_wake(&mut b, seat);
        leave_crown(&mut b, then);
        b.d.persist_crown();
        if restarted {
            restart_board(&mut b);
        }
        std::fs::remove_dir(&blocker).unwrap();
        b.d.team_land_stranded();

        assert_eq!(saved_mark(&b, audit).as_deref(), replaced.then_some("a later one"), "{case}");
        assert!(!b.d.open_crown_hands.contains_key(audit), "{case}");
        assert!(causes(&b, audit).is_empty(), "told once: {case}");
        assert!(b.d.orphan_raises.is_empty(), "{case}");
        let told = b.d.crown_hands.get(audit).map(|h| h.reason.as_str());
        let kept = then == CrownThen::Same && !replaced;
        assert_eq!(told, kept.then_some("which test?"), "{case}");
        if then != CrownThen::Same {
            assert!(b.d.crown_wakes.is_empty(), "{case}");
            b.d.persist_crown();
            let file = saved_ledger(&b).to_string();
            assert!(!file.contains("which test?"), "the old crown's words are gone: {case}");
        }
        if then == CrownThen::Nobody {
            continue;
        }
        // The same words again are a raise of their own.
        b.d.board.sessions.retain(|s| s.id != seat);
        raise(&mut b, AUDIT, "which test?");
        assert_eq!(causes(&b, audit), [WakeCause::Raised], "{case}");
        assert_eq!(saved_mark(&b, audit).as_deref(), Some("which test?"), "{case}");
    }
}

/// The hand told is down, one raised since is up, and the crown there is now
/// was told of neither.
fn assert_told_hand_retired(b: &mut Bed, audit: SeatKey, replaced: bool, case: &str) {
    assert_eq!(saved_mark(b, audit).as_deref(), replaced.then_some("a later one"), "{case}");
    assert!(b.d.orphan_raises.is_empty() && b.d.crown_wakes.is_empty(), "{case}");
    assert!(b.d.crown_hands.is_empty() && b.d.open_crown_hands.is_empty(), "{case}");
    b.d.persist_crown();
    assert!(!saved_ledger(b).to_string().contains("which test?"), "{case}");
}

/// The crown leaves, on disk, and the daemon stops before the ledger says so.
/// The next start finds the helper and its ticket both there, and still takes
/// down the hand the old crown was told of.
#[test]
fn a_told_hand_comes_down_when_the_ledger_missed_the_crown_leaving() {
    let cases = [CrownThen::Nobody, CrownThen::Another].map(|t| [(t, false), (t, true)]);
    for (then, replaced) in cases.into_iter().flatten() {
        let case = format!("{then:?}, replaced {replaced}");
        let mut b = helper_bed("receipt-crash");
        let (old, audit) = (b.crown, seat_helper(&mut b, AUDIT, "Audit", SessionState::Running));
        raise(&mut b, AUDIT, "which test?");
        let seat = send_agy_wake(&mut b, audit);
        let blocker = restart_aside(&mut b, |text| match replaced {
            true => text.replace("which test?", "a later one"),
            false => text,
        });
        take_agy_wake(&mut b, seat);
        leave_crown(&mut b, then);
        assert_eq!(saved_ledger(&b)["crown"], old.to_string(), "the ledger is behind: {case}");

        // The rename is finished, so the load has the ticket.
        std::fs::remove_dir(&blocker).unwrap();
        let aside = blocker.with_file_name(format!(".rekey-{}", b.worker));
        std::fs::rename(aside, &blocker).unwrap();
        assert!(store::load(&b.d.paths).unwrap().board.ticket(b.worker).is_some(), "{case}");
        restart_board(&mut b);
        assert_ne!(b.d.board.crown, Some(old), "{case}");
        assert_told_hand_retired(&mut b, audit, replaced, &case);
    }
}

/// The crown is told of a hand, the ticket refuses the write that takes it
/// down, and the crown leaves before the next try. The tick goes on trying, and
/// so does the next start.
#[test]
fn a_told_hand_comes_down_after_a_refused_write_and_the_crown_leaving() {
    let cases = [CrownThen::Nobody, CrownThen::Another].map(|t| [(t, false), (t, true)]);
    let cases = cases.into_iter().flatten().flat_map(|(t, r)| [(t, r, false), (t, r, true)]);
    for (then, replaced, restarted) in cases {
        let case = format!("{then:?}, replaced {replaced}, restarted {restarted}");
        let mut b = helper_bed("receipt-refused");
        let audit = seat_helper(&mut b, AUDIT, "Audit", SessionState::Running);
        raise(&mut b, AUDIT, "which test?");
        let seat = send_agy_wake(&mut b, audit);
        save_board(&mut b);
        // A rename under way refuses the ticket's write.
        let aside = b.d.paths.board_dir.join(format!("board/tickets/.rekey-{}", b.worker));
        std::fs::create_dir_all(&aside).unwrap();
        take_agy_wake(&mut b, seat);
        assert!(b.d.open_crown_hands.get(audit).unwrap().clearing, "{case}");
        leave_crown(&mut b, then);
        b.d.persist_crown();
        b.d.finish_hand_clears();
        assert_eq!(b.d.orphan_raises.len(), 1, "still refused: {case}");
        assert_eq!(saved_mark(&b, audit).as_deref(), Some("which test?"), "{case}");

        std::fs::remove_dir(&aside).unwrap();
        if replaced {
            let t = b.d.board.ticket_mut(b.worker).unwrap();
            t.set_mark(audit, Some(mark(AUDIT, "a later one")));
            store::save_ticket(&b.d.paths, t).unwrap();
        }
        b.d.persist_crown();
        if restarted {
            restart_board(&mut b);
        } else {
            b.d.finish_hand_clears();
        }
        assert_told_hand_retired(&mut b, audit, replaced, &case);
    }
}

/// Where the daemon is when the clear the old crown left is tried again.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Retry {
    /// Running, on its tick.
    Tick,
    /// Started again after the new raise was saved whole.
    Restart,
    /// Started again with the raise on the ticket, `RaiseAt` far in the ledger,
    /// and the old clear still in it.
    Stopped(RaiseAt),
    /// The same, prepared, with the ticket off the board until it lands.
    Lands,
}

/// The crown is told of a helper's hand, the ticket refuses the clear, and the
/// next crown comes. The helper raises again before the clear is tried again:
/// the same words, or others with the same preview in the same second. That is
/// a hand of its own, told to the new crown once and in full.
#[test]
fn a_raise_after_a_refused_clear_is_the_next_crowns() {
    let long = |end: &str| format!("{} {end}", "x".repeat(450));
    let words = [("which test?".into(), "which test?".into()), (long("first"), long("second"))];
    let retries = [
        Retry::Tick,
        Retry::Restart,
        Retry::Stopped(RaiseAt::Prepared),
        Retry::Stopped(RaiseAt::Open),
        Retry::Lands,
    ];
    let cases = words.iter().flat_map(|w| retries.map(|r| (w, r)));
    for ((before, again), retry) in cases {
        let case = format!("{retry:?}, {} bytes", again.len());
        let mut b = helper_bed("raise-again");
        let audit = seat_helper(&mut b, AUDIT, "Audit", SessionState::Running);
        raise(&mut b, AUDIT, before);
        let seat = send_agy_wake(&mut b, audit);
        save_board(&mut b);
        // A rename under way refuses the ticket's write.
        let aside = b.d.paths.board_dir.join(format!("board/tickets/.rekey-{}", b.worker));
        std::fs::create_dir_all(&aside).unwrap();
        take_agy_wake(&mut b, seat);
        leave_crown(&mut b, CrownThen::Another);
        std::fs::remove_dir(&aside).unwrap();
        assert_eq!(b.d.orphan_raises.len(), 1, "{case}");
        // Both hands go up in one second, and share their mark.
        let preview = mesimon_core::board::sanitize_reason(before).unwrap();
        let old = mesimon_core::board::Raised { at: "@1".into(), ..mark(AUDIT, &preview) };
        let mut hand = crownwake::HandOccurrence::new(&old, before);
        hand.clearing = true;
        *b.d.orphan_raises = vec![(audit, hand)];
        let t = b.d.board.ticket_mut(b.worker).unwrap();
        t.set_mark(audit, Some(old.clone()));
        store::save_ticket(&b.d.paths, t).unwrap();
        let left = b.d.orphan_raises.to_vec();

        raise(&mut b, AUDIT, again);
        assert_eq!(causes(&b, audit), [WakeCause::Raised], "{case}");
        assert!(b.d.orphan_raises.is_empty(), "{case}");
        let id = b.d.open_crown_hands.get(audit).unwrap().id;
        let mut hand = crownwake::HandOccurrence::new(&old, again);
        hand.id = id;
        b.d.open_crown_hands.insert(audit, hand);
        let t = b.d.board.ticket_mut(b.worker).unwrap();
        t.set_mark(audit, Some(old));
        store::save_ticket(&b.d.paths, t).unwrap();
        if matches!(retry, Retry::Stopped(_) | Retry::Lands) {
            *b.d.orphan_raises = left;
        }
        if matches!(retry, Retry::Stopped(RaiseAt::Prepared) | Retry::Lands) {
            let hand = b.d.open_crown_hands.remove(audit).unwrap();
            *b.d.preparing_hand = Some((audit, hand));
            b.d.crown_wakes.clear();
        }
        match retry {
            Retry::Tick => {
                b.d.finish_hand_clears();
            }
            Retry::Lands => {
                let blocker = restart_aside(&mut b, |text| text);
                assert!(causes(&b, audit).is_empty(), "{case}");
                std::fs::remove_dir(&blocker).unwrap();
                b.d.team_land_stranded();
            }
            Retry::Restart | Retry::Stopped(_) => {
                b.d.persist_crown();
                restart_board(&mut b);
            }
        }

        assert_eq!(saved_mark(&b, audit), Some(preview), "{case}");
        assert_eq!(b.d.current_crown_hand(audit).unwrap().reason, *again, "{case}");
        assert_eq!(causes(&b, audit), [WakeCause::Raised], "{case}");
        assert!(b.d.orphan_raises.is_empty(), "{case}");

        b.d.board.sessions.retain(|s| s.id != seat);
        b.crown = NEXT_CROWN;
        let seat = send_agy_wake(&mut b, audit);
        ack_agy_wake(&mut b, seat);
        assert_eq!(saved_mark(&b, audit), None, "{case}");
        assert_eq!(b.d.crown_hands.get(audit).unwrap().reason, *again, "{case}");
        b.d.persist_crown();
        restart_board(&mut b);
        assert!(causes(&b, audit).is_empty(), "told once: {case}");
        assert_eq!(b.d.crown_hands.get(audit).unwrap().reason, *again, "{case}");
    }
}

/// The daemon stops with the next raise prepared and the ticket not written:
/// the mark there is still the one the old crown was told of, and comes down.
#[test]
fn a_raise_that_never_reached_the_ticket_keeps_no_told_mark() {
    let mut b = helper_bed("raise-unsaved");
    let audit = seat_helper(&mut b, AUDIT, "Audit", SessionState::Running);
    let old = mesimon_core::board::Raised { at: "@1".into(), ..mark(AUDIT, "which test?") };
    let mut told = crownwake::HandOccurrence::new(&old, "which test?");
    told.clearing = true;
    let next = crownwake::HandOccurrence::new(&mark(AUDIT, "which test?"), "which test?");
    let t = b.d.board.ticket_mut(b.worker).unwrap();
    t.set_mark(audit, Some(old));
    store::save_ticket(&b.d.paths, t).unwrap();
    store::save_ticket(&b.d.paths, b.d.board.ticket(b.crown).unwrap()).unwrap();
    save_board(&mut b);
    *b.d.orphan_raises = vec![(audit, told)];
    *b.d.preparing_hand = Some((audit, next));
    b.d.persist_crown();
    restart_board(&mut b);
    assert_eq!(saved_mark(&b, audit), None);
    assert!(b.d.orphan_raises.is_empty() && b.d.open_crown_hands.is_empty());
    assert!(causes(&b, audit).is_empty());
}

/// Where the crown leaves a helper's told hand and the raise that replaced it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum LeftWith {
    /// The ticket is off the board, and lands while the daemon runs.
    Lands,
    /// The same, after one more start.
    RestartsThenLands,
    /// The ticket is there, and the daemon stopped before the ledger said that
    /// the crown had left.
    LedgerBehind,
}

/// The crown leaves with a helper's told hand still to come down and the raise
/// that replaced it told to nobody. Where that raise reached the ticket its mark
/// stays up, though the two share it; where it did not, the told mark comes down.
#[test]
fn an_untold_raise_outlives_its_crown_beside_the_clear_it_replaced() {
    let lefts = [LeftWith::Lands, LeftWith::RestartsThenLands, LeftWith::LedgerBehind];
    for (left, reached) in lefts.into_iter().flat_map(|l| [(l, true), (l, false)]) {
        let case = format!("{left:?}, reached the ticket {reached}");
        let mut b = helper_bed("raise-left");
        let audit = seat_helper(&mut b, AUDIT, "Audit", SessionState::Running);
        let long = |end: &str| format!("{} {end}", "x".repeat(450));
        let preview = mesimon_core::board::sanitize_reason(&long("first")).unwrap();
        let at = |at: &str| mesimon_core::board::Raised { at: at.into(), ..mark(AUDIT, &preview) };
        let mut told = crownwake::HandOccurrence::new(&at("@1"), &long("first"));
        told.clearing = true;
        let next = at(if reached { "@1" } else { "@2" });
        let next = crownwake::HandOccurrence::new(&next, &long("second"));
        let t = b.d.board.ticket_mut(b.worker).unwrap();
        t.set_mark(audit, Some(at("@1")));
        store::save_ticket(&b.d.paths, t).unwrap();
        store::save_ticket(&b.d.paths, b.d.board.ticket(b.crown).unwrap()).unwrap();
        *b.d.preparing_hand = Some((audit, next));

        if left == LeftWith::LedgerBehind {
            b.d.open_crown_hands.insert(audit, told);
            b.d.persist_crown();
            save_board(&mut b);
            // The stop finds the board without its crown, the ledger with it.
            b.d.preparing_hand.take();
            leave_crown(&mut b, CrownThen::Nobody);
            assert_eq!(saved_ledger(&b)["crown"], b.crown.to_string(), "{case}");
            restart_board(&mut b);
        } else {
            *b.d.orphan_raises = vec![(audit, told)];
            let blocker = restart_aside(&mut b, |text| text);
            leave_crown(&mut b, CrownThen::Nobody);
            b.d.persist_crown();
            if left == LeftWith::RestartsThenLands {
                restart_board(&mut b);
            }
            assert_eq!(b.d.orphan_raises.len(), 2, "nothing to compare yet: {case}");
            std::fs::remove_dir(&blocker).unwrap();
            b.d.team_land_stranded();
        }
        assert!(b.d.board.crown.is_none(), "{case}");
        assert_eq!(saved_mark(&b, audit), reached.then_some(preview), "{case}");
        assert!(b.d.orphan_raises.is_empty() && b.d.crown_wakes.is_empty(), "{case}");
        b.d.persist_crown();
        assert_eq!(saved_ledger(&b), serde_json::json!({ "schema_version": 2 }), "{case}");
    }
}

/// The schema the worker's ticket file is stamped.
fn ticket_stamp(b: &Bed) -> i64 {
    let key = &b.d.board.ticket(b.worker).unwrap().short_key;
    let file = b.d.paths.board_dir.join("board/tickets").join(key).join("ticket.toml");
    let file: toml::Value = toml::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    file["schema_version"].as_integer().unwrap()
}

/// The crown leaves while the helper is there, so the ledger keeps nothing of
/// its untold hand, and the helper's record goes after. The mark comes down at
/// the first start that reads the sessions, whatever else is on the ticket: the
/// ledger has no part in it.
#[test]
fn a_mark_without_an_owner_comes_down_with_an_empty_ledger() {
    let mut b = helper_bed("raise-unowned");
    let audit = seat_helper(&mut b, AUDIT, "Audit", SessionState::Running);
    let review = seat_helper(&mut b, REVIEW, "Review", SessionState::Running);
    raise(&mut b, AUDIT, "which test?");
    raise(&mut b, REVIEW, "which file?");
    store::save_ticket(&b.d.paths, b.d.board.ticket(b.crown).unwrap()).unwrap();
    leave_crown(&mut b, CrownThen::Nobody);
    b.d.persist_crown();
    let empty = serde_json::json!({ "schema_version": 2 });
    assert_eq!(saved_ledger(&b), empty);

    // Both still there: a start and the tick leave both marks.
    save_board(&mut b);
    restart_board(&mut b);
    b.d.retire_unowned_marks();
    assert_eq!(saved_mark(&b, audit).as_deref(), Some("which test?"));

    b.d.board.sessions.retain(|s| s.id != AUDIT);
    save_board(&mut b);
    let good = std::fs::read_to_string(b.d.paths.sessions_file()).unwrap();
    for bad in [r#"{"schema_version":99,"sessions":[]}"#, "[{"] {
        std::fs::write(b.d.paths.sessions_file(), bad).unwrap();
        restart_board(&mut b);
        b.d.retire_unowned_marks();
        assert!(b.d.sessions_unread);
        for (seat, reason) in [(audit, "which test?"), (review, "which file?")] {
            assert_eq!(saved_mark(&b, seat).as_deref(), Some(reason), "{bad}");
        }
    }

    // A mark that never reached the ledger, beside the living helper's newer one.
    std::fs::write(b.d.paths.sessions_file(), good).unwrap();
    let t = b.d.board.ticket_mut(b.worker).unwrap();
    t.set_mark(review, Some(mark(REVIEW, "a later one")));
    store::save_ticket(&b.d.paths, t).unwrap();
    assert_eq!(saved_ledger(&b), empty);
    restart_board(&mut b);
    assert_eq!(saved_mark(&b, audit), None, "nobody is left to lower it");
    assert_eq!(saved_mark(&b, review).as_deref(), Some("a later one"));
    assert_eq!(i64::from(store::TICKET_SCHEMA_HELPERS), ticket_stamp(&b));

    // The last goes while the daemon runs, and its ticket refuses the write.
    b.d.board.sessions.retain(|s| s.id != REVIEW);
    let aside = b.d.paths.board_dir.join(format!("board/tickets/.rekey-{}", b.worker));
    std::fs::create_dir_all(&aside).unwrap();
    let drawn = b.d.board_version;
    for _ in 0..3 {
        b.d.retire_unowned_marks();
    }
    assert_eq!(b.d.board_version, drawn, "a refused write redraws nothing");
    assert!(b.d.board.ticket(b.worker).unwrap().mark_of(review).is_some());
    assert_eq!(saved_mark(&b, review).as_deref(), Some("a later one"));
    std::fs::remove_dir(&aside).unwrap();
    b.d.retire_unowned_marks();
    assert_eq!(saved_mark(&b, review), None, "the next tick's try");
    assert_eq!(i64::from(store::TICKET_SCHEMA), ticket_stamp(&b));
    assert!(!b.d.board.ticket(b.worker).unwrap().has_open_hand(), "the merge is free");
}

/// A mark another computer of the seat states is that computer's to lower,
/// with sharing off and this computer signed out. One stated as this computer's
/// own has no owner once its session is gone, and none comes down while the
/// sharing state cannot be read.
#[test]
fn a_siblings_mark_is_not_without_an_owner() {
    use crate::team::state::TeamState;
    use mesimon_core::team::HelperMarks;
    use mesimon_team::wire::Role;
    let mut b = helper_bed("raise-sibling");
    let [me, studio] = [(); 2].map(|()| mesimon_team::crypto::DeviceKeys::generate());
    let id = mesimon_team::crypto::BoardId::random();
    let mut state = TeamState::new(id, Role::Owner, false, "Dana".into());
    state.pin_owner(me.public(), "Dana".into());
    state.verified_owners.insert(studio.id().to_hex(), studio.public());
    let marks = [(me.id(), mark(AUDIT, "mine")), (studio.id(), mark(REVIEW, "studio's"))];
    let t = b.d.board.ticket_mut(b.worker).unwrap();
    t.helper_hands = marks.iter().map(|(_, r)| r.clone()).collect();
    store::save_ticket(&b.d.paths, t).unwrap();
    let said = |(host, r): (mesimon_team::crypto::DeviceId, _)| {
        (host.to_hex(), HelperMarks { n: 1, marks: vec![r] })
    };
    state.seat_marks.insert(b.worker, marks.into_iter().map(said).collect());
    let shows = |b: &Bed| -> Vec<String> {
        let board = store::load(&b.d.paths).unwrap().board;
        let marks = &board.ticket(b.worker).unwrap().helper_hands;
        marks.iter().map(|r| r.reason.clone()).collect()
    };
    save_board(&mut b);

    // A sharing state that did not load says nothing of whose they are.
    std::fs::write(b.d.paths.team_file(), "{").unwrap();
    restart_board(&mut b);
    assert_eq!(shows(&b).len(), 2);

    state.save(&b.d.paths.team_file()).unwrap();
    *b.d.team_state_for_test() = Some(state);
    restart_board(&mut b);
    assert_eq!(shows(&b), ["studio's"]);

    // The board is not shared any more: there is no other computer.
    std::fs::remove_file(b.d.paths.team_file()).unwrap();
    *b.d.team_state_for_test() = None;
    restart_board(&mut b);
    assert!(shows(&b).is_empty());
}

/// Dismissing an exited helper frees its place for another, and takes its mark
/// down with it: its record stays, and nobody would lower it. A corpse the
/// person kept can go on, so its mark stays, and so does one whose Codex runtime
/// is still being stopped. What an earlier build left comes down at the start.
#[test]
fn a_dismissed_helpers_mark_goes_with_it() {
    for (left, crowned) in [(false, true), (false, false), (true, true), (true, false)] {
        let case = format!("left up {left}, crowned {crowned}");
        let mut b = helper_bed("raise-dismissed");
        let old = seat_helper(&mut b, REVIEW, "Review", SessionState::Running);
        raise(&mut b, REVIEW, "which file?");
        store::save_ticket(&b.d.paths, b.d.board.ticket(b.crown).unwrap()).unwrap();
        if !crowned {
            leave_crown(&mut b, CrownThen::Nobody);
        }
        b.d.persist_crown();
        let rec = b.d.board.sessions.iter_mut().find(|s| s.id == REVIEW).unwrap();
        rec.set_state(SessionState::Exited { reason: ExitReason::Crashed });
        save_board(&mut b);
        restart_board(&mut b);
        assert_eq!(saved_mark(&b, old).as_deref(), Some("which file?"), "resumable: {case}");

        if left {
            // As a build that dismissed it and left the mark.
            let rec = b.d.board.sessions.iter_mut().find(|s| s.id == REVIEW).unwrap();
            rec.set_state(SessionState::Exited { reason: ExitReason::Dismissed });
            (rec.kind, rec.codex_stopping) = (SessionKind::Codex, true);
            b.d.retire_unowned_marks();
            assert!(saved_mark(&b, old).is_some(), "still stopping: {case}");
            let rec = b.d.board.sessions.iter_mut().find(|s| s.id == REVIEW).unwrap();
            (rec.kind, rec.codex_stopping) = (SessionKind::Claude, false);
        } else {
            assert!(matches!(b.d.kill_session(REVIEW), Response::Ok), "{case}");
            assert_eq!(saved_mark(&b, old), None, "{case}");
            assert!(!b.d.open_crown_hands.contains_key(old), "{case}");
        }
        assert!(b.d.board.helper_in_slot(b.worker, "Review", "fable").is_none(), "{case}");
        let new = seat_helper(&mut b, AUDIT, "Review", SessionState::Running);
        let t = b.d.board.ticket_mut(b.worker).unwrap();
        t.set_mark(new, Some(mark(AUDIT, "which test?")));
        store::save_ticket(&b.d.paths, t).unwrap();
        save_board(&mut b);
        restart_board(&mut b);
        assert!(b.d.board.session(REVIEW).is_some(), "its record stays: {case}");
        assert_eq!(saved_mark(&b, old), None, "{case}");
        assert_eq!(saved_mark(&b, new).as_deref(), Some("which test?"), "{case}");
        assert!(!b.d.open_crown_hands.contains_key(old), "{case}");

        // The replacement's own clear leaves nothing for the merge to wait on.
        assert!(b.d.lower_hand_on(new), "{case}");
        assert!(!b.d.board.ticket(b.worker).unwrap().has_open_hand(), "{case}");
        assert_eq!(i64::from(store::TICKET_SCHEMA), ticket_stamp(&b), "{case}");
    }
}

/// How `sessions.json` came to be unread.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Unread {
    /// A newer build wrote it: left where it is, and not written.
    Newer,
    /// It does not parse: moved aside, and written anew.
    Broken,
}

/// A start that cannot read `sessions.json` knows of no helper that is gone:
/// their marks stay, and the ledger keeps what it says of them, through that
/// run's own writes, for the start that reads the file. That one takes down
/// the mark of the helper that really is gone and gives the other its own back.
#[test]
fn helpers_unread_at_a_start_keep_their_marks_and_their_ledger() {
    let whys = [Unread::Newer, Unread::Broken];
    let cases = RAISES.into_iter().flat_map(|at| whys.map(|why| (at, why)));
    for (at, why, uncrowned) in cases.flat_map(|(at, why)| [(at, why, false), (at, why, true)]) {
        let case = format!("{at:?}, {why:?}, uncrowned {uncrowned}");
        let mut b = helper_bed("raise-unread");
        let (helper, audit) = raise_as_far_as(&mut b, at);
        let ask = TurnAsk::Crown(b.crown);
        for seat in [helper, audit] {
            b.d.turns_open.insert(seat);
            b.d.turn_asks.insert(seat, ask);
            b.d.crown_heard.entry(seat).or_default();
        }
        b.d.lingered.insert(AUDIT);
        b.d.persist_crown();
        // Review is gone by the time the file can be read again.
        b.d.board.sessions.retain(|s| s.id != REVIEW);
        save_board(&mut b);
        let of_helpers = |b: &Bed| {
            let ledger = saved_ledger(b);
            let wakes: Vec<_> = (ledger["wakes"].as_array().into_iter().flatten())
                .filter(|w| w["worker"].as_str().unwrap().contains('/'))
                .cloned()
                .collect();
            let maps = ["turns_open", "asks", "heard", "lingered", "open_hands"]
                .map(|field| ledger[field].clone());
            // In the slot of the raise being saved, or set aside from it.
            let deferred = ledger["deferred_preparing"].as_array().into_iter().flatten();
            let slot = Some(&ledger["preparing_hand"]).filter(|hand| !hand.is_null());
            let prepared: Vec<_> = slot.into_iter().chain(deferred).cloned().collect();
            (wakes, maps, prepared)
        };
        let kept = of_helpers(&b);
        let good = std::fs::read_to_string(b.d.paths.sessions_file()).unwrap();
        let bad = match why {
            Unread::Newer => r#"{"schema_version":99,"sessions":[]}"#,
            Unread::Broken => "[{",
        };
        for start in 0..2 {
            std::fs::write(b.d.paths.sessions_file(), bad).unwrap();
            restart_board(&mut b);
            assert!(b.d.sessions_unread && b.d.board.sessions.is_empty(), "{case}");
            assert!(b.d.crown_wakes.is_empty(), "none is told of them meanwhile: {case}");
            // The restart's look at each worker, and a write of the run's own.
            b.d.hear_restored();
            b.d.crown_held.insert(b.worker);
            b.d.persist_crown();
            assert!(b.d.crown_saved(), "{case}");
            assert_eq!(of_helpers(&b), kept, "{case}, start {start}");
            assert_eq!(saved_ledger(&b)["schema_version"], 5, "{case}");
            assert_eq!(saved_mark(&b, helper).as_deref(), Some("which file?"), "{case}");
            assert_eq!(saved_mark(&b, audit).as_deref(), Some("which test?"), "{case}");
        }
        if uncrowned {
            assert!(matches!(b.d.uncrown(), Response::Ok));
            b.d.persist_crown();
            std::fs::write(b.d.paths.sessions_file(), bad).unwrap();
            restart_board(&mut b);
            assert_eq!(b.d.orphan_raises.len(), 2, "{case}");
            assert_eq!(saved_mark(&b, helper).as_deref(), Some("which file?"), "{case}");
        }

        std::fs::write(b.d.paths.sessions_file(), good).unwrap();
        restart_board(&mut b);
        assert!(!b.d.sessions_unread, "{case}");
        assert_eq!(saved_mark(&b, helper), None, "{case}");
        assert_eq!(saved_mark(&b, audit).as_deref(), Some("which test?"), "{case}");
        assert!(causes(&b, helper).is_empty() && b.d.orphan_raises.is_empty(), "{case}");
        if uncrowned {
            assert_eq!(saved_ledger(&b), serde_json::json!({ "schema_version": 2 }), "{case}");
        } else {
            assert!(causes(&b, audit).contains(&WakeCause::Raised), "{case}");
            assert!(b.d.open_crown_hands.contains_key(audit), "{case}");
            assert_eq!(b.d.turn_asks.get(audit), Some(&ask), "{case}");
            assert!(b.d.turns_open.contains(audit) && b.d.lingered.contains(&AUDIT), "{case}");
        }
    }
}

/// A helper's prepared raise waits out a start that cannot read the sessions,
/// and so does the slot's next: the primary raises, and the daemon stops before
/// it finishes. The start that reads the sessions finishes both, but for the
/// raise of a helper that is gone, whose mark comes down.
#[test]
fn a_prepared_raise_outlives_unread_sessions_and_the_primarys_next() {
    for stands in [true, false] {
        let mut b = helper_bed("raise-slot");
        let (helper, audit) = raise_as_far_as(&mut b, RaiseAt::Prepared);
        if !stands {
            b.d.board.sessions.retain(|s| s.id != REVIEW);
        }
        // A prepared raise is told to the crown the board holds.
        store::save_ticket(&b.d.paths, b.d.board.ticket(b.crown).unwrap()).unwrap();
        save_board(&mut b);
        let good = std::fs::read_to_string(b.d.paths.sessions_file()).unwrap();
        let unread = |b: &mut Bed| {
            std::fs::write(b.d.paths.sessions_file(), r#"{"schema_version":99}"#).unwrap();
            restart_board(b);
            assert!(b.d.sessions_unread);
        };
        unread(&mut b);
        let raised = mark(b.seat, "which key?");
        let hand = crownwake::HandOccurrence::new(&raised, "which key?");
        *b.d.preparing_hand = Some((SeatKey::primary(b.worker), hand));
        b.d.persist_crown();
        let t = b.d.board.ticket_mut(b.worker).unwrap();
        t.set_mark(SeatKey::primary(b.worker), Some(raised));
        store::save_ticket(&b.d.paths, t).unwrap();
        unread(&mut b);
        assert!(b.d.open_crown_hands.contains_key(SeatKey::primary(b.worker)), "{stands}");
        assert!(causes(&b, helper).is_empty(), "{stands}");
        assert_eq!(saved_mark(&b, helper).as_deref(), Some("which file?"), "{stands}");

        std::fs::write(b.d.paths.sessions_file(), good).unwrap();
        restart_board(&mut b);
        assert_eq!(saved_mark(&b, helper).is_some(), stands);
        assert_eq!(b.d.open_crown_hands.contains_key(helper), stands);
        let raised: &[WakeCause] = if stands { &[WakeCause::Raised] } else { &[] };
        assert_eq!(causes(&b, helper), raised, "{stands}");
        for seat in [SeatKey::primary(b.worker), audit] {
            assert!(b.d.current_crown_hand(seat).is_some(), "{stands}");
            assert!(causes(&b, seat).contains(&WakeCause::Raised), "{stands}");
        }
        assert!(b.d.orphan_raises.is_empty() && b.d.preparing_hand.is_none(), "{stands}");
        assert!(saved_ledger(&b).get("deferred_preparing").is_none(), "{stands}");
    }
}

/// The crown's box holds a wake of two helpers' hands, and one helper is gone
/// at the restart. The receipt takes down the other's hand and nothing of the
/// one gone, whose mark was replaced since.
#[test]
fn a_receipt_reaches_no_mark_of_a_helper_whose_wake_is_gone() {
    for filtered in [true, false] {
        let mut b = helper_bed("raise-entered");
        let (helper, audit) = raise_as_far_as(&mut b, RaiseAt::Open);
        let telling = b.d.telling();
        let wakes = std::mem::take(&mut *b.d.crown_wakes);
        assert_eq!(wakes.len(), 2);
        let seat = uuid::Uuid::from_u128(0x2034);
        *b.d.crown_wake_entering = Some(crownwake::Entering {
            crown: b.crown,
            session: seat,
            text: "two hands".into(),
            wakes,
            telling: telling.clone(),
            person_came: false,
            frame: None,
            pane: None,
            expires_ms: None,
            parked: false,
        });
        let t = b.d.board.ticket_mut(b.worker).unwrap();
        t.set_mark(helper, Some(mark(REVIEW, "a later one")));
        store::save_ticket(&b.d.paths, t).unwrap();
        b.d.persist_crown();
        b.d.board.sessions.retain(|s| s.id != REVIEW);
        *b.d.crown_wake_entering = None;
        restart_ledger(&mut b);
        let entering = b.d.crown_wake_entering.as_mut().unwrap();
        assert_eq!(entering.wakes.len(), 1);
        assert!(entering.telling.seats().all(|s| *s == audit));
        if !filtered {
            // The receipt itself asks for the wake, whatever the telling names.
            entering.telling = telling;
        }
        b.d.wake_entered(seat);
        assert_eq!(saved_mark(&b, helper).as_deref(), Some("a later one"), "{filtered}");
        assert!(!b.d.crown_hands.contains_key(helper), "{filtered}");
        assert_eq!(saved_mark(&b, audit), None, "{filtered}: the crown has it");
        assert_eq!(b.d.crown_hands.get(audit).unwrap().reason, "which test?", "{filtered}");
    }
}

/// A helper's record gone while the daemon runs leaves its raise in the file,
/// through a write of the ledger and the crown's leaving, for the next start.
#[test]
fn a_raise_outlives_a_record_removed_while_the_daemon_runs() {
    for (at, uncrowned) in RAISES.into_iter().flat_map(|at| [(at, false), (at, true)]) {
        let case = format!("{at:?}, uncrowned {uncrowned}");
        let mut b = helper_bed("raise-running");
        let (helper, audit) = raise_as_far_as(&mut b, at);
        b.d.board.sessions.retain(|s| s.id != REVIEW);
        if uncrowned {
            assert!(matches!(b.d.uncrown(), Response::Ok));
        } else {
            b.d.turns_open.insert(SeatKey::primary(b.worker));
        }
        assert!(!b.d.crown_saved(), "{case}");
        b.d.persist_crown();
        assert_eq!(saved_ledger(&b)["schema_version"], 5, "{case}");

        restart_ledger(&mut b);
        assert_eq!(saved_mark(&b, helper), None, "{case}");
        assert_eq!(saved_mark(&b, audit).as_deref(), Some("which test?"), "{case}");
        assert!(causes(&b, helper).is_empty(), "{case}");
        if uncrowned {
            assert_eq!(saved_ledger(&b), serde_json::json!({ "schema_version": 2 }), "{case}");
        }
    }
}

/// Words staged for a helper stay its own after a restart that has lost its
/// record, so the primary's next words do not overwrite them.
#[test]
fn a_helpers_staged_words_stay_its_own_without_its_record() {
    let mut b = helper_bed("staged-file");
    let helper = seat_helper(&mut b, REVIEW, "Review", end_turn());
    let mut q = queued(&b, REVIEW, QueuedSeat::Pane(REVIEW));
    q.staged_at = Some(7);
    b.d.queued.push(q);
    b.d.persist_queue();
    let file = std::fs::read_to_string(b.d.paths.queue_file()).unwrap();
    let json: serde_json::Value = serde_json::from_str(&file).unwrap();
    assert_eq!(json["schema_version"], 9, "an older build would call them the primary's");

    b.d.board.sessions.retain(|s| s.id != REVIEW);
    let (entries, _, barred) = crate::askqueue::load_or_recover(&b.d.paths);
    assert!(!barred);
    let root = b.d.paths.repo_root.clone();
    b.d.queued =
        entries.into_iter().filter_map(|e| QueuedAsk::restore(e, &b.d.board, &root)).collect();
    b.d.sweep_queue();
    let seat = QueuedSeat::Pane(b.seat);
    b.d.park_ask(
        SeatKey::primary(b.worker),
        seat,
        "for the primary".into(),
        Asker::Person,
        false,
        false,
    )
    .unwrap();
    let left: Vec<_> = b.d.queued.iter().map(|q| (q.key(), q.text.as_str())).collect();
    assert_eq!(left, [(helper, "look again"), (SeatKey::primary(b.worker), "for the primary")]);
}

/// A start announces the queued entries that stand. The primary's start, its
/// seat taken since, is not one for the helper's words beside it.
#[test]
fn a_dropped_start_is_not_announced_for_a_helpers_words() {
    for taken in [true, false] {
        let mut b = helper_bed("queue-announce");
        seat_helper(&mut b, REVIEW, "Review", end_turn());
        let start = queued(&b, b.seat, QueuedSeat::Start(AgentProvider::ClaudeCode, None));
        let mut staged = queued(&b, REVIEW, QueuedSeat::Pane(REVIEW));
        staged.staged_at = Some(7);
        b.d.queued = vec![start, staged];
        if !taken {
            b.d.board.sessions.retain(|s| s.id != b.seat);
        }
        b.d.sweep_restored_queue();
        b.d.feed.flush().unwrap();
        let feed = std::fs::read_to_string(b.d.paths.activity_log()).unwrap();
        let said = |cmd: &str| feed.matches(&format!("\"{cmd}\"")).count();
        assert_eq!(said("queued_start_restored"), usize::from(!taken));
        assert_eq!(said("queued_ask_dropped_target_gone"), usize::from(taken));
        assert_eq!(said("queued_ask_restored"), 1);
    }
}
