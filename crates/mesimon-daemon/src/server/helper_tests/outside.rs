//! A ticket whose words came from outside the board is the person's to start
//! and wake, at the keyboard (T-498): never the crown's (T-1954), when it
//! asks or when a start that waited is made.

use super::starts::beside_root;
use super::*;
use mesimon_core::board::ExecutionPolicy;
use mesimon_core::command::HelperAct;
use mesimon_core::content::ImportOrigin;

const OUTSIDE: &str = "came from outside the board";

/// Every way the crown starts or wakes an agent.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Road {
    Spawn,
    OwnParked,
    Exited,
    Takeover,
    Ask,
    AskExited,
    FreshHelper,
    BareHelper,
    ToldHelper,
    AskHelper,
}
use self::Road::{
    Ask, AskExited, AskHelper, BareHelper, Exited, FreshHelper, OwnParked, Spawn, Takeover,
    ToldHelper,
};

const WAKES: [Road; 8] =
    [OwnParked, Exited, Takeover, Ask, AskExited, BareHelper, ToldHelper, AskHelper];

/// The worker's worktree is being cut again, so whatever starts there waits.
fn laid(road: Road) -> (Bed, uuid::Uuid) {
    let mut b = helper_bed("outside");
    let me = seat_crown(&mut b, SessionKind::Claude);
    b.d.board.sessions.last_mut().unwrap().started_by = None;
    provisioning(&mut b);
    let seat = b.seat;
    let rec = b.d.board.sessions.iter_mut().find(|s| s.id == seat).unwrap();
    rec.claude_has_prompted = true;
    rec.cwd = "/gone".into();
    match road {
        Spawn => b.d.board.sessions.retain(|s| s.id != seat),
        OwnParked | Ask => rec.set_state(SessionState::Sleeping),
        Exited | AskExited => {
            // Codex vouches for its own saved conversations, so no store on
            // this machine is read for one.
            rec.kind = SessionKind::Codex;
            rec.codex_thread_id = Some("thread".into());
            rec.codex_has_run_turn = true;
            rec.set_state(SessionState::Exited { reason: ExitReason::Crashed });
        }
        Takeover => {
            rec.set_state(SessionState::Sleeping);
            rec.started_by = None;
        }
        FreshHelper => {}
        BareHelper | ToldHelper | AskHelper => {
            // At rest, so a helper's words wait for the worktree alone.
            rec.set_state(end_turn());
            seat_helper(&mut b, REVIEW, "Review", SessionState::Sleeping);
        }
    }
    (b, me)
}

fn call(b: &mut Bed, me: uuid::Uuid, road: Road) -> Response {
    let key = "T-2".to_string();
    let helper = matches!(road, BareHelper | ToldHelper | AskHelper);
    let seen = Some(if helper { b.d.seen_stamp(b.worker) } else { b.d.seen_token(b.worker) });
    let start = |text: &str| HelperAct::Start { text: text.into(), expect_secs: Some(90) };
    let command = match road {
        Spawn | OwnParked | Exited | Takeover => Command::AgentStartTicket {
            key,
            seen,
            plan: false,
            // A person's own start and a Codex conversation keep their tier.
            tier: matches!(road, Spawn | OwnParked).then(|| "fable".into()),
            workspace: Some("worktree".into()),
            expect_secs: Some(90),
        },
        Ask | AskExited => Command::AgentAskTicket {
            key,
            text: "look again".into(),
            seen,
            plan: false,
            deliver: Deliver::Idle,
            expect_secs: Some(90),
        },
        FreshHelper | BareHelper | ToldHelper | AskHelper => Command::AgentHelper {
            key,
            helper: "Review".into(),
            tier: Some("fable".into()),
            seen,
            act: match road {
                AskHelper => HelperAct::Ask {
                    text: "look again".into(),
                    plan: false,
                    deliver: Deliver::Idle,
                    expect_secs: Some(90),
                },
                ToldHelper => start("the lexer too"),
                _ => start(""),
            },
        },
    };
    b.d.handle_agent(me, command)
}

/// The words of a ticket the crown may start become an outsider's.
fn edited(b: &mut Bed) {
    b.d.board.ticket_mut(b.worker).unwrap().execution_policy = ExecutionPolicy::OwnerOnly;
}

fn waiting(b: &Bed) -> usize {
    b.d.pending_spawns.len() + b.d.pending_resumes.len() + b.d.queued.len()
}

fn person(b: &mut Bed, command: Command) -> Response {
    let stream = Arc::new(Mutex::new(UnixStream::pair().unwrap().0));
    b.d.handle(Envelope { principal: Principal::Local, command }, &stream)
}

