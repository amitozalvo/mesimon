//! A connected assistant's words to the board's crown, and the crown's
//! answer back (T-2062). Behind the grant's `crown` switch, off until the
//! person turns it on.
//!
//! **The road.** `ask_crown` is an operation like a filing or a start: an id
//! the assistant mints, recorded before anything is done, answered once.
//! The words land on the crown's card as a linked board's do (`park_ask`,
//! a `peer::FromBoard` entry), so a person's own words go first, entries
//! keep their order, and the queue sends them at the crown's idle or into
//! its running turn. They go in through the board's `Assistant ask`
//! template, which names the assistant and carries a handle this Mac made.
//! An assistant names no seat: the words go to the crown or nowhere.
//!
//! **The binding.** Each ask is bound to its grant, the crown ticket and
//! the crown's own session as they stood when the words were taken
//! (`peer::AssistantBind`). All of it is read again as the words are handed
//! over, on every road that hands them: the queue's drain, a person's send,
//! a wake. A grant that is gone or waiting, a switch turned off, a crown
//! that moved or was taken off, another session in the seat: the words go
//! nowhere and the ask reads `expired`. A sleeping or exited crown is woken
//! only where the same assistant may start agents and the ticket's
//! execution policy lets a start that is not the person's through; an empty
//! seat is never started.
//!
//! **Past the card.** Leaving the card is not reaching the crown: the words
//! may wait as a frame for the session's bridge, parked for a pane that is
//! coming up, or with a wake behind a worktree being rebuilt. The delivery
//! that carries them is stamped with the ask (`Owed::assistant`,
//! `PendingResume::assistant`), and everything the ask was taken under is
//! read again where the words actually leave the daemon: as the bridge is
//! handed its frames, before parked words go in or a key follows them, and
//! before a waiting wake is made or queued again (`assistant_owed_allowed`,
//! `assistant_ride_refused`). An ask that ends meanwhile takes back what
//! has not gone (`assistant_flight_retract`). Words waiting with a wake are
//! never replaced by an assistant's: its entry stays on the card behind
//! that wake (`assistant_ask_waits`), and other words that take a wake an
//! assistant's waited with end its ask.
//!
//! **The answer.** `answer_assistant` names the handle and nothing else. It
//! is taken once, from the session that reported the words as its prompt,
//! while that session is still the crown's, and only while the grant and
//! its switch stand. A handle is neither listed nor taken before that
//! report: an answer to words the crown never had would spend the ask. The text is scrubbed, markers of attachments taken out, held to
//! 8 KiB and refused whole past that. It is kept a day for the assistant to
//! read as often as it asks, then dropped; turning the switch off or
//! disconnecting the assistant drops it at once. The operation's record
//! outlives it, so the same id is never done twice.
//!
//! **What an assistant reads of it.** `queued` until this Mac holds the
//! crown's own report of the words as its prompt, then `delivered`;
//! `answered` with the text; `expired` with why; `unknown` where this Mac
//! stopped as the words went in. Every read is judged against the grant
//! and the switch as they stand when it is made.
//!
//! **Two kinds (T-2172).** The assistant says which a message is, in the
//! raised hand's words. A `question` waits for the crown's answer; a
//! `notice` owes none. The crown reads the kind in fixed words ahead of the
//! board's `Assistant ask` text, which stays the person's to rewrite. Owing
//! an answer and taking one are two things: a delivered notice rests at
//! `delivered`, is not listed to the crown as unanswered and is never
//! closed as such, and still takes one answer within its day. What a
//! notice was taken under is read like a question's all the same: a switch
//! turned off, a disconnect, a crown that moved or another session in the
//! seat shut it to an answer for good, and it goes on reading `delivered`.
//!
//! **One reminder.** A question the crown's session has and has not
//! answered is said back to it once, in the crown's own wake sentence
//! (`WakeCause::Unanswered`), at the end of the turn that took it: a fresh
//! `EndTurn` of the crown's own agent, never an error, a limit, an
//! interrupt or a helper's turn. A question that arrived while a turn was
//! open is not that turn's: its reminder waits for the next turn's end, or
//! for the crown to have sat idle `REMIND_SETTLE_MS` after it, which says
//! the words were taken in the turn that ended. The reminder is the
//! question's own (`Ask::reminded`), kept with it across a restart, read
//! against the answer and the binding again as the sentence is built, and
//! it never brings up a crown that is asleep.
use super::*;
use crate::server::peer::{AssistantBind, AssistantRide, FromBoard};
use mesimon_core::assistant::{MessageKind, CROWN_ANSWER_KEPT_MS, CROWN_ANSWER_MAX_BYTES};
use mesimon_core::command::AgentAssistantAsk;
use mesimon_core::crownact::{
    ANSWERED_ASSISTANT, ASSISTANT_ASKED, ASSISTANT_CLOSED, ASSISTANT_RECEIVED, ASSISTANT_REFUSED,
    ASSISTANT_TOLD,
};
use mesimon_core::prompts::AgentPrompt;

const SWITCH_OFF: &str = "the person has not let this assistant send words to the board's crown";
const NO_CROWN: &str = "this board has no crown; the person crowns a ticket at the Mac";
const NO_AGENT: &str = "the crown has no agent to read the words; the person starts one";
const EXTERNAL: &str = "the crown's session is one the person runs outside the board";
const AT_DIALOG: &str = "the crown waits on its person at a question or a plan; the ask can be \
                         made again once that is answered";
const PERSON_FIRST: &str = "the person's own words are queued for the crown and go first; the \
                            ask can be made again once they have gone";
const ASLEEP_NO_STARTS: &str = "the crown's agent is asleep or has exited, and the person has \
                                not let this assistant start agents";
const ASLEEP_KEYBOARD: &str = "the crown's agent is asleep or has exited, and its ticket waits \
                               for the person at the keyboard";
const SHELL_LINE: &str = "a line that begins with ! runs as a shell command, which only the \
                          person sends";
const NOT_TAKEN: &str = "the crown's card did not take the words, and nothing was sent";

/// Why an ask ended unsent or unanswered, as the assistant reads it.
const LEFT_CARD: &str = "the words left the crown's card before they were sent: the person \
                         dropped them, or the crown's agent stopped";
const INTERRUPTED: &str = "this Mac stopped or restarted before the words were sent; they were \
                           not sent and are not sent again";
const HANDED_UNSEEN: &str = "this Mac stopped as the words were going in; the crown may have \
                             them, and they are not sent again";
const SWITCHED_OFF: &str = "the person turned off this assistant's words to the crown";
const DISCONNECTED: &str = "the assistant was disconnected";
const CROWN_MOVED: &str = "the crown moved or was taken off before the ask was answered";
const SEAT_CHANGED: &str = "another session took the crown's seat before the ask was answered";
const NO_ANSWER: &str = "the crown did not answer within a day";
/// A day on with no report of the words from the crown's session: never
/// said of words it is known to have had.
const UNCONFIRMED: &str = "the crown's session did not confirm within a day that it took the \
                           words; they are not sent again";
const NOTICE_HAD: &str = "the crown's session has the notice; no answer is owed";
const QUESTION_HAD: &str = "the crown's session has the question and has not answered it";
const NOTICE_SHUT: &str = "the crown's session has the notice; it takes no answer now";

/// What the crown reads ahead of the board's `Assistant ask` text: which
/// kind the message is. Fixed words, so a rewritten template still says it.
const QUESTION_HEAD: &str = "[question ∙ its assistant waits for an answer] ";
const NOTICE_HEAD: &str = "[notice ∙ no answer is owed] ";

/// How long the crown sits idle, after the end of a turn a question arrived
/// in, before that turn is read as the one that took it.
pub(in crate::server) const REMIND_SETTLE_MS: u64 = 20_000;
const ANSWER_AGED: &str = "the crown answered; the answer was kept for a day and is no longer \
                           held";
const ANSWER_DROPPED: &str = "the crown answered; the answer was dropped when the switch was \
                              turned off or the assistant disconnected";
const HANDED_UNTAKEN: &str = "the crown's session did not take the words in time; it may have \
                              them, and they are not sent again";
const WAKE_OVERTAKEN: &str = "other words took the crown's wake before these were sent, and \
                              these were not sent";
