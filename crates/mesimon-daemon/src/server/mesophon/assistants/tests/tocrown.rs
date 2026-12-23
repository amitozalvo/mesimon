//! T-2062: a connected assistant's words to the crown and the crown's
//! answer back, on the bed `tests` builds. The crown's agent takes words
//! down the mod, so what was handed to it is read off `owed` and its
//! `UserPromptSubmit` is fed by hand.
use super::*;
use crate::server::queued_person_push_tests::prompt_frame;
use mesimon_core::assistant::{
    Asked, OpStatus, Operation, CROWN_ANSWER_KEPT_MS, CROWN_ANSWER_MAX_BYTES,
};
use mesimon_core::crownact::Cause;

const OPS: &str = "assistant-ops.json";
const DAY_AND_MORE: u64 = CROWN_ANSWER_KEPT_MS + 60_000;

fn crown_on() -> Switches {
    Switches { crown: true, ..Switches::default() }
}

fn op_of(reply: wire::Reply) -> Operation {
    match reply {
        wire::Reply::Operation(op) => op,
        other => panic!("not an operation: {other:?}"),
    }
}

fn turned_away(op: &Operation, reason: Refusal) -> bool {
    op.status == OpStatus::Refused && op.reason == Some(reason)
}

fn switch_off(reply: &wire::Reply) -> bool {
    matches!(reply, wire::Reply::Refused { reason: Refusal::SwitchOff, .. })
}

impl Bed {
    /// A crown whose agent sits idle in a pane that takes words down the
    /// mod: the ticket, and the agent's session.
    fn crowned(&mut self) -> (ulid::Ulid, uuid::Uuid) {
        let crown = self.ticket("Coordinate", "");
        let sid = uuid::Uuid::new_v4();
        let state = SessionState::Idle { stop_reason: StopReason::EndTurn };
        let mut rec = self.d.board.sessions[0].clone();
        rec.id = sid;
        rec.ticket = crown;
        rec.state = state.clone();
        rec.pane_key = Some("1:%7".into());
        rec.road = Road::Mod;
        self.d.board.sessions.push(rec);
        self.d.board.crown = Some(crown);
        self.d.modroad.seat_bridge(sid, &["submit"]);
        self.d.machines.insert(sid, Machine::new(state, 1_000));
        (crown, sid)
    }
    fn ask_crown(&mut self, seat: &mut Seat, id: uuid::Uuid, text: &str) -> wire::Reply {
        self.ask(seat, wire::Request::AskCrown { operation: id, text: text.into() })
    }
    fn asked(&mut self, seat: &mut Seat, id: uuid::Uuid, text: &str) -> Operation {
        op_of(self.ask_crown(seat, id, text))
    }
    fn stands(&mut self, seat: &mut Seat, id: uuid::Uuid) -> Operation {
        op_of(self.ask(seat, wire::Request::Status { operation: id }))
    }
    /// The words the crown's session was last handed.
    fn sent_to(&self, sid: uuid::Uuid) -> String {
        self.d
            .owed
            .get(&sid)
            .and_then(|o| o.sent.as_ref())
            .map(|p| p.text.clone())
            .unwrap_or_default()
    }
    /// The crown's session reports `words` as its prompt.
    fn heard_by(&mut self, sid: uuid::Uuid, words: &str) {
        let road = self.d.board.session(sid).unwrap().road;
        let _ = self.d.mod_next(sid, None, None, vec!["submit".into()]);
        self.d.on_hook(prompt_frame(sid, road, words));
    }
    /// Words of the board's own are going into the crown, so whatever is
    /// asked next waits on its card.
    fn hold_flight(&mut self, crown: ulid::Ulid, sid: uuid::Uuid) {
        self.d.owed.insert(sid, Owed::pasted(crown, Ack::CROWN_WAKE, 1));
    }
    fn crown_answers(&mut self, sid: uuid::Uuid, handle: &str, text: &str) -> Response {
        self.d.handle_agent(
            sid,
            Command::AgentAnswerAssistant { reply: handle.into(), text: text.into() },
        )
    }
    fn flip(&mut self, seat: &Seat, switch: Switch, on: bool) {
        self.local(LocalAction::AssistantSwitch { grant: seat.grant.to_hex(), switch, on })
            .unwrap();
    }
    fn ops_file(&self) -> String {
        std::fs::read_to_string(self.d.paths.state_dir.join(OPS)).unwrap_or_default()
    }
    /// The daemon stops and starts: the queue kept none of an assistant's
    /// words, and the ledger is read again.
    fn reboot(&mut self) {
        self.d.queued.clear();
        self.d.owed.clear();
        self.d.control.assistants.ops = Default::default();
        self.d.assistant_ops_start();
    }
    /// One ask handed to the idle crown and reported by it: the handle.
    fn delivered(
        &mut self,
        seat: &mut Seat,
        sid: uuid::Uuid,
        id: uuid::Uuid,
        text: &str,
    ) -> String {
        let taken = self.asked(seat, id, text);
        assert_eq!(taken.status, OpStatus::Queued, "{taken:?}");
        let words = self.sent_to(sid);
        assert!(words.contains(text), "handed: {words:?}");
        self.heard_by(sid, &words);
        assert_eq!(self.stands(seat, id).status, OpStatus::Delivered);
        self.d.assistant_ask_handle(id).expect("a handle")
    }
    fn answered(r: &Response) -> bool {
        matches!(r, Response::AgentAnsweredAssistant { .. })
    }
}

