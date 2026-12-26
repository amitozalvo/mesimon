//! Plain words for a ticket's own agent do not wait for its helpers (T-2114),
//! and everything that is more than words, or comes from anyone else, does.

use super::*;

const ELSEWHERE: uuid::Uuid = uuid::Uuid::from_u128(0x2114);

fn main_rec(b: &mut Bed) -> &mut SessionRecord {
    let seat = b.seat;
    b.d.board.sessions.iter_mut().find(|s| s.id == seat).unwrap()
}

/// The ticket's agent idle in a pane that takes words down the mod, and its
/// helper Review in `state`.
fn beside(name: &str, state: SessionState) -> Bed {
    let mut b = helper_bed(name);
    let seat = b.seat;
    seat_helper(&mut b, REVIEW, "Review", state);
    let rec = main_rec(&mut b);
    (rec.road, rec.confidence) = (Road::Mod, Confidence::High);
    rec.set_state(end_turn());
    b.d.modroad.seat_bridge(seat, &["submit"]);
    b
}

/// Another ticket's agent in the same checkout, idle and taking words.
fn neighbour(b: &mut Bed, ticket: ulid::Ulid) {
    let mut rec = main_rec(b).clone();
    (rec.id, rec.ticket, rec.pane_key) = (ELSEWHERE, ticket, Some("100:%77".into()));
    b.d.board.sessions.push(rec);
    b.d.modroad.seat_bridge(ELSEWHERE, &["submit"]);
}

fn words(b: &mut Bed, text: &str) -> u64 {
    let mut q = queued(b, b.seat, QueuedSeat::Pane(b.seat));
    q.text = text.into();
    let order = q.queued_order;
    b.d.queued.push(q);
    order
}

fn holds(b: &Bed, q: &QueuedAsk) -> bool {
    !b.d.ask_holders(q).is_empty() || b.d.ask_unresolved(q)
}

fn sent(b: &Bed, id: uuid::Uuid) -> Option<&str> {
    b.d.owed.get(&id)?.sent.as_ref().map(|p| p.text.as_str())
}

const ASKS: SessionState = SessionState::RequiresAction { reason: Reason::Question };
const LOST: SessionState = SessionState::Unknown { reason: UnknownReason::DaemonRestarted };

/// Every way a helper holds a checkout.
fn helpers_at_work() -> [SessionState; 5] {
    let tasks = SessionState::Idle { stop_reason: StopReason::Background };
    [SessionState::Running, SessionState::Spawning, tasks, ASKS, LOST]
}

/// The case of T-2025: the crown idle, its helper mid-turn, a message queued.
/// It goes on the next pass, on a crown's ticket and on any other.
#[test]
fn words_reach_an_idle_agent_while_its_helper_works() {
    for crowned in [true, false] {
        for state in helpers_at_work() {
            let case = format!("crowned {crowned}, helper {state:?}");
            let mut b = beside("past", state);
            b.d.board.crown = Some(if crowned { b.worker } else { b.crown });
            words(&mut b, "how is it going?");
            let order = b.d.queue_order();
            assert!(b.d.ask_waits_on(SeatKey::primary(b.worker), &order).is_empty(), "{case}");
            assert!(b.d.drain_queue(), "{case}");
            assert_eq!(sent(&b, b.seat), Some("how is it going?"), "{case}");
            assert!(b.d.queued.is_empty(), "{case}");
        }
    }
    // Words of ours on their way to the helper hold them no more than its turn.
    let mut b = beside("past-owed", end_turn());
    let helper = SeatKey::helper(b.worker, REVIEW);
    b.d.owed.insert(REVIEW, Owed::pasted(helper, Ack::PROMPT, now_ms()));
    words(&mut b, "go on");
    assert!(b.d.drain_queue() && sent(&b, b.seat) == Some("go on"));
}