fn prompt(ticket: ulid::Ulid, queued: bool) -> Command {
    Command::PromptSession {
        ticket,
        text: "from the person".into(),
        queued,
        immediately: false,
        accept_plan: false,
        plan: false,
        tier: None,
        recipient: None,
        resend: false,
        uploads: vec![],
    }
}

fn unstarted(b: &Bed) -> usize {
    b.d.crown_wakes.iter().filter(|w| w.cause == WakeCause::Unstarted).count()
}

/// Refused on every road before anything of the ticket moves, whether the
/// policy or the import's origin says so; the same call on an ordinary
/// ticket is taken, and waits as the crown's.
#[test]
fn the_crown_starts_and_wakes_nobody_on_a_ticket_from_outside() {
    for road in [Spawn, FreshHelper].into_iter().chain(WAKES) {
        for imported in [false, true] {
            let (mut b, me) = laid(road);
            if imported {
                let origin = ImportOrigin { source: ulid::Ulid(8), item: ulid::Ulid(9) };
                b.d.board.ticket_mut(b.worker).unwrap().import_origin = Some(origin);
            } else {
                edited(&mut b);
            }
            let Response::Err { message } = call(&mut b, me, road) else { panic!("{road:?}") };
            assert!(message.contains(OUTSIDE), "{road:?}: {message}");
            assert_eq!(waiting(&b), 0, "{road:?}");
            let t = b.d.board.ticket(b.worker).unwrap();
            assert_eq!(t.tier.as_deref(), Some("opus"), "{road:?}: the tier did not move");
            assert!(!b.d.crown_expects.contains_key(SeatKey::primary(b.worker)), "{road:?}");
        }
        let (mut b, me) = laid(road);
        let answer = call(&mut b, me, road);
        assert!(!matches!(answer, Response::Err { .. }), "{road:?}: {answer:?}");
        assert_eq!(waiting(&b), 1, "{road:?}: {answer:?}");
        assert_eq!(!b.d.pending_resumes.is_empty(), WAKES.contains(&road), "{road:?}");
        for r in &b.d.pending_resumes {
            assert_eq!(r.by, Some(b.crown), "{road:?}");
        }
        for s in &b.d.pending_spawns {
            assert_eq!(s.source, SpawnSource::Crown(b.crown), "{road:?}");
        }
    }
}

/// An agent already awake was started by the person, and still takes words.
#[test]
fn an_awake_agent_on_a_ticket_from_outside_still_takes_the_crowns_words() {
    let (mut b, me) = laid(FreshHelper);
    edited(&mut b);
    let answer = call(&mut b, me, Ask);
    assert!(matches!(answer, Response::AgentAsked { .. }), "{answer:?}");
    assert_eq!(b.d.queued.len(), 1, "behind its turn");
    assert_eq!(b.d.queued[0].wakes_for, None);
}

/// Accepted on an ordinary ticket and left to wait for its worktree, then the
/// ticket's words come from outside: nothing launches, nothing is left of it,
/// and the crown hears why once. With no edit the wait goes on, the crown's.
#[test]
fn a_start_that_waited_is_judged_again_before_it_is_made() {
    for road in [Spawn, FreshHelper].into_iter().chain(WAKES) {
        let (mut b, me) = laid(road);
        call(&mut b, me, road);
        b.d.replay_worktree_waiters(b.worker);
        assert_eq!((waiting(&b), unstarted(&b)), (1, 0), "{road:?}: an ordinary ticket waits on");
        for r in &b.d.pending_resumes {
            assert_eq!(r.by, Some(b.crown), "{road:?}: carried through the replay");
        }

        edited(&mut b);
        b.d.replay_worktree_waiters(b.worker);
        assert_eq!((waiting(&b), unstarted(&b)), (0, 1), "{road:?}");
        let told = b.d.crown_wakes.iter().find(|w| w.cause == WakeCause::Unstarted).unwrap();
        assert!(told.unstarted_words().contains(OUTSIDE), "{road:?}");
        assert!(!b.d.crown_expects.contains_key(told.worker), "{road:?}");
        assert!(b.d.owed.is_empty(), "{road:?}");
        let awake = b.d.board.sessions.iter().filter(|s| s.ticket == b.worker);
        let awake = awake.filter(|s| s.state.has_pane()).count();
        assert_eq!(
            awake,
            usize::from(matches!(road, FreshHelper | BareHelper | ToldHelper | AskHelper))
        );
    }
}