fn err_of(r: Response) -> String {
    match r {
        Response::Err { message } => message,
        other => panic!("not a refusal: {other:?}"),
    }
}

/// Off until the person turns it on: a connected assistant with every other
/// switch on reaches no crown, leaves no record and no words on any card.
/// On, its words go in through the board's template, naming it and carrying
/// the handle, and the requester the daemon mints says so.
#[test]
fn words_reach_the_crown_only_behind_the_switch_and_go_in_named() {
    let mut b = bed();
    let (_, sid) = b.crowned();
    let off = Switches { crown: false, ..all_on() };
    let mut seat = b.connect_assistant("Claude", off);
    let id = uuid::Uuid::new_v4();
    let reply = b.ask_crown(&mut seat, id, "what is blocked?");
    assert!(switch_off(&reply), "{reply:?}");
    assert!(b.d.queued.is_empty() && b.sent_to(sid).is_empty(), "nothing reached the crown");
    assert_eq!(b.d.assistant_asks_open(), 0);
    assert!(!b.ops_file().contains(&id.to_string()), "a refused switch records nothing");
    let by = b.d.assistant_principal(seat.grant, seat.keys.id()).unwrap();
    assert!(matches!(by, Principal::Assistant { crown: false, .. }));

    b.flip(&seat, Switch::Crown, true);
    let by = b.d.assistant_principal(seat.grant, seat.keys.id()).unwrap();
    assert!(matches!(by, Principal::Assistant { crown: true, .. }));
    let taken = b.asked(&mut seat, id, "what is blocked?");
    assert_eq!((taken.status, taken.asked), (OpStatus::Queued, Some(Asked::AskCrown)));
    assert!(taken.answer.is_none() && taken.ticket.is_none());
    let handle = b.d.assistant_ask_handle(id).unwrap();
    assert_eq!(
        b.sent_to(sid),
        format!(
            "Claude, an assistant the person connected to this board, asks: what is blocked? ∙ \
             answer_assistant reply={handle} replies to it"
        )
    );
    assert!(b.d.queued.is_empty(), "handed over, off the card");
}

/// The person's own `Assistant ask` text is kept in the board's file and is
/// what the crown is handed and reports; the switch off sends nothing and
/// leaves the text as written.
#[test]
fn the_persons_own_assistant_ask_text_is_kept_and_is_what_goes_in() {
    use mesimon_core::prompts::AgentPrompt;
    let mut b = bed();
    let (_, sid) = b.crowned();
    let mine = "{assistant} wants to know: {text} (handle {reply})";
    b.d.board.prompts.set(AgentPrompt::AssistantAsk, Some(mine.into()));
    crate::store::save_columns(&b.d.paths, &b.d.board).unwrap();
    let read = crate::store::load(&b.d.paths).unwrap().board;
    assert_eq!(read.prompts.custom(AgentPrompt::AssistantAsk), Some(mine));

    let mut seat = b.connect_assistant("Claude", crown_on());
    let id = uuid::Uuid::new_v4();
    assert_eq!(b.asked(&mut seat, id, "one").status, OpStatus::Queued);
    let handle = b.d.assistant_ask_handle(id).unwrap();
    let words = b.sent_to(sid);
    assert_eq!(words, format!("Claude wants to know: one (handle {handle})"));
    b.heard_by(sid, &words);
    assert_eq!(b.stands(&mut seat, id).status, OpStatus::Delivered);

    b.flip(&seat, Switch::Crown, false);
    b.d.owed.clear();
    assert!(switch_off(&b.ask_crown(&mut seat, uuid::Uuid::new_v4(), "two")));
    assert!(b.d.queued.is_empty() && b.sent_to(sid).is_empty());
    assert_eq!(b.d.board.prompts.custom(AgentPrompt::AssistantAsk), Some(mine));
}

