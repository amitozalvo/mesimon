//! Words, a resend, a tier and a queued entry bound to one session of a
//! ticket (T-2034), and what an awake helper keeps on the board.

use super::*;

fn local(b: &mut Bed, command: Command) -> Response {
    let stream = Arc::new(Mutex::new(UnixStream::pair().unwrap().0));
    b.d.handle(Envelope { principal: Principal::Local, command }, &stream)
}

/// The ticket page's field, on `session`'s row.
fn ask(b: &mut Bed, session: uuid::Uuid, text: &str, queued: bool, tier: Option<&str>) -> Response {
    let command = Command::PromptSessionBound {
        ticket: b.worker,
        session,
        text: text.into(),
        queued,
        immediately: false,
        accept_plan: false,
        plan: false,
        tier: tier.map(Into::into),
        resume: false,
        resend: false,
        uploads: Vec::new(),
    };
    local(b, command)
}

/// Every seat's queued words, by whose they are.
fn waiting(b: &Bed) -> Vec<(SeatKey, String)> {
    b.d.queued.iter().map(|q| (q.key(), q.text.clone())).collect()
}

/// Words go to the session they were written to. One that lost its seat, to
/// another agent or to nobody, takes nothing, and neither does the agent now
/// in its place.
#[test]
fn bound_words_reach_their_session_or_nobody() {
    let mut b = helper_bed("bound");
    let helper = seat_helper(&mut b, REVIEW, "Review", SessionState::Running);
    b.d.board.sessions[0].claude_has_prompted = true;
    b.d.board.sessions[1].set_state(SessionState::Running);
    ask(&mut b, REVIEW, "for the helper", true, None);
    let primary = b.seat;
    ask(&mut b, primary, "for the primary", true, None);
    let both = [
        (helper, "for the helper".to_string()),
        (SeatKey::primary(b.worker), "for the primary".to_string()),
    ];
    assert_eq!(waiting(&b), both);
    let rows = b.d.pending_items();
    assert_eq!(rows.iter().map(|p| p.helper).collect::<Vec<_>>(), [Some(REVIEW), None]);

    b.d.queued.clear();
    // The primary ended and a new one has the seat; the helper is gone.
    let next = uuid::Uuid::from_u128(0x99);
    let mut rec = b.d.board.session(primary).unwrap().clone();
    rec.id = next;
    b.d.board
        .sessions
        .iter_mut()
        .find(|s| s.id == primary)
        .unwrap()
        .set_state(SessionState::Exited { reason: ExitReason::Crashed });
    b.d.board.sessions.push(rec);
    b.d.board.sessions.retain(|s| s.id != REVIEW);
    let gone = "that session is no longer on this ticket ∙ nothing was sent";
    for session in [primary, REVIEW] {
        assert_eq!(message(ask(&mut b, session, "late", false, None)), gone);
        assert_eq!(message(ask(&mut b, session, "late", true, Some("opus"))), gone);
    }
    assert!(b.d.queued.is_empty() && b.d.owed.is_empty());
    assert_eq!(b.d.board.ticket(b.worker).unwrap().tier.as_deref(), Some("opus"));
}

/// A session that ended after its words were begun takes none of them, sent
/// or queued, and no conversation is started for them. The field opened on
/// one already ended says so, and its words resume it.
#[test]
fn words_for_a_session_that_ended_since_start_nothing() {
    let mut b = helper_bed("bound-ended");
    seat_helper(&mut b, REVIEW, "Review", SessionState::Running);
    b.d.board.sessions[0].claude_has_prompted = true;
    let primary = b.seat;
    let states =
        |b: &Bed| b.d.board.sessions.iter().map(|s| (s.id, s.state.clone())).collect::<Vec<_>>();
    for reason in [ExitReason::Crashed, ExitReason::Killed] {
        for session in [REVIEW, primary] {
            let rec = b.d.board.sessions.iter_mut().find(|s| s.id == session).unwrap();
            rec.set_state(SessionState::Exited { reason });
            let before = states(&b);
            for queued in [false, true] {
                assert_eq!(
                    message(ask(&mut b, session, "late", queued, None)),
                    mesimon_core::command::BOUND_SESSION_ENDED,
                    "{reason:?}, queued {queued}"
                );
            }
            assert_eq!(states(&b), before, "{reason:?}: nothing woke or started");
            assert!(b.d.queued.is_empty() && b.d.owed.is_empty());
        }
        for session in [REVIEW, primary] {
            assert!(b.d.bound_seat(b.worker, session, true).is_ok(), "its own row resumes it");
        }
    }
}

/// The field's tier pick is the bound session's: a helper's moves its own
/// record, and a tier it already has on the ticket refuses the whole send.
#[test]
fn a_bound_tier_pick_is_the_helpers_own() {
    let mut b = helper_bed("bound-tier");
    let helper = seat_helper(&mut b, REVIEW, "Review", SessionState::Running);
    b.d.board.sessions[0].claude_has_prompted = true;
    seat_helper(&mut b, AUDIT, "Review", SessionState::Running);
    b.d.board.sessions[0].tier = "opus".into();
    let taken = "this ticket already has Review (opus)";
    assert_eq!(message(ask(&mut b, REVIEW, "look", false, Some("opus"))), taken);
    let switch = |b: &mut Bed, session| {
        local(b, Command::SetSessionTier { ticket: b.worker, session, tier: "opus".into() })
    };
    assert_eq!(message(switch(&mut b, REVIEW)), taken);
    assert!(b.d.queued.is_empty() && b.d.owed.is_empty(), "no word went");

    b.d.board.sessions.retain(|s| s.id != AUDIT);
    // Mid-turn, so the words wait for the switch.
    ask(&mut b, REVIEW, "look", false, Some("opus"));
    assert_eq!(waiting(&b), [(helper, "look".to_string())]);
    assert_eq!(b.d.board.session(REVIEW).unwrap().tier, "opus");
    assert_eq!(b.d.board.ticket(b.worker).unwrap().tier.as_deref(), Some("opus"));
}

