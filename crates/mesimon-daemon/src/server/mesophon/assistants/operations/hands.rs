//! The crown's raised hands, read and answered by a connected assistant
//! (T-2066), behind the grant's hands switch.
//!
//! **Whose hands.** The open hands on the ticket that wears the crown which
//! that ticket's own session raised (`seat_or_corpse` of its primary seat):
//! never a helper's on the crown's ticket, never another ticket's. Any other
//! hand is answered in the words of an id nobody knows.
//!
//! **What leaves.** A hand's reason, why, options, recommendation and link,
//! and behind `crown_hand` its detail and a step's command, each past
//! `attachment::strip` and the scrub. A hand whose option, recommendation or
//! command held a picture is listed without that field and takes no answer
//! from an assistant; a setup proposal is listed by its reason alone.
//!
//! **The answer waits off the hand.** An accepted answer is written here, in
//! `assistant-ops.json`, and the hand stays open at its revision: the
//! person's own answer from the board or a phone is taken as on any open
//! hand, and ends the assistant's. Only where the crown's session takes
//! words does one writer step lay the response on the hand, with the
//! assistant as its origin, and send it (`delivery::drain_assistant_answers`).
//! A hand never waits `queued` under an assistant's answer.
//!
//! **Everything it was taken under is read again** at each step: the grant,
//! its switch, the crown and its own session, and for a wake the start it
//! needs. An answer whose binding ended is over for good: turning the switch
//! back on revives nothing, and its id replays how it ended. A daemon just
//! started judges no binding ended until Remote Control has read its
//! identity (`assistant_identity_read`): before that every grant looks
//! disconnected.
//!
//! **An answer the crown may hold, off its hand.** Where the binding ends
//! on an unknown delivery the hand is the person's again, and the answer's
//! own record keeps its words while that hand stands as it was given back.
//! The person's first answer to it is met once with what the crown may
//! already hold (`assistant_hand_caution`), and the crown's late report of
//! the words, before the person answered, answers the hand
//! (`assistant_hand_confirmed_late`). The person's own answer ends both.
use super::*;
use crate::server::mesophon::decisions::HandAuthority;
use crate::server::peer::{AssistantBind, AssistantRide, FromBoard};
use crate::server::person_hands::answers::{command_input, note_line};
use crate::server::person_hands::delivery::{
    assistant_name, assistant_request, AssistantLay, AssistantMove,
};
use mesimon_core::assistant::{CrownHand, HandReply};
use mesimon_core::person_hand::rule::{Act, Road};
use mesimon_core::person_hand::{
    is_author, is_change, AnswerInput, AssistantHandOrigin, HandOperation, HandReceipt,
    HandResponse, HandStatus, OpenHand,
};

const HANDS_OFF: &str =
    "the person has not let this assistant read or answer the crown's raised hands";
const NO_CROWN: &str = "this board has no crown; the person crowns a ticket at the Mac";
const NO_AGENT: &str = "the crown has no agent, so it has raised no hand";
const EXTERNAL: &str = "the crown's session is one the person runs outside the board";
const NO_HAND: &str = "the crown's own session has no open hand by that id";
const CHANGED: &str = "the hand changed since it was read; read the crown's hands again";
const NOT_OPEN: &str = "the hand takes no answer now: one is on its way, or it was answered";
const SETUP: &str = "a setup proposal is the person's to decide at the board";
const PLAIN: &str = "words alone: answered at the board";
pub(super) const PICTURE: &str = "holds a picture: answered at the board";
const WRONG_REPLY: &str = "that reply does not match the hand: a decision or a question takes \
                           answer, a step takes done, a notice takes acknowledge";
const NOT_OPTION: &str = "a decision's answer is one of its options, exactly as listed";
const NO_TEXT: &str = "done and acknowledge take no text";
const NOTE_PLACE: &str = "a note goes only with a decision's chosen option or a step's done";
const NOTE_LINE: &str = "a note is one readable line of at most 2048 bytes";
const BAD_WORDS: &str = "an answer is readable text of at most 8192 bytes";
const MARKER: &str = "an answer carries no picture and no attachment marker";
const COMMAND: &str = "words that begin with / and a command's name, or with !, would run a \
                       command in the crown's session, which only the person sends";
const ALREADY: &str = "an answer to that hand was already taken from an assistant; a hand takes \
                       one";
const NO_ASKER: &str = "the crown's agent is not where the hand was raised, and takes no answer \
                        to it now";
const WAITED: &str = "a hand is read and answered while the Mac is connected, and nothing was \
                      taken: the crown it was meant for may be another by now";

/// Why an answer ended undelivered, as the assistant reads it.
const DISCONNECTED: &str = "the assistant was disconnected";
const SWITCHED_OFF: &str = "the person turned off this assistant's answers to the crown's hands";
const CROWN_MOVED: &str = "the crown moved or was taken off before the answer was handed over";
const SEAT_CHANGED: &str =
    "another session took the crown's seat before the answer was handed over";
const PERSON_ANSWERED: &str = "the person answered this hand";
const HAND_GONE: &str = "the hand was lowered, withdrawn or raised anew before the answer was \
                         handed over";
const RESTARTED: &str = "this Mac restarted before the answer was handed over";
const INTERRUPTED: &str = "this Mac stopped before the answer was taken; nothing was sent";
const NOT_TAKEN: &str = "the crown's session took no words within a day";
const WAKE_FAILED: &str = "the crown's agent could not be woken, and the answer was not sent";
const WAKE_OVERTAKEN: &str = "other words took the crown's wake before the answer was handed over";
const UNKNOWN_BEHIND: &str = "an assistant's earlier answer to this hand may have reached the \
                              crown: it is the person's to answer at the board";
const MAY_HAVE: &str = "the crown may have these words; they are not sent again from here";

/// The words a step's `done` and a notice's `acknowledge` are kept under,
/// the person's own (`accept_hand_answers`).
const DONE: &str = "I’ve done it";
const ACKNOWLEDGE: &str = "Acknowledge";

/// The most an answer's text may be, the person's own bound.
const TEXT_MAX_BYTES: usize = 8192;
/// A day: how long an answer waits for the crown's session to take words.
const WAIT_MS: u64 = 24 * 60 * 60 * 1000;
/// The list's own budget, well inside one reply.
const LIST_MAX_BYTES: usize = 40 * 1024;
/// The most of an answer's words the person is shown in the caution.
const CAUTION_TEXT_MAX_BYTES: usize = 120;

/// Where an assistant's answer stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum HandStand {
    /// Taken, and off the hand: the hand is open at its revision.
    #[default]
    Waiting,
    /// Laid on the hand and going into the crown's session.
    Flying,
    /// The crown's session has the words, or a notice was acknowledged.
    Delivered,
    /// Handed over with no report of the words: gone in or not, this Mac
    /// cannot say.
    Unknown,
    Ended,
}