/// The rule reads neither side's provider: a Codex helper the board lost
/// sight of, with side work or still stopping is passed like any other, by a
/// Claude, a Codex or an agy agent.
#[test]
fn no_provider_on_either_side_changes_the_rule() {
    for main in [SessionKind::Claude, SessionKind::Codex, SessionKind::Agy] {
        for helper in [SessionKind::Claude, SessionKind::Codex, SessionKind::Agy] {
            for state in helpers_at_work() {
                let mut b = beside("kinds", state.clone());
                b.d.board.sessions[0].kind = helper;
                main_rec(&mut b).kind = main;
                let q = queued(&b, b.seat, QueuedSeat::Pane(b.seat));
                assert!(!holds(&b, &q), "{main:?} beside {helper:?} {state:?}");
            }
        }
        for sign in 0..3 {
            let mut b =
                beside("codex", if sign == 2 { SessionState::Sleeping } else { end_turn() });
            main_rec(&mut b).kind = main;
            let rec = &mut b.d.board.sessions[0];
            rec.kind = SessionKind::Codex;
            (rec.observation_hold, rec.codex_side_work, rec.codex_stopping) =
                (sign == 0, sign == 1, sign == 2);
            assert!(mesimon_core::quiet::is_working(rec), "sign {sign}");
            let mut q = queued(&b, b.seat, QueuedSeat::Pane(b.seat));
            assert!(!holds(&b, &q), "{main:?}, sign {sign}");
            q.text = "!git commit -am wip".into();
            assert!(holds(&b, &q), "{main:?}, sign {sign}: a shell line");
        }
    }
}

/// What is more than words waits for the helper as it did.
#[test]
fn more_than_words_still_waits_for_the_helper() {
    type Edit = fn(&mut QueuedAsk);
    let edits: [(&str, Edit); 10] = [
        ("plan mode", |q| q.plan = true),
        ("a plan's accept", |q| q.accept_plan = true),
        ("words on that accept", |q| q.send_on_accept = true),
        ("a launch's staged words", |q| q.staged_at = Some(1)),
        ("a tier switch's own words", |q| q.board_relaunch = true),
        ("a shell line", |q| q.text = "!git commit -am wip".into()),
        ("an indented shell line", |q| q.text = "\n !git commit -am wip".into()),
        ("a command", |q| q.text = "/compact".into()),
        ("a wake", |q| {
            let QueuedSeat::Pane(id) = q.seat else { panic!() };
            q.seat = QueuedSeat::Wake(id);
        }),
        ("a start", |q| q.seat = QueuedSeat::Start(AgentProvider::ClaudeCode, None)),
    ];
    for state in helpers_at_work() {
        let b = beside("more", state.clone());
        for (what, edit) in &edits {
            let mut q = queued(&b, b.seat, QueuedSeat::Pane(b.seat));
            assert!(!holds(&b, &q));
            edit(&mut q);
            assert!(holds(&b, &q), "{what}, helper {state:?}");
        }
        // Words that would carry a tier switch.
        let mut b = beside("tier", state.clone());
        main_rec(&mut b).tier_owed = true;
        let q = queued(&b, b.seat, QueuedSeat::Pane(b.seat));
        assert!(holds(&b, &q), "a tier switch, helper {state:?}");
    }
    let mut b = beside("shell-drain", SessionState::Running);
    words(&mut b, "!git commit -am wip");
    assert!(!b.d.drain_queue() && b.d.owed.is_empty() && b.d.queued.len() == 1);
    // The merge train and a plan's accept still count the helper.
    let cwd = b.d.board.sessions[0].cwd.clone();
    assert_eq!(b.d.checkout_holders(&cwd), [b.worker]);
    assert_eq!(b.d.accept_holders(&cwd), [b.worker]);
}