/// The pane reaper holds a wake as a worktree does.
#[test]
fn a_wake_that_waited_for_the_reaper_is_judged_again() {
    for road in WAKES {
        let (mut b, me) = laid(road);
        // The reaping is found by the resume alone, as where it began after
        // the crown's call was admitted.
        let id = if matches!(road, BareHelper | ToldHelper | AskHelper) { REVIEW } else { b.seat };
        let sid = b.d.board.session(id).unwrap().sid16();
        b.d.responsive.reaping.insert(sid, Instant::now());
        call(&mut b, me, road);
        assert!(b.d.responsive.resumes.contains(&id), "{road:?}");
        assert_eq!(b.d.pending_resumes[0].by, Some(b.crown), "{road:?}");
        edited(&mut b);
        let resumes = std::mem::take(&mut b.d.pending_resumes);
        b.d.replay_resumes(resumes);
        assert_eq!((waiting(&b), unstarted(&b)), (0, 1), "{road:?}");
    }
}

/// The person asks for the wake the crown's call left waiting: it is theirs,
/// parked or exited, and no edit refuses it.
#[test]
fn the_person_takes_over_a_waiting_wake() {
    for road in [OwnParked, Exited, Takeover, Ask, AskExited] {
        for gesture in ["wake", "resume", "words", "bound", "queue", "column"] {
            let exited = matches!(road, Exited | AskExited);
            if gesture == "wake" && exited {
                continue; // an exited agent is resumed, never woken
            }
            let (mut b, me) = laid(road);
            call(&mut b, me, road);
            assert_eq!(b.d.pending_resumes[0].by, Some(b.crown), "{road:?}");
            let (id, ticket) = (b.seat, b.worker);
            let command = match gesture {
                "wake" => Command::WakeSession { id },
                "resume" => Command::ResumeSession { id, confirm: false },
                "column" => Command::PromptColumn {
                    column: "TODO".into(),
                    text: "from the person".into(),
                    queued: false,
                    accept_plan: false,
                    requests: Default::default(),
                },
                "bound" => Command::PromptSessionBound {
                    ticket,
                    session: id,
                    text: "from the person".into(),
                    queued: false,
                    immediately: false,
                    accept_plan: false,
                    plan: false,
                    tier: None,
                    resume: exited,
                    resend: false,
                    uploads: vec![],
                },
                _ => prompt(ticket, gesture == "queue"),
            };
            if gesture == "column" {
                // The column holds the worker's ticket alone.
                b.d.board.tickets.iter_mut().filter(|t| t.id != ticket).for_each(|t| {
                    t.column = "REVIEW".into();
                });
            }
            let answer = person(&mut b, command);
            // Queued words to an exited agent read as undelivered though they
            // ride the wake, as before T-1954: its record holds no seat yet.
            if !(gesture == "queue" && exited) {
                assert!(!matches!(answer, Response::Err { .. }), "{road:?} {gesture}: {answer:?}");
            }
            assert_eq!(b.d.pending_resumes.len(), 1, "{road:?} {gesture}");
            assert_eq!(b.d.pending_resumes[0].by, None, "{road:?} {gesture}");
            let told = unstarted(&b);
            edited(&mut b);
            b.d.replay_worktree_waiters(ticket);
            assert_eq!(b.d.pending_resumes.len(), 1, "{road:?} {gesture}: still on its way");
            assert_eq!(unstarted(&b), told, "{road:?} {gesture}: the crown hears no refusal");
        }
    }
}

/// The crown's ask held for the person's send is the person's once sent, at
/// once or by the queue, on a ticket whose words came from outside since.
#[test]
fn a_held_ask_the_person_sends_is_the_persons() {
    for confirm in [false, true] {
        let (mut b, me) = laid(Takeover);
        let answer = call(&mut b, me, Ask);
        assert!(matches!(answer, Response::AgentAsked { held_for_person: true, .. }), "{answer:?}");
        assert_eq!(b.d.queued[0].wakes_for, Some(b.crown));
        edited(&mut b);
        b.d.drain_queue();
        assert_eq!(b.d.queued.len(), 1, "held for the person all the same");
        let ticket = b.worker;
        let command = if confirm {
            Command::ConfirmQueuedAsk {
                ticket,
                text: "look again".into(),
                accept_plan: false,
                plan: false,
                deliver: Deliver::Idle,
            }
        } else {
            Command::SendQueuedAsk { ticket, entry: None }
        };
        let answer = person(&mut b, command);
        assert!(!matches!(answer, Response::Err { .. }), "{confirm}: {answer:?}");
        assert_eq!(b.d.pending_resumes.len(), 1, "{confirm}");
        assert_eq!(b.d.pending_resumes[0].by, None, "{confirm}");
        b.d.replay_worktree_waiters(ticket);
        assert_eq!((b.d.pending_resumes.len(), unstarted(&b)), (1, 0), "{confirm}");
    }
}