/// A tier alone, bound: the primary's is the ticket's pick, and one meant for
/// a session since replaced moves nobody, the agent now there least of all.
#[test]
fn a_bound_tier_never_moves_the_session_that_took_over() {
    let mut b = helper_bed("bound-tier-gone");
    seat_helper(&mut b, REVIEW, "Review", SessionState::Running);
    let (ticket, primary) = (b.worker, b.seat);
    let switch = |b: &mut Bed, session, tier: &str| {
        local(b, Command::SetSessionTier { ticket, session, tier: tier.into() })
    };
    let ran = b.d.board.session(REVIEW).unwrap().tier.clone();
    assert!(matches!(switch(&mut b, primary, "opus"), Response::Ok));
    assert_eq!(b.d.board.ticket(ticket).unwrap().tier.as_deref(), Some("opus"));
    assert_eq!(b.d.board.session(REVIEW).unwrap().tier, ran, "the helper's is its own");

    let mut next = b.d.board.session(primary).unwrap().clone();
    next.id = uuid::Uuid::from_u128(0x99);
    let ended = b.d.board.sessions.iter_mut().find(|s| s.id == primary).unwrap();
    ended.set_state(SessionState::Exited { reason: ExitReason::Crashed });
    b.d.board.sessions.push(next);
    let gone = mesimon_core::command::BOUND_SESSION_GONE;
    assert_eq!(message(switch(&mut b, primary, "claude")), gone);
    assert_eq!(b.d.board.ticket(ticket).unwrap().tier.as_deref(), Some("opus"));
}

/// The keys on a queued row act on the entry drawn: a helper's is its own,
/// and the primary's waits untouched.
#[test]
fn a_helpers_queued_words_are_taken_back_by_their_entry() {
    let mut b = helper_bed("bound-queue");
    seat_helper(&mut b, REVIEW, "Review", SessionState::Running);
    for (id, seat) in [(b.seat, QueuedSeat::Pane(b.seat)), (REVIEW, QueuedSeat::Pane(REVIEW))] {
        let entry = queued(&b, id, seat);
        b.d.queued.push(entry);
    }
    let entry = b.d.queued[1].queued_order;
    let ticket = b.worker;
    let dropped = local(&mut b, Command::DropQueuedAsk { ticket, entry: Some(entry) });
    assert!(matches!(dropped, Response::Ok), "{dropped:?}");
    assert_eq!(waiting(&b), [(SeatKey::primary(ticket), "look again".to_string())]);
}

/// A resend is the bound seat's own unsent words.
#[test]
fn a_bound_resend_is_the_helpers_unsent_words() {
    let mut b = helper_bed("bound-resend");
    let helper = seat_helper(&mut b, REVIEW, "Review", end_turn());
    let resend = |b: &mut Bed, session| {
        let command = Command::PromptSessionBound {
            ticket: b.worker,
            session,
            text: String::new(),
            queued: false,
            immediately: false,
            accept_plan: false,
            plan: false,
            tier: None,
            resume: false,
            resend: true,
            uploads: Vec::new(),
        };
        local(b, command)
    };
    b.d.board.sessions[0].unsent =
        Some(mesimon_core::board::Unsent { text: "Look.".into(), ..Default::default() });
    let primary = b.seat;
    assert_eq!(message(resend(&mut b, primary)), "nothing unsent on this seat");
    let sent = resend(&mut b, REVIEW);
    assert!(matches!(sent, Response::Ok), "{sent:?}");
    assert!(b.d.owed.contains_key(&REVIEW) && !b.d.owed.contains_key(&primary));
    assert_eq!(b.d.seat_key_of(REVIEW, b.worker), helper);
}

/// An awake helper, idle or not, keeps its ticket on the board, and the
/// refusal parks nobody: the primary stays as it was.
#[test]
fn a_snooze_or_archive_with_an_awake_helper_parks_nobody() {
    let mut b = helper_bed("snooze");
    let long_idle = |b: &mut Bed| {
        for s in &mut b.d.board.sessions {
            if s.state.has_pane() {
                s.set_state(end_turn());
            }
        }
    };
    seat_helper(&mut b, REVIEW, "Review", end_turn());
    long_idle(&mut b);
    let id = b.worker;
    let snooze = Command::SnoozeTicket { id, until: now_secs() + 3600, needs_you: false };
    for command in [snooze, Command::ArchiveTicket { id }] {
        assert_eq!(message(local(&mut b, command)), "Review is still awake ∙ sleep it first");
        assert!(b.d.board.ticket(id).unwrap().archived.is_none());
        assert_eq!(b.d.board.ticket_awake_sessions(id), 2, "nothing was parked");
    }
}
