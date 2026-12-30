use super::*;
use crownask::ledger_tests::{bed, Bed};

const CROWN_SESSION: uuid::Uuid = uuid::Uuid::from_u128(1787);

/// T-2 is a watched person's parked agent. Its worktree is being rebuilt.
pub(super) fn parked() -> Bed {
    let mut b = bed("takeover");
    let d = &mut b.d;
    let cwd = d.paths.repo_root.join("rebuilding");
    let worker = &mut d.board.sessions[0];
    worker.set_state(SessionState::Sleeping);
    worker.cwd = cwd.display().to_string();
    d.board.crown_budget = 1;
    d.board.ticket_mut(b.worker).unwrap().workspace = Some(WorkspaceStrategy::Worktree);
    d.worktrees.insert(
        b.worker,
        Binding::new(
            cwd,
            "msmn/test".into(),
            String::new(),
            String::new(),
            BindingStatus::Provisioning,
        ),
    );
    d.crown_watched.insert(b.worker);
    d.board.sessions.push(SessionRecord::new(
        CROWN_SESSION,
        SessionKind::Claude,
        b.crown,
        vec!["claude".into()],
        d.paths.repo_root.display().to_string(),
        SessionState::Running,
    ));
    b
}

pub(super) fn start(b: &mut Bed, key: &str) -> Response {
    let id = b.d.board.ticket_by_key(key).unwrap().id;
    let seen = b.d.seen_token(id);
    b.d.handle_agent(
        CROWN_SESSION,
        Command::AgentStartTicket {
            key: key.into(),
            seen: Some(seen),
            plan: false,
            tier: None,
            workspace: Some("worktree".into()),
            expect_secs: Some(90),
        },
    )
}

fn local(b: &mut Bed, command: Command) -> Response {
    let (stream, _peer) = UnixStream::pair().unwrap();
    b.d.handle(Envelope { principal: Principal::Local, command }, &Arc::new(Mutex::new(stream)))
}

#[test]
fn a_person_keeps_a_pending_wake_in_either_order() {
    for gesture in ["wake", "words", "queue", "uncrown"] {
        let mut b = parked();
        let id = b.seat;
        let ticket = b.worker;
        let receipt = start(&mut b, "T-2");
        assert!(
            matches!(
                receipt,
                Response::AgentStarted { session_started: false, woken: true, budget_left: 0, .. }
            ),
            "{receipt:?}"
        );
        assert_eq!(b.d.pending_resumes[0].cause, ResumeCause::CrownTakeover(b.crown));
        let other = start(&mut b, "T-3");
        assert!(
            matches!(other, Response::Err { ref message } if message.contains("budget is spent")),
            "{other:?}"
        );
        assert_eq!(b.d.board.session(id).unwrap().started_by, None);
        let command = match gesture {
            "wake" => Command::WakeSession { id },
            "uncrown" => Command::Uncrown,
            _ => Command::PromptSession {
                ticket,
                text: "from the person".into(),
                queued: gesture == "queue",
                immediately: false,
                accept_plan: false,
                plan: false,
                tier: None,
                recipient: None,
                resend: false,
                uploads: vec![],
            },
        };
        let reply = local(&mut b, command);
        assert!(!matches!(reply, Response::Err { .. }), "{gesture}: {reply:?}");
        assert_eq!(b.d.pending_resumes[0].cause, ResumeCause::ParkedWake, "{gesture}");
        assert!(b.d.crown_seats().0.is_empty(), "{gesture} frees the reservation");
        if gesture == "uncrown" {
            assert!(matches!(b.d.crown_ticket(b.crown), Response::Ok));
        }
        let refused = start(&mut b, "T-2");
        assert!(
            matches!(refused, Response::Err { ref message } if message.contains("wake pending")),
            "{refused:?}"
        );
        assert_eq!(b.d.pending_resumes.len(), 1);
        assert_eq!(b.d.pending_resumes[0].cause, ResumeCause::ParkedWake);
    }
}

#[test]
fn blank_queued_enter_on_an_unprompted_seat_keeps_the_persons_pending_wake() {
    let mut b = parked();
    let ticket = b.worker;
    let path = b.d.paths.repo_root.join("unwritten.jsonl");
    b.d.board.sessions[0].transcript_path = Some(path.display().to_string());
    assert!(b.d.unprompted(b.seat));
    assert!(matches!(start(&mut b, "T-2"), Response::AgentStarted { session_started: false, .. }));
    let reply = local(
        &mut b,
        Command::PromptSession {
            ticket,
            text: String::new(),
            queued: true,
            immediately: false,
            accept_plan: false,
            plan: false,
            tier: None,
            recipient: None,
            resend: false,
            uploads: vec![],
        },
    );
    assert!(matches!(reply, Response::Provisioning), "{reply:?}");
    let wake = &b.d.pending_resumes[0];
    assert!(wake.brief);
    assert_eq!(wake.cause, ResumeCause::ParkedWake);
}