/// The crown's call on a wake the person already asked for joins it, and
/// makes it no less the person's.
#[test]
fn the_crown_joining_the_persons_wake_leaves_it_theirs() {
    for road in [OwnParked, Exited, Ask, AskExited] {
        let (mut b, me) = laid(road);
        let id = b.seat;
        let answer = person(&mut b, Command::ResumeSession { id, confirm: false });
        assert!(matches!(answer, Response::Provisioning), "{road:?}: {answer:?}");
        // The person's wake kept the seat the worn crown's (T-583).
        call(&mut b, me, road);
        assert_eq!(b.d.pending_resumes.len(), 1, "{road:?}");
        assert_eq!(b.d.pending_resumes[0].by, None, "{road:?}");
        edited(&mut b);
        b.d.replay_worktree_waiters(b.worker);
        assert_eq!(b.d.pending_resumes.len(), 1, "{road:?}");
    }
}

/// The person's own start and wake of the ticket go as they did.
#[test]
fn the_person_starts_and_wakes_a_ticket_from_outside() {
    for road in [Spawn, OwnParked, Exited] {
        let (mut b, _) = laid(road);
        edited(&mut b);
        let (id, ticket) = (b.seat, b.worker);
        let answer = person(
            &mut b,
            match road {
                Spawn => Command::SpawnSession {
                    ticket,
                    kind: SessionKind::Claude,
                    submit_prompt: true,
                    plan: false,
                },
                OwnParked => Command::WakeSession { id },
                _ => Command::ResumeSession { id, confirm: false },
            },
        );
        assert!(matches!(answer, Response::Provisioning), "{road:?}: {answer:?}");
        b.d.replay_worktree_waiters(ticket);
        assert_eq!(waiting(&b), 1, "{road:?}");
    }
}

/// A helper's wake whose worktree was freed waits again, for the main
/// checkout (T-2033), and is still the crown's there: an edit before that
/// queues nothing, and one after it is met at the drain. The queue's file
/// never holds it. The person's own waits and goes.
#[test]
fn a_wake_queued_again_for_the_main_checkout_keeps_whose_it_is() {
    let resume = |b: &Bed, by, prompt: Option<&str>| PendingResume {
        cause: ResumeCause::ParkedWake,
        by,
        ticket: b.worker,
        session: REVIEW,
        confirm: false,
        prompt: prompt.map(Into::into),
        prompt_receipt: None,
        brief: false,
        plan: false,
        ack: Ack::PROMPT,
        ask: None,
        assistant: None,
        phone: None,
    };
    let saved = |b: &Bed| {
        std::fs::read_to_string(b.d.paths.queue_file()).unwrap_or_default().contains("ticket")
    };
    for prompt in [None, Some("the lexer too")] {
        // Before: refused where it stands.
        let mut b = beside_root("again", SessionKind::Claude, SessionState::Sleeping);
        let waiting_wake = resume(&b, Some(b.crown), prompt);
        edited(&mut b);
        b.d.replay_resumes(vec![waiting_wake]);
        assert_eq!((waiting(&b), unstarted(&b)), (0, 1), "{prompt:?}");

        for (by_crown, edit) in [(true, true), (true, false), (false, true)] {
            let mut b = beside_root("again", SessionKind::Claude, SessionState::Sleeping);
            let by = by_crown.then_some(b.crown);
            let waiting_wake = resume(&b, by, prompt);
            b.d.replay_resumes(vec![waiting_wake]);
            assert_eq!(b.d.queued.len(), 1);
            assert_eq!((b.d.queued[0].wakes_for, b.d.queued[0].by), (by, None));
            assert_eq!(saved(&b), !by_crown, "the crown's never waits in a file");
            if edit {
                edited(&mut b);
            }
            // The agent on the main checkout rests, and a reaper holds the
            // helper's old pane, so a wake that goes is seen to wait.
            for s in b.d.board.sessions.iter_mut().filter(|s| s.ticket == ulid::Ulid(3)) {
                s.set_state(end_turn());
            }
            let sid = b.d.board.session(REVIEW).unwrap().sid16();
            b.d.responsive.reaping.insert(sid, Instant::now());
            b.d.drain_queue();
            assert!(b.d.queued.is_empty(), "{prompt:?} {by_crown} {edit}");
            let refused = by_crown && edit;
            assert_eq!(b.d.pending_resumes.len(), usize::from(!refused), "{by_crown} {edit}");
            assert_eq!(unstarted(&b), usize::from(refused), "{by_crown} {edit}");
            if let Some(r) = b.d.pending_resumes.first() {
                assert_eq!(r.by, by, "handed on");
            }
        }
    }

    // The person asks for the same wake: theirs, though it still waits.
    let mut b = beside_root("again", SessionKind::Claude, SessionState::Sleeping);
    let waiting_wake = resume(&b, Some(b.crown), None);
    b.d.replay_resumes(vec![waiting_wake]);
    person(&mut b, Command::WakeSession { id: REVIEW });
    assert_eq!((b.d.queued.len(), b.d.queued[0].wakes_for), (1, None));
}
