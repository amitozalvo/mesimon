//! T-2062: a connected assistant's words to the crown and the crown's
//! answer back, on the bed `tests` builds. The crown's agent takes words
//! down the mod, so what was handed to it is read off `owed` and its
//! `UserPromptSubmit` is fed by hand.
use super::*;
use crate::server::mesophon::assistants::operations::REMIND_SETTLE_MS;
use crate::server::queued_person_push_tests::prompt_frame;
use mesimon_core::assistant::{
    Asked, MessageKind, OpStatus, Operation, CROWN_ANSWER_KEPT_MS, CROWN_ANSWER_MAX_BYTES,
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
        self.ask_as(seat, id, text, MessageKind::Question)
    }
    fn ask_as(
        &mut self,
        seat: &mut Seat,
        id: uuid::Uuid,
        text: &str,
        kind: MessageKind,
    ) -> wire::Reply {
        self.ask(seat, wire::Request::AskCrown { operation: id, text: text.into(), kind })
    }
    /// One notice handed to the idle crown and reported by it: the handle.
    fn told(&mut self, seat: &mut Seat, sid: uuid::Uuid, id: uuid::Uuid, text: &str) -> String {
        let taken = op_of(self.ask_as(seat, id, text, MessageKind::Notice));
        assert_eq!(taken.status, OpStatus::Queued, "{taken:?}");
        let words = self.sent_to(sid);
        assert!(words.contains(text), "handed: {words:?}");
        self.heard_by(sid, &words);
        self.d.assistant_ask_handle(id).expect("a handle")
    }
    /// The crown's agent sits idle again, its turn over, nothing of the
    /// board's on its way in.
    fn crown_idle(&mut self, sid: uuid::Uuid) {
        let state = SessionState::Idle { stop_reason: StopReason::EndTurn };
        let rec = self.d.board.sessions.iter_mut().find(|s| s.id == sid).unwrap();
        rec.set_state(state);
        let seat = SeatKey::primary(rec.ticket);
        if self.d.turns_open.contains(seat) {
            self.d.turns_open.remove(seat);
        }
        self.d.owed.clear();
    }
    /// The crown's page acts, as its file keeps them.
    fn acts(&self) -> Vec<mesimon_core::crownact::CrownAct> {
        crate::crownacts::read(&self.d.paths.crown_acts_file())
    }
    /// The handles the crown is owed a reminder of.
    fn reminders(&self) -> Vec<String> {
        self.d.crown_wakes.iter().flat_map(|w| w.asks.clone()).collect()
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
        self.d.owed.insert(sid, Owed::pasted(SeatKey::primary(crown), Ack::CROWN_WAKE, 1));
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
    /// What the crown's bridge is handed at its next poll, each frame as
    /// its JSON.
    fn polled(&mut self, sid: uuid::Uuid) -> Vec<String> {
        match self.d.mod_next(sid, None, None, vec!["submit".into()]) {
            Response::ModFrames { frames } => frames.iter().map(ToString::to_string).collect(),
            _ => Vec::new(),
        }
    }
    /// An ask whose words left the card and wait as a frame the crown's
    /// bridge has not been handed: its operation.
    fn unpolled(&mut self, seat: &mut Seat, sid: uuid::Uuid, text: &str) -> uuid::Uuid {
        let id = uuid::Uuid::new_v4();
        let taken = self.asked(seat, id, text);
        assert_eq!(taken.status, OpStatus::Queued, "{taken:?}");
        assert!(self.d.queued.is_empty(), "off the card");
        assert!(self.sent_to(sid).contains(text), "owed to the crown's session");
        assert_eq!(self.d.modroad.unhanded(sid), 1, "one frame waits for the bridge");
        id
    }
    /// The handles the crown reads on its own ticket.
    fn listed(&mut self, sid: uuid::Uuid) -> Vec<String> {
        match self.d.handle_agent(sid, Command::AgentGetTicket { full: false }) {
            Response::AgentTicket { ticket } => {
                ticket.assistant_asks.into_iter().map(|a| a.reply).collect()
            }
            other => panic!("the crown's own read: {other:?}"),
        }
    }
    /// The crown's agent sleeps, and `seat`'s assistant may wake it.
    fn asleep(&mut self, crown: ulid::Ulid, sid: uuid::Uuid, seat: &Seat) {
        let rec = self.d.board.sessions.iter_mut().find(|s| s.id == sid).unwrap();
        rec.set_state(SessionState::Sleeping);
        self.d.board.ticket_mut(crown).unwrap().execution_policy =
            mesimon_core::board::ExecutionPolicy::LocalAutomation;
        self.flip(seat, Switch::Starts, true);
    }
    /// A wake of the crown's agent already waits behind its worktree, with
    /// the person's `words`.
    fn waking(&mut self, crown: ulid::Ulid, sid: uuid::Uuid, words: &str) {
        self.d.pending_resumes.push(PendingResume {
            cause: ResumeCause::ParkedWake,
            by: None,
            ticket: crown,
            session: sid,
            confirm: false,
            prompt: Some(words.into()),
            prompt_receipt: Some(ulid::Ulid::new()),
            brief: false,
            plan: false,
            ack: Ack::PROMPT,
            ask: None,
            assistant: None,
            phone: None,
        });
    }
    /// The crown's pane is still being reaped, so a wake of it waits.
    fn reaping(&mut self, sid: uuid::Uuid) {
        let sid16 = self.d.board.session(sid).unwrap().sid16();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
        self.d.responsive.reaping.insert(sid16, until);
    }
    /// The wakes that waited are made, as when their worktree is ready.
    fn replay(&mut self) {
        self.d.responsive.reaping.clear();
        let resumes = std::mem::take(&mut self.d.pending_resumes);
        self.d.replay_resumes(resumes);
    }
    /// A board this one reaches, for a linked board's ask: its root.
    fn linked(&mut self, name: &str) -> String {
        let dir = self.d.paths.state_dir.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let other = std::fs::canonicalize(&dir).unwrap().to_string_lossy().into_owned();
        let me = self.d.my_root();
        let mut links = self.d.links.value.clone();
        links.link(&me, &other);
        self.d.links.save(links).unwrap();
        other
    }
    /// The crown's seat as its own key reads it: what a resend would send.
    fn unsent_on(&self, sid: uuid::Uuid) -> Option<String> {
        self.d.board.session(sid).unwrap().unsent.as_ref().map(|u| u.text.clone())
    }
    fn card(&self) -> Vec<&str> {
        self.d
            .queued
            .iter()
            .filter_map(|q| q.from_board.as_ref())
            .map(|f| f.words.as_str())
            .collect()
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
            "[question ∙ its assistant waits for an answer] Claude, an assistant the person \
             connected to this board, asks: what is blocked? ∙ answer_assistant reply={handle} \
             replies to it"
        )
    );
    assert!(b.d.queued.is_empty(), "handed over, off the card");
}

/// The person's own `Assistant ask` text is kept in the board's file and is
/// what the crown is handed and reports, behind the board's fixed word for
/// the ask's kind (T-2172); the switch off sends nothing and leaves the
/// text as written.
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
    assert_eq!(
        words,
        format!(
            "[question ∙ its assistant waits for an answer] Claude wants to know: one (handle \
             {handle})"
        )
    );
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
    assert_eq!(b.d.crown_cause, Some(Cause::Assistant { assistant: "Claude".into(), hand: false }));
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
        wire::Request::AskCrown { operation: kept, text: "two".into(), kind: Default::default() },
        wire::Request::AskCrown {
            operation: uuid::Uuid::new_v4(),
            text: "new".into(),
            kind: Default::default(),
        },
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
            let refused = err_of(b.d.send_queued_ask(SeatKey::primary(crown)));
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
    let refused = err_of(b.d.send_queued_ask(SeatKey::primary(crown)));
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
    b.d.park_ask(
        SeatKey::primary(crown),
        QueuedSeat::Pane(sid),
        "mine".into(),
        Asker::Person,
        false,
        false,
    )
    .unwrap();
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

/// T-2114, the case of T-2025: the crown idle, its own helper mid-turn, an
/// assistant's words. They go in at once; another ticket's agent there holds
/// them.
#[test]
fn an_idle_crowns_helper_holds_no_assistants_words() {
    for own in [true, false] {
        let mut b = bed();
        let mut seat = b.connect_assistant("Claude", crown_on());
        let (crown, sid) = b.crowned();
        let mut rec = b.d.board.session(sid).unwrap().clone();
        (rec.id, rec.pane_key) = (uuid::Uuid::new_v4(), Some("1:%8".into()));
        rec.set_state(SessionState::Running);
        if own {
            rec.role = Some("Verifier".into());
        } else {
            rec.ticket = b.ticket("Another", "");
        }
        assert_eq!(b.d.board.session(sid).unwrap().ticket, crown);
        b.d.board.sessions.push(rec);
        b.asked(&mut seat, uuid::Uuid::new_v4(), "how is it going?");
        b.d.drain_queue();
        assert_eq!(b.sent_to(sid).contains("how is it going?"), own);
        assert_eq!(b.d.queued.len(), usize::from(!own));
    }
}