/// Anyone but the ticket's own helpers holds the words, the helper at work
/// or not: another ticket's agent, one that cannot be read, words on their
/// way to it, a deleted ticket's agent still closing, and the agent's own
/// words not yet confirmed.
#[test]
fn everyone_else_in_the_checkout_still_holds_the_words() {
    for state in [SessionState::Running, end_turn()] {
        for who in ["running", "unread", "owed", "closing", "own"] {
            let mut b = beside("else", state.clone());
            words(&mut b, "go on");
            let other = ulid::Ulid(3);
            match who {
                "own" => {
                    let owed = Owed::pasted(SeatKey::primary(b.worker), Ack::PROMPT, now_ms());
                    b.d.owed.insert(b.seat, owed);
                }
                "closing" => {
                    neighbour(&mut b, other);
                    let mut rec = b.d.board.sessions.pop().unwrap();
                    rec.set_state(SessionState::Running);
                    let at = b.d.board.tickets.iter().position(|t| t.id == other).unwrap();
                    let entry = GraceEntry {
                        ticket: b.d.board.tickets.remove(at),
                        sessions: vec![rec],
                        expires: Instant::now() + Duration::from_secs(30),
                        discard_worktree: false,
                        notes: Vec::new(),
                        attachments: Vec::new(),
                    };
                    b.d.grace.insert(other, entry);
                }
                _ => {
                    neighbour(&mut b, other);
                    let rec = b.d.board.sessions.last_mut().unwrap();
                    match who {
                        "running" => rec.set_state(SessionState::Running),
                        "unread" => rec.set_state(LOST),
                        _ => {
                            let owed = Owed::pasted(SeatKey::primary(other), Ack::PROMPT, now_ms());
                            b.d.owed.insert(ELSEWHERE, owed);
                        }
                    }
                }
            }
            b.d.drain_queue();
            assert_eq!(b.d.queued.len(), 1, "{who}, helper {state:?}");
        }
    }
}

/// Nothing passes the head of its own seat: the person's queued plan waits
/// for the helper, and an assistant's or a crown's later words behind it.
#[test]
fn later_words_never_pass_a_queued_plan() {
    let mut b = beside("head", SessionState::Running);
    let first = words(&mut b, "plan the parser");
    b.d.queued[0].plan = true;
    let second = words(&mut b, "how is it going?");
    let from = peer::FromBoard {
        name: "ChatGPT".into(),
        path: String::new(),
        words: "how is it going?".into(),
        reply: false,
        assistant: None,
    };
    (b.d.queued[1].from_board, b.d.queued[1].sends) = (Some(from), true);
    assert!(!b.d.drain_queue() && b.d.owed.is_empty());
    let left: Vec<_> = b.d.queued.iter().map(|q| q.queued_order).collect();
    assert_eq!(left, [first, second]);
    // On its own the same message goes.
    b.d.queued.remove(0);
    assert!(b.d.drain_queue());
    assert_eq!(sent(&b, b.seat), Some("how is it going?"));
}

/// Two tickets' words in one checkout. While the helper works, its own
/// ticket's go past the entry ahead of them, which the helper blocks, and
/// that entry keeps its place; once it rests the board's order stands. One
/// goes on each pass.
#[test]
fn one_entry_goes_per_checkout_whoever_is_ahead() {
    for works in [true, false] {
        let mut b = beside("order", if works { SessionState::Running } else { end_turn() });
        let ahead = b.crown;
        neighbour(&mut b, ahead);
        words(&mut b, "mine");
        let mut q = queued(&b, ELSEWHERE, QueuedSeat::Pane(ELSEWHERE));
        (q.ticket, q.text) = (ahead, "theirs".into());
        b.d.queued.push(q);
        let order = b.d.queue_order();
        assert_eq!(b.d.queued[order[0]].ticket, ahead, "the bed's order");
        let waits = |b: &Bed, t| b.d.ask_waits_on(SeatKey::primary(t), &order);
        let named =
            if works { (vec!["T-2".to_string()], vec![]) } else { (vec![], vec!["T-1".into()]) };
        assert_eq!((waits(&b, ahead), waits(&b, b.worker)), named, "works {works}");
        assert!(b.d.drain_queue());
        let went = if works { (Some("mine"), None) } else { (None, Some("theirs")) };
        assert_eq!((sent(&b, b.seat), sent(&b, ELSEWHERE)), went, "works {works}");
        assert!(!b.d.drain_queue(), "the words that went hold the rest");
        assert_eq!(b.d.queued.len(), 1);
    }
}

