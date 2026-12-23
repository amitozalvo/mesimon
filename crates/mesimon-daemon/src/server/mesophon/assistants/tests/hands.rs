//! T-2066: a connected assistant reads the crown's raised hands and passes
//! on the person's answer, on the bed `tests` builds. The crown's agent
//! takes words down the mod: an answer's probe is read off the daemon's own
//! channel, its frame off the bridge, and the session's report is fed by
//! hand.
use super::*;
use crate::server::person_hands::delivery::Probe;
use crate::server::queued_person_push_tests::{prompt_frame, worker_ticket};
use mesimon_core::assistant::{CrownHand, HandReply, OpStatus, Operation};
use mesimon_core::crownact::Cause;
use mesimon_core::person_hand::{AnswerInput, HandEdit, HandStatus, OpenHand, PairedHandOrigin};
use serde_json::json;

const OPS: &str = "assistant-ops.json";
const PANE: &str = "1:%7";

fn hands_on() -> Switches {
    Switches { hands: true, ..Switches::default() }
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

fn refused_as(reply: &wire::Reply, reason: Refusal) -> bool {
    matches!(reply, wire::Reply::Refused { reason: r, .. } if *r == reason)
}

fn exited() -> SessionState {
    SessionState::Exited { reason: mesimon_core::board::ExitReason::UserQuit }
}

fn picture() -> String {
    format!("[shot.png]({})", mesimon_core::attachment::target(ulid::Ulid::new()))
}

fn decision() -> serde_json::Value {
    json!({"ask": {"kind": "decision", "why": "The gate is green.", "options": ["Ship", "Hold"]}})
}

impl Bed {
    /// A crown whose agent sits idle in a pane that takes words down the
    /// mod, in a conversation the board knows: the ticket and the session.
    fn throne(&mut self) -> (ulid::Ulid, uuid::Uuid) {
        // The ledger is read at start, as a daemon's is, and the bed's
        // Remote Control has its identity, as after a first tick.
        self.d.assistant_ops_start();
        self.d.assistant_identity_read();
        let crown = self.ticket("Coordinate", "");
        let sid = uuid::Uuid::new_v4();
        let state = SessionState::Idle { stop_reason: StopReason::EndTurn };
        let mut rec = self.d.board.sessions[0].clone();
        rec.id = sid;
        rec.ticket = crown;
        rec.state = state.clone();
        rec.pane_key = Some(PANE.into());
        rec.road = Road::Mod;
        rec.claude_session_id = Some(uuid::Uuid::new_v4());
        rec.confidence = Confidence::High;
        self.d.board.sessions.push(rec);
        self.d.board.crown = Some(crown);
        self.d.modroad.seat_bridge(sid, &["submit"]);
        self.d.machines.insert(sid, Machine::new(state, 1_000));
        (crown, sid)
    }
    /// The crown's agent raises a typed hand: its id.
    fn raise(
        &mut self,
        crown: ulid::Ulid,
        sid: uuid::Uuid,
        reason: &str,
        mut edit: serde_json::Value,
    ) -> String {
        edit["operation"] = json!(uuid::Uuid::new_v4());
        let edit: HandEdit = serde_json::from_value(edit).unwrap();
        match self.d.typed_hand(sid, crown, None, reason.into(), edit) {
            Response::HandReceipt { receipt } => receipt.id,
            other => panic!("raise {reason}: {other:?}"),
        }
    }
    fn hands_read(&mut self, seat: &mut Seat) -> Vec<CrownHand> {
        match self.ask(seat, wire::Request::CrownHands {}) {
            wire::Reply::CrownHands { hands, .. } => hands,
            other => panic!("the crown's hands: {other:?}"),
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn give(
        &mut self,
        seat: &mut Seat,
        id: uuid::Uuid,
        hand: &str,
        revision: u64,
        reply: HandReply,
        text: &str,
        note: Option<&str>,
    ) -> wire::Reply {
        self.ask(
            seat,
            wire::Request::AnswerHand {
                operation: id,
                hand: hand.into(),
                revision,
                reply,
                text: text.into(),
                note: note.map(str::to_owned),
            },
        )
    }
    /// An answer to `hand` at revision 1 under a fresh id: the id and how
    /// it was taken.
    fn answer(&mut self, seat: &mut Seat, hand: &str, text: &str) -> (uuid::Uuid, Operation) {
        let id = uuid::Uuid::new_v4();
        (id, op_of(self.give(seat, id, hand, 1, HandReply::Answer, text, None)))
    }
    fn standing(&mut self, seat: &mut Seat, id: uuid::Uuid) -> Operation {
        op_of(self.ask(seat, wire::Request::Status { operation: id }))
    }
    /// The probe a ready answer started comes back, and the writer acts on
    /// it: `true` when one did.
    fn takeoff(&mut self) -> bool {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while let Ok(msg) =
            self._rx.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
        {
            if let Msg::AnswerProbed(batch, key, probe) = msg {
                assert!(matches!(probe, Probe::Native), "the crown takes words down the mod");
                self.d.finish_answer_probe(batch, key, probe);
                return true;
            }
        }
        false
    }
    /// The frames the crown's bridge has not been handed.
    fn unhanded(&mut self, sid: uuid::Uuid) -> Vec<String> {
        self.d.mod_unhanded(sid)
    }
    /// The crown's bridge polls: how many frames it was handed.
    fn poll(&mut self, sid: uuid::Uuid) -> usize {
        match self.d.mod_next(sid, None, Some(PANE.into()), vec!["submit".into()]) {
            Response::ModFrames { frames } => frames.len(),
            _ => 0,
        }
    }
    /// The crown's session reports `words` as its prompt.
    fn heard(&mut self, sid: uuid::Uuid, words: &str) {
        let road = self.d.board.session(sid).unwrap().road;
        let mut frame = prompt_frame(sid, road, words);
        frame.pane = Some(PANE.into());
        self.d.on_hook(frame);
    }
    fn open_hand(&self, crown: ulid::Ulid, id: &str) -> OpenHand {
        self.d
            .board
            .ticket(crown)
            .unwrap()
            .open_hands
            .iter()
            .find(|h| h.id == id)
            .cloned()
            .unwrap_or_else(|| panic!("hand {id} is not open"))
    }
    /// What the session reads of its own ticket, as JSON: `compact` is the
    /// crown's short view.
    fn view(&mut self, sid: uuid::Uuid, compact: bool) -> serde_json::Value {
        let cmd = Command::AgentGetTicket { full: !compact };
        match self.d.handle_agent_for_reader(sid, cmd, 6) {
            Response::AgentTicket { ticket } => serde_json::to_value(ticket).unwrap(),
            other => panic!("its own read: {other:?}"),
        }
    }
    /// Words of the board's own are going into the crown, so an answer
    /// waits for its session.
    fn busy(&mut self, crown: ulid::Ulid, sid: uuid::Uuid) {
        self.d.owed.insert(sid, Owed::pasted(SeatKey::primary(crown), Ack::CROWN_WAKE, 1));
    }
    fn free(&mut self, sid: uuid::Uuid) {
        self.d.owed.remove(&sid);
    }
    fn turn(&mut self, seat: &Seat, switch: Switch, on: bool) {
        self.local(LocalAction::AssistantSwitch { grant: seat.grant.to_hex(), switch, on })
            .unwrap();
    }
    fn hand_ledger(&self) -> String {
        std::fs::read_to_string(self.d.paths.state_dir.join(OPS)).unwrap_or_default()
    }
    fn ticket_file(&self, crown: ulid::Ulid) -> String {
        let key = self.key(crown);
        std::fs::read_to_string(crate::store::ticket_path(&self.d.paths, &key)).unwrap_or_default()
    }
    /// The ticket's file as saved: its schema stamp, and whether any
    /// response in it names an assistant.
    fn ticket_saved(&self, crown: ulid::Ulid) -> (i64, bool) {
        fn names(v: &toml::Value) -> bool {
            match v {
                toml::Value::Table(t) => t.iter().any(|(k, v)| k == "assistant" || names(v)),
                toml::Value::Array(a) => a.iter().any(names),
                _ => false,
            }
        }
        let file: toml::Value = toml::from_str(&self.ticket_file(crown)).unwrap();
        (file["schema_version"].as_integer().unwrap(), names(&file))
    }
    /// An answer taken and laid on the hand, its frame waiting for the
    /// bridge: the answer's id, the hand's and the words.
    fn flying(
        &mut self,
        seat: &mut Seat,
        crown: ulid::Ulid,
        sid: uuid::Uuid,
    ) -> (uuid::Uuid, String, String) {
        let hand = self.raise(crown, sid, "Ship today?", decision());
        let (id, taken) = self.answer(seat, &hand, "Ship");
        assert_eq!(taken.status, OpStatus::Queued, "{taken:?}");
        assert!(self.takeoff(), "the idle crown is probed at once");
        let h = self.open_hand(crown, &hand);
        assert_eq!(h.status, HandStatus::Sending);
        assert_eq!(self.unhanded(sid).len(), 1, "one frame waits for the bridge");
        let words = self.d.batch(crown, h.responses[0].operation).unwrap().words;
        (id, hand, words)
    }
    /// An answer handed to the bridge whose report never came, everything
    /// it was taken under still standing: the answer's id, the hand's, the
    /// response's own operation and the words.
    fn unknown(
        &mut self,
        seat: &mut Seat,
        crown: ulid::Ulid,
        sid: uuid::Uuid,
    ) -> (uuid::Uuid, String, uuid::Uuid, String) {
        let (id, hand, words) = self.flying(seat, crown, sid);
        assert_eq!(self.poll(sid), 1);
        let inner = self.open_hand(crown, &hand).responses[0].operation;
        self.lapse(inner);
        assert_eq!(self.open_hand(crown, &hand).status, HandStatus::DeliveryUnknown);
        (id, hand, inner, words)
    }
    /// The window for a report of operation `op`'s words runs out.
    fn lapse(&mut self, op: uuid::Uuid) {
        self.d
            .answer_attempts
            .insert(op, std::time::Instant::now() - std::time::Duration::from_secs(31));
        self.d.drain_hand_answers();
    }
    /// A paired phone's request, through the host's own admission.
    fn phone(&mut self, phone: &mut Seat, request: serde_json::Value) -> serde_json::Value {
        let id = phone.next;
        phone.next += 1;
        let body = json!({"id": id, "incarnation": phone.incarnation, "request": request});
        self.send(phone, id, body).expect("the phone is answered")
    }
    /// The person's own answer at the board.
    fn mine(&mut self, crown: ulid::Ulid, hand: &str, revision: u64, text: &str) -> Response {
        self.mine_as(uuid::Uuid::new_v4(), crown, hand, revision, text)
    }
    /// The same, under the operation the board's sheet for that hand holds:
    /// one id for every Enter on it.
    fn mine_as(
        &mut self,
        operation: uuid::Uuid,
        crown: ulid::Ulid,
        hand: &str,
        revision: u64,
        text: &str,
    ) -> Response {
        let mine = AnswerInput {
            id: hand.into(),
            revision,
            kind: "answer".into(),
            text: text.into(),
            note: None,
        };
        self.d.send_hand_answers(crown, operation, vec![mine])
    }
    /// The daemon stops: its files are as a running one keeps them, and
    /// nothing of Remote Control's is left in memory, its identity least of
    /// all.
    fn hand_stop(&mut self) {
        if let Some(stored) = self.d.control.stored.clone() {
            self.d.control_save(&stored).unwrap();
        }
        self.d.owed.clear();
        self.d.answer_attempts.clear();
        self.d.awaiting_hand_input.clear();
        self.d.hand_prompts.clear();
        let tx = self.d.control.tx.clone();
        self.d.control = Control::new(tx);
    }
    /// A daemon starts, in `run`'s order: the answers are recovered, then
    /// Remote Control reads its files. No tick has run.
    fn hand_start(&mut self) {
        self.d.recover_answers();
        self.d.control_start();
    }
    fn hand_restart(&mut self) {
        self.hand_stop();
        self.hand_start();
    }
    /// The new daemon's first tick, where Remote Control reads its
    /// identity. A test opens no connection to a relay.
    fn first_tick(&mut self) {
        self.d.control.retry = std::time::Instant::now() + std::time::Duration::from_secs(3600);
        self.d.control_tick();
    }
    fn closed_hand(&self, crown: ulid::Ulid, id: &str) -> mesimon_core::person_hand::ClosedHand {
        let t = self.d.board.ticket(crown).unwrap();
        assert!(t.open_hands.iter().all(|h| h.id != id), "hand {id} is still open");
        t.closed_hands
            .iter()
            .find(|c| c.hand.id == id)
            .cloned()
            .unwrap_or_else(|| panic!("hand {id} is not closed"))
    }
}

type Ending = (&'static str, fn(&mut Bed, &Seat, ulid::Ulid, uuid::Uuid), &'static str);

/// The five ways what an answer was taken under ends.
fn endings() -> [Ending; 5] {
    [
        ("the switch went off", |b, seat, _, _| b.turn(seat, Switch::Hands, false), "turned off"),
        (
            "the assistant was disconnected",
            |b, seat, _, _| {
                b.local(LocalAction::AssistantRevoke { grant: seat.grant.to_hex() }).unwrap();
            },
            "disconnected",
        ),
        ("Remote Control went off", |b, _, _, _| b.d.assistants_disabled(), "disconnected"),
        (
            "the crown moved",
            |b, _, _, _| {
                let next = b.ticket("Next crown", "");
                b.d.crown_leaves();
                b.d.board.crown = Some(next);
            },
            "crown moved",
        ),
        (
            "another session took the seat",
            |b, _, crown, sid| {
                let rec = b.d.board.sessions.iter_mut().find(|s| s.id == sid).unwrap();
                rec.set_state(exited());
                let mut next = rec.clone();
                next.id = uuid::Uuid::new_v4();
                next.ticket = crown;
                next.set_state(SessionState::Idle { stop_reason: StopReason::EndTurn });
                b.d.board.sessions.push(next);
                b.d.board.sessions.retain(|s| s.id != sid);
            },
            "another session",
        ),
    ]
}

/// Off until the person turns it on, and its own switch: with every other
/// switch on an assistant reads no hand and answers none, and nothing is
/// recorded. On, the crown's own open hands are listed with what they ask
/// and the replies they take.
#[test]
fn the_crowns_hands_are_read_and_answered_only_behind_their_own_switch() {
    let mut b = bed();
    let (crown, sid) = b.throne();
    let hand = b.raise(crown, sid, "Ship today?", decision());
    let off = Switches { hands: false, ..all_on() };
    let mut seat = b.connect_assistant("Claude", off);
    let id = uuid::Uuid::new_v4();
    let read = b.ask(&mut seat, wire::Request::CrownHands {});
    assert!(refused_as(&read, Refusal::SwitchOff), "{read:?}");
    let one = b.ask(&mut seat, wire::Request::CrownHand { hand: hand.clone(), revision: 1 });
    assert!(refused_as(&one, Refusal::SwitchOff), "{one:?}");
    let answered = b.give(&mut seat, id, &hand, 1, HandReply::Answer, "Ship", None);
    assert!(refused_as(&answered, Refusal::SwitchOff), "{answered:?}");
    assert!(!b.hand_ledger().contains(&id.to_string()), "no record of a refused answer");
    assert!(b.open_hand(crown, &hand).responses.is_empty());
    assert!(matches!(
        b.d.assistant_principal(seat.grant, seat.keys.id()).unwrap(),
        Principal::Assistant { hands: false, crown: true, .. }
    ));

    b.turn(&seat, Switch::Hands, true);
    let hands = b.hands_read(&mut seat);
    assert_eq!(hands.len(), 1, "{hands:?}");
    let h = &hands[0];
    assert_eq!((h.id.as_str(), h.revision, h.kind.as_str()), (hand.as_str(), 1, "decision"));
    assert_eq!((h.reason.as_str(), h.why.as_str()), ("Ship today?", "The gate is green."));
    assert_eq!(h.options, ["Ship", "Hold"]);
    assert_eq!((h.replies.as_slice(), h.status.as_str()), (&[HandReply::Answer][..], "open"));
    assert!(h.why_not.is_empty() && !h.pictures_removed);
    b.d.feed.flush().unwrap();
    let feed = std::fs::read_to_string(b.d.paths.activity_log()).unwrap();
    assert!(feed.contains("assistant_hands_read"), "the feed says a hand's text left");
    assert!(!feed.contains("Ship today?"), "and keeps none of it");
}

/// Every kind of the crown's own hand reads as what it is, and takes only
/// the replies an assistant gives: an answer to a decision or a question, a
/// step done, a notice acknowledged, nothing for words alone.
#[test]
fn each_kind_of_hand_lists_its_own_replies_and_its_detail_is_read_one_hand_at_a_time() {
    let mut b = bed();
    let (crown, sid) = b.throne();
    let mut seat = b.connect_assistant("Claude", hands_on());
    let question =
        b.raise(crown, sid, "Which region?", json!({"ask": {"kind": "question", "why": "Cost."}}));
    let step = b.raise(
        crown,
        sid,
        "Log in to the registry",
        json!({
            "ask": {"kind": "step", "why": "The push needs it."},
            "detail": "Two factor is on.\nUse the hardware key.",
            "command": "npm login"
        }),
    );
    let notice =
        b.raise(crown, sid, "Release is out", json!({"ask": {"kind": "notice", "why": "FYI."}}));
    let Response::AgentHandReceipt { id: plain, .. } =
        b.d.raise_person_hand(&Principal::Agent { session: sid }, sid, crown, "Look", 5)
    else {
        panic!("a plain hand")
    };
    let hands = b.hands_read(&mut seat);
    let by_id = |id: &str| hands.iter().find(|h| h.id == id).unwrap_or_else(|| panic!("{id}"));
    assert_eq!(by_id(&question).replies, [HandReply::Answer]);
    assert_eq!(by_id(&step).replies, [HandReply::Done]);
    assert!(by_id(&step).has_command && by_id(&step).detail_bytes > 0);
    assert_eq!(by_id(&notice).replies, [HandReply::Acknowledge]);
    let words = by_id(&plain);
    assert_eq!(words.kind, "plain");
    assert!(words.replies.is_empty() && words.why_not.contains("answered at the board"));
    // No field of the list holds a detail or a command.
    let listed = serde_json::to_string(&hands).unwrap();
    assert!(!listed.contains("hardware key") && !listed.contains("npm login"), "{listed}");

    let wire::Reply::CrownHand { detail, command, revision, pictures_removed, .. } =
        b.ask(&mut seat, wire::Request::CrownHand { hand: step.clone(), revision: 1 })
    else {
        panic!("the step's detail")
    };
    assert_eq!(detail, "Two factor is on.\nUse the hardware key.");
    assert_eq!((command.as_str(), revision, pictures_removed), ("npm login", 1, false));
    let stale = b.ask(&mut seat, wire::Request::CrownHand { hand: step, revision: 9 });
    assert!(refused_as(&stale, Refusal::Conflict), "{stale:?}");
}

/// Only the hands the crown's own session raised. Another ticket's agent's
/// hand, and one on the crown's ticket raised by another session, are not
/// listed, read or answered, and each is refused in an unknown id's words.
#[test]
fn no_other_agents_hand_is_listed_read_or_answered() {
    let mut b = bed();
    let (crown, sid) = b.throne();
    let mut seat = b.connect_assistant("Claude", hands_on());
    let own = b.raise(crown, sid, "Ship today?", decision());
    // A worker's hand on its own ticket.
    let worker = b.d.board.sessions[0].clone();
    b.d.board.tickets.push(worker_ticket(worker.ticket, "REVIEW", "a"));
    let mut edit = decision();
    edit["operation"] = json!(uuid::Uuid::new_v4());
    let theirs = match b.d.typed_hand(
        worker.id,
        worker.ticket,
        None,
        "Worker asks".into(),
        serde_json::from_value(edit).unwrap(),
    ) {
        Response::HandReceipt { receipt } => receipt,
        other => panic!("{other:?}"),
    };
    // A hand on the crown's ticket that another session raised.
    let mut hands = b.d.board.ticket(crown).unwrap().person_hands();
    let mut foreign = hands.open_hands[0].clone();
    foreign.id = "helpers-hand".into();
    foreign.by = mesimon_core::person_hand::author(uuid::Uuid::new_v4());
    hands.open_hands.push(foreign);
    b.d.save_person_hands(crown, hands).unwrap();

    let listed = b.hands_read(&mut seat);
    assert_eq!(listed.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(), [own.as_str()]);
    let unknown = |b: &mut Bed, seat: &mut Seat, hand: &str| {
        let read = b.ask(seat, wire::Request::CrownHand { hand: hand.into(), revision: 1 });
        let wire::Reply::Refused { reason: Refusal::NotFound, message } = read else {
            panic!("{hand}: {read:?}")
        };
        let answered =
            op_of(b.give(seat, uuid::Uuid::new_v4(), hand, 1, HandReply::Answer, "Ship", None));
        assert!(turned_away(&answered, Refusal::NotFound), "{hand}: {answered:?}");
        assert_eq!(answered.message, message, "{hand}");
        message
    };
    let nobody = unknown(&mut b, &mut seat, "no-such-hand");
    assert_eq!(unknown(&mut b, &mut seat, &theirs.id), nobody, "a worker's reads as nobody's");
    assert_eq!(unknown(&mut b, &mut seat, "helpers-hand"), nobody, "and a helper's");
    for t in &b.d.board.tickets {
        for h in t.open_hands.iter().filter(|h| h.id != own) {
            assert!(h.responses.is_empty() && h.status == HandStatus::Open, "{}", h.id);
        }
    }
}

/// The answer goes in as the person's, naming the assistant: laid on the
/// hand only as the crown's session takes it, delivered on that session's
/// own report, and the crown's turn is the assistant's passing on.
#[test]
fn an_answer_reaches_the_idle_crown_named_and_closes_the_hand() {
    let mut b = bed();
    let (crown, sid) = b.throne();
    let mut seat = b.connect_assistant("Claude", hands_on());
    let hand = b.raise(crown, sid, "Ship today?", decision());
    let id = uuid::Uuid::new_v4();
    let taken =
        op_of(b.give(&mut seat, id, &hand, 1, HandReply::Answer, "Ship", Some("after the gate")));
    assert_eq!(taken.status, OpStatus::Queued, "{taken:?}");
    // Not on the hand yet: the probe is out.
    let waiting = b.open_hand(crown, &hand);
    assert_eq!((waiting.status.clone(), waiting.revision), (HandStatus::Open, 1));
    assert!(waiting.responses.is_empty());
    assert!(!b.ticket_file(crown).contains("after the gate"));

    assert!(b.takeoff());
    let h = b.open_hand(crown, &hand);
    assert_eq!((h.status.clone(), h.revision), (HandStatus::Sending, 2));
    let by = h.responses[0].assistant.clone().expect("the assistant is the origin");
    assert_eq!((by.name.as_str(), by.operation), ("Claude", id));
    let words = b.d.batch(crown, h.responses[0].operation).unwrap().words;
    assert_eq!(
        words,
        format!(
            "decision hand {hand}\n> Ship today?\n\nClaude, an assistant the person connected \
             to this board, passes on the person's choice:\nShip\nNote: after the gate"
        )
    );
    assert_eq!(b.standing(&mut seat, id).status, OpStatus::Queued);
    assert_eq!(b.poll(sid), 1, "the bridge is handed the frame");
    b.heard(sid, &words);
    let t = b.d.board.ticket(crown).unwrap();
    assert!(t.open_hands.is_empty(), "the answered ask is closed");
    assert_eq!(t.closed_hands[0].hand.status, HandStatus::Delivered);
    let said = b.standing(&mut seat, id);
    assert_eq!(said.status, OpStatus::Delivered, "{said:?}");
    assert_eq!(
        b.d.crown_cause,
        Some(Cause::Assistant { assistant: "Claude".into(), hand: true }),
        "the crown's turn is not read as the person's own typing"
    );
    // The ledger keeps no word of a delivered answer.
    assert!(!b.hand_ledger().contains("after the gate"), "{}", b.hand_ledger());
    // The same id again is the same answer, never a second one.
    let again =
        op_of(b.give(&mut seat, id, &hand, 1, HandReply::Answer, "Ship", Some("after the gate")));
    assert_eq!(again.status, OpStatus::Delivered);
    let other = op_of(b.give(&mut seat, id, &hand, 1, HandReply::Answer, "Hold", None));
    assert!(turned_away(&other, Refusal::Conflict), "{other:?}");
}

/// While an assistant's answer waits for the crown's session the hand is
/// the person's as before: their own answer from the board, at the revision
/// their open editor holds, is taken and ends the assistant's. A phone's is
/// taken the same way. A second assistant answer to the hand is refused.
#[test]
fn the_persons_own_answer_comes_first_while_an_assistants_waits() {
    for phone in [false, true] {
        let mut b = bed();
        let (crown, sid) = b.throne();
        let mut seat = b.connect_assistant("Claude", hands_on());
        let hand = b.raise(crown, sid, "Ship today?", decision());
        b.busy(crown, sid);
        let (id, taken) = b.answer(&mut seat, &hand, "Ship");
        assert_eq!(taken.status, OpStatus::Queued, "{taken:?}");
        assert!(taken.message.contains("still open to the person"), "{taken:?}");
        assert!(!b.takeoff(), "a busy crown is not probed");
        let h = b.open_hand(crown, &hand);
        assert_eq!((h.status.clone(), h.revision), (HandStatus::Open, 1), "phone {phone}");
        assert!(h.responses.is_empty(), "never queued on the hand");
        assert!(!b.ticket_file(crown).contains("assistant"), "nor in the ticket's file");
        let listed = b.hands_read(&mut seat);
        assert_eq!(listed[0].status, "answer_on_its_way");
        assert!(listed[0].replies.is_empty());
        let (_, second) = b.answer(&mut seat, &hand, "Hold");
        assert!(turned_away(&second, Refusal::Conflict), "{second:?}");

        let mine = AnswerInput {
            id: hand.clone(),
            revision: 1,
            kind: "answer".into(),
            text: "Hold".into(),
            note: None,
        };
        let origin =
            PairedHandOrigin { host: "aa".into(), grant: "bb".into(), device: "cc".into() };
        let sent = b.d.queue_hand_answers(
            crown,
            uuid::Uuid::new_v4(),
            vec![mine],
            phone.then_some(origin),
            true,
        );
        assert!(matches!(sent, Response::HandReceipt { .. }), "phone {phone}: {sent:?}");
        let h = b.open_hand(crown, &hand);
        assert_eq!(h.responses.len(), 1);
        assert_eq!(h.responses[0].text, "Hold");
        assert!(h.responses[0].assistant.is_none());
        let said = b.standing(&mut seat, id);
        assert_eq!(said.status, OpStatus::Expired, "{said:?}");
        assert!(said.message.contains("the person answered"), "{said:?}");
        // Nothing of the assistant's goes in once the crown is free.
        b.free(sid);
        b.d.drain_hand_answers();
        let h = b.open_hand(crown, &hand);
        assert!(h.responses.iter().all(|r| r.assistant.is_none()), "phone {phone}");
    }
}

/// What an agent reads of its own hand never holds an assistant's answer
/// that has not reached it: not while it waits, goes in or is of unknown
/// delivery, in the full view or the crown's short one. Delivered, it is
/// there with the assistant's name and nothing of the grant.
#[test]
fn get_ticket_shows_an_assistants_answer_only_once_the_crown_has_it() {
    let mut b = bed();
    let (crown, sid) = b.throne();
    let mut seat = b.connect_assistant("Claude", hands_on());
    let hand = b.raise(crown, sid, "Ship today?", decision());
    let hidden = |b: &mut Bed, stage: &str| {
        for compact in [false, true] {
            let view = b.view(sid, compact).to_string();
            assert!(!view.contains("Hold fire"), "{stage}, compact {compact}: {view}");
            assert!(!view.contains("via_assistant"), "{stage}, compact {compact}");
        }
    };
    b.busy(crown, sid);
    let id = uuid::Uuid::new_v4();
    let taken =
        op_of(b.give(&mut seat, id, &hand, 1, HandReply::Answer, "Hold", Some("Hold fire")));
    assert_eq!(taken.status, OpStatus::Queued, "{taken:?}");
    hidden(&mut b, "waiting");

    b.free(sid);
    b.d.drain_hand_answers();
    assert!(b.takeoff());
    assert_eq!(b.open_hand(crown, &hand).status, HandStatus::Sending);
    hidden(&mut b, "sending");
    assert_eq!(b.view(sid, false)["open_hands"][0]["status"], "sending", "the status shows");

    // Handed to the bridge, then no report inside the window.
    assert_eq!(b.poll(sid), 1);
    let h = b.open_hand(crown, &hand);
    let inner = h.responses[0].operation;
    let words = b.d.batch(crown, inner).unwrap().words;
    b.d.answer_attempts
        .insert(inner, std::time::Instant::now() - std::time::Duration::from_secs(31));
    b.d.drain_hand_answers();
    assert_eq!(b.open_hand(crown, &hand).status, HandStatus::DeliveryUnknown);
    assert_eq!(b.standing(&mut seat, id).status, OpStatus::Unknown);
    hidden(&mut b, "delivery unknown");

    // The session's late report of those very words delivers it.
    b.heard(sid, &words);
    assert_eq!(b.standing(&mut seat, id).status, OpStatus::Delivered);
    for compact in [false, true] {
        let view = b.view(sid, compact);
        let answer = &view["resolved_asks"][0]["responses"][0];
        assert_eq!(answer["via_assistant"], "Claude", "compact {compact}: {view}");
        assert_eq!((&answer["text"], &answer["note"]), (&json!("Hold"), &json!("Hold fire")));
        let said = answer.to_string();
        for private in ["grant", "device", "operation", "\"assistant\"", "recipient", "paired"] {
            assert!(!said.contains(private), "compact {compact}: {private} in {said}");
        }
    }
    // Read as a worker once the crown is off: still named, still whole.
    b.d.board.crown = None;
    let view = b.view(sid, false);
    assert_eq!(view["resolved_asks"][0]["responses"][0]["via_assistant"], "Claude", "{view}");
}

/// An answer whose binding ends before the crown's bridge was handed its
/// frame is taken back whole, on each of the five endings: the frame is
/// gone, the response is off the hand, the hand is open at a new revision
/// for the person, and no agent read a word of it.
#[test]
fn an_answer_is_taken_back_whole_before_the_bridge_has_its_frame() {
    for (what, end, why) in endings() {
        let mut b = bed();
        let (crown, sid) = b.throne();
        let mut seat = b.connect_assistant("Claude", hands_on());
        let (id, hand, _) = b.flying(&mut seat, crown, sid);
        end(&mut b, &seat, crown, sid);
        b.d.drain_hand_answers();
        assert!(b.unhanded(sid).is_empty(), "{what}: the frame was taken back");
        assert_eq!(b.poll(sid), 0, "{what}: the bridge is handed nothing");
        let h = b.open_hand(crown, &hand);
        assert_eq!(h.status, HandStatus::Open, "{what}");
        assert_eq!(h.revision, 3, "{what}: a new revision");
        assert!(h.responses.is_empty(), "{what}: the response is off the hand");
        assert_eq!(h.operations.last().unwrap().receipt.status, "not_sent", "{what}");
        let ended = b.d.assistant_hand_ended(id).unwrap_or_default();
        assert!(ended.contains(why), "{what}: {ended:?}");
        assert!(!b.ticket_file(crown).contains("Claude"), "{what}: the file names no assistant");
        // The person answers the hand as any open one, while its asker sits.
        if b.d.board.session(sid).is_none() {
            continue;
        }
        let mine = AnswerInput {
            id: hand.clone(),
            revision: 3,
            kind: "answer".into(),
            text: "Hold".into(),
            note: None,
        };
        let sent = b.d.send_hand_answers(crown, uuid::Uuid::new_v4(), vec![mine]);
        assert!(matches!(sent, Response::HandReceipt { .. }), "{what}: {sent:?}");
    }
}

/// Once the bridge was handed the frame the crown may hold the words. Where
/// what the answer was taken under has ended, every word of it comes off
/// the hand at once and the hand is the person's again, open at a new
/// revision: the answer's own record reads unknown and the crown is shown
/// nothing of it. The crown's late report of those words, before the person
/// answered, is the hand's to learn too: it is answered, through the
/// assistant, and takes no other decision.
#[test]
fn an_answer_the_bridge_was_handed_ends_unknown_and_a_late_report_answers_the_hand() {
    for (what, end, _) in endings() {
        let mut b = bed();
        let (crown, sid) = b.throne();
        let mut seat = b.connect_assistant("Claude", hands_on());
        let (id, hand, words) = b.flying(&mut seat, crown, sid);
        assert_eq!(b.poll(sid), 1, "{what}");
        end(&mut b, &seat, crown, sid);
        b.d.drain_hand_answers();
        let h = b.open_hand(crown, &hand);
        assert_eq!((h.status.clone(), h.revision), (HandStatus::Open, 3), "{what}");
        assert!(h.responses.is_empty(), "{what}: no unconfirmed word stays on the hand");
        assert_eq!(b.d.assistant_hand_stand(id).as_deref(), Some("unknown"), "{what}");
        assert_eq!(b.ticket_saved(crown).1, false, "{what}: nor in its file");
        // An ending that left the session in its seat: it reads nothing of
        // the answer until its own report of the words is heard.
        if b.d.board.session(sid).is_none() || b.d.board.crown != Some(crown) {
            continue;
        }
        let view = b.view(sid, false).to_string();
        assert!(!view.contains("via_assistant"), "{what}: {view}");
        b.heard(sid, &words);
        assert_eq!(b.d.assistant_hand_stand(id).as_deref(), Some("delivered"), "{what}");
        // The hand says what the crown has: answered, in the assistant's
        // words and name, and closed as any answered ask.
        let closed = b.closed_hand(crown, &hand);
        assert_eq!(closed.closed_by, mesimon_core::person_hand::ANSWERED, "{what}");
        assert_eq!(closed.hand.status, HandStatus::Delivered, "{what}");
        let answer = closed.hand.responses.last().expect("the confirmed answer");
        assert_eq!(answer.text, "Ship", "{what}");
        assert_eq!(answer.assistant.as_ref().map(|a| a.name.as_str()), Some("Claude"), "{what}");
        let view = b.view(sid, false);
        let read = &view["resolved_asks"][0]["responses"][0];
        assert_eq!((&read["text"], &read["via_assistant"]), (&json!("Ship"), &json!("Claude")));
        // No other decision is taken for it, and the record keeps no words.
        let late = b.mine(crown, &hand, 3, "Hold");
        assert!(matches!(late, Response::Err { .. }), "{what}: {late:?}");
        assert!(!b.hand_ledger().contains("Ship"), "{what}: the words left the ledger");
    }
}

/// A hand an unknown answer came off does not take the person's own answer
/// in silence: the first is met with what the crown may already hold, in
/// words that name the assistant and its answer, and changes nothing. Said
/// once, the person's answer sent again is taken, and it stands: the
/// crown's late report of the assistant's words is the record's alone to
/// learn.
#[test]
fn the_person_is_told_what_the_crown_may_hold_before_their_own_answer_is_taken() {
    let mut b = bed();
    let (crown, sid) = b.throne();
    let mut seat = b.connect_assistant("Claude", hands_on());
    let (id, hand, words) = b.flying(&mut seat, crown, sid);
    assert_eq!(b.poll(sid), 1);
    b.turn(&seat, Switch::Hands, false);
    b.d.drain_hand_answers();
    assert_eq!(b.open_hand(crown, &hand).status, HandStatus::Open);

    // The board's sheet sends every Enter on a hand under one operation.
    let sheet = uuid::Uuid::new_v4();
    let first = b.mine_as(sheet, crown, &hand, 3, "Hold");
    let Response::Err { message } = first else { panic!("taken in silence: {first:?}") };
    for said in ["Claude", "“Ship”", "may already have", "again"] {
        assert!(message.contains(said), "{said}: {message}");
    }
    let h = b.open_hand(crown, &hand);
    assert_eq!((h.status.clone(), h.revision, h.responses.len()), (HandStatus::Open, 3, 0));
    // Said once, and the ledger remembers it was.
    assert!(b.hand_ledger().contains("\"cautioned\":\""), "{}", b.hand_ledger());

    let sent = b.mine_as(sheet, crown, &hand, 3, "Hold");
    assert!(matches!(sent, Response::HandReceipt { .. }), "{sent:?}");
    let mine = b.open_hand(crown, &hand);
    assert_eq!(mine.responses.len(), 1);
    assert!(mine.responses[0].assistant.is_none() && mine.responses[0].text == "Hold");
    assert!(!b.hand_ledger().contains("Ship"), "the assistant's words are kept no longer");

    // Theirs is on its way when the crown reports the assistant's words
    // after all: the person's newer answer is untouched, and is the one the
    // hand closes on.
    b.d.drain_hand_answers();
    assert!(b.takeoff());
    assert_eq!(b.poll(sid), 1);
    let mine = b.open_hand(crown, &hand);
    assert_eq!(mine.status, HandStatus::Sending);
    b.heard(sid, &words);
    assert_eq!(b.d.assistant_hand_stand(id).as_deref(), Some("delivered"));
    assert_eq!(b.open_hand(crown, &hand), mine, "the person's answer stands as it was");
    let own = b.d.batch(crown, mine.responses[0].operation).unwrap().words;
    b.heard(sid, &own);
    let view = b.view(sid, false);
    let responses = view["resolved_asks"][0]["responses"].as_array().unwrap();
    assert_eq!((responses.len(), &responses[0]["text"]), (1, &json!("Hold")), "{view}");
    assert!(!view.to_string().contains("via_assistant"), "{view}");
}

/// The record keeps an answer's words only while the hand stands as it was
/// given back. Lowered by the person once its asker is gone, or closed by a
/// write that is not the hands' own save (an archive), the words leave the
/// ledger: at that save, or at the next settle.
#[test]
fn the_words_of_an_answer_that_came_off_leave_the_ledger_with_the_hand() {
    use crate::server::person_hands::Edit;
    for archived in [false, true] {
        let mut b = bed();
        let (crown, sid) = b.throne();
        let mut seat = b.connect_assistant("Claude", hands_on());
        let (_, hand, _) = b.flying(&mut seat, crown, sid);
        assert_eq!(b.poll(sid), 1);
        b.turn(&seat, Switch::Hands, false);
        b.d.drain_hand_answers();
        assert_eq!(b.open_hand(crown, &hand).status, HandStatus::Open);
        assert!(b.hand_ledger().contains("Ship"), "kept while the hand stands as given back");
        if archived {
            assert!(b.d.close_person_hands(crown, "local"));
            b.d.assistant_ops_tick();
        } else {
            b.d.board.sessions.iter_mut().find(|s| s.id == sid).unwrap().set_state(exited());
            let lowered = b.d.edit_person_hand(
                &Principal::Local,
                crown,
                Edit::Lower { id: &hand, revision: Some(3) },
            );
            assert!(!matches!(lowered, Response::Err { .. }), "{lowered:?}");
        }
        assert!(!b.hand_ledger().contains("Ship"), "archived {archived}");
    }
}

/// The hand an unknown answer came off is the person's alone: the crown may
/// hold those words, so another assistant is told so and answers nothing,
/// until the hand's revision moves on.
#[test]
fn no_assistant_answers_a_hand_an_unknown_answer_came_off() {
    let mut b = bed();
    let (crown, sid) = b.throne();
    let mut seat = b.connect_assistant("Claude", hands_on());
    let mut other = b.connect_assistant("Gemini", hands_on());
    let (_, hand, _) = b.flying(&mut seat, crown, sid);
    assert_eq!(b.poll(sid), 1);
    b.turn(&seat, Switch::Hands, false);
    b.d.drain_hand_answers();
    assert_eq!(b.open_hand(crown, &hand).status, HandStatus::Open);
    let listed = b.hands_read(&mut other);
    assert!(listed[0].replies.is_empty(), "{listed:?}");
    assert!(listed[0].why_not.contains("may have reached the crown"), "{listed:?}");
    let again =
        op_of(b.give(&mut other, uuid::Uuid::new_v4(), &hand, 3, HandReply::Answer, "Hold", None));
    assert!(turned_away(&again, Refusal::Conflict), "{again:?}");
    assert!(b.open_hand(crown, &hand).responses.is_empty());
    assert!(!b.takeoff());
}

/// The paste road, a crown on the hook set: the handover is the paste's
/// permit. Before it an ended answer is taken back whole and the paste is
/// refused; after it the words may be in the box: the answer reads an
/// unknown delivery and the hand is the person's again.
#[test]
fn the_paste_road_is_taken_back_before_its_permit_and_unknown_after() {
    for permitted in [false, true] {
        for (what, end, _) in endings() {
            let mut b = bed();
            let (crown, sid) = b.throne();
            b.d.board.sessions.iter_mut().find(|s| s.id == sid).unwrap().road = Road::Hooks;
            let mut seat = b.connect_assistant("Claude", hands_on());
            let hand = b.raise(crown, sid, "Ship today?", decision());
            let (id, taken) = b.answer(&mut seat, &hand, "Ship");
            assert_eq!(taken.status, OpStatus::Queued, "{what}: {taken:?}");
            // The probe read an empty box in the crown's pane.
            let (batch, key) = loop {
                match b._rx.recv_timeout(std::time::Duration::from_secs(5)) {
                    Ok(Msg::AnswerProbed(batch, key, _)) => break (batch, key),
                    Ok(_) => {}
                    Err(e) => panic!("{what}: a ready answer is probed: {e}"),
                }
            };
            b.d.finish_answer_probe(batch, key, Probe::Pane(PANE.into()));
            let h = b.open_hand(crown, &hand);
            assert_eq!(h.status, HandStatus::Sending, "{what}");
            let inner = h.responses[0].operation;
            if permitted {
                assert!(b.d.permit_hand_input(crown, inner), "{what}: the paste may go");
            }
            end(&mut b, &seat, crown, sid);
            assert!(!b.d.permit_hand_input(crown, inner), "{what}: no paste after the ending");
            b.d.drain_hand_answers();
            let h = b.open_hand(crown, &hand);
            if permitted {
                // The words may be in the box: unknown, and off the hand.
                assert_eq!((h.status.clone(), h.revision), (HandStatus::Open, 3), "{what}");
                assert!(h.responses.is_empty(), "{what}");
                assert_eq!(b.d.assistant_hand_stand(id).as_deref(), Some("unknown"), "{what}");
            } else {
                assert_eq!((h.status.clone(), h.revision), (HandStatus::Open, 3), "{what}");
                assert!(h.responses.is_empty(), "{what}");
                assert!(b.d.assistant_hand_ended(id).is_some(), "{what}");
            }
        }
    }
}

/// An ended answer is over for good: the switch turned back on revives
/// nothing, its id replays how it ended for as long as the record is kept,
/// and a new answer takes a new id.
#[test]
fn turning_the_switch_back_on_revives_nothing() {
    let mut b = bed();
    let (crown, sid) = b.throne();
    let mut seat = b.connect_assistant("Claude", hands_on());
    let hand = b.raise(crown, sid, "Ship today?", decision());
    b.busy(crown, sid);
    let (id, taken) = b.answer(&mut seat, &hand, "Ship");
    assert_eq!(taken.status, OpStatus::Queued);
    b.turn(&seat, Switch::Hands, false);
    assert!(b.d.assistant_hand_ended(id).unwrap().contains("turned off"));
    b.turn(&seat, Switch::Hands, true);
    b.free(sid);
    b.d.drain_hand_answers();
    assert!(!b.takeoff(), "nothing goes in");
    assert!(b.open_hand(crown, &hand).responses.is_empty());
    let said = b.standing(&mut seat, id);
    assert_eq!(said.status, OpStatus::Expired, "{said:?}");
    let again = op_of(b.give(&mut seat, id, &hand, 1, HandReply::Answer, "Ship", None));
    assert_eq!(again.status, OpStatus::Expired, "the id replays its ending: {again:?}");
    // One that was going in and came off the hand is over too.
    let mut b = bed();
    let (crown, sid) = b.throne();
    let mut seat = b.connect_assistant("Claude", hands_on());
    let (id, hand, _) = b.flying(&mut seat, crown, sid);
    b.turn(&seat, Switch::Hands, false);
    b.turn(&seat, Switch::Hands, true);
    b.d.drain_hand_answers();
    assert!(!b.takeoff());
    assert!(b.open_hand(crown, &hand).responses.is_empty());
    assert_eq!(b.standing(&mut seat, id).status, OpStatus::Expired);
    // The hand is open at its new revision, and a new id answers it.
    let fresh = uuid::Uuid::new_v4();
    let taken = op_of(b.give(&mut seat, fresh, &hand, 3, HandReply::Answer, "Hold", None));
    assert_eq!(taken.status, OpStatus::Queued, "{taken:?}");
}

/// A restart: an answer that waited is over, never handed over by a Mac
/// that restarted under it; one that was going in reads `unknown`, its hand
/// at an unknown delivery.
#[test]
fn a_restart_ends_a_waiting_answer_and_leaves_one_in_flight_unknown() {
    let mut b = bed();
    let (crown, sid) = b.throne();
    let mut seat = b.connect_assistant("Claude", hands_on());
    let hand = b.raise(crown, sid, "Ship today?", decision());
    b.busy(crown, sid);
    let (id, _) = b.answer(&mut seat, &hand, "Ship");
    assert!(b.hand_ledger().contains("Ship"), "a waiting answer is kept in the ledger alone");
    b.hand_restart();
    b.first_tick();
    let ended = b.d.assistant_hand_ended(id).unwrap_or_default();
    assert!(ended.contains("restarted"), "{ended:?}");
    b.d.drain_hand_answers();
    assert!(!b.takeoff());
    assert!(b.open_hand(crown, &hand).responses.is_empty());

    let mut b = bed();
    let (crown, sid) = b.throne();
    let mut seat = b.connect_assistant("Claude", hands_on());
    let (id, hand, _) = b.flying(&mut seat, crown, sid);
    b.hand_restart();
    b.first_tick();
    assert_eq!(b.open_hand(crown, &hand).status, HandStatus::DeliveryUnknown);
    assert_eq!(b.d.assistant_hand_stand(id).as_deref(), Some("unknown"));
    // Nothing is sent again by the restart.
    b.d.drain_hand_answers();
    assert!(!b.takeoff());
}

/// A new daemon has read no identity for Remote Control until its first
/// tick, and until then no grant can be told from a disconnected one. A
/// restart under a grant that stands takes nothing off a hand: an answer
/// that was going in, or already of unknown delivery, keeps its words and
/// the person's Resend of them, before that tick and after it.
#[test]
fn a_restart_under_a_standing_grant_keeps_an_unknown_answer_and_its_resend() {
    for handed in [false, true] {
        let mut b = bed();
        let (crown, sid) = b.throne();
        let mut seat = b.connect_assistant("Claude", hands_on());
        let (id, hand) = if handed {
            let (id, hand, _, _) = b.unknown(&mut seat, crown, sid);
            (id, hand)
        } else {
            let (id, hand, _) = b.flying(&mut seat, crown, sid);
            (id, hand)
        };
        b.hand_restart();
        assert!(b.d.control.identity.is_none(), "a daemon just started has read no identity");
        let kept = |b: &Bed, when: &str| {
            let h = b.open_hand(crown, &hand);
            assert_eq!(h.status, HandStatus::DeliveryUnknown, "handed {handed}, {when}");
            assert_eq!(h.responses.len(), 1, "handed {handed}, {when}");
            assert_eq!(h.responses[0].text, "Ship", "handed {handed}, {when}");
            assert_eq!(
                b.d.assistant_hand_stand(id).as_deref(),
                Some("unknown"),
                "handed {handed}, {when}"
            );
            assert!(b.hand_ledger().contains("Ship"), "handed {handed}, {when}: for the Resend");
            h.responses[0].operation
        };
        let inner = kept(&b, "before the first tick");
        // A Resend asked in that moment is put off in words, and ends nothing.
        let early = b.d.resend_answers(crown, inner, uuid::Uuid::new_v4(), true);
        let Response::Err { message } = early else { panic!("handed {handed}: {early:?}") };
        assert!(message.contains("just started"), "handed {handed}: {message}");
        kept(&b, "after a Resend asked too early");
        // Nor do the ledger's own settle and the drain judge anything ended.
        b.d.assistant_ops_tick();
        b.d.drain_hand_answers();
        kept(&b, "after a settle and a drain before the first tick");

        b.first_tick();
        assert!(b.d.control.identity.is_some(), "the first tick read it");
        kept(&b, "after the first tick");
        b.d.assistant_ops_tick();
        kept(&b, "after a tick of the ledger's own");
        // The grant stands, so the Resend goes, as the assistant's still.
        let sent = b.d.resend_answers(crown, inner, uuid::Uuid::new_v4(), true);
        assert!(matches!(sent, Response::HandReceipt { .. }), "handed {handed}: {sent:?}");
        assert_eq!(b.d.assistant_hand_stand(id).as_deref(), Some("flying"), "handed {handed}");
        b.d.drain_hand_answers();
        assert!(b.takeoff(), "handed {handed}: the resend is probed and sent");
        assert_eq!(b.open_hand(crown, &hand).status, HandStatus::Sending, "handed {handed}");
    }
}

/// Where Remote Control really is gone when the daemon comes back, the
/// first tick is where that is known, and the hand is the person's again
/// then: put off, never dropped.
#[test]
fn a_restart_gives_the_hand_back_once_remote_control_is_known_to_be_gone() {
    type Gone = (&'static str, fn(&mut Bed));
    let gone: [Gone; 3] = [
        ("Remote Control was turned off", |b| {
            std::fs::remove_file(b.d.paths.state_dir.join("mesophon.json")).unwrap();
        }),
        ("this Mac has no identity", |b| b.d.team.set_device(None)),
        ("Remote Control's file does not read", |b| {
            std::fs::write(b.d.paths.state_dir.join("mesophon.json"), b"{not json").unwrap();
        }),
    ];
    for (what, lose) in gone {
        let mut b = bed();
        let (crown, sid) = b.throne();
        let mut seat = b.connect_assistant("Claude", hands_on());
        let (id, hand, _, _) = b.unknown(&mut seat, crown, sid);
        b.hand_stop();
        lose(&mut b);
        b.hand_start();
        let h = b.open_hand(crown, &hand);
        assert_eq!(
            (h.status.clone(), h.responses.len()),
            (HandStatus::DeliveryUnknown, 1),
            "{what}"
        );
        b.first_tick();
        let h = b.open_hand(crown, &hand);
        assert_eq!((h.status.clone(), h.revision), (HandStatus::Open, 3), "{what}");
        assert!(h.responses.is_empty(), "{what}");
        assert_eq!(b.d.assistant_hand_stand(id).as_deref(), Some("unknown"), "{what}");
        assert_eq!(b.ticket_saved(crown).1, false, "{what}: the file names no assistant");
    }
}

/// Signed out and back in under another device key, this Mac is not the
/// host its saved files name. Remote Control connects nothing there, and
/// the old host's grant is honoured by nothing either, whatever identity
/// the new sign-in carries: at the first tick the hand an unknown answer
/// was left on is the person's again, and a Resend sends none of its words.
#[test]
fn another_device_key_under_the_old_hosts_files_honours_no_grant() {
    use crate::team::device::DeviceFile;
    let mut b = bed();
    let (crown, sid) = b.throne();
    let mut seat = b.connect_assistant("Claude", hands_on());
    let (id, hand, inner, _) = b.unknown(&mut seat, crown, sid);
    b.hand_stop();
    // Device B, signed in with a key and a credential of its own. Both
    // saved files are host A's still.
    let relay = mesimon_team::relay::RelayEndpoint::parse("relay.example:9000").unwrap();
    b.d.team.set_device(Some(DeviceFile {
        credential: Some(mesimon_team::wire::Credential::generate()),
        ..DeviceFile::fresh("other".into(), relay)
    }));
    b.hand_start();
    assert_eq!(b.info().assistants.len(), 1, "host A's grant is still in the file");
    // The first tick as it runs: the host check is met before a connection.
    b.d.control_tick();
    assert!(b.d.control.identity.is_some(), "device B is signed in");
    let error = b.d.control.error.clone().unwrap_or_default();
    assert!(error.contains("different identity"), "{error}");
    assert!(b.d.control.jobs.is_none(), "no connection was opened");

    let h = b.open_hand(crown, &hand);
    assert_eq!((h.status.clone(), h.revision), (HandStatus::Open, 3));
    assert!(h.responses.is_empty(), "nothing of the old host's assistant stays on the hand");
    assert_eq!(b.d.assistant_hand_stand(id).as_deref(), Some("unknown"));
    assert_eq!(b.ticket_saved(crown).1, false);
    // No Resend sends the assistant's words from here.
    let refused = b.d.resend_answers(crown, inner, uuid::Uuid::new_v4(), true);
    assert!(matches!(refused, Response::Err { .. }), "{refused:?}");
    b.d.drain_hand_answers();
    assert!(!b.takeoff(), "nothing goes in");
    assert!(b.open_hand(crown, &hand).responses.is_empty());
    // The hand takes the person's own answer, told once what may be held.
    let told = b.mine(crown, &hand, 3, "Hold");
    assert!(matches!(told, Response::Err { .. }), "{told:?}");
    let sent = b.mine(crown, &hand, 3, "Hold");
    assert!(matches!(sent, Response::HandReceipt { .. }), "{sent:?}");
}

/// A hand of unknown delivery whose answer was an assistant's: the person's
/// Resend sends it again as the assistant's while everything it was taken
/// under stands. Where that ends, every attempt comes off the hand, nothing
/// is sent again, and where the answer stands is told only behind the
/// switch.
#[test]
fn a_resend_keeps_the_assistant_and_goes_only_while_its_binding_stands() {
    // Standing: the clone is the assistant's, and goes in under its record.
    let mut b = bed();
    let (crown, sid) = b.throne();
    let mut seat = b.connect_assistant("Claude", hands_on());
    let (id, hand, inner, _) = b.unknown(&mut seat, crown, sid);
    let again = uuid::Uuid::new_v4();
    let sent = b.d.resend_answers(crown, inner, again, true);
    assert!(matches!(sent, Response::HandReceipt { .. }), "{sent:?}");
    let h = b.open_hand(crown, &hand);
    assert_eq!(h.responses.len(), 2);
    assert!(h.responses[1].assistant.is_some(), "the clone keeps its origin");
    assert_eq!(b.d.assistant_hand_stand(id).as_deref(), Some("flying"));
    b.d.drain_hand_answers();
    assert!(b.takeoff(), "the resend is probed and sent");
    assert_eq!(b.open_hand(crown, &hand).status, HandStatus::Sending);
    // Its switch goes off before the bridge takes the frame: the resend is
    // taken back, and the first attempt, never confirmed, comes off too.
    b.turn(&seat, Switch::Hands, false);
    b.d.drain_hand_answers();
    let h = b.open_hand(crown, &hand);
    assert_eq!((h.status.clone(), h.responses.len()), (HandStatus::Open, 0));
    assert!(b.unhanded(sid).is_empty());
    // Nothing of it is sent again, whoever asks.
    let refused = b.d.resend_answers(crown, inner, uuid::Uuid::new_v4(), true);
    assert!(matches!(refused, Response::Err { .. }), "{refused:?}");
    // Where it stands is not told while the switch is off.
    let off = b.ask(&mut seat, wire::Request::Status { operation: id });
    assert!(refused_as(&off, Refusal::SwitchOff), "{off:?}");
    // Turned back on, it reads unknown and still answers nothing.
    b.turn(&seat, Switch::Hands, true);
    assert_eq!(b.standing(&mut seat, id).status, OpStatus::Unknown);
    b.d.drain_hand_answers();
    assert!(!b.takeoff());

    // An ending no event said (another session in the seat) is met at the
    // Resend: refused in words that name the assistant, and the hand is open.
    let mut b = bed();
    let (crown, sid) = b.throne();
    let mut seat = b.connect_assistant("Claude", hands_on());
    let (_, hand, inner, _) = b.unknown(&mut seat, crown, sid);
    let (_, seat_taken, _) = endings()[4];
    seat_taken(&mut b, &seat, crown, sid);
    let refused = b.d.resend_answers(crown, inner, uuid::Uuid::new_v4(), true);
    let Response::Err { message } = refused else { panic!("{refused:?}") };
    assert!(message.contains("Claude") && message.contains("open for your own"), "{message}");
    let h = b.open_hand(crown, &hand);
    assert_eq!(h.status, HandStatus::Open);
    assert!(h.responses.is_empty());
}

/// A paired phone recovers an assistant's unknown answer through its own
/// admission: its page offers Resend of that very attempt, the resend
/// carries both origins and goes while both stand, and a hand the answer
/// came off takes the phone's own answer directly.
#[test]
fn a_phone_resends_an_assistants_unknown_answer_and_answers_a_hand_given_back() {
    let mut b = bed();
    let (crown, sid) = b.throne();
    let mut phone = b.pair_phone();
    let mut seat = b.connect_assistant("Claude", hands_on());
    let (id, hand, inner, _) = b.unknown(&mut seat, crown, sid);
    let page = b.phone(&mut phone, json!({"op": "review_hand", "ticket": crown, "hand": hand}));
    assert_eq!(page["review"]["action"], "resend", "{page}");
    assert_eq!(page["review"]["previous"], json!(inner), "{page}");
    let resend = json!({"op": "reply_hand", "ticket": crown, "operation": uuid::Uuid::new_v4(),
        "previous": inner,
        "input": {"id": hand, "revision": 2, "kind": "resend", "text": "Send again"}});
    let saved = b.phone(&mut phone, resend);
    assert_eq!(saved["summary"]["status"], "queued", "{saved}");
    let clone = b.open_hand(crown, &hand).responses[1].clone();
    assert!(clone.assistant.is_some() && clone.paired.is_some(), "both origins ride");
    assert_eq!(b.d.assistant_hand_stand(id).as_deref(), Some("flying"));
    b.d.drain_hand_answers();
    assert!(b.takeoff(), "both origins stand: the resend goes");
    assert_eq!(b.open_hand(crown, &hand).status, HandStatus::Sending);

    // The switch goes off under it: everything of the assistant's comes off,
    // and the phone answers the hand itself, with no Resend in between.
    b.turn(&seat, Switch::Hands, false);
    b.d.drain_hand_answers();
    let h = b.open_hand(crown, &hand);
    assert_eq!(h.status, HandStatus::Open);
    assert!(h.responses.is_empty());
    let page = b.phone(&mut phone, json!({"op": "review_hand", "ticket": crown, "hand": hand}));
    assert!(page["review"].is_null(), "nothing left to recover: {page}");
    let own = json!({"op": "answer_hand", "ticket": crown, "operation": uuid::Uuid::new_v4(),
        "input": {"id": hand, "revision": h.revision, "kind": "answer", "text": "Hold"}});
    // Told what the crown may hold, in the page's own refusal. The same
    // operation again is a retry whose answer may never have reached the
    // page, and is told the same; the person's next press is a new
    // operation, and is taken.
    for _ in 0..2 {
        let told = b.phone(&mut phone, own.clone());
        assert_eq!(told["result"], "rejected", "{told}");
        assert!(told["message"].as_str().unwrap().contains("may already have reached"), "{told}");
        assert!(b.open_hand(crown, &hand).responses.is_empty());
    }
    let mut pressed = own;
    pressed["operation"] = json!(uuid::Uuid::new_v4());
    let saved = b.phone(&mut phone, pressed);
    assert_eq!(saved["summary"]["status"], "queued", "{saved}");
    let h = b.open_hand(crown, &hand);
    assert_eq!(h.responses.len(), 1);
    assert_eq!(h.responses[0].text, "Hold");
    assert!(h.responses[0].assistant.is_none() && h.responses[0].paired.is_some());
}

/// Confirmation is an attempt's own. An answer that went unknown, was sent
/// again by the person and went unknown again is never shown to the crown,
/// in either view or after an uncrown, once the person's own answer to that
/// hand is delivered: not the first attempt, not the second.
#[test]
fn no_attempt_of_an_unconfirmed_answer_is_shown_once_the_persons_own_is_delivered() {
    let mut b = bed();
    let (crown, sid) = b.throne();
    let mut seat = b.connect_assistant("Claude", hands_on());
    let (_, hand, inner, _) = b.unknown(&mut seat, crown, sid);
    let again = uuid::Uuid::new_v4();
    let sent = b.d.resend_answers(crown, inner, again, true);
    assert!(matches!(sent, Response::HandReceipt { .. }), "{sent:?}");
    b.d.drain_hand_answers();
    assert!(b.takeoff());
    assert_eq!(b.poll(sid), 1);
    b.lapse(again);
    let h = b.open_hand(crown, &hand);
    assert_eq!((h.status.clone(), h.responses.len()), (HandStatus::DeliveryUnknown, 2));
    assert!(h.responses[0].sent_ms.is_some(), "the first attempt keeps its send time");

    b.turn(&seat, Switch::Hands, false);
    b.d.drain_hand_answers();
    let h = b.open_hand(crown, &hand);
    assert_eq!((h.status.clone(), h.responses.len()), (HandStatus::Open, 0));
    // Told once that the crown may hold the assistant's, then taken.
    let told = b.mine(crown, &hand, h.revision, "Hold");
    assert!(matches!(told, Response::Err { .. }), "{told:?}");
    let sent = b.mine(crown, &hand, h.revision, "Hold");
    assert!(matches!(sent, Response::HandReceipt { .. }), "{sent:?}");
    b.d.drain_hand_answers();
    assert!(b.takeoff());
    assert_eq!(b.poll(sid), 1);
    let own = b.open_hand(crown, &hand).responses[0].operation;
    let words = b.d.batch(crown, own).unwrap().words;
    b.heard(sid, &words);
    let shown = |b: &mut Bed, compact: bool| {
        let view = b.view(sid, compact);
        let responses = view["resolved_asks"][0]["responses"].as_array().unwrap().clone();
        assert_eq!(responses.len(), 1, "compact {compact}: {view}");
        assert_eq!(responses[0]["text"], "Hold", "compact {compact}: {view}");
        assert!(!view.to_string().contains("via_assistant"), "compact {compact}: {view}");
    };
    shown(&mut b, false);
    shown(&mut b, true);
    b.d.board.crown = None;
    shown(&mut b, false);
    let (stamp, named) = b.ticket_saved(crown);
    assert!(stamp < 11 && !named, "an ordinary file again: {stamp}, {named}");
}

/// The crown's agent exits under an answer of unknown delivery and the
/// person lowers the stranded hand: closed history keeps the record and
/// none of the assistant's words, and the ticket's file is an ordinary one
/// again, with nothing an older build could read as the person's.
#[test]
fn a_hand_lowered_at_an_unknown_delivery_keeps_none_of_the_assistants_words() {
    use crate::server::person_hands::Edit;
    let mut b = bed();
    let (crown, sid) = b.throne();
    let mut seat = b.connect_assistant("Claude", hands_on());
    let (_, hand, _, _) = b.unknown(&mut seat, crown, sid);
    assert_eq!(b.ticket_saved(crown), (11, true), "an unconfirmed answer is past older builds");
    b.d.board.sessions.iter_mut().find(|s| s.id == sid).unwrap().set_state(exited());
    let lowered = b.d.edit_person_hand(
        &Principal::Local,
        crown,
        Edit::Lower { id: &hand, revision: Some(2) },
    );
    assert!(!matches!(lowered, Response::Err { .. }), "{lowered:?}");
    let t = b.d.board.ticket(crown).unwrap();
    let closed = t.closed_hands.iter().find(|c| c.hand.id == hand).expect("lowered");
    assert!(closed.hand.responses.is_empty(), "{:?}", closed.hand.responses);
    assert!(
        closed.hand.operations.iter().any(|o| o.request.contains("assistant_hand")),
        "its record stays"
    );
    let (stamp, named) = b.ticket_saved(crown);
    assert!(stamp < 11 && !named, "an ordinary file again: {stamp}, {named}");
    // The conversation resumed reads its closed hand without them.
    let idle = SessionState::Idle { stop_reason: StopReason::EndTurn };
    b.d.board.sessions.iter_mut().find(|s| s.id == sid).unwrap().set_state(idle);
    for compact in [false, true] {
        assert!(!b.view(sid, compact).to_string().contains("via_assistant"));
    }
}

/// A bound Codex crown is given an assistant's answer as a start that asks
/// this Mac once more before it submits, as a phone's is: the permit reads
/// the answer's standing, and is refused once its switch is off.
#[test]
fn a_bound_codex_crown_asks_the_final_permit_for_an_assistants_answer() {
    let mut b = bed();
    let (crown, sid) = b.throne();
    let rec = b.d.board.sessions.iter_mut().find(|s| s.id == sid).unwrap();
    (rec.kind, rec.road) = (SessionKind::Codex, Road::Hooks);
    rec.codex_thread_id = Some("thread".into());
    let mut seat = b.connect_assistant("Claude", hands_on());
    let hand = b.raise(crown, sid, "Ship today?", decision());
    let (id, taken) = b.answer(&mut seat, &hand, "Ship");
    assert_eq!(taken.status, OpStatus::Queued, "{taken:?}");
    let (batch, key) = loop {
        match b._rx.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok(Msg::AnswerProbed(batch, key, _)) => break (batch, key),
            Ok(_) => {}
            Err(e) => panic!("a ready answer is probed: {e}"),
        }
    };
    b.d.finish_answer_probe(batch, key, Probe::Pane(PANE.into()));
    let h = b.open_hand(crown, &hand);
    assert_eq!(h.status, HandStatus::Sending);
    let inner = h.responses[0].operation;
    assert_eq!(
        b.d.paired_owed_hand(sid),
        Some((crown, inner)),
        "the runtime is told to ask before it submits"
    );
    b.turn(&seat, Switch::Hands, false);
    assert!(!b.d.permit_hand_input(crown, inner), "no permit once the switch is off");
    b.d.drain_hand_answers();
    let h = b.open_hand(crown, &hand);
    assert_eq!(h.status, HandStatus::Open);
    assert!(h.responses.is_empty(), "taken back whole: the runtime never had its permit");
    assert!(b.d.assistant_hand_ended(id).is_some());
}

/// Where an answer stands is the switch's to tell: off, a status read of
/// it is refused whatever became of the answer, and on again it reads.
#[test]
fn where_an_answer_stands_is_not_told_while_the_switch_is_off() {
    let mut b = bed();
    let (crown, sid) = b.throne();
    let mut seat = b.connect_assistant("Claude", hands_on());
    let (id, _, words) = b.flying(&mut seat, crown, sid);
    assert_eq!(b.poll(sid), 1);
    b.heard(sid, &words);
    assert_eq!(b.standing(&mut seat, id).status, OpStatus::Delivered);
    b.turn(&seat, Switch::Hands, false);
    let off = b.ask(&mut seat, wire::Request::Status { operation: id });
    assert!(refused_as(&off, Refusal::SwitchOff), "{off:?}");
    b.turn(&seat, Switch::Hands, true);
    assert_eq!(b.standing(&mut seat, id).status, OpStatus::Delivered);
}

/// The crown's agent sleeps or has exited. With *Starting agents* off the
/// answer is refused and nothing is kept; on, it is taken and the agent is
/// woken once as the assistant's own start, read again before a wake that
/// waited is made.
#[test]
fn a_sleeping_or_exited_crown_takes_an_answer_only_through_the_starts_switch() {
    for state in [SessionState::Sleeping, exited()] {
        let mut b = bed();
        let (crown, sid) = b.throne();
        let mut seat = b.connect_assistant("Claude", hands_on());
        let hand = b.raise(crown, sid, "Ship today?", decision());
        b.d.board.sessions.iter_mut().find(|s| s.id == sid).unwrap().set_state(state.clone());
        let (id, refused) = b.answer(&mut seat, &hand, "Ship");
        assert!(turned_away(&refused, Refusal::SwitchOff), "{state:?}: {refused:?}");
        assert!(refused.message.contains("start agents"), "{refused:?}");
        assert_eq!(b.d.assistant_hand_stand(id), None, "{state:?}: nothing was kept");
        assert!(b.d.pending_resumes.is_empty() && b.open_hand(crown, &hand).responses.is_empty());

        // On, but the ticket waits for the person at the keyboard.
        b.turn(&seat, Switch::Starts, true);
        b.d.board.ticket_mut(crown).unwrap().execution_policy =
            mesimon_core::board::ExecutionPolicy::OwnerOnly;
        let (_, refused) = b.answer(&mut seat, &hand, "Ship");
        assert!(turned_away(&refused, Refusal::Seat), "{state:?}: {refused:?}");

        // Allowed: taken, and the wake that waits behind the pane's reaping
        // is the answer's own.
        b.d.board.ticket_mut(crown).unwrap().execution_policy =
            mesimon_core::board::ExecutionPolicy::LocalAutomation;
        let sid16 = b.d.board.session(sid).unwrap().sid16();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
        b.d.responsive.reaping.insert(sid16, until);
        let (id, taken) = b.answer(&mut seat, &hand, "Ship");
        assert_eq!(taken.status, OpStatus::Queued, "{state:?}: {taken:?}");
        assert_eq!(b.d.pending_resumes.len(), 1, "{state:?}: one wake waits");
        let ride = b.d.pending_resumes[0].assistant.as_ref().expect("the answer's own wake");
        assert!(ride.own_wake && ride.from.words.is_empty());
        assert!(b.d.pending_resumes[0].prompt.is_none(), "it carries no words");
        // Turned off before the wake is made: no agent is woken.
        b.turn(&seat, Switch::Starts, false);
        b.d.responsive.reaping.clear();
        let resumes = std::mem::take(&mut b.d.pending_resumes);
        b.d.replay_resumes(resumes);
        assert!(b.d.pending_resumes.is_empty(), "{state:?}");
        assert_eq!(b.d.board.session(sid).unwrap().state, state, "{state:?}: not woken");
        let ended = b.d.assistant_hand_ended(id).unwrap_or_default();
        assert!(ended.contains("start agents"), "{state:?}: {ended:?}");
        assert!(b.open_hand(crown, &hand).responses.is_empty());
    }
}

/// A notice is acknowledged where it stands: the hand closes with the
/// assistant named, nothing is typed, and no agent is woken, whatever the
/// crown's seat.
#[test]
fn a_notice_is_acknowledged_at_once_and_wakes_nobody() {
    for state in [None, Some(SessionState::Sleeping), Some(exited())] {
        let mut b = bed();
        let (crown, sid) = b.throne();
        let mut seat = b.connect_assistant("Claude", hands_on());
        let hand = b.raise(
            crown,
            sid,
            "Release is out",
            json!({"ask": {"kind": "notice", "why": "FYI."}}),
        );
        if let Some(state) = &state {
            b.d.board.sessions.iter_mut().find(|s| s.id == sid).unwrap().set_state(state.clone());
        }
        let id = uuid::Uuid::new_v4();
        let said = op_of(b.give(&mut seat, id, &hand, 1, HandReply::Acknowledge, "", None));
        assert_eq!(said.status, OpStatus::Applied, "{state:?}: {said:?}");
        let t = b.d.board.ticket(crown).unwrap();
        assert!(t.open_hands.is_empty(), "{state:?}");
        let closed = &t.closed_hands[0];
        assert_eq!(closed.hand.status, HandStatus::Acknowledged);
        assert!(closed.closed_by.starts_with("assistant:"), "{}", closed.closed_by);
        assert!(b.d.pending_resumes.is_empty() && b.d.queued.is_empty(), "{state:?}: no wake");
        assert!(!b.takeoff(), "{state:?}: nothing is typed");
        if state.is_none() {
            let view = b.view(sid, false);
            let answer = &view["resolved_asks"][0]["responses"][0];
            assert_eq!(answer["via_assistant"], "Claude", "{view}");
        }
        // The wrong reply for the kind is refused.
        let hand = b.raise(crown, sid, "Second", json!({"ask": {"kind": "notice", "why": "FYI."}}));
        let wrong =
            op_of(b.give(&mut seat, uuid::Uuid::new_v4(), &hand, 1, HandReply::Done, "", None));
        assert!(turned_away(&wrong, Refusal::Invalid), "{wrong:?}");
    }
}

/// No picture leaves in a hand: a reason, a why or a detail has its
/// markers taken out and says so, and a hand whose choice, recommendation
/// or command held one is listed without that field and takes no answer
/// from an assistant.
#[test]
fn a_hand_that_holds_a_picture_leaves_without_it() {
    let mut b = bed();
    let (crown, sid) = b.throne();
    let mut seat = b.connect_assistant("Claude", hands_on());
    let shot = picture();
    let choice = b.raise(
        crown,
        sid,
        "Which layout?",
        json!({"ask": {
            "kind": "decision", "why": "Both fit.",
            "options": [format!("This one {shot}"), "The other"]
        }}),
    );
    let step = b.raise(
        crown,
        sid,
        "Run the migration",
        json!({
            "ask": {"kind": "step", "why": "Needed."},
            "command": format!("open {shot}")
        }),
    );
    let told = b.raise(
        crown,
        sid,
        "Pick a region",
        json!({
            "ask": {"kind": "question", "why": format!("See {shot} for the map.")},
            "detail": format!("The chart: {shot}\nEU is cheaper.")
        }),
    );
    let hands = b.hands_read(&mut seat);
    let listed = serde_json::to_string(&hands).unwrap();
    assert!(!listed.contains(mesimon_core::attachment::PREFIX), "{listed}");
    assert!(!listed.contains("shot.png"), "{listed}");
    let by_id = |id: &str| hands.iter().find(|h| h.id == id).unwrap();
    for id in [&choice, &step] {
        let h = by_id(id);
        assert!(h.replies.is_empty(), "{h:?}");
        assert_eq!(h.why_not, "holds a picture: answered at the board");
        assert!(h.pictures_removed);
    }
    assert!(by_id(&choice).options.is_empty(), "the changed field is left out");
    assert!(!by_id(&step).has_command);
    let q = by_id(&told);
    assert_eq!(q.replies, [HandReply::Answer], "a picture in the why changes no choice");
    assert!(q.pictures_removed && q.why.contains("for the map"));
    let wire::Reply::CrownHand { detail, pictures_removed, .. } =
        b.ask(&mut seat, wire::Request::CrownHand { hand: told.clone(), revision: 1 })
    else {
        panic!("its detail")
    };
    assert!(pictures_removed && detail.contains("EU is cheaper") && !detail.contains("shot"));
    let wire::Reply::CrownHand { command, pictures_removed, .. } =
        b.ask(&mut seat, wire::Request::CrownHand { hand: step.clone(), revision: 1 })
    else {
        panic!("the step")
    };
    assert!(command.is_empty() && pictures_removed);
    // Neither pictured hand is answered by an assistant.
    let picked = op_of(b.give(
        &mut seat,
        uuid::Uuid::new_v4(),
        &choice,
        1,
        HandReply::Answer,
        "The other",
        None,
    ));
    assert!(turned_away(&picked, Refusal::Invalid), "{picked:?}");
    let done = op_of(b.give(&mut seat, uuid::Uuid::new_v4(), &step, 1, HandReply::Done, "", None));
    assert!(turned_away(&done, Refusal::Invalid), "{done:?}");
}

/// An answer and its note are text alone: a picture's marker, a line that
/// would run a command and a control are refused in either, and a
/// decision's answer is one of its options exactly. Nothing refused leaves
/// a record or touches the hand.
#[test]
fn an_answer_and_its_note_carry_no_marker_and_no_command() {
    let mut b = bed();
    let (crown, sid) = b.throne();
    let mut seat = b.connect_assistant("Claude", hands_on());
    let hand = b.raise(crown, sid, "Ship today?", decision());
    let question =
        b.raise(crown, sid, "Which region?", json!({"ask": {"kind": "question", "why": "Cost."}}));
    let shot = picture();
    let bad = [
        format!("see {shot}"),
        "/compact".to_string(),
        "/plan now".to_string(),
        "!rm -rf .".to_string(),
        "  /clear".to_string(),
        "fine\n/model opus".to_string(),
        "bell\u{7}".to_string(),
        "x".repeat(8193),
    ];
    for words in &bad {
        let id = uuid::Uuid::new_v4();
        let answer = b.give(&mut seat, id, &question, 1, HandReply::Answer, words, None);
        assert!(refused_as(&answer, Refusal::Invalid), "answer {words:?}: {answer:?}");
        assert!(!b.hand_ledger().contains(&id.to_string()), "{words:?} left a record");
    }
    for words in &bad[..5] {
        let id = uuid::Uuid::new_v4();
        let noted = b.give(&mut seat, id, &hand, 1, HandReply::Answer, "Ship", Some(words));
        assert!(refused_as(&noted, Refusal::Invalid), "note {words:?}: {noted:?}");
    }
    let lines = b.give(
        &mut seat,
        uuid::Uuid::new_v4(),
        &hand,
        1,
        HandReply::Answer,
        "Ship",
        Some("two\nlines"),
    );
    assert!(refused_as(&lines, Refusal::Invalid), "{lines:?}");
    // A path is no command.
    let path = op_of(b.give(
        &mut seat,
        uuid::Uuid::new_v4(),
        &question,
        1,
        HandReply::Answer,
        "/tmp/export.csv is where it went",
        None,
    ));
    assert_eq!(path.status, OpStatus::Queued, "{path:?}");
    // A decision takes one of its options, exactly.
    for near in ["ship", "Ship it", "Ship "] {
        let op =
            op_of(b.give(&mut seat, uuid::Uuid::new_v4(), &hand, 1, HandReply::Answer, near, None));
        assert!(turned_away(&op, Refusal::Invalid), "{near:?}: {op:?}");
    }
    // A note goes with a chosen option or a step's done, nowhere else.
    let mut b = bed();
    let (crown, sid) = b.throne();
    let mut seat = b.connect_assistant("Claude", hands_on());
    let question =
        b.raise(crown, sid, "Which region?", json!({"ask": {"kind": "question", "why": "Cost."}}));
    let noted = op_of(b.give(
        &mut seat,
        uuid::Uuid::new_v4(),
        &question,
        1,
        HandReply::Answer,
        "EU",
        Some("cheaper"),
    ));
    assert!(turned_away(&noted, Refusal::Invalid), "{noted:?}");
    assert!(b.open_hand(crown, &question).responses.is_empty());
}

/// A setup proposal is listed by its reason alone and decided by no
/// assistant; a stale revision is refused, and the crown gone is said.
#[test]
fn a_stale_revision_and_a_board_without_a_crown_are_refused_in_words() {
    let mut b = bed();
    let (crown, sid) = b.throne();
    let mut seat = b.connect_assistant("Claude", hands_on());
    let hand = b.raise(crown, sid, "Ship today?", decision());
    let stale =
        op_of(b.give(&mut seat, uuid::Uuid::new_v4(), &hand, 7, HandReply::Answer, "Ship", None));
    assert!(turned_away(&stale, Refusal::Conflict), "{stale:?}");
    assert!(b.open_hand(crown, &hand).responses.is_empty());
    b.d.board.crown = None;
    let read = b.ask(&mut seat, wire::Request::CrownHands {});
    assert!(refused_as(&read, Refusal::Seat), "{read:?}");
    let gone =
        op_of(b.give(&mut seat, uuid::Uuid::new_v4(), &hand, 1, HandReply::Answer, "Ship", None));
    assert!(turned_away(&gone, Refusal::Seat), "{gone:?}");
}

/// A waiting answer the crown's session never takes ends after a day.
#[test]
fn a_waiting_answer_ends_after_a_day() {
    let mut b = bed();
    let (crown, sid) = b.throne();
    let mut seat = b.connect_assistant("Claude", hands_on());
    let hand = b.raise(crown, sid, "Ship today?", decision());
    b.busy(crown, sid);
    let (id, _) = b.answer(&mut seat, &hand, "Ship");
    b.d.assistant_hand_answers_age(24 * 60 * 60 * 1000 + 1);
    b.d.assistant_ops_tick();
    let said = b.standing(&mut seat, id);
    assert_eq!(said.status, OpStatus::Expired, "{said:?}");
    assert!(said.message.contains("within a day"), "{said:?}");
    assert!(!b.hand_ledger().contains("\"text\""), "an ended answer keeps no words");
}