const WAKE_FAILED: &str = "the crown's agent could not be woken, and the words were not sent";
const NOT_YET_HAD: &str = "the crown's session has not reported those words as its prompt yet; \
                           an ask is answered once it has";

/// An ask by the grant and operation it was made under: what a delivery
/// carrying its words is stamped with.
type AskKey = (BoardId, Uuid);

/// Where an ask stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum AskStand {
    /// On the crown's card, not yet handed to its session.
    #[default]
    Queued,
    /// Typed or submitted into the crown's session, with no report from
    /// that session of the words yet.
    Handed,
    /// The crown's session reported the words as its prompt.
    Delivered,
    Answered,
    Expired,
    /// Handed as this Mac stopped: gone in or not, it cannot say.
    Unsure,
}

impl AskStand {
    /// Not ended: still the crown's to answer.
    fn open(self) -> bool {
        matches!(self, Self::Queued | Self::Handed | Self::Delivered | Self::Unsure)
    }

    /// Off the card with no report of the words from the crown's session:
    /// they may still be this Mac's to hold back.
    fn flying(self) -> bool {
        matches!(self, Self::Handed | Self::Unsure)
    }
}

/// One ask an assistant made of the crown, beside its operation's record.
/// The words themselves are never kept here: only the answer is, for a day.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Ask {
    #[serde(default = "no_grant")]
    grant: BoardId,
    #[serde(default)]
    op: Uuid,
    /// What the crown answers by: made here, said in the prompt.
    #[serde(default)]
    handle: String,
    /// The assistant's name as the crown was told it.
    #[serde(default)]
    name: String,
    /// The crown ticket and its own session as the words were taken.
    #[serde(default)]
    crown: ulid::Ulid,
    #[serde(default)]
    session: Uuid,
    #[serde(default)]
    stand: AskStand,
    /// The words as they were handed over, by their key (`words_key`).
    #[serde(default)]
    words: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    answer: Option<String>,
    #[serde(default)]
    at_ms: u64,
    #[serde(default)]
    handed_ms: u64,
    #[serde(default)]
    answered_ms: u64,
    /// Why it expired, or what became of its answer.
    #[serde(default)]
    message: String,
    /// A notice (T-2172): no answer is owed for it.
    #[serde(default)]
    notice: bool,
    /// A delivered notice that takes no answer any more: what it was taken
    /// under ended, or its day did. It goes on reading `delivered`.
    #[serde(default)]
    shut: bool,
    /// When the crown's session confirmed the words.
    #[serde(default)]
    delivered_ms: u64,
    /// Confirmed while a turn of the crown's was open: that turn's end is
    /// not this question's.
    #[serde(default)]
    mid_turn: bool,
    /// When the turn it arrived in ended, while the crown has begun none
    /// since: idle past `REMIND_SETTLE_MS` from here, that turn took it.
    #[serde(default)]
    settle_ms: u64,
    /// The board said this question back to the crown, once.
    #[serde(default)]
    reminded: bool,
    /// Confirmed by a receipt that says its words wait in the agent's own
    /// queue behind a running turn (agy's Enter, its box read empty): no
    /// turn has taken them. Neither that turn's end nor the idle after it
    /// is this question's. It is a turn's own once the crown's session
    /// reports the words as its prompt, and that turn's end is the one.
    #[serde(default)]
    queued: bool,
}

impl Ask {
    fn kind(&self) -> MessageKind {
        if self.notice {
            MessageKind::Notice
        } else {
            MessageKind::Question
        }
    }

    /// A question the crown's session has and has not answered.
    fn unanswered(&self) -> bool {
        !self.notice && self.stand == AskStand::Delivered
    }

    /// The crown's session has it: the words are past holding back, and
    /// what ends from here is whether an answer is taken.
    fn rests(&self) -> bool {
        self.notice && self.stand == AskStand::Delivered
    }
}

impl Daemon {
    fn asks(&self) -> &Vec<Ask> {
        &self.control.assistants.ops.stored.asks
    }

    fn asks_mut(&mut self) -> &mut Vec<Ask> {
        &mut self.control.assistants.ops.stored.asks
    }

    /// The grant an ask came under, while it is one the person turned on
    /// and its crown switch is on: judged through `authorize` with the
    /// requester minted from the grant as it stands.
    fn assistant_crown_allowed(&self, grant: BoardId, crown: ulid::Ulid) -> bool {
        let device =
            self.control.assistants.stored.grants.iter().find(|g| g.id == grant).map(|g| g.device);
        device.and_then(|device| self.assistant_principal(grant, device)).is_some_and(|by| {
            !authorize(&by, &Action::AskCrown, &Resource::Ticket { id: crown }).denied()
        })
    }

    // ---- asking ----------------------------------------------------------