/// The words waiting for the agent say whose answer they wait on by that
/// agent's own question, never its helper's: the phone hides Send now on it.
#[test]
fn a_helpers_question_is_not_the_agents() {
    for (main, helper, asking) in [
        (SessionState::Running, ASKS, false),
        (ASKS, SessionState::Running, true),
        (ASKS, end_turn(), true),
    ] {
        let mut b = beside("asking", helper.clone());
        main_rec(&mut b).set_state(main.clone());
        let entry = words(&mut b, "go on");
        let rows = b.d.pending_items();
        let row = rows.iter().find(|p| p.entry == entry).unwrap();
        let want: &[&str] = if asking { &["T-2"] } else { &[] };
        assert_eq!(row.asking, want, "agent {main:?}, helper {helper:?}");
        assert_eq!(row.waits_on, ["T-2"], "its own turn");
    }
    // Another ticket's key is any of its agents', as it was.
    let mut b = beside("asking-other", ASKS);
    neighbour(&mut b, ulid::Ulid(3));
    let mut q = queued(&b, ELSEWHERE, QueuedSeat::Pane(ELSEWHERE));
    q.ticket = ulid::Ulid(3);
    b.d.queued.push(q);
    let order = b.d.queue_order();
    assert_eq!(b.d.ask_asking(SeatKey::primary(ulid::Ulid(3)), &order), ["T-2"]);
}

/// The row says `after helper` only where a helper alone holds the words:
/// not while the agent itself works or is owed words, not for words that go
/// past the helper, nor for an accept, which has a row of its own.
#[test]
fn a_row_names_the_helper_only_when_it_alone_holds_the_words() {
    let flag = |b: &Bed, entry| {
        let rows = b.d.pending_items();
        rows.iter().find(|p| p.entry == entry).unwrap().behind_helper
    };
    for state in helpers_at_work() {
        let mut b = beside("row", state.clone());
        let entry = words(&mut b, "!git commit -am wip");
        assert!(flag(&b, entry), "helper {state:?}");
        b.d.queued[0].text = "go on".into();
        assert!(!flag(&b, entry), "plain words wait for nobody, helper {state:?}");
        b.d.queued[0].plan = true;
        assert!(flag(&b, entry), "a plan, helper {state:?}");
        b.d.queued[0].accept_plan = true;
        assert!(!flag(&b, entry), "an accept, helper {state:?}");
        b.d.queued[0].accept_plan = false;
        main_rec(&mut b).set_state(SessionState::Running);
        assert!(!flag(&b, entry), "its own turn, helper {state:?}");
        main_rec(&mut b).set_state(end_turn());
        let owed = Owed::pasted(SeatKey::primary(b.worker), Ack::PROMPT, now_ms());
        b.d.owed.insert(b.seat, owed);
        assert!(!flag(&b, entry), "its own words on their way, helper {state:?}");
    }
    let mut b = beside("row-quiet", end_turn());
    let entry = words(&mut b, "!git commit -am wip");
    assert!(!flag(&b, entry), "the helper rests");
    // The status line's receipt says it too.
    b.d.board.sessions[0].set_state(SessionState::Running);
    b.d.queued.clear();
    let key = SeatKey::primary(b.worker);
    let reply = b.d.enqueue_ask(key, QueuedSeat::Pane(b.seat), "!make".into(), false, false);
    assert!(matches!(reply, Response::Queued { behind_helper: true, .. }), "{reply:?}");
}