/// One answer an assistant gave a hand, beside its operation's record. Its
/// words are kept only until they are delivered or the answer ends; one that
/// came off its hand at an unknown delivery keeps them while the hand stands
/// as it was given back.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct HandAnswer {
    #[serde(default = "no_grant")]
    grant: BoardId,
    #[serde(default)]
    device: String,
    /// The assistant's operation, and the one the hand's response carries.
    #[serde(default)]
    op: Uuid,
    #[serde(default)]
    inner: Uuid,
    #[serde(default)]
    assistant: String,
    /// The assistant's name as the crown is told it.
    #[serde(default)]
    name: String,
    /// The crown ticket and its own session as the answer was taken.
    #[serde(default)]
    crown: ulid::Ulid,
    #[serde(default)]
    session: Uuid,
    #[serde(default)]
    hand: String,
    /// The hand's revision the answer stands on.
    #[serde(default)]
    revision: u64,
    /// The response's word: `answer`, `done`, `acknowledge`.
    #[serde(default)]
    kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    note: Option<String>,
    #[serde(default)]
    stand: HandStand,
    /// What it was taken under ended while its words were unconfirmed: no
    /// step of it is allowed again, whatever is turned back on.
    #[serde(default)]
    shut: bool,
    /// The crown's agent was woken for it, once.
    #[serde(default)]
    woke: bool,
    /// Its words came off the hand at an unknown delivery, the binding
    /// ended: `revision` is the hand's as it was given back to the person,
    /// and `key` the words' own, by which a late report of them is known.
    #[serde(default)]
    released: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key: Option<u64>,
    /// The person was told, at their own answer to the hand given back,
    /// that the crown may hold these words: the operation it was said to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cautioned: Option<Uuid>,
    #[serde(default)]
    at_ms: u64,
    #[serde(default)]
    message: String,
}

impl HandAnswer {
    fn origin(&self) -> AssistantHandOrigin {
        AssistantHandOrigin {
            grant: self.grant.to_hex(),
            device: self.device.clone(),
            assistant: self.assistant.clone(),
            name: self.name.clone(),
            operation: self.op,
        }
    }

    fn is(&self, origin: &AssistantHandOrigin) -> bool {
        self.op == origin.operation && self.grant.to_hex() == origin.grant
    }

    fn lay(&self) -> AssistantLay {
        AssistantLay {
            origin: self.origin(),
            operation: self.inner,
            ticket: self.crown,
            session: self.session,
            hand: self.hand.clone(),
            revision: self.revision,
            kind: self.kind.clone(),
            text: self.text.clone(),
            note: self.note.clone(),
        }
    }
}

/// A line on its way out and whether a picture was taken from it.
fn line_out(text: &str) -> (String, bool) {
    let stripped = mesimon_core::attachment::strip(text);
    let changed = stripped != text;
    (mesimon_core::text::scrub_text(&stripped).trim().to_string(), changed)
}

/// Lines on their way out and whether a picture was taken from them.
fn lines_out(text: &str) -> (String, bool) {
    let stripped = mesimon_core::attachment::strip(text);
    let changed = stripped != text;
    (outbound(&stripped), changed)
}

/// Why words an assistant sent for a hand are not taken, read off the
/// words alone: a picture's marker, a line that would run a command, a
/// control, a size.
fn words_refusal(text: &str) -> Option<&'static str> {
    if mesimon_core::attachment::strip(text) != text
        || !mesimon_core::attachment::references(text).is_empty()
    {
        return Some(MARKER);
    }
    if command_input(text) || text.lines().any(command_input) {
        return Some(COMMAND);
    }
    None
}

impl Daemon {
    fn hand_answers(&self) -> &Vec<HandAnswer> {
        &self.control.assistants.ops.stored.hand_answers
    }

    fn hand_answers_mut(&mut self) -> &mut Vec<HandAnswer> {
        &mut self.control.assistants.ops.stored.hand_answers
    }

    fn hand_answer_at(&self, origin: &AssistantHandOrigin) -> Option<usize> {
        self.hand_answers().iter().position(|a| a.is(origin))
    }

    /// The crown's ticket and its own session, or why an assistant reads
    /// and answers no hand now.
    fn assistant_hands_seat(&self) -> Result<(ulid::Ulid, Uuid), (Refusal, &'static str)> {
        let Some(t) = self.board.crown_holder() else {
            return Err((Refusal::Seat, NO_CROWN));
        };
        let Some(rec) = self.board.seat_or_corpse(SeatKey::primary(t.id)) else {
            return Err((Refusal::Seat, NO_AGENT));
        };
        if rec.observe_only() {
            return Err((Refusal::Seat, EXTERNAL));
        }
        Ok((t.id, rec.id))
    }

    /// The open hand `id` the crown's own session raised.
    fn assistant_own_hand(&self, crown: ulid::Ulid, session: Uuid, id: &str) -> Option<&OpenHand> {
        self.board
            .ticket(crown)?
            .open_hands
            .iter()
            .find(|h| h.id == id && is_author(&h.by, session))
    }

    /// Whether an answer of an assistant's stands on hand `h` and is not
    /// over: waiting or going in.
    fn assistant_hand_held(&self, crown: ulid::Ulid, h: &OpenHand) -> bool {
        self.hand_answers().iter().any(|a| {
            a.crown == crown
                && a.hand == h.id
                && matches!(a.stand, HandStand::Waiting | HandStand::Flying)
        })
    }

    /// An assistant's answer of unknown delivery came off hand `h` as its
    /// binding ended, and the hand is as it was given back: the crown may
    /// hold those words, so no assistant answers it again. The person's
    /// own answer, or the crown's raising it anew, moves the revision on.
    fn assistant_hand_unknown_behind(&self, crown: ulid::Ulid, h: &OpenHand) -> bool {
        self.hand_answers()
            .iter()
            .any(|a| a.crown == crown && a.hand == h.id && a.released && a.revision == h.revision)
    }

    // ---- reading ---------------------------------------------------------

    /// One hand as an assistant reads it, built field by field.
    fn assistant_hand_row(&self, crown: ulid::Ulid, h: &OpenHand) -> CrownHand {
        let (reason, mut pictures) = line_out(&h.reason);
        let mut row = CrownHand {
            id: outbound_line(&h.id),
            revision: h.revision,
            reason,
            raised_ms: h.at_ms,
            ..Default::default()
        };
        row.status = match h.status {
            HandStatus::Open | HandStatus::Unset => "open",
            HandStatus::Waiting => "waiting_on_crown",
            _ => "answer_on_its_way",
        }
        .into();
        let Some(ask) = &h.ask else {
            (row.kind, row.why_not, row.pictures_removed) =
                ("plain".into(), PLAIN.into(), pictures);
            return row;
        };
        if is_change(h) {
            (row.kind, row.why_not) = ("setup_proposal".into(), SETUP.into());
            row.pictures_removed = pictures;
            return row;
        }
        row.kind = outbound_line(&ask.kind);
        let (why, cut) = lines_out(&ask.why);
        row.why = why;
        pictures |= cut;
        row.url = ask.url.as_ref().or(ask.context_url.as_ref()).map(|u| outbound_line(u));
        // A choice, a recommendation or a command a picture was taken from
        // is not the one the crown offered: the field is left out, and the
        // hand is the person's to answer.
        let options: Vec<(String, bool)> = ask.options.iter().map(|o| line_out(o)).collect();
        let recommend = ask.recommend.as_deref().map(line_out);
        let (detail, detail_cut) = lines_out(&h.detail);
        let command = line_out(&h.command);
        let mut pictured = false;
        if options.iter().any(|(_, cut)| *cut) {
            pictured = true;
        } else {
            row.options = options.into_iter().map(|(o, _)| o).collect();
        }
        match recommend {
            Some((_, true)) => pictured = true,
            Some((r, false)) => row.recommend = Some(r),
            None => {}
        }
        if command.1 {
            pictured = true;
        } else {
            row.has_command = !command.0.is_empty();
        }
        row.detail_bytes = detail.len() as u64;
        row.pictures_removed = pictures | detail_cut | pictured;
        if pictured {
            row.why_not = PICTURE.into();
        } else if self.assistant_hand_unknown_behind(crown, h) {
            row.why_not = UNKNOWN_BEHIND.into();
        } else if self.assistant_hand_held(crown, h) || row.status != "open" {
            if row.status == "open" {
                row.status = "answer_on_its_way".into();
            }
            row.why_not = NOT_OPEN.into();
        } else {
            let offered = match self.hand_rule(crown, h) {
                mesimon_core::person_hand::rule::Hand::Ask(f) => f.assistant_replies(),
                mesimon_core::person_hand::rule::Hand::Change(_) => Default::default(),
            };
            row.replies = [
                (Act::Answer, HandReply::Answer),
                (Act::Done, HandReply::Done),
                (Act::Acknowledge, HandReply::Acknowledge),
            ]
            .into_iter()
            .filter(|(act, _)| offered.has(*act))
            .map(|(_, reply)| reply)
            .collect();
            if row.replies.is_empty() {
                row.why_not = NOT_OPEN.into();
            }
        }
        row
    }