/// The whole road: handed is `queued` until the crown's session reports the
/// words, then `delivered`; the crown reads the handle on its own ticket,
/// never the words; one answer is taken, read as often as it is asked for,
/// and the same request again is the same answer and sends nothing.
#[test]
fn the_crown_answers_once_and_the_answer_is_read_again_and_again() {
    let mut b = bed();
    let (crown, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let id = uuid::Uuid::new_v4();
    let taken = b.asked(&mut seat, id, "what is blocked?");
    assert_eq!(taken.status, OpStatus::Queued);
    assert!(taken.message.contains("has not reported"), "{taken:?}");
    let words = b.sent_to(sid);
    b.heard_by(sid, &words);
    assert_eq!(b.stands(&mut seat, id).status, OpStatus::Delivered);
    assert_eq!(b.d.crown_cause, Some(Cause::Assistant { assistant: "Claude".into() }));
    assert_eq!(b.d.crown_said.get(&crown).unwrap().words, "Claude: what is blocked?");

    // The crown's own read lists the handle and whose it is.
    let handle = b.d.assistant_ask_handle(id).unwrap();
    let Response::AgentTicket { ticket } =
        b.d.handle_agent(sid, Command::AgentGetTicket { full: false })
    else {
        panic!("the crown's own read")
    };
    assert_eq!(ticket.assistant_asks.len(), 1);
    assert_eq!(
        (ticket.assistant_asks[0].reply.as_str(), ticket.assistant_asks[0].assistant.as_str()),
        (handle.as_str(), "Claude")
    );
    let read = serde_json::to_string(&ticket.assistant_asks).unwrap();
    assert!(!read.contains("blocked"), "never the words: {read}");

    // A handle nobody was given answers nothing.
    assert!(err_of(b.crown_answers(sid, "a0000000", "x")).contains("no assistant's ask"));
    let done = b.crown_answers(sid, &handle, "T-4 waits on a review.\nNothing else.");
    assert!(
        matches!(&done, Response::AgentAnsweredAssistant { assistant, kept_secs }
            if assistant == "Claude" && *kept_secs == 86_400),
        "{done:?}"
    );
    for _ in 0..3 {
        let read = b.stands(&mut seat, id);
        assert_eq!(read.status, OpStatus::Answered);
        assert_eq!(read.answer.as_deref(), Some("T-4 waits on a review.\nNothing else."));
    }
    // First answer wins.
    assert!(err_of(b.crown_answers(sid, &handle, "changed my mind")).contains("already answered"));
    assert_eq!(
        b.stands(&mut seat, id).answer.as_deref(),
        Some("T-4 waits on a review.\nNothing else.")
    );

    // The same request under the same id is that request, and sends nothing.
    b.d.owed.clear();
    let again = b.asked(&mut seat, id, "what is blocked?");
    assert_eq!(again.status, OpStatus::Answered);
    assert!(b.d.queued.is_empty() && b.sent_to(sid).is_empty(), "sent once");
    // Other words under it are a conflict.
    let other = b.asked(&mut seat, id, "something else");
    assert!(turned_away(&other, Refusal::Conflict) && other.answer.is_none(), "{other:?}");
    // Answered, it is off the crown's list.
    let Response::AgentTicket { ticket } =
        b.d.handle_agent(sid, Command::AgentGetTicket { full: false })
    else {
        panic!("the crown's own read")
    };
    assert!(ticket.assistant_asks.is_empty());
}

/// Turning the switch off takes unsent words off the card, ends the ask and
/// drops every answer kept for that assistant; and while it is off neither
/// a status nor the same request again says anything of an ask.
#[test]
fn switch_off_cancels_unsent_words_drops_answers_and_gates_every_read() {
    let mut b = bed();
    let (crown, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let first = uuid::Uuid::new_v4();
    let handle = b.delivered(&mut seat, sid, first, "one");
    assert!(Bed::answered(&b.crown_answers(sid, &handle, "the private answer")));
    assert!(b.ops_file().contains("the private answer"));
    // A second, still on the card behind words going in.
    let second = uuid::Uuid::new_v4();
    b.hold_flight(crown, sid);
    assert_eq!(b.asked(&mut seat, second, "two").status, OpStatus::Queued);
    assert_eq!(b.d.queued.len(), 1);

    b.flip(&seat, Switch::Crown, false);
    assert!(b.d.queued.is_empty(), "the unsent words came off the card");
    assert!(!b.ops_file().contains("the private answer"), "the answer is gone from the file");
    for id in [first, second] {
        let status = b.ask(&mut seat, wire::Request::Status { operation: id });
        assert!(switch_off(&status), "status of {id}: {status:?}");
    }
    for (id, text) in [(first, "one"), (second, "two")] {
        let replay = b.ask_crown(&mut seat, id, text);
        assert!(switch_off(&replay), "replay of {id}: {replay:?}");
    }
    // The crown's box frees up, and the queue has nothing of it to send.
    b.d.owed.clear();
    b.d.drain_queue();
    assert!(b.sent_to(sid).is_empty(), "nothing was sent after the switch went off");

    // On again: the records stand, the answer does not come back, and the
    // unsent ask is over.
    b.flip(&seat, Switch::Crown, true);
    let read = b.stands(&mut seat, first);
    assert_eq!((read.status, read.answer.as_deref()), (OpStatus::Answered, None));
    assert!(read.message.contains("dropped"), "{read:?}");
    let over = b.stands(&mut seat, second);
    assert_eq!(over.status, OpStatus::Expired);
    assert!(over.message.contains("turned off"), "{over:?}");
    assert!(b.d.queued.is_empty());
}

/// A handed ask whose assistant lost its switch or its grant before the
/// crown answered: the answer is refused in words and nothing is kept.
#[test]
fn an_answer_after_the_switch_went_off_or_the_grant_went_is_not_kept() {
    let mut b = bed();
    let (_, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let id = uuid::Uuid::new_v4();
    let handle = b.delivered(&mut seat, sid, id, "one");
    b.flip(&seat, Switch::Crown, false);
    let refused = err_of(b.crown_answers(sid, &handle, "too late"));
    assert!(refused.contains("no longer open"), "{refused}");
    assert!(!b.ops_file().contains("too late"));

    // Revoked with an answer kept: the answer goes, and the grant reads
    // nothing at all from then on.
    b.flip(&seat, Switch::Crown, true);
    b.d.owed.clear();
    let kept = uuid::Uuid::new_v4();
    let handle = b.delivered(&mut seat, sid, kept, "two");
    assert!(Bed::answered(&b.crown_answers(sid, &handle, "kept for now")));
    let unsent = uuid::Uuid::new_v4();
    b.hold_flight(b.d.board.crown.unwrap(), sid);
    assert_eq!(b.asked(&mut seat, unsent, "three").status, OpStatus::Queued);
    let (grant, device) = (seat.grant, seat.keys.id());
    b.local(LocalAction::AssistantRevoke { grant: grant.to_hex() }).unwrap();
    assert!(b.d.queued.is_empty(), "revoking takes its unsent words off the card");
    assert!(!b.ops_file().contains("kept for now"));
    for ask in [
        wire::Request::Status { operation: kept },
        wire::Request::AskCrown { operation: kept, text: "two".into() },
        wire::Request::AskCrown { operation: uuid::Uuid::new_v4(), text: "new".into() },
    ] {
        assert_eq!(b.d.assistant_ask(grant, device, &ask), wire::Reply::Revoked);
    }
    assert!(b.d.queued.is_empty());
    // Remote Control off takes whatever is left with it.
    let mut other = b.connect_assistant("ChatGPT", crown_on());
    b.d.owed.clear();
    let id = uuid::Uuid::new_v4();
    let handle = b.delivered(&mut other, sid, id, "four");
    assert!(Bed::answered(&b.crown_answers(sid, &handle, "the last answer")));
    b.d.assistants_disabled();
    assert!(!b.ops_file().contains("the last answer"));
    assert_eq!(b.d.assistant_asks_open(), 0);
}

/// The crown moves, or comes off: an assistant's words still on the old
/// card go nowhere, by the queue or by the person's send, and whoever wears
/// the crown next answers nothing that was handed to the last.
#[test]
fn a_crown_that_moved_takes_no_assistants_words_on_any_road() {
    // The crown's own leaving takes them off the card.
    let mut b = bed();
    let (crown, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let id = uuid::Uuid::new_v4();
    b.hold_flight(crown, sid);
    assert_eq!(b.asked(&mut seat, id, "for the old crown").status, OpStatus::Queued);
    assert_eq!(b.d.queued.len(), 1);
    let next = b.ticket("Next crown", "");
    b.d.crown_leaves();
    b.d.board.crown = Some(next);
    b.d.owed.clear();
    assert!(b.d.queued.is_empty(), "no words are left for a person's ^y on the old ticket");
    assert!(matches!(b.d.person_send_queued(crown, None), Response::Err { .. }));
    b.d.drain_queue();
    assert!(b.sent_to(sid).is_empty(), "the old crown's agent was sent nothing");
    let over = b.stands(&mut seat, id);
    assert_eq!(over.status, OpStatus::Expired);
    assert!(over.message.contains("crown moved"), "{over:?}");

    // And where the words are still on the card when the crown is found
    // elsewhere, each road reads the binding itself as it hands them over.
    for by_hand in [false, true] {
        let mut b = bed();
        let (crown, sid) = b.crowned();
        let mut seat = b.connect_assistant("Claude", crown_on());
        let id = uuid::Uuid::new_v4();
        b.hold_flight(crown, sid);
        assert_eq!(b.asked(&mut seat, id, "for the old crown").status, OpStatus::Queued);
        let next = b.ticket("Next crown", "");
        b.d.board.crown = Some(next);
        b.d.owed.clear();
        if by_hand {
            b.d.hold_crown_sends();
            let refused = err_of(b.d.send_queued_ask(crown));
            assert!(refused.contains("crown moved"), "{refused}");
        } else {
            b.d.drain_queue();
        }
        assert!(b.sent_to(sid).is_empty(), "by_hand {by_hand}: nothing was sent");
        assert!(b.d.queued.is_empty(), "by_hand {by_hand}: the words are off the card");
        b.d.board.crown = Some(crown);
        assert_eq!(b.stands(&mut seat, id).status, OpStatus::Expired, "by_hand {by_hand}");
    }

    // Handed and unanswered when the crown leaves: the handle is dead.
    let mut b = bed();
    let (crown, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let id = uuid::Uuid::new_v4();
    let handle = b.delivered(&mut seat, sid, id, "one");
    let next = b.ticket("Next crown", "");
    b.d.crown_leaves();
    b.d.board.crown = Some(next);
    let refused = err_of(b.crown_answers(sid, &handle, "from the old crown"));
    assert!(refused.contains("only the crown"), "{refused}");
    b.d.board.crown = Some(crown);
    assert!(err_of(b.crown_answers(sid, &handle, "back again")).contains("no longer open"));
    assert_eq!(b.stands(&mut seat, id).status, OpStatus::Expired);
}

/// The words are bound to the crown's session as it stood: another session
/// in the seat is handed nothing, and only the session that was handed an
/// ask answers it.
#[test]
fn another_session_in_the_crowns_seat_is_handed_and_answers_nothing() {
    let mut b = bed();
    let (crown, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let id = uuid::Uuid::new_v4();
    b.hold_flight(crown, sid);
    assert_eq!(b.asked(&mut seat, id, "for that session").status, OpStatus::Queued);
    // The seat's agent is replaced under the queued words.
    let other = uuid::Uuid::new_v4();
    b.d.owed.clear();
    let state = SessionState::Idle { stop_reason: StopReason::EndTurn };
    b.d.board.sessions.iter_mut().find(|s| s.id == sid).unwrap().id = other;
    b.d.modroad.seat_bridge(other, &["submit"]);
    b.d.machines.insert(other, Machine::new(state, 1_000));
    b.d.hold_crown_sends();
    let refused = err_of(b.d.send_queued_ask(crown));
    assert!(refused.contains("another session"), "{refused}");
    assert!(b.sent_to(other).is_empty() && b.sent_to(sid).is_empty());
    assert_eq!(b.stands(&mut seat, id).status, OpStatus::Expired);

    // A helper on the crown's ticket, or any session but the one handed
    // the ask, answers nothing.
    let id = uuid::Uuid::new_v4();
    let handle = b.delivered(&mut seat, other, id, "one");
    let mut helper = b.d.board.session(other).unwrap().clone();
    helper.id = uuid::Uuid::new_v4();
    helper.role = Some("reviewer".into());
    let helper_id = helper.id;
    b.d.board.sessions.push(helper);
    let refused = err_of(b.crown_answers(helper_id, &handle, "from a helper"));
    assert!(!b.ops_file().contains("from a helper"), "{refused}");
    assert_eq!(b.stands(&mut seat, id).status, OpStatus::Delivered);
    assert!(Bed::answered(&b.crown_answers(other, &handle, "from the crown")));
}

/// A sleeping or exited crown is woken only by an assistant that may start
/// agents, on a ticket whose policy lets a start that is not the person's
/// through; an empty seat is never started; and words that waited for a
/// wake are judged again as it is made.
#[test]
fn a_sleeping_crown_wakes_only_where_the_assistant_may_start_agents() {
    let mut b = bed();
    let (crown, sid) = b.crowned();
    b.d.board.sessions.iter_mut().find(|s| s.id == sid).unwrap().set_state(SessionState::Sleeping);
    let mut seat = b.connect_assistant("Claude", crown_on());
    let asleep = b.asked(&mut seat, uuid::Uuid::new_v4(), "wake up");
    assert!(turned_away(&asleep, Refusal::SwitchOff), "{asleep:?}");
    assert!(asleep.message.contains("start agents"), "{asleep:?}");
    assert!(b.d.queued.is_empty() && b.d.pending_resumes.is_empty());

    b.flip(&seat, Switch::Starts, true);
    b.d.board.ticket_mut(crown).unwrap().execution_policy =
        mesimon_core::board::ExecutionPolicy::OwnerOnly;
    let keyboard = b.asked(&mut seat, uuid::Uuid::new_v4(), "wake up");
    assert!(turned_away(&keyboard, Refusal::Seat), "{keyboard:?}");
    assert!(keyboard.message.contains("keyboard"), "{keyboard:?}");
    assert!(b.d.queued.is_empty() && b.d.pending_resumes.is_empty());

    // Allowed: the words are bound to a wake, and read again as it is made.
    b.d.board.ticket_mut(crown).unwrap().execution_policy =
        mesimon_core::board::ExecutionPolicy::LocalAutomation;
    let by = b.d.assistant_principal(seat.grant, seat.keys.id()).unwrap();
    let (found, at, session) = b.d.assistant_crown_seat(&by).expect("a wake is allowed");
    assert_eq!((found, session), (crown, sid));
    assert!(matches!(at, QueuedSeat::Wake(id) if id == sid));
    let bind = crate::server::peer::AssistantBind {
        grant: seat.grant,
        device: seat.keys.id(),
        op: uuid::Uuid::new_v4(),
        session: sid,
        handle: "a1".into(),
    };
    // (No ask stands in the ledger for this hand-made binding, so past the
    // wake's own gates the refusal is that the words left the card.)
    let wake = QueuedSeat::Wake(sid);
    assert!(b.d.assistant_bind_refusal(crown, &wake, &bind).unwrap().contains("left the crown"));
    b.flip(&seat, Switch::Starts, false);
    assert!(b.d.assistant_bind_refusal(crown, &wake, &bind).unwrap().contains("start agents"));
    b.flip(&seat, Switch::Starts, true);
    b.d.board.ticket_mut(crown).unwrap().execution_policy =
        mesimon_core::board::ExecutionPolicy::OwnerOnly;
    assert!(b.d.assistant_bind_refusal(crown, &wake, &bind).unwrap().contains("keyboard"));

    // No agent at all: refused, and nothing is started.
    b.d.board.ticket_mut(crown).unwrap().execution_policy =
        mesimon_core::board::ExecutionPolicy::LocalAutomation;
    b.d.board.sessions.retain(|s| s.ticket != crown);
    let empty = b.asked(&mut seat, uuid::Uuid::new_v4(), "anyone there?");
    assert!(turned_away(&empty, Refusal::Seat), "{empty:?}");
    assert!(empty.message.contains("no agent"), "{empty:?}");
    assert!(b.d.queued.is_empty() && b.d.pending_spawns.is_empty());
    assert!(b.d.board.sessions.iter().all(|s| s.ticket != crown), "no agent was started");
}

/// What is refused before a word is queued: no crown, the person's own
/// words waiting, a crown at a question or a plan, a shell line, nothing.
#[test]
fn the_person_goes_first_and_a_crown_at_a_dialog_takes_nothing() {
    let mut b = bed();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let none = b.asked(&mut seat, uuid::Uuid::new_v4(), "hello");
    assert!(turned_away(&none, Refusal::Seat) && none.message.contains("no crown"), "{none:?}");

    let (crown, sid) = b.crowned();
    for text in ["", "   \n ", "!rm -rf target"] {
        let reply = b.ask_crown(&mut seat, uuid::Uuid::new_v4(), text);
        assert!(
            matches!(reply, wire::Reply::Refused { reason: Refusal::Invalid, .. }),
            "{text:?}: {reply:?}"
        );
    }
    assert!(b.d.queued.is_empty() && b.sent_to(sid).is_empty());

    // The person's own words are queued for the crown.
    b.hold_flight(crown, sid);
    b.d.park_ask(crown, QueuedSeat::Pane(sid), "mine".into(), Asker::Person, false, false).unwrap();
    let busy = b.asked(&mut seat, uuid::Uuid::new_v4(), "hello");
    assert!(turned_away(&busy, Refusal::Busy) && busy.message.contains("go first"), "{busy:?}");
    assert_eq!(b.d.queued.len(), 1, "only the person's words wait");
    b.d.queued.clear();
    b.d.owed.clear();

    for reason in [Reason::Question, Reason::Plan] {
        b.d.board
            .sessions
            .iter_mut()
            .find(|s| s.id == sid)
            .unwrap()
            .set_state(SessionState::RequiresAction { reason });
        let busy = b.asked(&mut seat, uuid::Uuid::new_v4(), "hello");
        assert!(turned_away(&busy, Refusal::Busy), "{reason:?}: {busy:?}");
        assert!(b.d.queued.is_empty() && b.sent_to(sid).is_empty(), "{reason:?}");
    }
}

/// Three unanswered asks on a board, whoever made them; the fourth is
/// refused, and an answer makes room.
#[test]
fn the_crown_holds_three_unanswered_asks_and_no_more() {
    let mut b = bed();
    let (crown, sid) = b.crowned();
    let mut claude = b.connect_assistant("Claude", crown_on());
    let mut other = b.connect_assistant("ChatGPT", crown_on());
    let first = uuid::Uuid::new_v4();
    let handle = b.delivered(&mut claude, sid, first, "one");
    // Words of the board's are going in; the next two wait on the card
    // in order.
    b.hold_flight(crown, sid);
    assert_eq!(b.asked(&mut other, uuid::Uuid::new_v4(), "two").status, OpStatus::Queued);
    assert_eq!(b.asked(&mut claude, uuid::Uuid::new_v4(), "three").status, OpStatus::Queued);
    let order: Vec<&str> =
        b.d.queued.iter().filter_map(|q| q.from_board.as_ref()).map(|f| f.words.as_str()).collect();
    assert_eq!(order, ["two", "three"], "in the order they were asked");
    let fourth = b.asked(&mut other, uuid::Uuid::new_v4(), "four");
    assert!(turned_away(&fourth, Refusal::Limit), "{fourth:?}");
    assert_eq!(b.d.queued.len(), 2);

    assert!(Bed::answered(&b.crown_answers(sid, &handle, "done")));
    assert_eq!(b.asked(&mut other, uuid::Uuid::new_v4(), "five").status, OpStatus::Queued);
    assert_eq!(b.d.queued.len(), 3);
}

/// Two assistants may mint the same operation id: each ask is its own, with
/// its own handle, and neither reads the other's answer.
#[test]
fn one_operation_id_under_two_grants_is_two_asks() {
    let mut b = bed();
    let (_, sid) = b.crowned();
    let mut claude = b.connect_assistant("Claude", crown_on());
    let mut other = b.connect_assistant("ChatGPT", crown_on());
    let id = uuid::Uuid::new_v4();
    let handle = b.delivered(&mut claude, sid, id, "from the first");
    assert!(Bed::answered(&b.crown_answers(sid, &handle, "for Claude alone")));
    b.d.owed.clear();
    let taken = b.asked(&mut other, id, "from the second");
    assert_eq!(taken.status, OpStatus::Queued, "{taken:?}");
    assert!(taken.answer.is_none());
    assert!(b.sent_to(sid).starts_with("ChatGPT, an assistant"), "{}", b.sent_to(sid));
    assert_eq!(b.stands(&mut claude, id).answer.as_deref(), Some("for Claude alone"));
    assert!(b.stands(&mut other, id).answer.is_none());
}

/// An answer is text alone, held to 8 KiB and refused whole past that, with
/// nothing of an attachment in it; the ask stays open for a shorter one.
#[test]
fn an_answer_is_text_alone_and_never_cut() {
    let mut b = bed();
    let (_, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let id = uuid::Uuid::new_v4();
    let handle = b.delivered(&mut seat, sid, id, "one");
    let long = "x".repeat(CROWN_ANSWER_MAX_BYTES + 1);
    let refused = err_of(b.crown_answers(sid, &handle, &long));
    assert!(refused.contains(&format!("{} bytes", CROWN_ANSWER_MAX_BYTES + 1)), "{refused}");
    assert_eq!(b.stands(&mut seat, id).status, OpStatus::Delivered, "still open");
    assert!(err_of(b.crown_answers(sid, &handle, " \n ")).contains("nothing to send"));

    let marked = "see ![shot.png](mesimon-attachment:01ARZ3NDEKTSV4RRFFQ69G5FAV) \x1b[31mred\x07";
    assert!(Bed::answered(&b.crown_answers(sid, &handle, marked)));
    let read = b.stands(&mut seat, id).answer.unwrap();
    assert!(!read.contains("mesimon-attachment") && !read.contains("shot.png"), "{read:?}");
    assert!(!read.contains('\x1b') && !read.contains('\x07'), "{read:?}");
    assert!(read.starts_with("see") && read.contains("red"), "{read:?}");
    let exact = "y".repeat(CROWN_ANSWER_MAX_BYTES);
    let id = uuid::Uuid::new_v4();
    b.d.owed.clear();
    let handle = b.delivered(&mut seat, sid, id, "two");
    assert!(Bed::answered(&b.crown_answers(sid, &handle, &exact)));
    assert_eq!(b.stands(&mut seat, id).answer.map(|a| a.len()), Some(CROWN_ANSWER_MAX_BYTES));
}

/// A day on, the answer's text is gone from the file and the record is not:
/// the same id is still that request and sends nothing. An ask nobody
/// answered in a day ends.
#[test]
fn a_day_on_the_answer_is_dropped_and_the_record_stays() {
    let mut b = bed();
    let (_, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let answered = uuid::Uuid::new_v4();
    let handle = b.delivered(&mut seat, sid, answered, "one");
    assert!(Bed::answered(&b.crown_answers(sid, &handle, "kept a day")));
    b.d.owed.clear();
    let silent = uuid::Uuid::new_v4();
    b.delivered(&mut seat, sid, silent, "two");
    assert_eq!(b.stands(&mut seat, answered).answer.as_deref(), Some("kept a day"));

    b.d.assistant_asks_age(DAY_AND_MORE);
    b.d.assistant_ops_tick();
    assert!(!b.ops_file().contains("kept a day"), "the text is gone from the file");
    let read = b.stands(&mut seat, answered);
    assert_eq!((read.status, read.answer.as_deref()), (OpStatus::Answered, None));
    assert!(read.message.contains("kept for a day"), "{read:?}");
    let over = b.stands(&mut seat, silent);
    assert_eq!(over.status, OpStatus::Expired);
    assert!(over.message.contains("within a day"), "{over:?}");
    assert_eq!(b.d.assistant_asks_open(), 0);

    b.d.owed.clear();
    let again = b.asked(&mut seat, answered, "one");
    assert_eq!(again.status, OpStatus::Answered);
    assert!(b.d.queued.is_empty() && b.sent_to(sid).is_empty(), "never sent twice");
}

/// A restart: words still on the card were never sent and are not sent
/// again; words handed over with no report may or may not have gone in, and
/// the crown that has them still answers; a confirmed handover stands.
#[test]
fn a_restart_settles_unsent_and_unconfirmed_asks() {
    let mut b = bed();
    let (crown, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let confirmed = uuid::Uuid::new_v4();
    b.delivered(&mut seat, sid, confirmed, "one");
    b.d.owed.clear();
    let handed = uuid::Uuid::new_v4();
    assert_eq!(b.asked(&mut seat, handed, "two").status, OpStatus::Queued);
    assert!(b.sent_to(sid).contains("two"), "handed, not yet reported");
    let unsent = uuid::Uuid::new_v4();
    b.hold_flight(crown, sid);
    assert_eq!(b.asked(&mut seat, unsent, "three").status, OpStatus::Queued);
    assert_eq!(b.d.queued.len(), 1);

    b.reboot();
    assert_eq!(b.stands(&mut seat, confirmed).status, OpStatus::Delivered);
    let unsure = b.stands(&mut seat, handed);
    assert_eq!(unsure.status, OpStatus::Unknown, "{unsure:?}");
    let over = b.stands(&mut seat, unsent);
    assert_eq!(over.status, OpStatus::Expired);
    assert!(over.message.contains("restarted"), "{over:?}");
    // None of them is sent again, by its own id or by the queue.
    for (id, text) in [(handed, "two"), (unsent, "three")] {
        let _ = b.asked(&mut seat, id, text);
    }
    b.d.drain_queue();
    assert!(b.d.queued.is_empty() && b.sent_to(sid).is_empty(), "nothing is sent again");
    // The crown that did get the words answers them.
    let handle = b.d.assistant_ask_handle(handed).unwrap();
    assert!(Bed::answered(&b.crown_answers(sid, &handle, "got them after all")));
    assert_eq!(b.stands(&mut seat, handed).answer.as_deref(), Some("got them after all"));
}

/// Words for the crown never wait at the relay, and the feed names the road
/// and never the words.
#[test]
fn a_letter_carries_no_words_to_the_crown_and_the_feed_keeps_none() {
    let mut b = bed();
    let (_, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let board = b.d.control.stored.as_ref().unwrap().board;
    let host = b.host.public();
    let letter = serde_json::json!({"letter": "assistant", "ask": {"ask": "ask_crown",
        "operation": uuid::Uuid::new_v4(), "text": "words that waited"}});
    let envelope = control::seal_mail(board, seat.grant, &seat.keys, &host, letter).unwrap();
    b.log.clear();
    b.frame(Wire::Mail { items: vec![control::MailItem { device: seat.keys.id(), envelope }] });
    let receipt = b
        .take(|w| match w {
            Wire::Collected { receipt, .. } => Some(receipt.clone()),
            _ => None,
        })
        .pop()
        .expect("a receipt");
    let body = control::open_receipt(board, seat.grant, &receipt, &seat.keys, &host).unwrap();
    assert_eq!(body["kind"], "unavailable", "{body}");
    assert!(b.d.queued.is_empty() && b.sent_to(sid).is_empty(), "the letter sent nothing");

    let id = uuid::Uuid::new_v4();
    let handle = b.delivered(&mut seat, sid, id, "the secret question");
    assert!(Bed::answered(&b.crown_answers(sid, &handle, "the secret answer")));
    b.d.feed.flush().unwrap();
    let feed = std::fs::read_to_string(b.d.paths.activity_log()).unwrap();
    for cmd in ["assistant_ask_received", "assistant_ask_sent", "answer_assistant"] {
        assert!(feed.contains(cmd), "{cmd} is in the feed");
    }
    assert!(!feed.contains("secret"), "the feed keeps no words");
}