/// Unanswered asks never hold the next one out (T-2171): each reaches the
/// crown's session with none before it answered, more wait on the card in
/// order, and the first is still the crown's to answer.
#[test]
fn unanswered_asks_never_hold_the_next_one_out() {
    let mut b = bed();
    let (crown, sid) = b.crowned();
    let mut claude = b.connect_assistant("Claude", crown_on());
    let mut other = b.connect_assistant("ChatGPT", crown_on());
    let ids: Vec<_> = (0..6).map(|_| uuid::Uuid::new_v4()).collect();
    let handles: Vec<_> = ids
        .iter()
        .enumerate()
        .map(|(n, id)| b.delivered(&mut claude, sid, *id, &format!("ask {n}")))
        .collect();
    assert_eq!(b.listed(sid), handles, "every one is the crown's to answer");

    // Words of the board's are going in; the next wait on the card in
    // order, another assistant's among them.
    b.hold_flight(crown, sid);
    for n in 6..10 {
        let taken = b.asked(&mut claude, uuid::Uuid::new_v4(), &format!("ask {n}"));
        assert_eq!(taken.status, OpStatus::Queued, "{taken:?}");
    }
    let theirs = b.asked(&mut other, uuid::Uuid::new_v4(), "from another");
    assert_eq!(theirs.status, OpStatus::Queued, "{theirs:?}");
    assert_eq!(b.card(), ["ask 6", "ask 7", "ask 8", "ask 9", "from another"]);

    assert!(Bed::answered(&b.crown_answers(sid, &handles[0], "done")));
    assert_eq!(b.stands(&mut claude, ids[0]).answer.as_deref(), Some("done"));
    assert_eq!(b.stands(&mut claude, ids[5]).status, OpStatus::Delivered);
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
    assert!(b.sent_to(sid).contains("] ChatGPT, an assistant"), "{}", b.sent_to(sid));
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
/// are answered only once the crown's session reports them; a confirmed
/// handover stands.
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
    let words = b.sent_to(sid);
    assert!(words.contains("two"), "handed, not yet reported");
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
    // Whether the crown has the words is not known: no handle is listed
    // for them and no answer is taken, until its session reports them.
    let handle = b.d.assistant_ask_handle(handed).unwrap();
    assert!(!b.listed(sid).contains(&handle));
    let refused = err_of(b.crown_answers(sid, &handle, "too early"));
    assert!(refused.contains("has not reported"), "{refused}");
    b.heard_by(sid, &words);
    assert_eq!(b.stands(&mut seat, handed).status, OpStatus::Delivered);
    assert!(b.listed(sid).contains(&handle));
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

/// Leaving the card is not reaching the crown. Words that wait as a frame
/// for the crown's bridge are taken back when their ask ends, whatever
/// ended it: the bridge's next poll is handed nothing, and the session owes
/// no receipt for words it never had.
#[test]
fn a_frame_the_bridge_was_not_handed_is_taken_back_when_its_ask_ends() {
    type Ending = (&'static str, fn(&mut Bed, &Seat), &'static str);
    let endings: [Ending; 5] = [
        (
            "the crown moved",
            |b, _| {
                let next = b.ticket("Next crown", "");
                b.d.crown_leaves();
                b.d.board.crown = Some(next);
            },
            "crown moved",
        ),
        ("the switch went off", |b, seat| b.flip(seat, Switch::Crown, false), "turned off"),
        (
            "the assistant was revoked",
            |b, seat| {
                b.local(LocalAction::AssistantRevoke { grant: seat.grant.to_hex() }).unwrap();
            },
            "disconnected",
        ),
        ("Remote Control went off", |b, _| b.d.assistants_disabled(), "disconnected"),
        (
            "the board was bound anew",
            |b, _| {
                b.d.control.assistants.stored.board = None;
                b.d.assistants_bind();
            },
            "disconnected",
        ),
    ];
    for (what, end, why) in endings {
        let mut b = bed();
        let (_, sid) = b.crowned();
        let mut seat = b.connect_assistant("Claude", crown_on());
        let id = b.unpolled(&mut seat, sid, "for the crown alone");
        end(&mut b, &seat);
        assert_eq!(b.d.modroad.unhanded(sid), 0, "{what}: the frame was taken back");
        let handed = b.polled(sid);
        assert!(handed.is_empty(), "{what}: the bridge was handed {handed:?}");
        assert!(b.sent_to(sid).is_empty(), "{what}: nothing is owed to the session");
        assert!(!b.d.board.session(sid).unwrap().pending_submit, "{what}");
        let ended = b.d.assistant_ask_ended(id).unwrap_or_default();
        assert!(ended.contains(why), "{what}: {ended:?}");
        assert_eq!(b.d.assistant_asks_open(), 0, "{what}");
        b.d.feed.flush().unwrap();
        let feed = std::fs::read_to_string(b.d.paths.activity_log()).unwrap();
        assert!(feed.contains("assistant_ask_retracted"), "{what}: the feed says so");
        assert!(!feed.contains("for the crown alone"), "{what}: and keeps no words");
    }
}

/// The binding is read again where the words actually leave the daemon: a
/// switch or a crown that changed with no word of it to the asks still
/// stops the frame at the bridge's poll. One whose binding stands is
/// handed out.
#[test]
fn the_bridge_reads_the_binding_again_as_it_is_handed_the_frame() {
    // The switch is off in the grant as it stands, and nothing said so.
    let mut b = bed();
    let (_, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let id = b.unpolled(&mut seat, sid, "one");
    let grants = &mut b.d.control.assistants.stored.grants;
    grants.iter_mut().find(|g| g.id == seat.grant).unwrap().switches.crown = false;
    assert!(b.polled(sid).is_empty(), "the frame is not handed out");
    assert_eq!(b.d.modroad.unhanded(sid), 0);
    assert!(b.sent_to(sid).is_empty());
    assert!(b.d.assistant_ask_ended(id).unwrap().contains("turned off"));

    // The crown is elsewhere, and its leaving ran no hook.
    let mut b = bed();
    let (_, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let id = b.unpolled(&mut seat, sid, "two");
    let next = b.ticket("Next crown", "");
    b.d.board.crown = Some(next);
    assert!(b.polled(sid).is_empty(), "the old crown's bridge is handed nothing");
    assert!(b.d.assistant_ask_ended(id).unwrap().contains("crown moved"));

    // The tick reads it too, before any poll.
    let mut b = bed();
    let (_, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let id = b.unpolled(&mut seat, sid, "three");
    let next = b.ticket("Next crown", "");
    b.d.board.crown = Some(next);
    b.d.assistant_ops_tick();
    assert_eq!(b.d.modroad.unhanded(sid), 0, "the tick took the frame back");
    assert!(b.d.assistant_ask_ended(id).unwrap().contains("crown moved"));

    // Everything stands: the frame goes out, once.
    let mut b = bed();
    let (_, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let id = b.unpolled(&mut seat, sid, "four");
    let handed = b.polled(sid);
    assert!(handed.len() == 1 && handed[0].contains("four"), "{handed:?}");
    assert!(b.d.assistant_ask_ended(id).is_none());
    // Handed to the mod, the words are past taking back: an ask that ends
    // now ends, and the board owes them nothing more.
    b.flip(&seat, Switch::Crown, false);
    assert!(b.sent_to(sid).is_empty());
    assert!(b.d.assistant_ask_ended(id).unwrap().contains("turned off"));
}

/// A handle is the crown's only once its session reported the words as its
/// prompt. Before that, on the card, as an unhanded frame, or handed to the
/// mod with no report, no handle is listed and no answer is taken, so the
/// one answer is never spent on words the crown did not have.
#[test]
fn an_ask_the_crown_has_not_reported_lists_no_handle_and_takes_no_answer() {
    let mut b = bed();
    let (_, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let id = b.unpolled(&mut seat, sid, "what is blocked?");
    let words = b.sent_to(sid);
    let handle = b.d.assistant_ask_handle(id).unwrap();
    let early = |b: &mut Bed, seat: &mut Seat, when: &str| {
        assert!(b.listed(sid).is_empty(), "{when}: no handle is listed");
        let refused = err_of(b.crown_answers(sid, &handle, "an answer too early"));
        assert!(refused.contains("has not reported"), "{when}: {refused}");
        assert!(!b.ops_file().contains("an answer too early"), "{when}: nothing was kept");
        assert_eq!(b.stands(seat, id).status, OpStatus::Queued, "{when}");
    };
    early(&mut b, &mut seat, "before the bridge polled");
    // A receipt with no text confirms nothing while the frame is unhanded.
    b.d.settle_prompt(sid, None, true);
    early(&mut b, &mut seat, "a receipt ahead of the frame");
    assert!(!b.polled(sid).is_empty());
    early(&mut b, &mut seat, "handed to the mod, unreported");
    // Another prompt in that session is not these words.
    let road = b.d.board.session(sid).unwrap().road;
    b.d.on_hook(prompt_frame(sid, road, "something the person typed"));
    early(&mut b, &mut seat, "another prompt");

    b.d.on_hook(prompt_frame(sid, road, &words));
    assert_eq!(b.stands(&mut seat, id).status, OpStatus::Delivered);
    assert_eq!(b.listed(sid), std::slice::from_ref(&handle));
    assert!(Bed::answered(&b.crown_answers(sid, &handle, "nothing is blocked")));
    assert_eq!(b.stands(&mut seat, id).answer.as_deref(), Some("nothing is blocked"));
}

/// A session whose report of a prompt carries no text confirms an ask by
/// the delivery's own receipt, once the words were handed to it.
#[test]
fn a_receipt_without_text_confirms_the_ask_its_delivery_carried() {
    let mut b = bed();
    let (_, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let id = b.unpolled(&mut seat, sid, "one");
    assert!(!b.polled(sid).is_empty());
    b.d.settle_prompt(sid, None, true);
    assert_eq!(b.stands(&mut seat, id).status, OpStatus::Delivered);
}

/// A wake of the crown already waits behind its worktree with the person's
/// words. An assistant's ask never takes their place: it stays on the card,
/// a second behind it in order, both `queued`, by the queue's own send and
/// by a person's alike.
#[test]
fn words_waiting_with_a_wake_are_never_replaced_by_an_assistants() {
    let mut b = bed();
    let (crown, sid) = b.crowned();
    let mut claude = b.connect_assistant("Claude", crown_on());
    let mut other = b.connect_assistant("ChatGPT", crown_on());
    b.asleep(crown, sid, &claude);
    b.flip(&other, Switch::Starts, true);
    b.waking(crown, sid, "the person's own words");
    let first = uuid::Uuid::new_v4();
    let second = uuid::Uuid::new_v4();
    assert_eq!(b.asked(&mut claude, first, "from the first").status, OpStatus::Queued);
    assert_eq!(b.asked(&mut other, second, "from the second").status, OpStatus::Queued);
    let waiting = |b: &Bed| b.d.pending_resumes[0].prompt.clone().unwrap_or_default();
    assert_eq!(waiting(&b), "the person's own words");
    assert_eq!(b.card(), ["from the first", "from the second"]);
    b.d.drain_queue();
    let refused = err_of(b.d.send_queued_ask(SeatKey::primary(crown)));
    assert!(refused.contains("being woken") && refused.contains("stay queued"), "{refused}");
    assert_eq!(waiting(&b), "the person's own words");
    assert!(b.d.pending_resumes[0].assistant.is_none());
    assert_eq!(b.card(), ["from the first", "from the second"]);
    for id in [first, second] {
        let read = b.stands(if id == first { &mut claude } else { &mut other }, id);
        assert_eq!(read.status, OpStatus::Queued, "{read:?}");
        assert!(read.message.contains("card"), "{read:?}");
    }
}

/// An assistant's own ask wakes the crown, and the wake waits. A second
/// assistant's ask waits on the card behind it and replaces nothing; the
/// person's own words for that wake take it, and the ask they replaced ends
/// unsent.
#[test]
fn an_assistants_waiting_wake_keeps_its_words_until_the_persons_take_it() {
    let mut b = bed();
    let (crown, sid) = b.crowned();
    let mut claude = b.connect_assistant("Claude", crown_on());
    let mut other = b.connect_assistant("ChatGPT", crown_on());
    b.asleep(crown, sid, &claude);
    b.flip(&other, Switch::Starts, true);
    b.reaping(sid);
    let first = uuid::Uuid::new_v4();
    assert_eq!(b.asked(&mut claude, first, "from the first").status, OpStatus::Queued);
    assert!(b.d.queued.is_empty(), "the words left the card with the wake");
    let ride = b.d.pending_resumes[0].assistant.clone().expect("the wake carries the ask");
    assert!(ride.own_wake && ride.from.words == "from the first");
    let waiting = b.d.pending_resumes[0].prompt.clone().unwrap();
    assert!(waiting.contains("from the first"), "{waiting}");

    let second = uuid::Uuid::new_v4();
    assert_eq!(b.asked(&mut other, second, "from the second").status, OpStatus::Queued);
    b.d.drain_queue();
    assert_eq!(b.d.pending_resumes[0].prompt.as_deref(), Some(waiting.as_str()));
    assert_eq!(b.card(), ["from the second"], "the later ask keeps its place on the card");
    assert_eq!(b.stands(&mut claude, first).status, OpStatus::Queued);
    assert_eq!(b.stands(&mut other, second).status, OpStatus::Queued);

    // The person's own words for the sleeping crown take the wake.
    let resp =
        b.d.prompt_sleeping(SeatKey::primary(crown), "mine, first".into(), false, Ack::PROMPT);
    assert!(matches!(resp, Response::Provisioning), "{resp:?}");
    assert_eq!(b.d.pending_resumes[0].prompt.as_deref(), Some("mine, first"));
    assert!(b.d.pending_resumes[0].assistant.is_none());
    let over = b.stands(&mut claude, first);
    assert_eq!(over.status, OpStatus::Expired, "{over:?}");
    assert!(over.message.contains("other words took"), "{over:?}");
    assert_eq!(b.card(), ["from the second"]);
}

/// A wake that waits with an assistant's words is the assistant's still
/// when it is made: the grant, both switches, the crown and the ticket's
/// policy are read again, and where one no longer stands no agent is woken
/// and no words go in.
#[test]
fn a_waiting_wake_is_judged_again_before_it_is_made() {
    type Change = (&'static str, fn(&mut Bed, &Seat, ulid::Ulid), &'static str);
    let changes: [Change; 4] = [
        ("starts off", |b, seat, _| b.flip(seat, Switch::Starts, false), "start agents"),
        (
            "the ticket waits for the keyboard",
            |b, _, crown| {
                b.d.board.ticket_mut(crown).unwrap().execution_policy =
                    mesimon_core::board::ExecutionPolicy::OwnerOnly;
            },
            "keyboard",
        ),
        (
            "the crown switch off in the grant",
            |b, seat, _| {
                let grants = &mut b.d.control.assistants.stored.grants;
                grants.iter_mut().find(|g| g.id == seat.grant).unwrap().switches.crown = false;
            },
            "turned off",
        ),
        (
            "the crown elsewhere",
            |b, _, _| {
                let next = b.ticket("Next crown", "");
                b.d.board.crown = Some(next);
            },
            "crown moved",
        ),
    ];
    for (what, change, why) in changes {
        let mut b = bed();
        let (crown, sid) = b.crowned();
        let mut seat = b.connect_assistant("Claude", crown_on());
        b.asleep(crown, sid, &seat);
        b.reaping(sid);
        let id = uuid::Uuid::new_v4();
        assert_eq!(b.asked(&mut seat, id, "wake up").status, OpStatus::Queued, "{what}");
        assert!(b.d.pending_resumes[0].assistant.is_some(), "{what}");
        change(&mut b, &seat, crown);
        b.replay();
        assert!(b.d.pending_resumes.is_empty() && b.d.queued.is_empty(), "{what}");
        assert!(b.sent_to(sid).is_empty() && !b.d.owed.contains_key(&sid), "{what}");
        let rec = b.d.board.session(sid).unwrap();
        assert_eq!(rec.state, SessionState::Sleeping, "{what}: no agent was woken");
        let ended = b.d.assistant_ask_ended(id).unwrap_or_default();
        assert!(ended.contains(why), "{what}: {ended:?}");
    }

    // Turning the switch off by hand, or the tick finding the start gone,
    // takes the wake away before any replay.
    for by_tick in [false, true] {
        let mut b = bed();
        let (crown, sid) = b.crowned();
        let mut seat = b.connect_assistant("Claude", crown_on());
        b.asleep(crown, sid, &seat);
        b.reaping(sid);
        let id = uuid::Uuid::new_v4();
        assert_eq!(b.asked(&mut seat, id, "wake up").status, OpStatus::Queued);
        if by_tick {
            b.flip(&seat, Switch::Starts, false);
            b.d.assistant_ops_tick();
        } else {
            b.flip(&seat, Switch::Crown, false);
        }
        assert!(b.d.pending_resumes.is_empty(), "by_tick {by_tick}: the wake is not made");
        assert!(b.d.assistant_ask_ended(id).is_some(), "by_tick {by_tick}");
    }

    // A wake the person asked for too goes on without the words.
    let mut b = bed();
    let (crown, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    b.asleep(crown, sid, &seat);
    b.reaping(sid);
    let id = uuid::Uuid::new_v4();
    assert_eq!(b.asked(&mut seat, id, "wake up").status, OpStatus::Queued);
    b.d.cancel_pending_takeover(sid);
    b.flip(&seat, Switch::Crown, false);
    assert_eq!(b.d.pending_resumes.len(), 1, "the person's wake stands");
    assert!(b.d.pending_resumes[0].prompt.is_none(), "without the assistant's words");
    assert!(b.d.pending_resumes[0].assistant.is_none());
}

/// The day is read on every status and every replay, not only by the tick
/// that drops what aged.
#[test]
fn a_day_old_ask_or_answer_reads_so_before_any_tick() {
    let mut b = bed();
    let (_, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let answered = uuid::Uuid::new_v4();
    let handle = b.delivered(&mut seat, sid, answered, "one");
    assert!(Bed::answered(&b.crown_answers(sid, &handle, "kept a day")));
    b.d.owed.clear();
    let silent = uuid::Uuid::new_v4();
    b.delivered(&mut seat, sid, silent, "two");
    b.d.assistant_asks_age(DAY_AND_MORE);
    let read = b.stands(&mut seat, answered);
    assert_eq!((read.status, read.answer.as_deref()), (OpStatus::Answered, None), "{read:?}");
    assert!(read.message.contains("kept for a day"), "{read:?}");
    let over = b.stands(&mut seat, silent);
    assert_eq!(over.status, OpStatus::Expired, "{over:?}");
    let again = b.asked(&mut seat, answered, "one");
    assert_eq!((again.status, again.answer.as_deref()), (OpStatus::Answered, None), "{again:?}");
    let again = b.asked(&mut seat, silent, "two");
    assert_eq!(again.status, OpStatus::Expired, "{again:?}");
}

/// A waiting wake whose binding stands is made, and the words parked for
/// the pane that comes up are the assistant's still: an ask that ends
/// before they go in takes them with it, by the person's switch or by the
/// tick's own read.
#[test]
fn words_parked_for_a_woken_crown_are_taken_back_when_their_ask_ends() {
    for by_tick in [false, true] {
        let mut b = bed();
        let (crown, sid) = b.crowned();
        let mut seat = b.connect_assistant("Claude", crown_on());
        b.asleep(crown, sid, &seat);
        b.reaping(sid);
        let id = uuid::Uuid::new_v4();
        assert_eq!(b.asked(&mut seat, id, "wake up").status, OpStatus::Queued);
        b.replay();
        assert_eq!(b.d.board.session(sid).unwrap().state, SessionState::Spawning);
        let parked = b.d.owed[&sid].parked.clone().expect("parked for the pane");
        assert!(parked.text.contains("wake up"), "{}", parked.text);
        assert_eq!(b.d.owed[&sid].assistant, Some((seat.grant, id)), "the assistant's still");
        assert_eq!(b.stands(&mut seat, id).status, OpStatus::Queued);
        assert!(b.listed(sid).is_empty(), "no handle before the session reports the words");

        if by_tick {
            let grants = &mut b.d.control.assistants.stored.grants;
            grants.iter_mut().find(|g| g.id == seat.grant).unwrap().switches.crown = false;
            b.d.assistant_ops_tick();
        } else {
            b.flip(&seat, Switch::Crown, false);
        }
        assert!(!b.d.owed.contains_key(&sid), "by_tick {by_tick}: the parked words are gone");
        let ended = b.d.assistant_ask_ended(id).unwrap_or_default();
        assert!(ended.contains("turned off"), "by_tick {by_tick}: {ended:?}");
    }
}

/// The board gives up on a delivery the crown's mod never took. An
/// assistant's words are not kept on the seat for a resend, which carries
/// no binding: the ask reads `unknown`, and after the crown moves the old
/// seat's resend has nothing of them to send.
#[test]
fn words_the_mod_never_took_are_not_kept_for_the_seats_resend() {
    let mut b = bed();
    let (crown, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let id = b.unpolled(&mut seat, sid, "for the crown alone");
    b.d.owed.get_mut(&sid).unwrap().expires = Some(1);
    b.d.settle_owed(mesimon_core::clock::now_ms());
    assert!(!b.d.owed.contains_key(&sid), "the board gave up on the delivery");
    assert_eq!(b.unsent_on(sid), None, "nothing is kept on the seat");
    assert_eq!(b.d.modroad.unhanded(sid), 0);
    let read = b.stands(&mut seat, id);
    assert_eq!(read.status, OpStatus::Unknown, "{read:?}");
    assert!(read.message.contains("not sent again"), "{read:?}");

    let next = b.ticket("Next crown", "");
    b.d.crown_leaves();
    b.d.board.crown = Some(next);
    let refused = err_of(b.d.resend_unsent(SeatKey::primary(crown)));
    assert!(refused.contains("nothing unsent"), "{refused}");
    assert!(b.polled(sid).is_empty() && b.sent_to(sid).is_empty(), "the old crown gets nothing");
    assert!(b.d.assistant_ask_ended(id).unwrap().contains("crown moved"));
}

/// A shutdown hands owed words over to the next daemon as `unsent`. An
/// assistant's are not among them, as an unhanded frame or parked for a
/// pane coming up: the next daemon reads the ask `unknown` and resends
/// nothing.
#[test]
fn a_shutdown_hands_over_none_of_an_assistants_words() {
    // A frame the bridge was never handed.
    let mut b = bed();
    let (crown, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let id = b.unpolled(&mut seat, sid, "one");
    assert!(!b.d.hand_over_owed(), "nothing was handed over");
    assert_eq!(b.unsent_on(sid), None);
    b.reboot();
    b.d.modroad.outbox_cleared(sid);
    assert_eq!(b.stands(&mut seat, id).status, OpStatus::Unknown);
    assert!(!b.d.resend_after_restart(sid), "the next daemon resends nothing");
    assert!(err_of(b.d.resend_unsent(SeatKey::primary(crown))).contains("nothing unsent"));

    // Words parked for the pane a wake brought up.
    let mut b = bed();
    let (crown, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    b.asleep(crown, sid, &seat);
    b.reaping(sid);
    let id = uuid::Uuid::new_v4();
    assert_eq!(b.asked(&mut seat, id, "two").status, OpStatus::Queued);
    b.replay();
    assert!(b.d.owed[&sid].parked.is_some());
    assert!(!b.d.hand_over_owed(), "nothing was handed over");
    assert_eq!(b.unsent_on(sid), None);
    b.reboot();
    assert_eq!(b.stands(&mut seat, id).status, OpStatus::Unknown);
}

/// A bridge that polls again without acking is handed the same frame once
/// more. Not an assistant's whose ask ended in between, or whose binding no
/// longer stands: the frame leaves the queue handed or not, and the second
/// poll is handed nothing.
#[test]
fn a_frame_handed_once_and_not_acked_is_not_handed_again_after_its_ask_ends() {
    type Ending = (&'static str, fn(&mut Bed, &Seat));
    let endings: [Ending; 4] = [
        ("the switch went off", |b, seat| b.flip(seat, Switch::Crown, false)),
        ("the crown moved", |b, _| {
            let next = b.ticket("Next crown", "");
            b.d.crown_leaves();
            b.d.board.crown = Some(next);
        }),
        ("the assistant was revoked", |b, seat| {
            b.local(LocalAction::AssistantRevoke { grant: seat.grant.to_hex() }).unwrap();
        }),
        // Nothing said so: the poll's own read of the binding finds it.
        ("the switch is off in the grant", |b, seat| {
            let grants = &mut b.d.control.assistants.stored.grants;
            grants.iter_mut().find(|g| g.id == seat.grant).unwrap().switches.crown = false;
        }),
    ];
    for (what, end) in endings {
        let mut b = bed();
        let (_, sid) = b.crowned();
        let mut seat = b.connect_assistant("Claude", crown_on());
        let id = b.unpolled(&mut seat, sid, "for the crown alone");
        let first = b.polled(sid);
        assert!(first.len() == 1 && first[0].contains("for the crown alone"), "{what}");
        end(&mut b, &seat);
        let again = b.polled(sid);
        assert!(again.is_empty(), "{what}: the second poll was handed {again:?}");
        assert!(b.sent_to(sid).is_empty(), "{what}");
        assert!(b.d.assistant_ask_ended(id).is_some(), "{what}");
    }
    // While everything stands, the unacked frame is handed again.
    let mut b = bed();
    let (_, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    b.unpolled(&mut seat, sid, "still wanted");
    assert_eq!(b.polled(sid).len(), 1);
    let again = b.polled(sid);
    assert!(again.len() == 1 && again[0].contains("still wanted"), "{again:?}");
}

/// A linked board's ask that comes while a wake waits with words, an
/// assistant's or the person's, waits on the card behind them and replaces
/// neither.
#[test]
fn a_linked_boards_ask_never_replaces_the_words_waiting_with_a_wake() {
    // An assistant's ask woke the sleeping crown, and the wake waits.
    let mut b = bed();
    let (crown, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    b.asleep(crown, sid, &seat);
    b.reaping(sid);
    let id = uuid::Uuid::new_v4();
    assert_eq!(b.asked(&mut seat, id, "from the assistant").status, OpStatus::Queued);
    let waiting = b.d.pending_resumes[0].prompt.clone().unwrap();
    let spoke = b.linked("spoke");
    let taken = b.d.peer_ask(spoke, "T-1".into(), "Spoke".into(), "from the spoke".into(), None);
    assert!(matches!(taken, Response::PeerAsked(_)), "{taken:?}");
    b.d.drain_queue();
    assert_eq!(b.d.pending_resumes[0].prompt.as_deref(), Some(waiting.as_str()));
    assert!(b.d.pending_resumes[0].assistant.is_some(), "the wake is the assistant's still");
    assert_eq!(b.card(), ["from the spoke"], "the later ask waits on the card");
    let refused = err_of(b.d.send_queued_ask(SeatKey::primary(crown)));
    assert!(refused.contains("being woken"), "{refused}");
    assert_eq!(b.stands(&mut seat, id).status, OpStatus::Queued, "the first ask stands");
    assert!(b.d.assistant_ask_ended(id).is_none());

    // The person's own words wait with the wake.
    let mut b = bed();
    let (crown, sid) = b.crowned();
    let seat = b.connect_assistant("Claude", crown_on());
    b.asleep(crown, sid, &seat);
    b.waking(crown, sid, "the person's own words");
    let spoke = b.linked("spoke");
    let taken = b.d.peer_ask(spoke, "T-1".into(), "Spoke".into(), "from the spoke".into(), None);
    assert!(matches!(taken, Response::PeerAsked(_)), "{taken:?}");
    b.d.drain_queue();
    assert_eq!(b.d.pending_resumes[0].prompt.as_deref(), Some("the person's own words"));
    assert_eq!(b.card(), ["from the spoke"]);
}

// ---- T-2172: two kinds, one reminder, the day's end ------------------------

/// A message goes in under its kind, in the board's own words ahead of the
/// `Assistant ask` text, and its status says which it was taken as. A
/// question is left off the wire, so a Mac from before kinds reads it.
#[test]
fn a_message_goes_in_under_its_kind_and_reads_it_back() {
    let mut b = bed();
    let (_, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let notice = uuid::Uuid::new_v4();
    let handle = b.told(&mut seat, sid, notice, "the release is out");
    let read = b.stands(&mut seat, notice);
    assert_eq!((read.status, read.message_kind), (OpStatus::Delivered, Some(MessageKind::Notice)));
    assert!(read.message.contains("no answer is owed"), "{read:?}");
    b.crown_idle(sid);
    let question = uuid::Uuid::new_v4();
    b.delivered(&mut seat, sid, question, "is T-4 blocked?");
    let read = b.stands(&mut seat, question);
    assert_eq!(read.message_kind, Some(MessageKind::Question));
    assert!(read.message.contains("has not answered"), "{read:?}");

    let said = |kind| {
        serde_json::to_value(wire::Request::AskCrown { operation: notice, text: "x".into(), kind })
            .unwrap()
    };
    assert!(said(MessageKind::Question).get("kind").is_none(), "an older Mac reads a question");
    assert_eq!(said(MessageKind::Notice)["kind"], "notice");

    // The crown's page: each is its own line, under the message's own id.
    let acts = b.acts();
    let told: Vec<_> = acts.iter().filter(|a| a.act == "assistant_told").collect();
    assert_eq!(told.len(), 1);
    assert_eq!((told[0].detail.as_str(), told[0].msg.as_deref()), ("Claude", Some(&*handle)));
    assert_eq!(acts.iter().filter(|a| a.act == "assistant_asked").count(), 1);
    assert_eq!(acts.iter().filter(|a| a.act == "assistant_received").count(), 2);
}

/// The same operation id sent as the other kind is another request, and
/// is refused as one; the first stands as it was taken.
#[test]
fn one_operation_id_is_one_kind() {
    let mut b = bed();
    let (_, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let id = uuid::Uuid::new_v4();
    b.delivered(&mut seat, sid, id, "one");
    let other = op_of(b.ask_as(&mut seat, id, "one", MessageKind::Notice));
    assert!(turned_away(&other, Refusal::Conflict), "{other:?}");
    let again = b.asked(&mut seat, id, "one");
    assert_eq!(
        (again.status, again.message_kind),
        (OpStatus::Delivered, Some(MessageKind::Question))
    );
}

/// A notice owes no answer: the crown's own read lists none, and a day on
/// it still reads `delivered`
/// and is never closed as unanswered. It takes one answer within its day.
#[test]
fn a_notice_owes_no_answer_and_takes_one() {
    let mut b = bed();
    let (crown, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let mut handles = Vec::new();
    let mut ids = Vec::new();
    for text in ["one", "two", "three", "four"] {
        let id = uuid::Uuid::new_v4();
        handles.push(b.told(&mut seat, sid, id, text));
        ids.push(id);
        b.crown_idle(sid);
    }
    assert!(b.d.assistant_asks_view(crown, sid).is_empty(), "a notice is not listed");

    // One answer, as a question takes.
    assert!(Bed::answered(&b.crown_answers(sid, &handles[0], "noted")));
    let read = b.stands(&mut seat, ids[0]);
    assert_eq!((read.status, read.answer.as_deref()), (OpStatus::Answered, Some("noted")));
    assert!(err_of(b.crown_answers(sid, &handles[0], "again")).contains("already"));

    // A day on: delivered still, and shut to an answer.
    b.d.assistant_asks_age(DAY_AND_MORE);
    let read = b.stands(&mut seat, ids[1]);
    assert_eq!(read.status, OpStatus::Delivered, "{read:?}");
    assert!(read.message.contains("takes no answer now"), "{read:?}");
    assert!(read.reason.is_none());
    assert!(err_of(b.crown_answers(sid, &handles[1], "late")).contains("takes no answer now"));
    let closed = b.acts().iter().filter(|a| a.act == "assistant_closed").count();
    assert_eq!(closed, 0, "no notice is closed as unanswered");
}

/// Taking an answer is judged for a notice as for a question: the switch
/// turned off shuts a delivered notice for good, and it goes on reading
/// `delivered`, never `expired`.
#[test]
fn a_delivered_notice_is_shut_by_the_switch_and_never_reads_closed() {
    let mut b = bed();
    let (_, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let id = uuid::Uuid::new_v4();
    let handle = b.told(&mut seat, sid, id, "the release is out");
    b.flip(&seat, Switch::Crown, false);
    assert!(switch_off(&b.ask(&mut seat, wire::Request::Status { operation: id })));
    assert!(!Bed::answered(&b.crown_answers(sid, &handle, "thanks")), "the switch is off");
    b.flip(&seat, Switch::Crown, true);
    let read = b.stands(&mut seat, id);
    assert_eq!(read.status, OpStatus::Delivered, "{read:?}");
    assert!(read.answer.is_none());
    assert!(err_of(b.crown_answers(sid, &handle, "thanks")).contains("takes no answer now"));

    // Another session in the crown's seat shuts one too.
    b.crown_idle(sid);
    let second = uuid::Uuid::new_v4();
    let handle = b.told(&mut seat, sid, second, "and tagged");
    let other = uuid::Uuid::new_v4();
    b.d.board.sessions.iter_mut().find(|s| s.id == sid).unwrap().id = other;
    assert_eq!(b.stands(&mut seat, second).status, OpStatus::Delivered);
    assert!(!Bed::answered(&b.crown_answers(other, &handle, "x")));
}

/// Only a question the crown's session confirmed reads as unanswered after
/// a day. Words it never confirmed say that, and never that the crown did
/// not answer.
#[test]
fn only_a_confirmed_question_closes_unanswered_after_a_day() {
    let mut b = bed();
    let (_, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let confirmed = uuid::Uuid::new_v4();
    let handle = b.delivered(&mut seat, sid, confirmed, "one");
    b.crown_idle(sid);
    let unseen = uuid::Uuid::new_v4();
    assert_eq!(b.asked(&mut seat, unseen, "two").status, OpStatus::Queued);
    assert!(b.sent_to(sid).contains("two"), "handed, and never reported");
    b.d.assistant_asks_age(DAY_AND_MORE);
    let over = b.stands(&mut seat, confirmed);
    assert_eq!(over.status, OpStatus::Expired, "{over:?}");
    assert!(over.message.contains("did not answer within a day"), "{over:?}");
    let lost = b.stands(&mut seat, unseen);
    assert_eq!(lost.status, OpStatus::Expired, "{lost:?}");
    assert!(lost.message.contains("did not confirm"), "{lost:?}");
    assert!(!lost.message.contains("did not answer"), "{lost:?}");
    let acts = b.acts();
    let closed: Vec<_> = acts.iter().filter(|a| a.act == "assistant_closed").collect();
    let why_of = |h: &str| closed.iter().find(|a| a.msg.as_deref() == Some(h)).map(|a| &*a.why);
    assert_eq!(why_of(&handle), Some("unanswered after a day"));
    assert_eq!(closed.len(), 2, "{closed:?}");
}

/// A message the board turned away is a line on the crown's page with why,
/// and none where the board has no crown to show it on.
#[test]
fn a_refused_message_is_on_the_crowns_page_where_there_is_one() {
    let mut b = bed();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let none = b.asked(&mut seat, uuid::Uuid::new_v4(), "hello");
    assert!(turned_away(&none, Refusal::Seat), "{none:?}");
    assert!(b.acts().is_empty(), "no crown, no page");

    let (_, sid) = b.crowned();
    b.d.board
        .sessions
        .iter_mut()
        .find(|s| s.id == sid)
        .unwrap()
        .set_state(SessionState::RequiresAction { reason: Reason::Question });
    let busy = b.asked(&mut seat, uuid::Uuid::new_v4(), "hello");
    assert!(turned_away(&busy, Refusal::Busy), "{busy:?}");
    let acts = b.acts();
    let refused: Vec<_> = acts.iter().filter(|a| a.act == "assistant_refused").collect();
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(refused[0].detail, "Claude");
    assert_eq!(refused[0].why, "the crown waits on your answer");
    assert!(refused[0].msg.is_none() && refused[0].words.is_none(), "never the words");
}

/// A question the crown's session took and left unanswered is said back to
/// it once, at the end of the turn that took it: by handle, whose it is and
/// for how long, in the crown's own wake sentence. Never twice, a restart
/// between or not, and never for a notice.
#[test]
fn an_unanswered_question_is_said_back_once_at_its_turns_end() {
    let mut b = bed();
    let (crown, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let handle = b.delivered(&mut seat, sid, uuid::Uuid::new_v4(), "is T-4 blocked?");
    b.crown_idle(sid);
    b.told(&mut seat, sid, uuid::Uuid::new_v4(), "the release is out");
    b.crown_idle(sid);
    assert!(b.reminders().is_empty(), "nothing before the turn ends");

    b.d.assistant_turn_ended(crown);
    assert_eq!(b.reminders(), [handle.as_str()], "the question, and not the notice");
    assert!(b.d.assistant_ask_reminded(&handle));
    let text = b.d.crown_wake_text();
    let said = format!("has not answered Claude's question {handle} from 0 s ago (delivered is");
    assert!(text.contains(&said), "{text}");
    assert!(text.contains("said once"), "{text}");
    assert!(!text.contains("blocked"), "never the words: {text}");
    let key = &b.d.board.ticket(crown).unwrap().short_key;
    assert!(text.ends_with(&format!("get_ticket key={key} for state and notes")), "{text}");
    // The crown's page reads the sentence back.
    let events = mesimon_core::crownact::parse_wake(&text, Some(key)).expect("a wake it reads");
    assert_eq!(events.len(), 1);
    assert!(events[0].summary.starts_with("reminded: no answer yet to Claude's question"));
    assert_eq!(
        (events[0].key.as_deref(), &*events[0].qualifiers),
        (None, &["said once".to_string()][..])
    );
    let news = b.d.crown_wake_news();
    let events = mesimon_core::crownact::parse_wake_detail(&news, Some(key)).expect("its news");
    assert!(events[0].summary.starts_with("reminded: no answer yet to Claude's"), "{news}");

    // Said: the next turn's end says nothing, and neither does a restart.
    b.d.crown_wakes.clear();
    b.d.assistant_turn_ended(crown);
    assert!(b.reminders().is_empty(), "once");
    assert!(b.ops_file().contains("\"reminded\":true"), "kept with the question");
    b.reboot();
    b.d.assistant_turn_ended(crown);
    assert!(b.reminders().is_empty(), "once, across a restart");
}

/// The reminder is the turn's that took the question. One that arrived
/// while a turn was open is not that turn's: it waits for the next turn's
/// end, or for the crown to have sat idle since.
#[test]
fn a_question_that_arrived_mid_turn_is_not_that_turns() {
    let mut b = bed();
    let (crown, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let open = SeatKey::primary(crown);
    // Turn A is running as the words are confirmed.
    b.d.turns_open.insert(open);
    let handle = b.delivered(&mut seat, sid, uuid::Uuid::new_v4(), "one");
    b.d.turns_open.remove(open);
    b.crown_idle(sid);
    b.d.assistant_turn_ended(crown);
    assert!(b.reminders().is_empty(), "turn A's end is not this question's");
    assert!(!b.d.assistant_ask_reminded(&handle));

    // Turn B begins before the crown sat idle long: its end is the one.
    let now = mesimon_core::clock::now_ms();
    b.d.turns_open.insert(open);
    b.d.assistant_reminders_settle(now + REMIND_SETTLE_MS + 1);
    assert!(b.reminders().is_empty(), "a turn is open");
    b.d.turns_open.remove(open);
    b.d.assistant_reminders_settle(now + 10 * REMIND_SETTLE_MS);
    assert!(b.reminders().is_empty(), "the wait ended with turn B's start");
    b.d.assistant_turn_ended(crown);
    assert_eq!(b.reminders(), [handle]);

    // No turn follows: idle long enough, turn A took it.
    b.d.crown_wakes.clear();
    b.d.turns_open.insert(open);
    let second = b.delivered(&mut seat, sid, uuid::Uuid::new_v4(), "two");
    b.d.turns_open.remove(open);
    b.crown_idle(sid);
    b.d.assistant_turn_ended(crown);
    b.hold_flight(crown, sid);
    let now = mesimon_core::clock::now_ms();
    b.d.assistant_reminders_settle(now + REMIND_SETTLE_MS - 1_000);
    assert!(b.reminders().is_empty(), "not yet");
    b.d.assistant_reminders_settle(now + REMIND_SETTLE_MS + 1_000);
    assert_eq!(b.reminders(), [second]);
}

/// agy queues an Enter behind its running turn, and its box, read empty,
/// confirms the words before any turn reads them. Question B confirmed so
/// while turn A runs is neither A's nor the idle's after A: A's end, a long
/// idle, another turn's end and a restart all leave B's one reminder
/// unspent. B is a turn's own once the crown's session reports its words
/// as its prompt, and that turn's end is the one that says it back.
#[test]
fn a_question_agy_queued_behind_a_turn_keeps_its_reminder_until_its_own_turn_ends() {
    let mut b = bed();
    let (crown, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let open = SeatKey::primary(crown);
    b.d.turns_open.insert(open);
    let id = uuid::Uuid::new_v4();
    assert_eq!(b.asked(&mut seat, id, "is T-4 blocked?").status, OpStatus::Queued);
    let words = b.sent_to(sid);
    assert!(words.contains("is T-4 blocked?"), "{words}");
    // The entry as agy's Enter mid-turn leaves it: queued, acked off the box.
    let entry = b.d.owed.get_mut(&sid).expect("owed to the crown's session");
    let frame = entry.frame.take();
    (entry.screen_acked, entry.agy_queued) = (true, true);
    if let Some(frame) = frame {
        b.d.mod_unqueue(sid, &frame);
    }
    b.d.settle_prompt(sid, None, true);
    assert_eq!(b.stands(&mut seat, id).status, OpStatus::Delivered, "the session has the words");
    let handle = b.d.assistant_ask_handle(id).expect("a handle");
    assert_eq!(b.listed(sid), [handle.as_str()], "and the crown may answer it");

    // Turn A ends, and the crown sits idle long past the settle.
    b.d.turns_open.remove(open);
    b.crown_idle(sid);
    b.d.assistant_turn_ended(crown);
    let now = mesimon_core::clock::now_ms();
    b.d.assistant_reminders_settle(now + REMIND_SETTLE_MS + 1);
    b.d.assistant_reminders_settle(now + 100 * REMIND_SETTLE_MS);
    assert!(b.reminders().is_empty(), "B never began: turn A's end and the idle are not its");
    assert!(!b.d.assistant_ask_reminded(&handle));
    assert!(!b.ops_file().contains("\"reminded\":true"), "nothing spent on disk");

    // Another turn's end, B still unread, and a restart: the same.
    b.d.turns_open.insert(open);
    b.d.turns_open.remove(open);
    b.d.assistant_turn_ended(crown);
    b.reboot();
    b.d.assistant_turn_ended(crown);
    b.d.assistant_reminders_settle(mesimon_core::clock::now_ms() + 100 * REMIND_SETTLE_MS);
    assert!(b.reminders().is_empty() && !b.d.assistant_ask_reminded(&handle), "still B's own");

    // agy invokes B: the session reports its words, and that turn ends.
    let road = b.d.board.session(sid).unwrap().road;
    b.d.on_hook(prompt_frame(sid, road, &words));
    assert!(b.reminders().is_empty(), "begun, not ended");
    b.crown_idle(sid);
    b.d.assistant_turn_ended(crown);
    assert_eq!(b.reminders(), [handle.as_str()], "B's own turn ended with no answer");
    assert!(b.d.assistant_ask_reminded(&handle));
}

/// A question still on the card when the turn in flight ends is no turn's
/// yet: its one reminder is not spent. Two the crown took are one sentence.
#[test]
fn a_queued_question_keeps_its_reminder_and_two_taken_are_one_sentence() {
    let mut b = bed();
    let (crown, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let first = b.delivered(&mut seat, sid, uuid::Uuid::new_v4(), "one");
    b.hold_flight(crown, sid);
    let queued = uuid::Uuid::new_v4();
    assert_eq!(b.asked(&mut seat, queued, "two").status, OpStatus::Queued);
    assert_eq!(b.card(), ["two"]);
    b.d.assistant_turn_ended(crown);
    assert_eq!(b.reminders(), [first.as_str()]);
    let waiting = b.d.assistant_ask_handle(queued).unwrap();
    assert!(!b.d.assistant_ask_reminded(&waiting), "the queued one's reminder is unspent");

    // It goes in, its own turn ends, and both are owed in one sentence.
    b.crown_idle(sid);
    b.d.drain_queue();
    let words = b.sent_to(sid);
    assert!(words.contains("two"), "{words}");
    b.heard_by(sid, &words);
    b.crown_idle(sid);
    b.hold_flight(crown, sid);
    b.d.assistant_turn_ended(crown);
    assert_eq!(b.reminders(), [first.clone(), waiting.clone()]);
    assert_eq!(b.d.crown_wakes.len(), 1, "one wake");
    let text = b.d.crown_wake_text();
    assert_eq!(text.matches("has not answered").count(), 1, "{text}");
    assert!(text.contains(&first) && text.contains(&waiting), "{text}");
}

/// What the reminder names is read again as it is sent: a question
/// answered meanwhile, or one whose switch went off, is not said, and a
/// reminder with nothing left to say is dropped.
#[test]
fn a_reminder_is_read_again_before_it_is_sent() {
    let mut b = bed();
    let (crown, sid) = b.crowned();
    let mut claude = b.connect_assistant("Claude", crown_on());
    let mut other = b.connect_assistant("ChatGPT", crown_on());
    let one = b.delivered(&mut claude, sid, uuid::Uuid::new_v4(), "one");
    b.crown_idle(sid);
    let two = b.delivered(&mut other, sid, uuid::Uuid::new_v4(), "two");
    b.crown_idle(sid);
    b.hold_flight(crown, sid);
    b.d.assistant_turn_ended(crown);
    assert_eq!(b.reminders(), [one.clone(), two.clone()]);

    assert!(Bed::answered(&b.crown_answers(sid, &one, "done")));
    let text = b.d.crown_wake_text();
    assert!(!text.contains(&one) && text.contains(&two), "{text}");
    assert!(b.d.drop_answered_reminders());
    assert_eq!(b.reminders(), [two]);

    b.flip(&other, Switch::Crown, false);
    assert!(b.d.drop_answered_reminders());
    assert!(b.d.crown_wakes.is_empty(), "nothing left to say");
}

/// A reminder staged down the crown's mod and not yet handed to its bridge
/// is read again where it leaves the daemon. Words to the crown switched
/// off between the stage and the bridge's poll: the poll is handed
/// nothing, the assistant's name and the handle never reach the crown, and
/// nothing is left owed. Staged beside another assistant's reminder, the
/// wake is rebuilt without the one that went.
#[test]
fn a_staged_reminder_is_taken_back_when_its_switch_goes_off_before_the_poll() {
    let mut b = bed();
    let (crown, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let handle = b.delivered(&mut seat, sid, uuid::Uuid::new_v4(), "is T-4 blocked?");
    b.crown_idle(sid);
    b.d.assistant_turn_ended(crown);
    b.d.drain_crown_wakes(None);
    let staged = b.d.crown_wake_entering.as_ref().expect("the wake is on its way");
    assert!(staged.frame.is_some() && staged.text.contains(&handle), "{}", staged.text);
    assert_eq!(b.d.modroad.unhanded(sid), 1, "a frame no bridge was handed");

    b.flip(&seat, Switch::Crown, false);
    assert!(!b.d.assistant_reminder_stands(&handle));
    let handed = b.polled(sid);
    assert!(handed.is_empty(), "the bridge was handed {handed:?}");
    assert!(b.d.crown_wake_entering.is_none() && b.d.crown_wakes.is_empty(), "nothing owed");
    assert_eq!(b.d.modroad.unhanded(sid), 0, "and no frame waits");
    assert!(!b.d.owed.contains_key(&sid), "no entry would press it in");
    b.d.drain_crown_wakes(None);
    assert!(b.polled(sid).is_empty(), "nothing is said later either");

    // Two assistants' reminders in one wake, and one of them goes.
    let mut b = bed();
    let (crown, sid) = b.crowned();
    let mut claude = b.connect_assistant("Claude", crown_on());
    let mut other = b.connect_assistant("ChatGPT", crown_on());
    let one = b.delivered(&mut claude, sid, uuid::Uuid::new_v4(), "one");
    b.crown_idle(sid);
    let two = b.delivered(&mut other, sid, uuid::Uuid::new_v4(), "two");
    b.crown_idle(sid);
    b.d.assistant_turn_ended(crown);
    b.d.drain_crown_wakes(None);
    assert_eq!(b.d.modroad.unhanded(sid), 1);
    b.flip(&other, Switch::Crown, false);
    assert!(b.polled(sid).is_empty(), "the wake naming both is taken back");
    assert_eq!(b.reminders(), [one.as_str()], "owed again without the one that went");
    b.d.drain_crown_wakes(None);
    let handed = b.polled(sid).join("\n");
    assert!(handed.contains(&one) && handed.contains("Claude's question"), "{handed}");
    assert!(!handed.contains(&two) && !handed.contains("ChatGPT"), "{handed}");
}

/// A bridge that polls again without acking is handed the same frame once
/// more, a reminder's while it stands. Not one whose switch went off in
/// between: the second poll is handed nothing. A frame the bridge printed
/// is the crown's, and from there the answer alone is gated.
#[test]
fn a_reminder_handed_once_and_not_acked_is_not_handed_again_once_revoked() {
    let mut b = bed();
    let (crown, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let handle = b.delivered(&mut seat, sid, uuid::Uuid::new_v4(), "is T-4 blocked?");
    b.crown_idle(sid);
    b.d.assistant_turn_ended(crown);
    b.d.drain_crown_wakes(None);
    let first = b.polled(sid).join("\n");
    assert!(first.contains(&handle), "{first}");
    let again = b.polled(sid).join("\n");
    assert!(again.contains(&handle), "while it stands: {again}");
    b.flip(&seat, Switch::Crown, false);
    let after = b.polled(sid);
    assert!(after.is_empty(), "the next poll was handed {after:?}");
    assert!(b.d.crown_wake_entering.is_none() && b.d.crown_wakes.is_empty());

    // Printed: the bridge's ack is the take, and nothing comes back.
    let mut b = bed();
    let (crown, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let handle = b.delivered(&mut seat, sid, uuid::Uuid::new_v4(), "is T-4 blocked?");
    b.crown_idle(sid);
    b.d.assistant_turn_ended(crown);
    b.d.drain_crown_wakes(None);
    let frame = b.d.crown_wake_entering.as_ref().and_then(|e| e.frame.clone()).expect("a frame");
    assert_eq!(b.polled(sid).len(), 1);
    b.d.mod_taken(sid, &frame);
    b.flip(&seat, Switch::Crown, false);
    assert!(b.d.owed.get(&sid).is_some_and(|o| o.taken), "the entry stands, taken");
    assert!(err_of(b.crown_answers(sid, &handle, "late")).contains("off"), "the answer is gated");
}

/// The crown's ledger says a reminder in words an older build cannot read
/// (`cause: unanswered`, a wake's `asks`). While one is queued or on its
/// way in, the file is stamped with the schema that brought them, so a
/// build rolled back to the one before leaves it byte for byte with its
/// writes barred, and quarantines nothing: the watches, hands and wakes
/// beside the reminder come back whole with the newer build. Without one,
/// the stamp is the older one again.
#[test]
fn a_ledger_holding_a_reminder_is_left_alone_by_an_older_build() {
    use crate::server::crownledger::{Ledger, CROWN_SCHEMA, PERMISSION_SCHEMA};
    let stamp = |b: &mut Bed| {
        b.d.persist_crown();
        let text = std::fs::read_to_string(b.d.paths.crown_file()).unwrap();
        let json: serde_json::Value = serde_json::from_str(&text).unwrap();
        (json["schema_version"].as_u64().unwrap() as u32, text)
    };
    let mut b = bed();
    let (crown, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let watched = b.ticket("Watched", "");
    b.d.crown_watched.insert(watched);
    let (before, _) = stamp(&mut b);
    assert!(before < CROWN_SCHEMA, "no reminder, no newer stamp: {before}");

    let handle = b.delivered(&mut seat, sid, uuid::Uuid::new_v4(), "is T-4 blocked?");
    b.crown_idle(sid);
    b.hold_flight(crown, sid);
    b.d.assistant_turn_ended(crown);
    let (queued, text) = stamp(&mut b);
    assert_eq!(queued, CROWN_SCHEMA, "queued: {text}");
    assert!(text.contains(r#""cause": "unanswered""#) && text.contains(&handle), "{text}");

    // The build before this one reads schema 6 and no further.
    let file = b.d.paths.crown_file();
    let (ledger, notices, barred) =
        crate::store::load_versioned::<Ledger>(&file, PERMISSION_SCHEMA, "the crown's ledger", "");
    assert!(ledger.is_none() && barred, "refused whole, writes barred: {notices:?}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text, "the bytes are untouched");
    let beside: Vec<String> = std::fs::read_dir(file.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .filter(|n| n.starts_with("crown.json") && n != "crown.json")
        .collect();
    assert!(beside.is_empty(), "nothing quarantined: {beside:?}");
    // This build reads it back whole, the watch beside the reminder too.
    let (ledger, _, barred) =
        crate::store::load_versioned::<Ledger>(&file, CROWN_SCHEMA, "the crown's ledger", "");
    assert!(ledger.is_some() && !barred);
    assert!(text.contains(&watched.to_string()), "the watch is in the same file: {text}");

    // On its way down the mod, and then taken by the bridge: still stamped.
    b.d.owed.clear();
    b.d.drain_crown_wakes(None);
    assert!(b.d.crown_wakes.is_empty() && b.d.crown_wake_entering.is_some(), "in delivery");
    let (entering, text) = stamp(&mut b);
    assert_eq!(entering, CROWN_SCHEMA, "in delivery: {text}");

    // Said and answered: nothing of a reminder is left, and neither is the stamp.
    let frame = b.d.crown_wake_entering.as_ref().and_then(|e| e.frame.clone()).expect("a frame");
    assert_eq!(b.polled(sid).len(), 1);
    b.d.mod_taken(sid, &frame);
    b.d.on_mod_submit(
        sid,
        &crate::server::HookFrame {
            session: sid.to_string(),
            event: "ModSubmit".into(),
            reason: Some(frame.clone()),
            pane: Some("1:%7".into()),
            road: Road::Mod,
            payload: serde_json::json!({ "outcome": "entered" }),
        },
    );
    let (after, text) = stamp(&mut b);
    assert!(after < CROWN_SCHEMA, "the reminder went, and so did the stamp: {text}");
}

/// The crown taken off its ticket, or given to another, while its wake
/// waits as a frame for the bridge: the frame goes with the crown. The
/// former crown is an ordinary agent, and its bridge's next poll is handed
/// nothing of the crown's news, the assistant's name and the question's
/// handle among it. Before the first poll, and before the retry of a frame
/// handed once and not acked. No receipt is kept for a prompt that will
/// never come.
#[test]
fn a_staged_reminder_leaves_the_outbox_when_the_crown_is_removed_or_moved() {
    type Ending = (&'static str, fn(&mut Bed));
    let endings: [Ending; 2] = [
        ("the crown was removed", |b| {
            let r = b.d.uncrown();
            assert!(!matches!(r, Response::Err { .. }), "{r:?}");
            assert_eq!(b.d.board.crown, None);
        }),
        ("the crown went to another ticket", |b| {
            let next = b.ticket("Next crown", "");
            let r = b.d.crown_ticket(next);
            assert!(!matches!(r, Response::Err { .. }), "{r:?}");
            assert_eq!(b.d.board.crown, Some(next));
        }),
    ];
    for (what, end) in endings {
        for handed_once in [false, true] {
            let what = format!("{what}, handed once: {handed_once}");
            let mut b = bed();
            let (crown, sid) = b.crowned();
            let mut seat = b.connect_assistant("Claude", crown_on());
            let handle = b.delivered(&mut seat, sid, uuid::Uuid::new_v4(), "is T-4 blocked?");
            b.crown_idle(sid);
            b.d.assistant_turn_ended(crown);
            b.d.drain_crown_wakes(None);
            let staged = b.d.crown_wake_entering.as_ref().expect("the wake is on its way");
            let frame = staged.frame.clone().expect("down the mod as a frame");
            assert!(staged.text.contains(&handle), "{what}");
            if handed_once {
                let first = b.polled(sid).join("\n");
                assert!(first.contains(&handle) && first.contains("Claude"), "{what}: {first}");
            } else {
                assert_eq!(b.d.modroad.unhanded(sid), 1, "{what}");
            }

            end(&mut b);
            let after = b.polled(sid);
            assert!(after.is_empty(), "{what}: the former crown's poll was handed {after:?}");
            assert!(b.d.crown_wake_entering.is_none() && b.d.crown_wakes.is_empty(), "{what}");
            assert!(!b.d.owed.contains_key(&sid), "{what}: nothing would press it in");
            let rec = b.d.board.session(sid).unwrap();
            let kept = rec.board_prompts.iter().any(|p| p.frame.as_deref() == Some(&*frame));
            assert!(!kept, "{what}: no receipt waits for that frame");
            b.d.drain_crown_wakes(None);
            assert!(b.polled(sid).is_empty(), "{what}: and nothing is said later");
        }
    }
}

/// A reminder alone never brings up a crown that is asleep: it waits.
#[test]
fn a_reminder_alone_never_wakes_a_sleeping_crown() {
    let mut b = bed();
    let (crown, sid) = b.crowned();
    let mut seat = b.connect_assistant("Claude", crown_on());
    let handle = b.delivered(&mut seat, sid, uuid::Uuid::new_v4(), "one");
    b.crown_idle(sid);
    b.hold_flight(crown, sid);
    b.d.assistant_turn_ended(crown);
    b.d.owed.clear();
    b.d.board.sessions.iter_mut().find(|s| s.id == sid).unwrap().set_state(SessionState::Sleeping);
    b.d.drain_crown_wakes(None);
    assert_eq!(b.reminders(), [handle], "still owed");
    assert!(b.d.pending_resumes.is_empty(), "and the crown sleeps on");
    assert!(b.sent_to(sid).is_empty());
}