    /// `crown_hands`: the open hands the crown's own session raised.
    pub(in crate::server) fn assistant_crown_hands(&mut self, by: &Principal) -> wire::Reply {
        let crown = self.board.crown_holder().map(|t| t.id);
        let resource = Resource::Ticket { id: crown.unwrap_or_default() };
        if authorize(by, &Action::ReadCrownHand, &resource).denied() {
            return wire::Reply::refused(Refusal::SwitchOff, HANDS_OFF);
        }
        let (crown, session) = match self.assistant_hands_seat() {
            Ok(found) => found,
            Err((reason, message)) => return wire::Reply::refused(reason, message),
        };
        let mut hands = Vec::new();
        let (mut used, mut omitted) = (0, 0);
        let own = self
            .board
            .ticket(crown)
            .into_iter()
            .flat_map(|t| t.open_hands.iter())
            .filter(|h| is_author(&h.by, session));
        for h in own {
            let row = self.assistant_hand_row(crown, h);
            let size = serde_json::to_vec(&row).map_or(usize::MAX, |b| b.len());
            if omitted > 0 || used + size > LIST_MAX_BYTES {
                omitted += 1;
                continue;
            }
            used += size;
            hands.push(row);
        }
        self.feed.board("assistant", "assistant_hands_read", Some(crown));
        wire::Reply::CrownHands { at: mesimon_core::clock::now_ms(), hands, omitted }
    }

    /// `crown_hand`: one of those hands' detail and a step's command.
    pub(in crate::server) fn assistant_crown_hand(
        &mut self,
        by: &Principal,
        hand: &str,
        revision: u64,
    ) -> wire::Reply {
        let crown = self.board.crown_holder().map(|t| t.id);
        let resource = Resource::Ticket { id: crown.unwrap_or_default() };
        if authorize(by, &Action::ReadCrownHand, &resource).denied() {
            return wire::Reply::refused(Refusal::SwitchOff, HANDS_OFF);
        }
        let (crown, session) = match self.assistant_hands_seat() {
            Ok(found) => found,
            Err((reason, message)) => return wire::Reply::refused(reason, message),
        };
        let Some(h) = self.assistant_own_hand(crown, session, hand) else {
            return wire::Reply::refused(Refusal::NotFound, NO_HAND);
        };
        if h.revision != revision {
            return wire::Reply::refused(Refusal::Conflict, CHANGED);
        }
        // A setup proposal's body is the person's alone.
        if is_change(h) || h.ask.is_none() {
            return wire::Reply::CrownHand {
                hand: outbound_line(&h.id),
                revision,
                detail: String::new(),
                command: String::new(),
                pictures_removed: false,
            };
        }
        let (detail, cut) = lines_out(&h.detail);
        let (command, pictured) = line_out(&h.command);
        let reply = wire::Reply::CrownHand {
            hand: outbound_line(&h.id),
            revision,
            detail,
            command: if pictured { String::new() } else { command },
            pictures_removed: cut || pictured,
        };
        self.feed.board("assistant", "assistant_hand_read", Some(crown));
        reply
    }

    // ---- answering -------------------------------------------------------