#[test]
fn a_person_superseding_an_unwatched_takeover_tells_the_crown_once_and_retires_its_expectation() {
    let mut b = parked();
    b.d.crown_watched.clear();
    let id = b.seat;
    assert!(matches!(
        start(&mut b, "T-2"),
        Response::AgentStarted { session_started: false, woken: true, .. }
    ));
    assert!(b.d.crown_expects.contains_key(SeatKey::primary(b.worker)));
    assert!(matches!(local(&mut b, Command::WakeSession { id }), Response::Provisioning));
    assert!(!b.d.crown_expects.contains_key(SeatKey::primary(b.worker)));
    assert_eq!(b.d.crown_wakes.len(), 1);
    assert_eq!(b.d.crown_wake_text(), "T-2 \"T-2\" could not start (the person took over the pending wake and keeps the seat) ∙ get_ticket key=T-2 for state and notes");
    // Once delivered, a repeated gesture cannot owe the line again.
    b.d.crown_wakes.clear();
    assert!(matches!(local(&mut b, Command::WakeSession { id }), Response::Provisioning));
    assert!(b.d.crown_wakes.is_empty());
}

#[test]
fn reaper_then_worktree_keeps_the_claim_until_failure_and_notifies_once() {
    let mut b = parked();
    let sid = b.d.board.session(b.seat).unwrap().sid16();
    let generation = Instant::now();
    b.d.responsive.reaping.insert(sid.clone(), generation);
    assert!(matches!(start(&mut b, "T-2"), Response::AgentStarted { session_started: false, .. }));
    assert!(b.d.responsive.resumes.contains(&b.seat));
    b.d.reaped(vec![(sid, generation, responsive::Reap::Gone)], Duration::ZERO);
    assert!(!b.d.responsive.resumes.contains(&b.seat));
    assert_eq!(b.d.pending_resumes[0].cause, ResumeCause::CrownTakeover(b.crown));
    assert_eq!(b.d.crown_seats().0, ["T-2"]);
    b.d.on_provisioned(
        b.worker,
        Err(("worktree".into(), "failed to rebuild".into())),
        Duration::ZERO,
        vec![],
    );
    assert!(b.d.pending_resumes.is_empty());
    assert!(b.d.crown_seats().0.is_empty());
    assert!(b.d.crown_watched.contains(&b.worker));
    assert_eq!(b.d.board.session(b.seat).unwrap().started_by, None);
    assert_eq!(
        b.d.crown_wakes
            .iter()
            .filter(|w| w.worker == SeatKey::primary(b.worker)
                && w.cause == crownwake::WakeCause::Unstarted)
            .count(),
        1
    );
}

#[test]
fn a_deferred_wake_of_an_already_owned_seat_also_reserves_one_slot() {
    let mut b = parked();
    b.d.board.sessions[0].started_by = Some(b.crown);
    let receipt = start(&mut b, "T-2");
    assert!(
        matches!(receipt, Response::AgentStarted { session_started: false, budget_left: 0, .. }),
        "{receipt:?}"
    );
    assert_eq!(b.d.pending_resumes[0].cause, ResumeCause::ParkedWake);
    let repeated = start(&mut b, "T-2");
    assert!(
        matches!(repeated, Response::AgentStarted { session_started: false, budget_left: 0, .. }),
        "{repeated:?}"
    );
}

#[test]
fn restoring_a_watch_between_the_two_writes_follows_the_durable_owner() {
    let mut b = parked();
    let receipt = start(&mut b, "T-2");
    assert!(matches!(receipt, Response::AgentStarted { session_started: false, .. }));
    b.d.persist_crown();
    for committed in [false, true] {
        let mut restarted = parked();
        restarted.d.board.sessions[0].started_by = committed.then_some(b.crown);
        let (ledger, _, _) = crownledger::load_or_recover(&b.d.paths);
        restarted.d.restore_crown(ledger);
        assert!(restarted.d.pending_resumes.is_empty());
        assert_eq!(restarted.d.crown_watched.contains(&b.worker), !committed);
        assert_eq!(restarted.d.board.started_by_crown(b.worker), committed);
    }
}

#[test]
fn a_failed_worktree_root_refuses_before_a_takeover_can_reserve_the_seat() {
    let mut b = parked();
    b.d.worktrees.get_mut(&b.worker).unwrap().status = BindingStatus::Evicted;
    std::fs::write(b.d.paths.worktrees_root(), "occupied").unwrap();
    let reply = start(&mut b, "T-2");
    assert!(matches!(reply, Response::Err { .. }), "{reply:?}");
    assert!(b.d.pending_resumes.is_empty());
    assert!(b.d.crown_seats().0.is_empty());
    assert!(b.d.crown_watched.contains(&b.worker));
    assert_eq!(b.d.board.session(b.seat).unwrap().started_by, None);
}