    /// `ask_crown`: words for the crown's agent, landing on its card.
    pub(in crate::server) fn assistant_ask_crown(
        &mut self,
        g: &AssistantGrant,
        by: &Principal,
        id: Uuid,
        text: &str,
        kind: MessageKind,
    ) -> wire::Reply {
        if self.control.assistants.ops.barred {
            return unavailable(BARRED);
        }
        // The switch before anything else is said, an earlier ask's
        // standing included: the authorization reads no ticket's id, and a
        // board with no crown is told so only past it.
        let crown = self.board.crown_holder().map(|t| t.id);
        let resource = Resource::Ticket { id: crown.unwrap_or_default() };
        if authorize(by, &Action::AskCrown, &resource).denied() {
            return wire::Reply::refused(Refusal::SwitchOff, SWITCH_OFF);
        }
        let stripped = mesimon_core::attachment::strip(text);
        let text = match mesimon_core::command::sanitize_prompt(&stripped) {
            Ok(Some(text)) => text,
            Ok(None) => return wire::Reply::refused(Refusal::Invalid, "nothing to send"),
            Err(why) => return wire::Reply::refused(Refusal::Invalid, why),
        };
        if mesimon_core::road::is_shell(&text) {
            return wire::Reply::refused(Refusal::Invalid, SHELL_LINE);
        }
        // A question's fingerprint is what it was before kinds, so an id
        // from then replays; a notice's is its own, so the same id sent as
        // the other kind is a different request and is refused as one.
        let notice = kind == MessageKind::Notice;
        let print = if notice {
            print_of(&("ask_crown", "notice", &text))
        } else {
            print_of(&("ask_crown", &text))
        };
        // Before the replay is read: an ask or an answer a day old reads so.
        self.assistant_asks_settle();
        if let Some(reply) = self.assistant_op_replay(g.id, id, Asked::AskCrown, &print) {
            return reply;
        }
        if let Some(reply) =
            self.assistant_op_record(g, id, Asked::AskCrown, &print, crown).refusal()
        {
            return reply;
        }
        if let Some(op) = self.assistant_op_mut(g.id, id) {
            op.notice = notice;
        }
        let name = Some(outbound_line(&g.name))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "an assistant".into());
        let (crown, seat, session) = match self.assistant_crown_seat(by) {
            Ok(found) => found,
            Err((reason, message)) => {
                return self.assistant_ask_turned_away(crown, g.id, id, &name, reason, message)
            }
        };
        // Asks still unanswered are never counted here: none holds the next
        // one out (T-2171).
        let handle = loop {
            let made = format!("a{}", &Uuid::new_v4().simple().to_string()[..8]);
            if !self.asks().iter().any(|a| a.handle == made) {
                break made;
            }
        };
        let said = self.board.prompts.render(
            AgentPrompt::AssistantAsk,
            &[("assistant", &name), ("reply", &handle), ("text", &text)],
        );
        let words = format!("{}{said}", if notice { NOTICE_HEAD } else { QUESTION_HEAD });
        self.asks_mut().push(Ask {
            grant: g.id,
            op: id,
            handle: handle.clone(),
            name: name.clone(),
            crown,
            session,
            stand: AskStand::Queued,
            words: 0,
            answer: None,
            at_ms: mesimon_core::clock::now_ms(),
            handed_ms: 0,
            answered_ms: 0,
            message: String::new(),
            notice,
            shut: false,
            delivered_ms: 0,
            mid_turn: false,
            queued: false,
            settle_ms: 0,
            reminded: false,
        });
        if !self.assistant_ops_save() {
            self.asks_mut().retain(|a| !(a.grant == g.id && a.op == id));
            let (reason, why) = (Refusal::Failed, UNSAVED);
            return self.assistant_ask_turned_away(Some(crown), g.id, id, &name, reason, why);
        }
        let bind = AssistantBind { grant: g.id, device: g.device, op: id, session, handle };
        let from = FromBoard {
            name: name.clone(),
            path: String::new(),
            words: text,
            reply: false,
            assistant: Some(bind),
        };
        // Why the card refused stays on the Mac.
        if self
            .park_ask(SeatKey::primary(crown), seat, words, Asker::Board(from), false, false)
            .is_err()
        {
            self.asks_mut().retain(|a| !(a.grant == g.id && a.op == id));
            let (reason, why) = (Refusal::Failed, NOT_TAKEN);
            return self.assistant_ask_turned_away(Some(crown), g.id, id, &name, reason, why);
        }
        self.feed.board_outcome("assistant", "assistant_ask_received", Some(crown), "queued");
        // As a linked board's words go (`peer_ask`): by the queue at the
        // crown's idle, or into its running turn where nothing stands
        // ahead of them. Words the board held on a question wait for the
        // person's send.
        let held = self.queued.last().is_none_or(|q| q.held_for_person());
        if !held {
            self.drain_queue();
            if self.crown_mid_turn(crown) {
                let _ = self.send_queued_ask(SeatKey::primary(crown));
            }
        }
        self.assistant_asks_settle();
        self.broadcast();
        self.assistant_op_reply(g.id, id)
    }

    /// A recorded ask is refused: the operation says so from then on, and
    /// where the board has a crown its page says a message was turned away
    /// and why. With no crown there is no page to say it on. A request
    /// refused before it was recorded (the switch off, words that do not
    /// read, a full ledger) is the assistant's alone to hear.
    fn assistant_ask_turned_away(
        &mut self,
        crown: Option<ulid::Ulid>,
        grant: BoardId,
        id: Uuid,
        name: &str,
        reason: Refusal,
        message: &str,
    ) -> wire::Reply {
        if let Some(crown) = crown.filter(|c| self.board.is_crowned(*c)) {
            let outcome = format!("{reason:?}").to_lowercase();
            self.feed.board_outcome("assistant", "assistant_ask_refused", Some(crown), &outcome);
            let extra = ActExtra {
                detail: name.into(),
                why: refused_why(message).into(),
                ..ActExtra::default()
            };
            let now = mesimon_core::clock::now_ms();
            self.record_crown_act(crown, crown, ASSISTANT_REFUSED, now, extra);
            self.broadcast();
        }
        self.assistant_op_refuse(grant, id, reason, message)
    }

    // ---- the one reminder -----------------------------------------------

    /// A turn of the crown's own agent on `crown` ended, fresh and whole
    /// (`Idle{EndTurn}` the board saw, never an error, a limit, an
    /// interrupt or a helper's). Each question this session has, has not
    /// answered and was not reminded of is that turn's, and its reminder is
    /// owed now, all of them in one sentence; one that arrived while the
    /// turn was open is not, and waits (`REMIND_SETTLE_MS`). Before the
    /// queue is drained: a question still on the card is no turn's yet.
    pub(in crate::server) fn assistant_turn_ended(&mut self, crown: ulid::Ulid) {
        if !self.board.is_crowned(crown) {
            return;
        }
        let Some(session) = self.board.seat(SeatKey::primary(crown)).map(|s| s.id) else {
            return;
        };
        // One still in the agent's own queue is no turn's yet (`queued`).
        let mine = |a: &Ask| {
            a.crown == crown && a.session == session && a.unanswered() && !a.reminded && !a.queued
        };
        // Asked before it is written: the ledger is saved only on a change.
        if !self.asks().iter().any(mine) {
            return;
        }
        let now = mesimon_core::clock::now_ms();
        let mut due = Vec::new();
        for ask in self.asks_mut().iter_mut().filter(|a| mine(a)) {
            if ask.mid_turn {
                (ask.mid_turn, ask.settle_ms) = (false, now);
            } else {
                (ask.reminded, ask.settle_ms) = (true, 0);
                due.push(ask.handle.clone());
            }
        }
        self.assistant_ops_save();
        self.assistant_remind(crown, due);
    }

    /// The questions that arrived in a turn since ended, whose crown has
    /// sat idle `REMIND_SETTLE_MS` since: that turn took them, and their
    /// reminder is owed. A turn begun meanwhile is theirs instead, and its
    /// own end says so. Each tick, at `now`.
    pub(in crate::server) fn assistant_reminders_settle(&mut self, now: u64) {
        if !self.asks().iter().any(|a| a.settle_ms != 0 || a.mid_turn) {
            return;
        }
        let mut changed = false;
        let mut due: Vec<(ulid::Ulid, String)> = Vec::new();
        for at in 0..self.asks().len() {
            let a = &self.asks()[at];
            if a.settle_ms == 0 && !a.mid_turn {
                continue;
            }
            let seat = SeatKey::primary(a.crown);
            let open = self.turns_open.contains(seat);
            let idle = self.board.seat(seat).is_some_and(|s| {
                s.id == a.session
                    && matches!(s.state, SessionState::Idle { stop_reason: StopReason::EndTurn })
            });
            let waited = now.saturating_sub(a.settle_ms) >= REMIND_SETTLE_MS;
            let (unanswered, mid_turn, settling) = (a.unanswered(), a.mid_turn, a.settle_ms != 0);
            let ask = &mut self.asks_mut()[at];
            if !unanswered || ask.reminded {
                (ask.mid_turn, ask.settle_ms) = (false, 0);
                changed = true;
            } else if mid_turn && !open {
                // Its turn closed with no fresh end (an error, an
                // interrupt): nothing says the words were taken, and the
                // next turn's end is the question's own.
                ask.mid_turn = false;
                changed = true;
            } else if settling && open {
                ask.settle_ms = 0;
                changed = true;
            } else if settling && idle && waited {
                (ask.reminded, ask.settle_ms) = (true, 0);
                due.push((ask.crown, ask.handle.clone()));
                changed = true;
            }
        }
        if !changed {
            return;
        }
        self.assistant_ops_save();
        if let Some(crown) = due.first().map(|d| d.0) {
            let handles = due.into_iter().filter(|d| d.0 == crown).map(|d| d.1).collect();
            self.assistant_remind(crown, handles);
            self.drain_crown_wakes(None);
            self.broadcast();
        }
    }

    /// Owe the crown its one sentence about `handles`, each already marked
    /// reminded and saved: a reminder lost to a stop is never said twice.
    fn assistant_remind(&mut self, crown: ulid::Ulid, handles: Vec<String>) {
        if handles.is_empty() || !self.board.is_crowned(crown) {
            return;
        }
        self.feed.board("automation", "assistant_ask_reminder", Some(crown));
        self.owe_unanswered(crown, handles);
    }

    /// The question under `handle` is still one to remind the crown of, as
    /// everything stands now: marked for it, delivered to the session in
    /// the crown's seat, unanswered, and under a grant whose switch is on.
    pub(in crate::server) fn assistant_reminder_stands(&self, handle: &str) -> bool {
        let now = mesimon_core::clock::now_ms();
        self.asks().iter().any(|a| {
            a.handle == handle
                && a.reminded
                && a.unanswered()
                && !asked_out(a, now)
                && self.board.is_crowned(a.crown)
                && self.board.seat_or_corpse(SeatKey::primary(a.crown)).map(|s| s.id)
                    == Some(a.session)
                && self.assistant_crown_allowed(a.grant, a.crown)
        })
    }

    /// The reminder's own words for `handles`, those that still stand:
    /// whose question, its handle and how long the crown has had it.
    /// `None` where none stands.
    pub(in crate::server) fn assistant_reminder_words(&self, handles: &[String]) -> Option<String> {
        if handles.is_empty() {
            return None;
        }
        let now = mesimon_core::clock::now_ms();
        let said: Vec<String> = handles
            .iter()
            .filter(|h| self.assistant_reminder_stands(h))
            .filter_map(|h| self.asks().iter().find(|a| &a.handle == h))
            .map(|a| {
                let since = if a.delivered_ms != 0 { a.delivered_ms } else { a.handed_ms };
                let age = mesimon_core::crownact::span(now.saturating_sub(since));
                format!("{}'s question {} from {age} ago", a.name, a.handle)
            })
            .collect();
        (!said.is_empty()).then(|| said.join(", "))
    }

    /// The crown's ticket, the seat its agent is in and that agent's
    /// session, or why an assistant's words do not go there now.
    pub(in crate::server) fn assistant_crown_seat(
        &self,
        by: &Principal,
    ) -> Result<(ulid::Ulid, QueuedSeat, Uuid), (Refusal, &'static str)> {
        let Some(t) = self.board.crown_holder() else {
            return Err((Refusal::Seat, NO_CROWN));
        };
        let crown = t.id;
        let seat = self.seat_of(crown);
        let session = match &seat {
            QueuedSeat::Pane(id) | QueuedSeat::Wake(id) => *id,
            // An empty seat is the person's to start.
            QueuedSeat::Start(..) => return Err((Refusal::Seat, NO_AGENT)),
        };
        let live = self.board.live_agent(crown);
        if live.is_some_and(|rec| rec.observe_only()) {
            return Err((Refusal::Seat, EXTERNAL));
        }
        if live.is_some_and(|rec| {
            rec.state.question_stop()
                || rec.state == SessionState::RequiresAction { reason: Reason::Plan }
        }) {
            return Err((Refusal::Busy, AT_DIALOG));
        }
        if self.queued.iter().any(|q| q.key() == SeatKey::primary(crown) && q.persons()) {
            return Err((Refusal::Busy, PERSON_FIRST));
        }
        // Waking is starting: the same switch, and the ticket's own policy.
        if matches!(seat, QueuedSeat::Wake(_)) {
            if let Some(why) = self.assistant_wake_refusal(by, crown) {
                return Err(why);
            }
        }
        Ok((crown, seat, session))
    }

    /// Why this assistant's words wake no sleeping or exited crown.
    pub(super) fn assistant_wake_refusal(
        &self,
        by: &Principal,
        crown: ulid::Ulid,
    ) -> Option<(Refusal, &'static str)> {
        let resource = Resource::Ticket { id: crown };
        if authorize(by, &Action::StartAgent, &resource).denied() {
            return Some((Refusal::SwitchOff, ASLEEP_NO_STARTS));
        }
        let policy = self.board.ticket(crown)?.effective_execution_policy();
        mesimon_core::authorize::authorize_execution(by, policy)
            .denied()
            .then_some((Refusal::Seat, ASLEEP_KEYBOARD))
    }

    // ---- the binding, read as the words are handed over ------------------

    /// Why words bound by `bind`, queued on `ticket` at `seat`, go nowhere
    /// now. `None` where everything they were taken under still stands.
    pub(in crate::server) fn assistant_bind_refusal(
        &self,
        ticket: ulid::Ulid,
        seat: &QueuedSeat,
        bind: &AssistantBind,
    ) -> Option<&'static str> {
        // The grant as the file holds it, served and turned on, and its
        // switch as it stands: a fresh requester through `authorize`.
        let Some(by) = self.assistant_principal(bind.grant, bind.device) else {
            return Some(DISCONNECTED);
        };
        if authorize(&by, &Action::AskCrown, &Resource::Ticket { id: ticket }).denied() {
            return Some(SWITCHED_OFF);
        }
        if !self.board.is_crowned(ticket) {
            return Some(CROWN_MOVED);
        }
        let seated = match seat {
            QueuedSeat::Pane(id) | QueuedSeat::Wake(id) => Some(*id),
            QueuedSeat::Start(..) => None,
        };
        let primary = self.board.seat_or_corpse(SeatKey::primary(ticket)).map(|s| s.id);
        if seated != Some(bind.session) || primary != Some(bind.session) {
            return Some(SEAT_CHANGED);
        }
        if matches!(seat, QueuedSeat::Wake(_)) {
            if let Some((_, why)) = self.assistant_wake_refusal(&by, ticket) {
                return Some(why);
            }
        }
        let standing = self
            .asks()
            .iter()
            .any(|a| a.grant == bind.grant && a.op == bind.op && a.stand == AskStand::Queued);
        (!standing).then_some(LEFT_CARD)
    }

    /// The queue is about to hand `q` over. `Some(why)` where it is an
    /// assistant's whose binding no longer holds: the ask is ended, and the
    /// caller sends nothing.
    pub(in crate::server) fn assistant_ask_refused(
        &mut self,
        q: &QueuedAsk,
    ) -> Option<&'static str> {
        let bind = q.from_board.as_ref()?.assistant.as_ref()?;
        let why = self.assistant_bind_refusal(q.ticket, &q.seat, bind)?;
        self.assistant_ask_end(bind.grant, bind.op, why);
        self.feed.board_outcome("assistant", "assistant_ask_dropped", Some(q.ticket), "unsent");
        Some(why)
    }

    /// An open ask ends unanswered, for `why`.
    fn assistant_ask_end(&mut self, grant: BoardId, op: Uuid, why: &str) {
        let open = |a: &Ask| a.grant == grant && a.op == op && a.stand.open();
        let Some(at) = self.asks().iter().position(open) else { return };
        self.assistant_ask_expire(at, why);
        self.assistant_ops_save();
    }

    /// The open ask at `at` ends, for `why`. Words of it that left the card
    /// and that the crown's session never reported are taken back, as far
    /// as they still can be. The caller saves.
    fn assistant_ask_expire(&mut self, at: usize, why: &str) {
        let ask = &mut self.asks_mut()[at];
        let flying = ask.stand.flying();
        // Past the card its page has a line, which now says how it ended.
        let paged = ask.stand != AskStand::Queued;
        (ask.stand, ask.message) = (AskStand::Expired, why.into());
        let ask = ask.clone();
        if flying {
            self.assistant_flight_retract(&ask);
        }
        if paged {
            self.assistant_ask_act(&ask, ASSISTANT_CLOSED, closed_why(why));
        }
    }

    /// A delivered notice takes no answer from here, for `why`: it goes on
    /// reading `delivered`, since the crown's session has it. The caller
    /// saves.
    fn assistant_notice_shut(&mut self, at: usize, why: &str) {
        let ask = &mut self.asks_mut()[at];
        (ask.shut, ask.message) = (true, why.into());
    }

    /// One step of a message's life on the crown's page, under the
    /// message's own id. A crown that has moved on keeps no line of it.
    fn assistant_ask_act(&mut self, ask: &Ask, word: &'static str, why: &str) {
        if !self.board.is_crowned(ask.crown) {
            return;
        }
        let extra = ActExtra {
            detail: ask.name.clone(),
            msg: Some(ask.handle.clone()),
            why: why.into(),
            ..ActExtra::default()
        };
        let now = mesimon_core::clock::now_ms();
        self.record_crown_act(ask.crown, ask.crown, word, now, extra);
    }

    /// The crown's session has ask `at`'s words. `mid_turn` where a turn of
    /// the crown's was open as they were confirmed: that turn's end is then
    /// not a question's own. `queued` where the receipt says they wait in
    /// the agent's own queue behind that turn, read by none: then no
    /// turn's end is, until the session reports them as its prompt
    /// (`assistant_ask_heard`). The caller saves.
    fn assistant_ask_delivered(&mut self, at: usize, queued: bool) {
        let crown = self.asks()[at].crown;
        let mid_turn = self.turns_open.contains(SeatKey::primary(crown));
        let now = mesimon_core::clock::now_ms();
        let ask = &mut self.asks_mut()[at];
        let queued = queued && !ask.notice;
        (ask.stand, ask.message) = (AskStand::Delivered, String::new());
        (ask.delivered_ms, ask.settle_ms, ask.queued) = (now, 0, queued);
        ask.mid_turn = mid_turn && !ask.notice && !queued;
        let ask = ask.clone();
        self.assistant_ask_act(&ask, ASSISTANT_RECEIVED, "");
    }

    // ---- past the card ---------------------------------------------------

    /// Whether a wake that waits for its worktree carries ask `key` as the
    /// ask's own: the start it would make is then read again with the rest.
    fn assistant_owns_wake(&self, key: AskKey) -> bool {
        self.pending_resumes
            .iter()
            .filter_map(|r| r.assistant.as_ref())
            .any(|ride| ride.key() == Some(key) && ride.own_wake)
    }

    /// Why words that left the card under ask `a`, and that the crown's
    /// session has not reported, go no further. Everything they were taken
    /// under is read as it stands now: the grant, its switch, the crown and
    /// its own session, and for a wake still to be made (`wake`) the start
    /// it needs.
    fn assistant_flight_refusal(&self, a: &Ask, wake: bool) -> Option<&'static str> {
        let device = self
            .control
            .assistants
            .stored
            .grants
            .iter()
            .find(|g| g.id == a.grant)
            .map(|g| g.device);
        let Some(by) = device.and_then(|device| self.assistant_principal(a.grant, device)) else {
            return Some(DISCONNECTED);
        };
        if authorize(&by, &Action::AskCrown, &Resource::Ticket { id: a.crown }).denied() {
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

    /// Take back what of ask `a` has not reached the crown's agent: a frame
    /// still in its bridge's queue, never handed or handed and not acked,
    /// words parked for a pane, a wake of its own that waits for its
    /// worktree. Words already in the pane stay there; the board owes them
    /// nothing more, so no key of its follows.
    fn assistant_flight_retract(&mut self, a: &Ask) {
        let key = (a.grant, a.op);
        let rides = |r: &PendingResume| r.assistant.as_ref().is_some_and(|x| x.key() == Some(key));
        let mut unsent = false;
        // The wake was the ask's alone: it is not made. A wake a person
        // also asked for goes on without the words.
        let before = self.pending_resumes.len();
        self.pending_resumes
            .retain(|r| !(rides(r) && r.assistant.as_ref().is_some_and(|x| x.own_wake)));
        unsent |= self.pending_resumes.len() != before;
        for r in self.pending_resumes.iter_mut().filter(|r| rides(r)) {
            (r.prompt, r.prompt_receipt, r.brief, r.assistant) = (None, None, false, None);
            unsent = true;
        }
        if let Some(o) = self.owed.get(&a.session).filter(|o| o.assistant == Some(key)) {
            let frame = o.frame.clone();
            let unhanded = frame.as_ref().is_some_and(|f| !self.mod_frame_handed(a.session, f));
            unsent |= unhanded || o.parked.is_some();
            // Handed once or never, the frame leaves the bridge's queue: a
            // poll that does not ack it is handed the same frame again.
            if let Some(frame) = &frame {
                self.mod_unqueue(a.session, frame);
            }
            self.drop_owed(a.session);
            self.persist_and_notify();
        }
        if unsent {
            // No turn of the crown's is this assistant's now.
            if self.crown_cause_owed.as_ref().is_some_and(|(words, _)| *words == a.words) {
                self.crown_cause_owed = None;
            }
            self.feed.board_outcome(
                "assistant",
                "assistant_ask_retracted",
                Some(a.crown),
                "unsent",
            );
        }
    }

    /// Words stamped `key` are about to go further: a frame to its bridge,
    /// parked words into a pane, a key after them, a paste in a refused
    /// submit's place. `false` where their ask is over, or where what it
    /// was taken under no longer stands: the ask ends, and what of it has
    /// not gone is taken back. Words the crown's session already reported
    /// are past holding.
    pub(in crate::server) fn assistant_flight_allowed(&mut self, key: Option<AskKey>) -> bool {
        let Some(key) = key else { return true };
        let Some(at) = self.asks().iter().position(|a| (a.grant, a.op) == key) else {
            return false;
        };
        let ask = self.asks()[at].clone();
        match ask.stand {
            AskStand::Delivered | AskStand::Answered => true,
            AskStand::Expired => {
                self.assistant_flight_retract(&ask);
                false
            }
            AskStand::Queued | AskStand::Handed | AskStand::Unsure => {
                let wake = self.assistant_owns_wake(key);
                let Some(why) = self.assistant_flight_refusal(&ask, wake) else { return true };
                self.assistant_ask_expire(at, why);
                self.assistant_ops_save();
                self.feed.board_outcome(
                    "assistant",
                    "assistant_ask_dropped",
                    Some(ask.crown),
                    "unsent",
                );
                self.broadcast();
                false
            }
        }
    }

    /// `assistant_flight_allowed` of the delivery owed on `session`. Where
    /// it is refused the entry is gone, and with it a frame no bridge was
    /// handed: nothing of it is sent, pressed or sent again.
    pub(in crate::server) fn assistant_owed_allowed(&mut self, session: Uuid) -> bool {
        if !self.reminder_owed_allowed(session) {
            return false;
        }
        let Some(key) = self.owed.get(&session).and_then(|o| o.assistant) else { return true };
        if self.assistant_flight_allowed(Some(key)) {
            return true;
        }
        // An ask whose record is gone left its entry behind.
        if let Some(o) = self.owed.get(&session).filter(|o| o.assistant == Some(key)) {
            if let Some(frame) = o.frame.clone() {
                self.mod_unqueue(session, &frame);
            }
            self.drop_owed(session);
            self.persist_and_notify();
        }
        false
    }

    /// The crown's wake owed on `session` names an assistant's question in
    /// its reminder, and its words are still the daemon's to hold back: a
    /// frame no bridge has printed (handed once and unacked included, as
    /// an assistant's own ask is, `assistant_owed_allowed`), or words
    /// parked on a launch. The reminder is read again here, where they
    /// would leave. One that no longer stands (the question answered or
    /// closed, the switch off, the grant or the crown's session gone) takes
    /// the whole wake back: nothing of it is sent, its wakes are owed again
    /// without that handle, and the next drain says what is left. Words a
    /// bridge printed or a pane was pasted are the crown's, and nothing
    /// here takes them back; `answer_assistant` reads the question again
    /// for itself.
    fn reminder_owed_allowed(&mut self, session: Uuid) -> bool {
        let stale = self.crown_wake_entering.as_ref().is_some_and(|e| {
            e.session == session
                && e.wakes.iter().flat_map(|w| &w.asks).any(|h| !self.assistant_reminder_stands(h))
        });
        if !stale {
            return true;
        }
        let Some(o) = self.owed.get(&session).filter(|o| o.ack.is_crown_wake()) else {
            return true;
        };
        let frame = o.frame.clone();
        let unsent = if frame.is_some() { !o.taken } else { o.parked.is_some() };
        if !unsent {
            return true;
        }
        if let Some(frame) = &frame {
            self.cancel_board_prompt(session, frame);
            self.mod_unqueue(session, frame);
        }
        self.drop_owed(session);
        self.wake_not_entered(session);
        self.drop_answered_reminders();
        self.journal.line(&format!(
            "crown wake in session {session}: taken back, its reminder no longer stands"
        ));
        self.feed.board("automation", "crown_wake_reminder_revoked", self.board.crown);
        self.persist_and_notify();
        false
    }

    /// A card entry of words from outside the board waits where a wake is
    /// already being prepared for its seat. An assistant's waits behind any
    /// such wake; a linked board's behind one that carries words. So the
    /// words waiting with a wake, a person's or an assistant's, are never
    /// replaced by words that go by themselves, and the entries behind keep
    /// their order on the card.
    pub(in crate::server) fn assistant_ask_waits(&self, q: &QueuedAsk) -> bool {
        let Some(from) = &q.from_board else { return false };
        let session = match q.seat {
            QueuedSeat::Pane(id) | QueuedSeat::Wake(id) => id,
            QueuedSeat::Start(..) => return false,
        };
        self.pending_resumes
            .iter()
            .any(|r| r.session == session && (from.assistant.is_some() || r.prompt.is_some()))
    }

    /// A wake that waited for its worktree is about to be made, or queued
    /// to wait again, with an assistant's words: why they go no further,
    /// the ask ended, or `None` where everything it was taken under stands.
    /// The start is read again only while the wake is the ask's own.
    pub(in crate::server) fn assistant_ride_refused(
        &mut self,
        ride: &AssistantRide,
    ) -> Option<&'static str> {
        let key = ride.key()?;
        // The wake is a hand's answer's own (T-2066), which carries no words.
        if self.assistant_hand_keyed(key) {
            return self.assistant_hand_ride_refused(key);
        }
        let Some(at) = self.asks().iter().position(|a| (a.grant, a.op) == key) else {
            return Some(LEFT_CARD);
        };
        let ask = self.asks()[at].clone();
        if ask.stand != AskStand::Handed {
            return Some(LEFT_CARD);
        }
        let why = self.assistant_flight_refusal(&ask, ride.own_wake)?;
        self.assistant_ask_expire(at, why);
        self.assistant_ops_save();
        self.feed.board_outcome("assistant", "assistant_ask_dropped", Some(ask.crown), "unsent");
        self.broadcast();
        Some(why)
    }

    /// Other words took the wake an assistant's waited with: its ask ends.
    pub(in crate::server) fn assistant_ride_overtaken(&mut self, ride: &AssistantRide) {
        if let Some(key) = ride.key().filter(|key| self.assistant_hand_keyed(*key)) {
            return self.assistant_hand_ride_ended(key, false);
        }
        self.assistant_ride_ended(ride, WAKE_OVERTAKEN);
    }

    /// The wake an assistant's words waited with was not made.
    pub(in crate::server) fn assistant_ride_failed(&mut self, ride: &AssistantRide) {
        if let Some(key) = ride.key().filter(|key| self.assistant_hand_keyed(*key)) {
            return self.assistant_hand_ride_ended(key, true);
        }
        self.assistant_ride_ended(ride, WAKE_FAILED);
    }

    fn assistant_ride_ended(&mut self, ride: &AssistantRide, why: &str) {
        let Some((grant, op)) = ride.key() else { return };
        self.assistant_ask_end(grant, op, why);
        self.broadcast();
    }

    /// The wake goes back on the crown's card to wait for the main
    /// checkout: its words are queued once more, as the assistant's.
    pub(in crate::server) fn assistant_ride_requeued(&mut self, ride: &AssistantRide) {
        let Some(key) = ride.key() else { return };
        let handed = |a: &&mut Ask| (a.grant, a.op) == key && a.stand == AskStand::Handed;
        if let Some(ask) = self.asks_mut().iter_mut().find(handed) {
            (ask.stand, ask.words, ask.handed_ms) = (AskStand::Queued, 0, 0);
            self.assistant_ops_save();
        }
    }

    /// Put right what moved under the asks: queued words whose binding no
    /// longer holds come off the card, an ask whose words left the card
    /// unsent ends, one whose crown changed or that waited a day ends, and
    /// an answer a day old is dropped. `true` when anything changed.
    pub(in crate::server) fn assistant_asks_settle(&mut self) -> bool {
        if self.asks().is_empty() {
            return false;
        }
        let now = mesimon_core::clock::now_ms();
        let mut changed = false;
        // Words still on the card, each read against its binding.
        let stale: Vec<(u64, BoardId, Uuid, &'static str)> = self
            .queued
            .iter()
            .filter_map(|q| {
                let bind = q.from_board.as_ref()?.assistant.as_ref()?;
                let why = self.assistant_bind_refusal(q.ticket, &q.seat, bind)?;
                Some((q.queued_order, bind.grant, bind.op, why))
            })
            .collect();
        for (order, grant, op, why) in stale {
            let ticket = self.queued.iter().find(|q| q.queued_order == order).map(|q| q.ticket);
            self.queued.retain(|q| q.queued_order != order);
            if let Some(ask) = self
                .asks_mut()
                .iter_mut()
                .find(|a| a.grant == grant && a.op == op && a.stand.open())
            {
                (ask.stand, ask.message) = (AskStand::Expired, why.into());
            }
            self.feed.board_outcome("assistant", "assistant_ask_dropped", ticket, "unsent");
            changed = true;
        }
        let on_card: Vec<(BoardId, Uuid)> = self
            .queued
            .iter()
            .filter_map(|q| q.from_board.as_ref()?.assistant.as_ref())
            .map(|b| (b.grant, b.op))
            .collect();
        let ended: Vec<(usize, &'static str)> = self
            .asks()
            .iter()
            .enumerate()
            .filter_map(|(at, a)| {
                let why = match a.stand {
                    AskStand::Queued if !on_card.contains(&(a.grant, a.op)) => LEFT_CARD,
                    AskStand::Queued => return None,
                    // Off the card and unreported: all of it read again,
                    // so words still this Mac's to hold back are held.
                    s if s.flying() => {
                        let wake = self.assistant_owns_wake((a.grant, a.op));
                        match self.assistant_flight_refusal(a, wake) {
                            Some(why) => why,
                            // Never "did not answer": nothing says the
                            // crown's session had the words.
                            None if asked_out(a, now) => UNCONFIRMED,
                            None => return None,
                        }
                    }
                    AskStand::Delivered if a.shut => return None,
                    AskStand::Delivered => {
                        let primary =
                            self.board.seat_or_corpse(SeatKey::primary(a.crown)).map(|s| s.id);
                        if !self.board.is_crowned(a.crown) {
                            CROWN_MOVED
                        } else if primary != Some(a.session) {
                            SEAT_CHANGED
                        } else if asked_out(a, now) {
                            NO_ANSWER
                        } else {
                            return None;
                        }
                    }
                    _ => return None,
                };
                Some((at, why))
            })
            .collect();
        for (at, why) in ended {
            // A notice the crown's session has is not closed as unanswered:
            // it only stops taking an answer.
            if self.asks()[at].rests() {
                self.assistant_notice_shut(at, why);
            } else {
                self.assistant_ask_expire(at, why);
            }
            changed = true;
        }

        for ask in self.asks_mut().iter_mut().filter(|a| answer_aged(a, now)) {
            (ask.answer, ask.message) = (None, ANSWER_AGED.into());
            changed = true;
        }
        // An ask outlives its operation's record by nothing.
        let ledger = &mut self.control.assistants.ops.stored;
        let before = ledger.asks.len();
        let ops = &ledger.ops;
        ledger.asks.retain(|a| ops.iter().any(|o| o.grant == a.grant && o.id == a.op));
        changed |= ledger.asks.len() != before;
        if changed {
            self.assistant_ops_save();
            self.broadcast();
        }
        changed
    }

    /// The person turned the switch off, or the assistant was disconnected
    /// (`grant`), or Remote Control's board went (`None`): its words still
    /// on the card come off, its open asks end, and every answer kept for
    /// it is dropped now. The operations' records stay.
    pub(in crate::server) fn assistant_asks_close(&mut self, grant: Option<BoardId>, off: bool) {
        let why = if off { SWITCHED_OFF } else { DISCONNECTED };
        let of = |g: BoardId| grant.is_none_or(|only| only == g);
        let before = self.queued.len();
        self.queued.retain(|q| {
            !q.from_board.as_ref().and_then(|fb| fb.assistant.as_ref()).is_some_and(|b| of(b.grant))
        });
        let mut changed = self.queued.len() != before;
        for at in 0..self.asks().len() {
            if !of(self.asks()[at].grant) {
                continue;
            }
            if self.asks()[at].rests() {
                if !self.asks()[at].shut {
                    self.assistant_notice_shut(at, why);
                    changed = true;
                }
            } else if self.asks()[at].stand.open() {
                self.assistant_ask_expire(at, why);
                changed = true;
            }
            let ask = &mut self.asks_mut()[at];
            if ask.answer.take().is_some() {
                ask.message = ANSWER_DROPPED.into();
                changed = true;
            }
        }
        if changed {
            self.assistant_ops_save();
            self.broadcast();
        }
    }

    /// The crown comes off its ticket: an assistant's words still on its
    /// card go nowhere, and no ask handed to it is answered by whoever sits
    /// there next.
    pub(in crate::server) fn assistant_asks_crown_left(&mut self) {
        let before = self.queued.len();
        self.queued.retain(|q| q.from_board.as_ref().is_none_or(|fb| fb.assistant.is_none()));
        let mut changed = self.queued.len() != before;
        for at in 0..self.asks().len() {
            if self.asks()[at].rests() {
                if !self.asks()[at].shut {
                    self.assistant_notice_shut(at, CROWN_MOVED);
                    changed = true;
                }
            } else if self.asks()[at].stand.open() {
                self.assistant_ask_expire(at, CROWN_MOVED);
                changed = true;
            }
        }
        if changed {
            self.assistant_ops_save();
        }
    }

    /// At start: the queue kept none of an assistant's words, so an ask
    /// still on the card was never sent, and one handed over with no report
    /// of it may or may not have gone in. `true` when one changed.
    pub(super) fn assistant_asks_restart(&mut self) -> bool {
        let mut changed = false;
        for ask in self.asks_mut().iter_mut() {
            let (stand, why) = match ask.stand {
                AskStand::Queued => (AskStand::Expired, INTERRUPTED),
                AskStand::Handed => (AskStand::Unsure, HANDED_UNSEEN),
                _ => continue,
            };
            (ask.stand, ask.message) = (stand, why.into());
            changed = true;
        }
        changed
    }

    // ---- the handover ----------------------------------------------------

    /// An assistant's words left the card for the crown's session: the feed
    /// names the road and never the words, the crown's card says whose they
    /// were, and the turn that takes them is caused by that assistant. The
    /// delivery that carries them, an entry owed on the session or a wake
    /// behind its worktree, is stamped with the ask.
    pub(in crate::server) fn assistant_ask_handed(
        &mut self,
        crown: ulid::Ulid,
        fb: &FromBoard,
        bind: &AssistantBind,
        words: u64,
    ) {
        self.feed.board("assistant", "assistant_ask_sent", Some(crown));
        self.crown_said(crown, &format!("{}: {}", fb.name, fb.words));
        let notice =
            self.asks().iter().any(|a| a.grant == bind.grant && a.op == bind.op && a.notice);
        let word = if notice { ASSISTANT_TOLD } else { ASSISTANT_ASKED };
        self.crown_heard_message(crown, word, &fb.name, words, Some(bind.handle.clone()));
        let now = mesimon_core::clock::now_ms();
        if let Some(ask) = self
            .asks_mut()
            .iter_mut()
            .find(|a| a.grant == bind.grant && a.op == bind.op && a.stand == AskStand::Queued)
        {
            (ask.stand, ask.words, ask.handed_ms) = (AskStand::Handed, words, now);
        }
        let key = (bind.grant, bind.op);
        let these = |text: &str| mesimon_core::crownact::words_key(text) == words;
        let owed = self.owed.get_mut(&bind.session).filter(|o| {
            o.assistant.is_none()
                && o.sent.as_ref().or(o.parked.as_ref()).is_some_and(|p| these(&p.text))
        });
        if let Some(o) = owed {
            o.assistant = Some(key);
        } else if let Some(r) = self.pending_resumes.iter_mut().find(|r| {
            r.session == bind.session
                && r.assistant.is_none()
                && r.prompt.as_deref().is_some_and(these)
        }) {
            // The queue held the entry back while a wake waited here, so
            // one that carries these words was made for them.
            r.assistant = Some(AssistantRide { from: fb.clone(), own_wake: true });
        }
        self.assistant_ops_save();
    }

    /// The board gave up on the delivery stamped `key`: its mod never took
    /// the frame in time, its pane never took the paste, or this Mac is
    /// stopping. The words are kept nowhere for a resend, and whether the
    /// crown's session has them is not known: the ask reads `unknown` until
    /// that session reports them, its crown changes or its day ends.
    pub(in crate::server) fn assistant_ask_lost(&mut self, key: AskKey) {
        let handed = |a: &&mut Ask| (a.grant, a.op) == key && a.stand == AskStand::Handed;
        if let Some(ask) = self.asks_mut().iter_mut().find(handed) {
            (ask.stand, ask.message) = (AskStand::Unsure, HANDED_UNTAKEN.into());
            self.assistant_ops_save();
        }
    }

    /// The delivery stamped `key` was acked by the crown's session on a
    /// road whose report carries no text: the handover is confirmed.
    /// `queued` where that ack is of words entered behind a running turn,
    /// into the agent's own queue (agy's Enter): the session has them and
    /// no turn has read them.
    pub(in crate::server) fn assistant_ask_confirmed(&mut self, key: AskKey, queued: bool) {
        let handed = |a: &Ask| (a.grant, a.op) == key && a.stand == AskStand::Handed;
        if let Some(at) = self.asks().iter().position(handed) {
            self.assistant_ask_delivered(at, queued);
            self.assistant_ops_save();
        }
    }

    /// The crown's session `session` reported `words` as its prompt: where
    /// they are an ask handed to that session, the handover is confirmed.
    /// Where they are a question that waited in the agent's own queue
    /// (`queued`), this is the turn that takes it beginning: its end is the
    /// question's own from here.
    pub(in crate::server) fn assistant_ask_heard(&mut self, session: Uuid, words: Option<&str>) {
        let Some(words) = words else { return };
        let key = mesimon_core::crownact::words_key(words);
        let these = |a: &Ask| a.words == key || words.contains(&format!("reply={}", a.handle));
        let heard: Vec<usize> = self
            .asks()
            .iter()
            .enumerate()
            .filter(|(_, a)| a.session == session && a.stand.flying() && these(a))
            .map(|(at, _)| at)
            .collect();
        for at in &heard {
            self.assistant_ask_delivered(*at, false);
        }
        let mut begun = false;
        for ask in self.asks_mut().iter_mut() {
            if ask.session == session && ask.queued && these(ask) {
                (ask.queued, ask.mid_turn, ask.settle_ms) = (false, false, 0);
                begun = true;
            }
        }
        if !heard.is_empty() || begun {
            self.assistant_ops_save();
        }
    }

    // ---- the answer ------------------------------------------------------

    /// `answer_assistant`, from the crown on `ticket`: one answer to the
    /// ask `reply` names, kept for the assistant to read.
    pub(in crate::server) fn agent_answer_assistant(
        &mut self,
        session: Uuid,
        ticket: ulid::Ulid,
        reply: &str,
        text: &str,
    ) -> Response {
        let err = |message: String| Response::Err { message };
        if !self.board.is_crowned(ticket) {
            return err(self.crown_refusal(ticket, "an assistant's ask"));
        }
        // The crown's own agent, never a helper on its ticket.
        if self.board.seat_or_corpse(SeatKey::primary(ticket)).map(|s| s.id) != Some(session) {
            return err("only the crown's own agent answers an assistant".into());
        }
        self.assistant_asks_settle();
        let reply = reply.trim();
        let Some(at) = self.asks().iter().position(|a| a.handle == reply) else {
            return err(format!("no assistant's ask carries the reply handle {reply}"));
        };
        let ask = self.asks()[at].clone();
        if ask.crown != ticket || ask.session != session {
            return err("that ask was handed to another session, which alone answers it".into());
        }
        match ask.stand {
            AskStand::Answered => {
                return err(format!(
                    "{}'s ask {reply} is already answered; an ask takes one answer",
                    ask.name
                ))
            }
            AskStand::Expired => {
                return err(format!(
                    "{}'s ask {reply} is no longer open ({}); nothing was kept",
                    ask.name, ask.message
                ))
            }
            // An answer to words this session never reported would spend
            // the ask on something its agent may not have read.
            AskStand::Queued | AskStand::Handed | AskStand::Unsure => {
                return err(NOT_YET_HAD.into())
            }
            AskStand::Delivered if ask.shut => {
                return err(format!(
                    "{}'s notice {reply} takes no answer now ({}); nothing was kept",
                    ask.name, ask.message
                ))
            }
            AskStand::Delivered => {}
        }
        if !self.assistant_crown_allowed(ask.grant, ticket) {
            self.assistant_asks_close(Some(ask.grant), true);
            return err(format!(
                "the person turned off Words to the crown for {} or disconnected it; nothing \
                 was kept, and nothing leaves this computer for it",
                ask.name
            ));
        }
        // Text alone: scrubbed as anything that leaves the process is, and
        // no attachment marker rides out in it. Never cut.
        let clean = mesimon_core::text::scrub_lines(&mesimon_core::attachment::strip(text));
        let clean = clean.trim();
        if clean.is_empty() {
            return err("nothing to send".into());
        }
        if clean.len() > CROWN_ANSWER_MAX_BYTES {
            return err(format!(
                "the answer is {} bytes and the limit is {CROWN_ANSWER_MAX_BYTES} (8 KiB); \
                 nothing was kept, and the ask is still open for a shorter one",
                clean.len()
            ));
        }
        let now = mesimon_core::clock::now_ms();
        {
            let ask = &mut self.asks_mut()[at];
            ask.stand = AskStand::Answered;
            ask.answer = Some(clean.to_string());
            (ask.answered_ms, ask.message) = (now, String::new());
        }
        if !self.assistant_ops_save() {
            let kept = &mut self.asks_mut()[at];
            (kept.stand, kept.answer, kept.answered_ms) = (ask.stand, None, 0);
            return err("this computer could not save the answer; nothing was kept".into());
        }
        self.feed.board("agent", "answer_assistant", Some(ticket));
        let extra = ActExtra {
            detail: ask.name.clone(),
            msg: Some(ask.handle.clone()),
            ..ActExtra::default()
        };
        self.record_crown_act(ticket, ticket, ANSWERED_ASSISTANT, now, extra);
        self.broadcast();
        Response::AgentAnsweredAssistant {
            assistant: ask.name,
            kept_secs: CROWN_ANSWER_KEPT_MS / 1000,
        }
    }

    /// The questions the crown's session `session` on `ticket` reported as
    /// its prompt and has not answered: handle, whose, and how long ago.
    /// Never the words, never an ask still on its way, and never a notice,
    /// which owes no answer.
    pub(in crate::server) fn assistant_asks_view(
        &self,
        ticket: ulid::Ulid,
        session: Uuid,
    ) -> Vec<AgentAssistantAsk> {
        let now = mesimon_core::clock::now_ms();
        self.asks()
            .iter()
            .filter(|a| a.crown == ticket && a.session == session && a.unanswered())
            .map(|a| AgentAssistantAsk {
                reply: a.handle.clone(),
                assistant: a.name.clone(),
                age_secs: now.saturating_sub(a.handed_ms) / 1000,
            })
            .collect()
    }

    // ---- what the assistant reads ----------------------------------------

    /// Why a read of operation `id` says nothing: it is an ask of the
    /// crown, and the grant's switch is off now. The switch is read again
    /// on every status and every replay, so an answer written before it was
    /// turned off is never read after.
    pub(super) fn assistant_crown_gate(&self, g: &AssistantGrant, id: Uuid) -> Option<wire::Reply> {
        let op = self.assistant_op(g.id, id).filter(|o| o.asked == Asked::AskCrown)?;
        let crown = op.ticket.unwrap_or_default();
        (!self.assistant_crown_allowed(g.id, crown))
            .then(|| wire::Reply::refused(Refusal::SwitchOff, SWITCH_OFF))
    }

    /// Where an ask of the crown stands, in the assistant's words.
    pub(super) fn assistant_crown_report(&self, op: &Op) -> Operation {
        let ask = self.asks().iter().find(|a| a.grant == op.grant && a.op == op.id);
        let allowed = self.assistant_crown_allowed(op.grant, op.ticket.unwrap_or_default());
        // The day is read here, on every status and every replay, and not
        // left to the tick that drops what aged.
        let now = mesimon_core::clock::now_ms();
        let (status, message, answer) = match ask {
            // Recorded and never queued: this Mac stopped in between.
            None => (OpStatus::Expired, INTERRUPTED.to_string(), None),
            // A notice the crown's session has rests there, its day over
            // or not.
            Some(a) if a.rests() && (a.shut || asked_out(a, now)) => {
                (OpStatus::Delivered, NOTICE_SHUT.to_string(), None)
            }
            Some(a) if a.stand.flying() && asked_out(a, now) => {
                (OpStatus::Expired, UNCONFIRMED.to_string(), None)
            }
            Some(a) if a.stand == AskStand::Delivered && asked_out(a, now) => {
                (OpStatus::Expired, NO_ANSWER.to_string(), None)
            }
            Some(a) if a.stand == AskStand::Answered && answer_aged(a, now) => {
                (OpStatus::Answered, ANSWER_AGED.to_string(), None)
            }
            Some(a) => match a.stand {
                AskStand::Queued => {
                    (OpStatus::Queued, "the words wait on the crown's card".into(), None)
                }
                AskStand::Handed => (
                    OpStatus::Queued,
                    "the words were handed to the crown's session, which has not reported \
                     them yet"
                        .into(),
                    None,
                ),
                AskStand::Delivered if a.notice => (OpStatus::Delivered, NOTICE_HAD.into(), None),
                AskStand::Delivered => (OpStatus::Delivered, QUESTION_HAD.into(), None),
                AskStand::Answered => match a.answer.as_ref().filter(|_| allowed) {
                    Some(text) => {
                        (OpStatus::Answered, "the crown answered".into(), Some(text.clone()))
                    }
                    None if a.message.is_empty() => {
                        (OpStatus::Answered, ANSWER_DROPPED.into(), None)
                    }
                    None => (OpStatus::Answered, a.message.clone(), None),
                },
                AskStand::Expired => (OpStatus::Expired, a.message.clone(), None),
                AskStand::Unsure if a.message.is_empty() => {
                    (OpStatus::Unknown, HANDED_UNSEEN.into(), None)
                }
                AskStand::Unsure => (OpStatus::Unknown, a.message.clone(), None),
            },
        };
        Operation {
            operation: op.id,
            status,
            asked: Some(Asked::AskCrown),
            ticket: None,
            column: None,
            existing: false,
            reason: None,
            message,
            answer,
            message_kind: Some(ask.map_or(
                if op.notice { MessageKind::Notice } else { MessageKind::Question },
                Ask::kind,
            )),
        }
    }

    #[cfg(test)]
    pub(in crate::server) fn assistant_asks_open(&self) -> usize {
        self.asks().iter().filter(|a| a.stand.open()).count()
    }

    /// The handle of the ask made under `op`, for a test to answer by.
    #[cfg(test)]
    pub(in crate::server) fn assistant_ask_handle(&self, op: Uuid) -> Option<String> {
        self.asks().iter().find(|a| a.op == op).map(|a| a.handle.clone())
    }

    /// Why the ask made under `op` ended, where it did.
    #[cfg(test)]
    pub(in crate::server) fn assistant_ask_ended(&self, op: Uuid) -> Option<String> {
        self.asks()
            .iter()
            .find(|a| a.op == op && a.stand == AskStand::Expired)
            .map(|a| a.message.clone())
    }

    /// Age an ask's clocks by `ms`, for a test of the day's end.
    #[cfg(test)]
    pub(in crate::server) fn assistant_asks_age(&mut self, ms: u64) {
        for ask in self.asks_mut() {
            ask.at_ms = ask.at_ms.saturating_sub(ms);
            ask.handed_ms = ask.handed_ms.saturating_sub(ms);
            ask.delivered_ms = ask.delivered_ms.saturating_sub(ms);
            ask.answered_ms = ask.answered_ms.saturating_sub(ms);
        }
    }

    /// Whether the question under `handle` was said back to the crown.
    #[cfg(test)]
    pub(in crate::server) fn assistant_ask_reminded(&self, handle: &str) -> bool {
        self.asks().iter().any(|a| a.handle == handle && a.reminded)
    }
}

/// An ask that left the card a day ago and is still unanswered.
fn asked_out(a: &Ask, now: u64) -> bool {
    now.saturating_sub(a.handed_ms) >= CROWN_ANSWER_KEPT_MS
}

/// An answer kept its day.
fn answer_aged(a: &Ask, now: u64) -> bool {
    a.answer.is_some() && now.saturating_sub(a.answered_ms) >= CROWN_ANSWER_KEPT_MS
}

/// A refusal in the few words the crown's page has room for at 80
/// columns: why the board turned an assistant's message away.
fn refused_why(message: &str) -> &'static str {
    match message {
        NO_AGENT => "the crown has no agent",
        EXTERNAL => "the crown's agent runs outside mesimon",
        AT_DIALOG => "the crown waits on your answer",
        PERSON_FIRST => "your own words go to the crown first",
        ASLEEP_NO_STARTS | ASLEEP_KEYBOARD => "the crown is asleep",
        SHELL_LINE => "the crown's box holds a shell line",
        _ => "this Mac could not take it",
    }
}

/// How a message ended with no answer, in the few words its line on the
/// crown's page says after `ended:`; a question the crown had for a day is
/// `closed unanswered after a day`.
fn closed_why(message: &str) -> &'static str {
    match message {
        NO_ANSWER => mesimon_core::crownact::UNANSWERED_A_DAY,
        UNCONFIRMED | HANDED_UNSEEN | HANDED_UNTAKEN => "the crown never confirmed it",
        SWITCHED_OFF => "you turned Words to the crown off",
        DISCONNECTED => "its assistant was disconnected",
        CROWN_MOVED => "the crown moved to another ticket",
        SEAT_CHANGED => "the crown's session changed",
        AT_DIALOG => "the crown waits on your answer",
        PERSON_FIRST => "your own words went first",
        INTERRUPTED => "this Mac stopped before it went",
        _ => "it could not be delivered",
    }
}