    /// `answer_hand`: the person's answer to one of the crown's own hands,
    /// passed on by an assistant. Taken here, laid on the hand only as the
    /// crown's session takes it.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::server) fn assistant_answer_hand(
        &mut self,
        g: &AssistantGrant,
        by: &Principal,
        id: Uuid,
        hand: &str,
        revision: u64,
        reply: HandReply,
        text: &str,
        note: Option<&str>,
    ) -> wire::Reply {
        if self.control.assistants.ops.barred {
            return unavailable(BARRED);
        }
        // The switch before anything else is said, an earlier answer's
        // standing included.
        let crown = self.board.crown_holder().map(|t| t.id);
        let resource = Resource::Ticket { id: crown.unwrap_or_default() };
        if authorize(by, &Action::AnswerCrownHand, &resource).denied() {
            return wire::Reply::refused(Refusal::SwitchOff, HANDS_OFF);
        }
        let invalid = |why: &str| wire::Reply::refused(Refusal::Invalid, why);
        let note = note.map(str::trim).filter(|n| !n.is_empty());
        // The words, read off themselves: both the answer and its note.
        if text.len() > TEXT_MAX_BYTES || mesimon_core::text::scrub_lines(text) != text {
            return invalid(BAD_WORDS);
        }
        if let Some(why) = words_refusal(text).or(note.and_then(words_refusal)) {
            return invalid(why);
        }
        if note.is_some_and(|n| !note_line(n)) {
            return invalid(NOTE_LINE);
        }
        match reply {
            HandReply::Answer if text.trim().is_empty() => return invalid(BAD_WORDS),
            HandReply::Done | HandReply::Acknowledge if !text.is_empty() => {
                return invalid(NO_TEXT)
            }
            HandReply::Acknowledge if note.is_some() => return invalid(NOTE_PLACE),
            _ => {}
        }
        let print = print_of(&("answer_hand", hand, revision, reply, text, note));
        self.assistant_hand_answers_settle();
        if let Some(reply) = self.assistant_op_replay(g.id, id, Asked::AnswerHand, &print) {
            return reply;
        }
        if let Some(reply) =
            self.assistant_op_record(g, id, Asked::AnswerHand, &print, crown).refusal()
        {
            return reply;
        }
        let (crown, session) = match self.assistant_hands_seat() {
            Ok(found) => found,
            Err((reason, message)) => return self.assistant_op_refuse(g.id, id, reason, message),
        };
        let Some(h) = self.assistant_own_hand(crown, session, hand).cloned() else {
            return self.assistant_op_refuse(g.id, id, Refusal::NotFound, NO_HAND);
        };
        if h.revision != revision {
            return self.assistant_op_refuse(g.id, id, Refusal::Conflict, CHANGED);
        }
        if is_change(&h) {
            return self.assistant_op_refuse(g.id, id, Refusal::Invalid, SETUP);
        }
        let Some(ask) = h.ask.clone() else {
            return self.assistant_op_refuse(g.id, id, Refusal::Invalid, PLAIN);
        };
        let row = self.assistant_hand_row(crown, &h);
        if row.why_not == PICTURE {
            return self.assistant_op_refuse(g.id, id, Refusal::Invalid, PICTURE);
        }
        if self.assistant_hand_unknown_behind(crown, &h) {
            return self.assistant_op_refuse(g.id, id, Refusal::Conflict, UNKNOWN_BEHIND);
        }
        if self.assistant_hand_held(crown, &h) {
            return self.assistant_op_refuse(g.id, id, Refusal::Conflict, ALREADY);
        }
        // The hand rule's word on this reply, by the assistant's own road.
        let act = match reply {
            HandReply::Answer => Act::Answer,
            HandReply::Done => Act::Done,
            HandReply::Acknowledge => Act::Acknowledge,
        };
        if self.hand_rule(crown, &h).reply_refusal(Road::Assistant, Some(act)).is_some() {
            let (reason, why) = if h.status == HandStatus::Open {
                (Refusal::Invalid, WRONG_REPLY)
            } else {
                (Refusal::Conflict, NOT_OPEN)
            };
            return self.assistant_op_refuse(g.id, id, reason, why);
        }
        let words = match (reply, ask.kind.as_str()) {
            (HandReply::Answer, "decision") if !ask.options.iter().any(|o| o == text) => {
                return self.assistant_op_refuse(g.id, id, Refusal::Invalid, NOT_OPTION);
            }
            (HandReply::Answer, "decision") => text,
            (HandReply::Answer, _) if note.is_some() => {
                return self.assistant_op_refuse(g.id, id, Refusal::Invalid, NOTE_PLACE);
            }
            (HandReply::Answer, _) => text,
            (HandReply::Done, _) => DONE,
            (HandReply::Acknowledge, _) => ACKNOWLEDGE,
        };
        let name = outbound_line(&g.name);
        let answer = HandAnswer {
            grant: g.id,
            device: g.device.to_hex(),
            op: id,
            inner: Uuid::new_v4(),
            assistant: g.assistant.clone(),
            name,
            crown,
            session,
            hand: h.id.clone(),
            revision,
            kind: reply.word().into(),
            text: words.into(),
            note: note.map(str::to_owned),
            stand: HandStand::Waiting,
            shut: false,
            woke: false,
            released: false,
            key: None,
            cautioned: None,
            at_ms: mesimon_core::clock::now_ms(),
            message: String::new(),
        };
        // A notice is acknowledged here and now: it closes, nothing is
        // typed and no agent is woken for it.
        if reply == HandReply::Acknowledge {
            return self.assistant_acknowledge(g, by, answer);
        }
        // Where the crown's agent sleeps or has exited, taking the answer
        // is waking it: the starts switch and the ticket's own policy, or
        // nothing is kept.
        let asleep = self.board.session(session).is_none_or(|s| !s.state.has_pane());
        if asleep {
            if let Some((reason, why)) = self.assistant_wake_refusal(by, crown) {
                return self.assistant_op_refuse(g.id, id, reason, why);
            }
        } else if self.answer_recipient(crown, &h, false).is_none() {
            return self.assistant_op_refuse(g.id, id, Refusal::Seat, NO_ASKER);
        }
        self.hand_answers_mut().push(answer);
        if !self.assistant_ops_save() {
            self.hand_answers_mut().retain(|a| !(a.grant == g.id && a.op == id));
            return self.assistant_op_refuse(g.id, id, Refusal::Failed, UNSAVED);
        }
        self.feed.board_outcome(
            "assistant",
            "assistant_hand_answer_received",
            Some(crown),
            "waiting",
        );
        // Handed over now where the crown's session takes words now.
        self.drain_hand_answers();
        self.broadcast();
        self.assistant_op_reply(g.id, id)
    }

    /// A notice acknowledged for the person: the hand closes with the
    /// assistant named, in one save.
    fn assistant_acknowledge(
        &mut self,
        g: &AssistantGrant,
        by: &Principal,
        mut answer: HandAnswer,
    ) -> wire::Reply {
        let (crown, id) = (answer.crown, answer.op);
        let now = mesimon_core::clock::now_ms();
        let Some(mut hands) = self.board.ticket(crown).map(|t| t.person_hands()) else {
            return self.assistant_op_refuse(g.id, id, Refusal::NotFound, NO_HAND);
        };
        let open = |h: &OpenHand| {
            h.id == answer.hand && h.revision == answer.revision && h.status == HandStatus::Open
        };
        let Some(at) = hands.open_hands.iter().position(open) else {
            return self.assistant_op_refuse(g.id, id, Refusal::Conflict, CHANGED);
        };
        let h = &mut hands.open_hands[at];
        let receipt = HandReceipt {
            status: "acknowledged".into(),
            route: "person".into(),
            ..Default::default()
        };
        h.details.responses.push(HandResponse {
            paired: None,
            assistant: Some(answer.origin()),
            kind: answer.kind.clone(),
            text: answer.text.clone(),
            operation: answer.inner,
            revision: answer.revision,
            recipient: None,
            position: 0,
            queued_ms: now,
            frame: None,
            pane: None,
            note: None,
            wire_key: None,
            sent_ms: None,
        });
        h.details.operations.push(HandOperation {
            operation: answer.inner,
            request: assistant_request(&answer.origin(), &answer.hand),
            receipt,
        });
        h.details.revision += 1;
        h.details.status = HandStatus::Acknowledged;
        hands.close(at, by.note_author(), now);
        (answer.stand, answer.text) = (HandStand::Delivered, String::new());
        self.hand_answers_mut().push(answer);
        if !self.assistant_ops_save() {
            self.hand_answers_mut().retain(|a| !(a.grant == g.id && a.op == id));
            return self.assistant_op_refuse(g.id, id, Refusal::Failed, UNSAVED);
        }
        if self.save_person_hands(crown, hands).is_err() {
            self.hand_answers_mut().retain(|a| !(a.grant == g.id && a.op == id));
            return self.assistant_op_refuse(g.id, id, Refusal::Failed, UNSAVED);
        }
        self.feed.board_outcome("assistant", "assistant_hand_acknowledged", Some(crown), "applied");
        self.broadcast();
        self.assistant_op_reply(g.id, id)
    }

    /// What a letter that waited at the relay is answered: a hand is read
    /// and answered live or not at all.
    pub(in crate::server) fn assistant_hand_waited() -> wire::Reply {
        wire::Reply::Unavailable { message: WAITED.into() }
    }

    // ---- the binding, read at every step ---------------------------------

    /// Why answer `a` goes no further. Everything it was taken under is
    /// read as it stands now: the grant, its switch, the crown and its own
    /// session, and for a wake still to be made (`wake`) the start it needs.
    fn assistant_hand_binding(&self, a: &HandAnswer, wake: bool) -> Option<&'static str> {
        let device = self
            .control
            .assistants
            .stored
            .grants
            .iter()
            .find(|g| g.id == a.grant && g.device.to_hex() == a.device)
            .map(|g| g.device);
        let Some(by) = device.and_then(|device| self.assistant_principal(a.grant, device)) else {
            return Some(DISCONNECTED);
        };
        if authorize(&by, &Action::AnswerCrownHand, &Resource::Ticket { id: a.crown }).denied() {
            return Some(SWITCHED_OFF);
        }
        if !self.board.is_crowned(a.crown) {
            return Some(CROWN_MOVED);
        }
        let primary = self.board.seat_or_corpse(SeatKey::primary(a.crown)).map(|s| s.id);
        if primary != Some(a.session) {
            return Some(SEAT_CHANGED);
        }
        if wake {
            return self.assistant_wake_refusal(&by, a.crown).map(|(_, why)| why);
        }
        None
    }

    /// Whether the delivery of a response with this assistant origin may go
    /// on from here: only while its answer is going in and everything it
    /// was taken under still stands. Anything else is revoked, for good.
    pub(in crate::server) fn assistant_hand_authority(
        &self,
        origin: &AssistantHandOrigin,
    ) -> HandAuthority {
        let standing = self.hand_answers().iter().find(|a| a.is(origin)).is_some_and(|a| {
            a.stand == HandStand::Flying
                && !a.shut
                && self.assistant_hand_binding(a, false).is_none()
        });
        if standing {
            HandAuthority::Allowed
        } else {
            HandAuthority::Revoked
        }
    }

    /// The answers that wait off their hands, oldest first.
    pub(in crate::server) fn assistant_lays(&self) -> Vec<AssistantLay> {
        let mut waiting: Vec<&HandAnswer> =
            self.hand_answers().iter().filter(|a| a.stand == HandStand::Waiting).collect();
        waiting.sort_by_key(|a| a.at_ms);
        waiting.into_iter().map(HandAnswer::lay).collect()
    }

    /// The waiting answer `origin` names, where everything it was taken
    /// under still stands. `Err` says why not; `Ok(None)` is no such answer.
    pub(in crate::server) fn assistant_lay(
        &self,
        origin: &AssistantHandOrigin,
    ) -> Result<Option<AssistantLay>, &'static str> {
        let Some(a) =
            self.hand_answers().iter().find(|a| a.is(origin) && a.stand == HandStand::Waiting)
        else {
            return Ok(None);
        };
        match self.assistant_hand_binding(a, false) {
            Some(why) => Err(why),
            None => Ok(Some(a.lay())),
        }
    }

    /// Why the waiting answer `origin` names goes no further now.
    pub(in crate::server) fn assistant_lay_refusal(
        &self,
        origin: &AssistantHandOrigin,
        wake: bool,
    ) -> Option<&'static str> {
        let a = self.hand_answers().iter().find(|a| a.is(origin))?;
        self.assistant_hand_binding(a, wake)
    }

    /// An unknown delivery of this origin the person may send again: its
    /// binding never ended and stands now.
    pub(in crate::server) fn assistant_hand_resendable(
        &self,
        origin: &AssistantHandOrigin,
    ) -> bool {
        self.hand_answers().iter().find(|a| a.is(origin)).is_some_and(|a| {
            a.stand == HandStand::Unknown
                && !a.shut
                && self.assistant_hand_binding(a, false).is_none()
        })
    }

    /// An unknown delivery of this origin that goes no further: its
    /// binding ended, or no record of it is kept. Never one still going in.
    fn assistant_hand_stranded(&self, origin: &AssistantHandOrigin) -> bool {
        match self.hand_answers().iter().find(|a| a.is(origin)) {
            None => true,
            Some(a) => match a.stand {
                HandStand::Waiting | HandStand::Flying => false,
                HandStand::Unknown => a.shut || self.assistant_hand_binding(a, false).is_some(),
                HandStand::Delivered | HandStand::Ended => true,
            },
        }
    }

    /// The delivery moved the answer `origin` names.
    pub(in crate::server) fn assistant_hand_move(
        &mut self,
        origin: &AssistantHandOrigin,
        to: AssistantMove,
    ) {
        let Some(at) = self.hand_answer_at(origin) else { return };
        // A daemon just started knows no binding to have ended.
        let ended = self
            .assistant_bindings_read()
            .then(|| self.assistant_hand_binding(&self.hand_answers()[at], false))
            .flatten();
        let a = &mut self.hand_answers_mut()[at];
        let crown = a.crown;
        let outcome = match to {
            AssistantMove::Fly => {
                (a.stand, a.message) = (HandStand::Flying, String::new());
                "sending"
            }
            // Its words came back unsent. Where what it was taken under has
            // ended meanwhile, it is over.
            AssistantMove::Wait(_) if a.shut || ended.is_some() => {
                a.stand = HandStand::Ended;
                if !a.shut || a.message.is_empty() {
                    a.message = ended.unwrap_or(SWITCHED_OFF).into();
                }
                (a.text, a.note) = (String::new(), None);
                "unsent"
            }
            AssistantMove::Wait(revision) => {
                (a.stand, a.revision) = (HandStand::Waiting, revision);
                "waiting"
            }
            AssistantMove::Delivered => {
                (a.stand, a.message) = (HandStand::Delivered, String::new());
                (a.text, a.note) = (String::new(), None);
                "delivered"
            }
            AssistantMove::Unknown => {
                (a.stand, a.message) = (HandStand::Unknown, MAY_HAVE.into());
                a.shut |= ended.is_some();
                "unknown"
            }
            AssistantMove::End(why) => {
                a.stand = HandStand::Ended;
                // Why it ended was said where its binding did (`shut`).
                if !why.is_empty() {
                    a.message = why;
                } else if !a.shut || a.message.is_empty() {
                    a.message = ended.unwrap_or(SWITCHED_OFF).into();
                }
                (a.text, a.note) = (String::new(), None);
                "unsent"
            }
        };
        self.assistant_ops_save();
        self.feed.board_outcome("assistant", "assistant_hand_answer", Some(crown), outcome);
    }

    /// A waiting answer ends, for `why`: nothing of it was laid or sent.
    pub(in crate::server) fn assistant_lay_end(&mut self, origin: &AssistantHandOrigin, why: &str) {
        let Some(at) = self.hand_answer_at(origin) else { return };
        if self.hand_answers()[at].stand != HandStand::Waiting {
            return;
        }
        self.assistant_hand_expire(at, why);
        self.assistant_ops_save();
        self.broadcast();
    }

    /// The answer at `at` ends for `why`, and a wake that was its own is
    /// not made. The caller saves.
    fn assistant_hand_expire(&mut self, at: usize, why: &str) {
        let a = &mut self.hand_answers_mut()[at];
        (a.stand, a.message) = (HandStand::Ended, why.into());
        (a.text, a.note) = (String::new(), None);
        let (key, crown) = ((a.grant, a.op), a.crown);
        self.pending_resumes.retain(|r| {
            !r.assistant.as_ref().is_some_and(|ride| ride.key() == Some(key) && ride.own_wake)
        });
        self.feed.board_outcome("assistant", "assistant_hand_answer", Some(crown), "unsent");
    }

    /// Why a waiting answer's hand no longer takes it, where it does not:
    /// the person answered, or the hand is gone.
    pub(in crate::server) fn assistant_lay_stale(
        &self,
        lay: &AssistantLay,
    ) -> Option<&'static str> {
        let hand = self.assistant_own_hand(lay.ticket, lay.session, &lay.hand);
        match hand {
            Some(h) if h.revision == lay.revision && h.status == HandStatus::Open => None,
            Some(h) if h.responses.last().is_some_and(|r| r.assistant.is_none()) => {
                Some(PERSON_ANSWERED)
            }
            // Closed by the person's own answer, or simply gone.
            None if self.board.ticket(lay.ticket).is_some_and(|t| {
                t.closed_hands.iter().any(|c| {
                    c.hand.id == lay.hand
                        && c.hand.responses.last().is_some_and(|r| r.assistant.is_none())
                })
            }) =>
            {
                Some(PERSON_ANSWERED)
            }
            _ => Some(HAND_GONE),
        }
    }

    // ---- the wake --------------------------------------------------------

    /// The crown's agent sleeps or has exited, and answer `lay` waits for
    /// it: woken once, as the assistant's own start, with the start read
    /// again here and where a wake that waits for its worktree is replayed.
    pub(in crate::server) fn assistant_hand_wake(&mut self, lay: &AssistantLay) {
        let Some(at) = self.hand_answer_at(&lay.origin) else { return };
        let a = self.hand_answers()[at].clone();
        if let Some(why) = self.assistant_hand_binding(&a, true) {
            return self.assistant_lay_end(&lay.origin, why);
        }
        let Some(rec) = self.board.session(a.session) else {
            return self.assistant_lay_end(&lay.origin, SEAT_CHANGED);
        };
        let on_root = std::path::Path::new(&self.wake_cwd(rec)) == self.paths.repo_root;
        if rec.codex_stopping
            || self.pending_resumes.iter().any(|r| r.session == a.session)
            || self.queued.iter().any(|q| q.key() == rec.seat_key())
            || (on_root && !self.root_quiet())
        {
            return;
        }
        if a.woke {
            return self.assistant_lay_end(&lay.origin, WAKE_FAILED);
        }
        self.hand_answers_mut()[at].woke = true;
        self.assistant_ops_save();
        match self.resume_session_for(a.session, false, false, ResumeCause::ParkedWake) {
            Response::Err { .. } | Response::NeedsConfirm { .. } => {
                self.assistant_lay_end(&lay.origin, WAKE_FAILED);
            }
            resp => {
                // A wake parked behind its worktree is this answer's own:
                // the replay reads everything again before it is made.
                if matches!(resp, Response::Provisioning) {
                    let device = self
                        .control
                        .assistants
                        .stored
                        .grants
                        .iter()
                        .find(|g| g.id == a.grant)
                        .map(|g| g.device);
                    if let (Some(device), Some(r)) = (
                        device,
                        self.pending_resumes
                            .iter_mut()
                            .find(|r| r.session == a.session && r.assistant.is_none()),
                    ) {
                        r.assistant = Some(AssistantRide {
                            from: FromBoard {
                                name: a.name.clone(),
                                path: String::new(),
                                words: String::new(),
                                reply: false,
                                assistant: Some(AssistantBind {
                                    grant: a.grant,
                                    device,
                                    op: a.op,
                                    session: a.session,
                                    handle: String::new(),
                                }),
                            },
                            own_wake: true,
                        });
                    }
                }
                self.feed.board("assistant", "assistant_hand_woke_crown", Some(a.crown));
            }
        }
    }

    /// Whether `key` names a hand's answer, and no ask of the crown.
    pub(super) fn assistant_hand_keyed(&self, key: (BoardId, Uuid)) -> bool {
        self.hand_answers().iter().any(|a| (a.grant, a.op) == key)
    }

    /// A wake that waited for its worktree is about to be made for the
    /// answer `key` names: why it is not, the answer ended, or `None`.
    pub(super) fn assistant_hand_ride_refused(
        &mut self,
        key: (BoardId, Uuid),
    ) -> Option<&'static str> {
        let at = self.hand_answers().iter().position(|a| (a.grant, a.op) == key)?;
        let a = self.hand_answers()[at].clone();
        if a.stand != HandStand::Waiting {
            return Some(HAND_GONE);
        }
        let why = self.assistant_hand_binding(&a, true)?;
        self.assistant_hand_expire(at, why);
        self.assistant_ops_save();
        self.broadcast();
        Some(why)
    }

    /// The wake made for the answer `key` names was not made, or other
    /// words took it: the answer ends.
    pub(super) fn assistant_hand_ride_ended(&mut self, key: (BoardId, Uuid), failed: bool) {
        let waiting = |a: &HandAnswer| (a.grant, a.op) == key && a.stand == HandStand::Waiting;
        let Some(at) = self.hand_answers().iter().position(waiting) else { return };
        self.assistant_hand_expire(at, if failed { WAKE_FAILED } else { WAKE_OVERTAKEN });
        self.assistant_ops_save();
        self.broadcast();
    }

    /// The wake for the answer `ride` names waits for the main checkout
    /// instead: it is made from the tick once that is quiet, read again.
    pub(in crate::server) fn assistant_hand_rewake(&mut self, ride: &AssistantRide) -> bool {
        let Some(key) = ride.key() else { return false };
        let Some(a) = self.hand_answers_mut().iter_mut().find(|a| (a.grant, a.op) == key) else {
            return false;
        };
        a.woke = false;
        self.assistant_ops_save();
        true
    }

    // ---- endings ---------------------------------------------------------

    /// What moved under the answers is put right: a waiting one whose
    /// binding ended, whose hand the person answered or that waited a day
    /// ends; one going in or of unknown delivery whose binding ended is
    /// shut for good, and the delivery takes back what it still can.
    pub(in crate::server) fn assistant_hand_answers_settle(&mut self) -> bool {
        // Nothing is judged before Remote Control has read its identity.
        if self.hand_answers().is_empty() || !self.assistant_bindings_read() {
            return false;
        }
        let now = mesimon_core::clock::now_ms();
        let kept: Vec<(BoardId, Uuid)> =
            self.control.assistants.ops.stored.ops.iter().map(|o| (o.grant, o.id)).collect();
        let before = self.hand_answers().len();
        self.hand_answers_mut().retain(|a| kept.contains(&(a.grant, a.op)));
        let mut changed = self.hand_answers().len() != before;
        let mut shut = false;
        for at in 0..self.hand_answers().len() {
            let a = self.hand_answers()[at].clone();
            match a.stand {
                HandStand::Waiting => {
                    let why = self
                        .assistant_hand_binding(&a, false)
                        .or_else(|| self.assistant_lay_stale(&a.lay()))
                        .or((now.saturating_sub(a.at_ms) >= WAIT_MS).then_some(NOT_TAKEN));
                    if let Some(why) = why {
                        self.assistant_hand_expire(at, why);
                        changed = true;
                    }
                }
                HandStand::Flying | HandStand::Unknown
                    if !a.shut && self.assistant_hand_binding(&a, false).is_some() =>
                {
                    self.hand_answers_mut()[at].shut = true;
                    shut |= a.stand == HandStand::Flying;
                    changed = true;
                }
                _ => {}
            }
        }
        if changed {
            self.assistant_ops_save();
        }
        if shut {
            // Its words still this Mac's to hold back are held now.
            self.drain_hand_answers();
        }
        // The net under every write that closes a hand past its own save.
        let mut crowns: Vec<ulid::Ulid> =
            self.hand_answers().iter().filter(|a| a.released).map(|a| a.crown).collect();
        crowns.dedup();
        for crown in crowns {
            self.assistant_hand_words_settle(crown);
        }
        self.assistant_hands_release() || changed
    }

    /// The grant's answers end (`None`: every grant's): the switch went
    /// off, the assistant was disconnected, Remote Control was turned off
    /// or bound anew. Said at the event, with the tick as the net under it.
    pub(in crate::server) fn assistant_hand_answers_close(
        &mut self,
        grant: Option<BoardId>,
        off: bool,
    ) {
        let why = if off { SWITCHED_OFF } else { DISCONNECTED };
        let mut changed = false;
        let mut flying = false;
        for at in 0..self.hand_answers().len() {
            let a = &self.hand_answers()[at];
            if grant.is_some_and(|g| g != a.grant) {
                continue;
            }
            match a.stand {
                HandStand::Waiting => {
                    self.assistant_hand_expire(at, why);
                    changed = true;
                }
                HandStand::Flying | HandStand::Unknown if !a.shut => {
                    flying |= a.stand == HandStand::Flying;
                    let a = &mut self.hand_answers_mut()[at];
                    (a.shut, a.message) = (true, why.into());
                    changed = true;
                }
                _ => {}
            }
        }
        if changed {
            self.assistant_ops_save();
        }
        if flying {
            self.drain_hand_answers();
        }
        self.assistant_hands_release();
    }

    /// The crown moved or was taken off: every answer was for that crown.
    pub(in crate::server) fn assistant_hand_answers_crown_left(&mut self) {
        let mut changed = false;
        let mut flying = false;
        for at in 0..self.hand_answers().len() {
            let a = &self.hand_answers()[at];
            match a.stand {
                HandStand::Waiting => {
                    self.assistant_hand_expire(at, CROWN_MOVED);
                    changed = true;
                }
                HandStand::Flying | HandStand::Unknown if !a.shut => {
                    flying |= a.stand == HandStand::Flying;
                    let a = &mut self.hand_answers_mut()[at];
                    (a.shut, a.message) = (true, CROWN_MOVED.into());
                    changed = true;
                }
                _ => {}
            }
        }
        if changed {
            self.assistant_ops_save();
        }
        if flying {
            self.drain_hand_answers();
        }
        self.assistant_hands_release();
    }

    /// At start: an answer that waited is over, never handed over by a Mac
    /// that restarted under it; one that was going in may be with the
    /// crown, and is said so. `true` when anything changed.
    pub(super) fn assistant_hand_answers_restart(&mut self) -> bool {
        let mut changed = false;
        for at in 0..self.hand_answers().len() {
            let a = self.hand_answers()[at].clone();
            match a.stand {
                HandStand::Waiting => {
                    self.assistant_hand_expire(at, RESTARTED);
                    changed = true;
                }
                HandStand::Flying => {
                    // Laid on the hand or not: the response is the record.
                    let laid = self.board.ticket(a.crown).is_some_and(|t| {
                        t.open_hands
                            .iter()
                            .chain(t.closed_hands.iter().map(|c| &c.hand))
                            .any(|h| h.responses.iter().any(|r| r.operation == a.inner))
                    });
                    if laid {
                        let a = &mut self.hand_answers_mut()[at];
                        (a.stand, a.message) = (HandStand::Unknown, MAY_HAVE.into());
                    } else {
                        self.assistant_hand_expire(at, RESTARTED);
                    }
                    changed = true;
                }
                _ => {}
            }
        }
        changed
    }

    /// Every open hand left at an unknown delivery by an assistant's answer
    /// that can go no further (its binding ended, or no record of it is
    /// kept) is the person's again: every attempt of that answer comes off
    /// it, and it is open at a new revision. Nothing unconfirmed of an
    /// assistant's stays on a hand past the end of what it was taken under.
    /// The crown may hold the words: the answer's own record still says so
    /// and keeps them while the hand stands as it was given back, and no
    /// assistant answers that hand until its revision moves on.
    pub(in crate::server) fn assistant_hands_release(&mut self) -> bool {
        // Judged only by a ledger that was read and reads, and only once
        // Remote Control has read its identity this daemon life: before
        // that, or where the file is a newer build's, nothing is known to
        // have ended.
        let ops = &self.control.assistants.ops;
        if !ops.started || ops.barred || !ops.identity_read {
            return false;
        }
        let stranded = |d: &Self, h: &OpenHand| {
            h.status == HandStatus::DeliveryUnknown
                && h.responses
                    .last()
                    .and_then(|r| r.assistant.as_ref())
                    .is_some_and(|by| d.assistant_hand_stranded(by))
        };
        let tickets: Vec<ulid::Ulid> = self
            .board
            .tickets
            .iter()
            .filter(|t| t.open_hands.iter().any(|h| stranded(self, h)))
            .map(|t| t.id)
            .collect();
        let mut released = false;
        for ticket in tickets {
            let Some(t) = self.board.ticket(ticket) else { continue };
            let mut hands = t.person_hands();
            let mut given_back = Vec::new();
            for at in 0..hands.open_hands.len() {
                if !stranded(self, &hands.open_hands[at]) {
                    continue;
                }
                let h = &hands.open_hands[at];
                let by = h.responses.last().and_then(|r| r.assistant.clone());
                let last = h.responses.last().map(|r| r.operation);
                let key = last
                    .and_then(|op| self.batch(ticket, op))
                    .map(|b| mesimon_core::crownact::words_key(&b.words));
                let h = &mut hands.open_hands[at];
                let gone: Vec<Uuid> = h
                    .responses
                    .iter()
                    .filter(|r| r.assistant.is_some())
                    .map(|r| r.operation)
                    .collect();
                h.details.responses.retain(|r| r.assistant.is_none());
                h.details.revision += 1;
                h.details.status = HandStatus::Open;
                let revision = h.details.revision;
                for op in h.details.operations.iter_mut().filter(|o| gone.contains(&o.operation)) {
                    op.receipt.status = "unknown".into();
                    op.receipt.revision = revision;
                }
                given_back.push((by, gone, key, revision));
            }
            if given_back.is_empty() || self.save_person_hands(ticket, hands).is_err() {
                continue;
            }
            released = true;
            for (by, gone, key, revision) in given_back {
                for op in gone {
                    self.forget_hand_delivery(op);
                }
                let Some(at) = by.as_ref().and_then(|by| self.hand_answer_at(by)) else { continue };
                let a = &mut self.hand_answers_mut()[at];
                if a.stand != HandStand::Delivered {
                    (a.stand, a.shut) = (HandStand::Unknown, true);
                    (a.released, a.key, a.revision) = (true, key, revision);
                    a.cautioned = None;
                    if a.message.is_empty() {
                        a.message = MAY_HAVE.into();
                    }
                }
            }
            self.feed.board_outcome("assistant", "assistant_hand_answer", Some(ticket), "released");
        }
        if released {
            self.assistant_ops_save();
            self.broadcast();
        }
        released
    }

    /// The crown's session `session` reported `words` as its prompt: where
    /// they are an answer of unknown delivery handed to that session, it
    /// is delivered after all.
    pub(in crate::server) fn assistant_hand_heard(&mut self, session: Uuid, words: Option<&str>) {
        let Some(words) = words else { return };
        // Words that came off their hand as the binding ended.
        let heard = [
            Some(mesimon_core::crownact::words_key(words)),
            crate::server::pasted_content(words).map(mesimon_core::crownact::words_key),
        ];
        let late: Vec<usize> = (0..self.hand_answers().len())
            .filter(|at| {
                let a = &self.hand_answers()[*at];
                a.session == session
                    && a.stand == HandStand::Unknown
                    && a.released
                    && a.key.is_some()
                    && heard.contains(&a.key)
            })
            .collect();
        for at in &late {
            self.assistant_hand_confirmed_late(*at);
        }
        if !late.is_empty() {
            self.assistant_ops_save();
            self.broadcast();
        }
        let unknown: Vec<AssistantLay> = self
            .hand_answers()
            .iter()
            .filter(|a| a.session == session && a.stand == HandStand::Unknown)
            .map(HandAnswer::lay)
            .collect();
        for lay in unknown {
            self.assistant_unknown_heard(&lay, words);
        }
    }

    /// The crown's session reported the words of the answer at `at`, which
    /// came off its hand as its binding ended. Where the hand still stands
    /// as it was given back (open at that revision, the person's own
    /// answer not on it) it is answered after all: the response is laid
    /// back on it as delivered, the assistant named, and the hand closes
    /// as any answered ask, so it takes no other decision. Where the
    /// person answered meanwhile, or the hand is gone, theirs stands
    /// untouched. Either way the record reads delivered and keeps no
    /// words. The caller saves the ledger.
    fn assistant_hand_confirmed_late(&mut self, at: usize) {
        let a = self.hand_answers()[at].clone();
        let now = mesimon_core::clock::now_ms();
        let given_back = self.board.ticket(a.crown).map(|t| t.person_hands()).and_then(|hands| {
            let at = hands.open_hands.iter().position(|h| {
                h.id == a.hand
                    && is_author(&h.by, a.session)
                    && h.revision == a.revision
                    && h.status == HandStatus::Open
            })?;
            Some((hands, at))
        });
        if let Some((mut hands, i)) = given_back.filter(|_| !a.text.is_empty()) {
            let recipient = self.hand_recipient(a.session);
            let h = &mut hands.open_hands[i];
            // The attempt the words went out in: the last this answer left
            // in the hand's record as it was given back.
            let attempt = h
                .operations
                .iter()
                .rev()
                .find(|o| o.receipt.status == "unknown" && o.receipt.revision == a.revision)
                .map_or(a.inner, |o| o.operation);
            h.details.responses.push(HandResponse {
                paired: None,
                assistant: Some(a.origin()),
                kind: a.kind.clone(),
                text: a.text.clone(),
                operation: attempt,
                revision: a.revision,
                recipient,
                position: 0,
                queued_ms: a.at_ms,
                frame: None,
                pane: None,
                note: a.note.clone(),
                wire_key: a.key,
                sent_ms: Some(now),
            });
            h.details.revision += 1;
            h.details.status = HandStatus::Delivered;
            hands.close_answered(now);
            if self.save_person_hands(a.crown, hands).is_ok() {
                // The crown's own card says whose words they were.
                if self.board.is_crowned(a.crown) {
                    let extra = ActExtra {
                        detail: assistant_name(&a.origin()).into(),
                        words: a.key,
                        ..ActExtra::default()
                    };
                    let act = mesimon_core::crownact::ASSISTANT_ANSWERED_HAND;
                    self.record_crown_act(a.crown, a.crown, act, now, extra);
                }
                self.feed.board_outcome(
                    "assistant",
                    "assistant_hand_answer",
                    Some(a.crown),
                    "delivered",
                );
            }
        }
        let a = &mut self.hand_answers_mut()[at];
        (a.stand, a.message) = (HandStand::Delivered, String::new());
        (a.text, a.note) = (String::new(), None);
    }

    /// The person answers hands on `ticket` under `operation`. Where one of
    /// them is a hand an assistant's answer of unknown delivery came off,
    /// still as it was given back, the crown may already hold that answer:
    /// said here once, in words, before the person's own is taken, and
    /// theirs sent again is taken. From a phone (`paired`) the same
    /// operation again is a retry whose answer may never have reached the
    /// page: it is told the same, and the next press, a new operation, is
    /// the one taken. The board's sheet sends every Enter on a hand under
    /// one operation and reads each answer as it is made, so there the
    /// second Enter is. `None` where there is nothing to say.
    pub(in crate::server) fn assistant_hand_caution(
        &mut self,
        ticket: ulid::Ulid,
        operation: Uuid,
        paired: bool,
        answers: &[AnswerInput],
    ) -> Option<String> {
        let open: Vec<(String, u64)> = self
            .board
            .ticket(ticket)?
            .open_hands
            .iter()
            .filter(|h| h.status == HandStatus::Open)
            .filter(|h| answers.iter().any(|a| a.id == h.id && a.revision == h.revision))
            .map(|h| (h.id.clone(), h.revision))
            .collect();
        let asker =
            if self.board.is_crowned(ticket) { "the crown" } else { "the agent that asked" };
        let mut said = None;
        let mut marked = false;
        for a in self.hand_answers_mut().iter_mut().filter(|a| {
            a.crown == ticket
                && a.released
                && matches!(a.stand, HandStand::Unknown | HandStand::Delivered)
        }) {
            if !open.iter().any(|(id, revision)| *id == a.hand && *revision == a.revision) {
                continue;
            }
            match a.cautioned {
                None => (a.cautioned, marked) = (Some(operation), true),
                Some(told) if paired && told == operation => {}
                Some(_) => continue,
            }
            said.get_or_insert_with(|| {
                let who = match a.name.trim() {
                    "" => "An assistant's".to_string(),
                    name => format!("{name}'s"),
                };
                let text = mesimon_core::text::cap_bytes(a.text.trim(), CAUTION_TEXT_MAX_BYTES);
                let answer = match text {
                    "" => "answer".to_string(),
                    text if text.len() < a.text.trim().len() => format!("answer “{text}…”"),
                    text => format!("answer “{text}”"),
                };
                mesimon_core::text::scrub_text(&format!(
                    "{who} {answer} may already have reached {asker}. Send yours again to \
                     answer anyway."
                ))
            });
        }
        if marked {
            self.assistant_ops_save();
        }
        said
    }

    /// The hands of `ticket` were saved. An answer that came off one of
    /// them at an unknown delivery keeps its words only while that hand
    /// stands as it was given back: once the person answered it, or it was
    /// lowered, withdrawn or raised anew, they are kept no longer.
    pub(in crate::server) fn assistant_hand_words_settle(&mut self, ticket: ulid::Ulid) {
        let held = |a: &HandAnswer| {
            a.crown == ticket && a.released && (!a.text.is_empty() || a.note.is_some())
        };
        if !self.hand_answers().iter().any(held) {
            return;
        }
        let open: Vec<(String, u64)> = self
            .board
            .ticket(ticket)
            .into_iter()
            .flat_map(|t| t.open_hands.iter())
            .filter(|h| h.status == HandStatus::Open)
            .map(|h| (h.id.clone(), h.revision))
            .collect();
        let mut dropped = false;
        for a in self.hand_answers_mut().iter_mut().filter(|a| held(a)) {
            if !open.iter().any(|(id, revision)| *id == a.hand && *revision == a.revision) {
                (a.text, a.note) = (String::new(), None);
                dropped = true;
            }
        }
        if dropped {
            self.assistant_ops_save();
        }
    }

    // ---- what the assistant reads ----------------------------------------

    /// Why a read of operation `id` says nothing: it is an answer to a
    /// hand, and the grant's switch is off now. Read on every status, so
    /// where an answer stands is never told after the switch was turned off.
    pub(super) fn assistant_hands_gate(&self, g: &AssistantGrant, id: Uuid) -> Option<wire::Reply> {
        let op = self.assistant_op(g.id, id).filter(|o| o.asked == Asked::AnswerHand)?;
        let resource = Resource::Ticket { id: op.ticket.unwrap_or_default() };
        let allowed = self
            .assistant_principal(g.id, g.device)
            .is_some_and(|by| !authorize(&by, &Action::AnswerCrownHand, &resource).denied());
        (!allowed).then(|| wire::Reply::refused(Refusal::SwitchOff, HANDS_OFF))
    }

    /// Where an answer to a hand stands, in the assistant's words.
    pub(super) fn assistant_hand_report(&self, op: &Op) -> Operation {
        let answer = self.hand_answers().iter().find(|a| a.grant == op.grant && a.op == op.id);
        let (status, message) = match answer {
            // Recorded and never taken: this Mac stopped in between.
            None => (OpStatus::Expired, INTERRUPTED.to_string()),
            Some(a) => match a.stand {
                HandStand::Waiting => (
                    OpStatus::Queued,
                    "the answer waits for the crown's session to take words; the hand is still \
                     open to the person"
                        .into(),
                ),
                HandStand::Flying => {
                    (OpStatus::Queued, "the answer is going into the crown's session".into())
                }
                HandStand::Delivered if a.kind == HandReply::Acknowledge.word() => {
                    (OpStatus::Applied, "the notice is acknowledged".into())
                }
                HandStand::Delivered => {
                    (OpStatus::Delivered, "the crown's session has the answer".into())
                }
                HandStand::Unknown => (OpStatus::Unknown, MAY_HAVE.into()),
                HandStand::Ended => (OpStatus::Expired, a.message.clone()),
            },
        };
        Operation {
            operation: op.id,
            status,
            asked: Some(Asked::AnswerHand),
            ticket: None,
            column: None,
            existing: false,
            reason: None,
            message,
            answer: None,
            message_kind: None,
        }
    }

    /// Why the answer made under `op` ended, where it did.
    #[cfg(test)]
    pub(in crate::server) fn assistant_hand_ended(&self, op: Uuid) -> Option<String> {
        self.hand_answers()
            .iter()
            .find(|a| a.op == op && a.stand == HandStand::Ended)
            .map(|a| a.message.clone())
    }

    /// The stand of the answer made under `op`, by its word.
    #[cfg(test)]
    pub(in crate::server) fn assistant_hand_stand(&self, op: Uuid) -> Option<String> {
        let a = self.hand_answers().iter().find(|a| a.op == op)?;
        serde_json::to_value(a.stand).ok()?.as_str().map(str::to_owned)
    }

    /// Age an answer's clock by `ms`, for a test of the day's end.
    #[cfg(test)]
    pub(in crate::server) fn assistant_hand_answers_age(&mut self, ms: u64) {
        for a in self.hand_answers_mut() {
            a.at_ms = a.at_ms.saturating_sub(ms);
        }
    }
}
