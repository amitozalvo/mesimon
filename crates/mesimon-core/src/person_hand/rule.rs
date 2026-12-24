//! One rule for what the person may do with an open hand, and from where
//! (T-1952). The board, the paired phone's allowlist and the daemon's writers
//! each worked this out over the hand's status, and four tickets fixed one
//! copy drifting from another. The daemon gathers [`Facts`] once; the phone's
//! allowlist and the writers read them here.
//!
//! `testdata/hand_rule_asks.tsv` pins every cell. It was written by probing
//! the writers and the phone's reads before any of them read this module, and
//! a test walks the whole cell space against it: a set that grew fails as
//! widened, one that shrank fails too.
//!
//! A crown's proposed setup change has its own facts and table
//! ([`Proposal`]): [`Kind::of`] is `None` for one, and [`Hand`] is either.
//! What the board itself offers is not here yet.

use super::{HandStatus, OpenHand};

#[cfg(any(test, feature = "test-support"))]
pub mod table;

macro_rules! words {
    ($(#[$m:meta])* $name:ident { $($(#[$vm:meta])* $v:ident = $w:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $name { $($(#[$vm])* $v),+ }
        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$v),+];
            pub fn word(self) -> &'static str { match self { $($name::$v => $w),+ } }
        }
    };
}

words! {
    /// One thing the person does with a hand.
    Act {
        Answer = "answer",
        Clarify = "clarify",
        Acknowledge = "acknowledge",
        Done = "done",
        Lower = "lower",
        /// An answer whose delivery is unknown, sent again.
        Resend = "resend",
        /// An answer its asker never took, cancelled.
        Cancel = "cancel",
        /// An answer held as a provider command, reworded.
        Edit = "edit",
        /// A read: the phone opens a hand whose target changed. No writer takes it.
        Inspect = "inspect",
        /// A proposed setup change, written whole.
        Approve = "approve",
        Reject = "reject",
        /// An approved one, put back.
        Undo = "undo",
        /// A completed one's receipt, retired.
        Dismiss = "dismiss",
    }
}

mod proposal;
pub use proposal::{dismissible, held_back, Body, Proposal, Said};
mod read;
pub use read::{read, sole_open_answer, Desk, ASSISTANT_HAND};

impl Act {
    /// The act a reply's `kind` word names.
    pub fn reply(kind: &str) -> Option<Act> {
        REPLIES.into_iter().find(|a| a.word() == kind)
    }
}

/// The replies, in the order the phone lists them.
const REPLIES: [Act; 4] = [Act::Done, Act::Answer, Act::Acknowledge, Act::Clarify];

/// A set of acts.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Acts(u16);

impl Acts {
    pub const NONE: Acts = Acts(0);

    pub fn of(acts: &[Act]) -> Acts {
        acts.iter().fold(Acts::NONE, |set, &a| set.with(a))
    }
    pub fn has(self, act: Act) -> bool {
        self.0 & (1 << act as u16) != 0
    }
    #[must_use]
    pub fn with(self, act: Act) -> Acts {
        Acts(self.0 | 1 << act as u16)
    }
    #[must_use]
    pub fn and(self, other: Acts) -> Acts {
        Acts(self.0 | other.0)
    }
    /// The acts here that `other` lacks.
    #[must_use]
    pub fn beyond(self, other: Acts) -> Acts {
        Acts(self.0 & !other.0)
    }
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
    pub fn iter(self) -> impl Iterator<Item = Act> {
        Act::ALL.iter().copied().filter(move |&a| self.has(a))
    }
    /// The replies among them, as the phone lists them.
    pub fn reply_words(self) -> Vec<&'static str> {
        REPLIES.into_iter().filter(|&a| self.has(a)).map(Act::word).collect()
    }
}

impl std::fmt::Debug for Acts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.is_empty() {
            return f.write_str("-");
        }
        f.write_str(&self.iter().map(Act::word).collect::<Vec<_>>().join(","))
    }
}

words! {
    /// What the hand asks.
    Kind {
        /// Words alone: no typed ask.
        Plain = "plain",
        /// Two to nine choices.
        Decision = "decision",
        /// One choice, or ten or more: a count no agent's ask is saved with.
        DecisionOdd = "decision-odd",
        DecisionEmpty = "decision-empty",
        Question = "question",
        Notice = "notice",
        Step = "step",
        /// A kind this build does not know.
        Unknown = "unknown",
    }
}

impl Kind {
    /// `None` for a proposed setup change, which [`Proposal`] reads.
    pub fn of(h: &OpenHand) -> Option<Kind> {
        let Some(ask) = &h.ask else { return Some(Kind::Plain) };
        Some(match ask.kind.as_str() {
            crate::proposal::KIND => return None,
            "decision" => match ask.options.len() {
                0 => Kind::DecisionEmpty,
                2..=9 => Kind::Decision,
                _ => Kind::DecisionOdd,
            },
            "question" => Kind::Question,
            "notice" => Kind::Notice,
            "step" => Kind::Step,
            _ => Kind::Unknown,
        })
    }
}

words! {
    /// The kind of the person's last words on the hand.
    Last {
        None = "none",
        Answer = "answer",
        Clarify = "clarify",
        Done = "done",
        Acknowledge = "acknowledge",
        Other = "other",
    }
}

impl Last {
    pub fn of(h: &OpenHand) -> Last {
        match h.responses.last().map(|r| r.kind.as_str()) {
            None => Last::None,
            Some("answer") => Last::Answer,
            Some("clarify") => Last::Clarify,
            Some("done") => Last::Done,
            Some("acknowledge") => Last::Acknowledge,
            Some(_) => Last::Other,
        }
    }
    fn act(self) -> Option<Act> {
        match self {
            Last::Answer => Some(Act::Answer),
            Last::Clarify => Some(Act::Clarify),
            Last::Done => Some(Act::Done),
            Last::Acknowledge => Some(Act::Acknowledge),
            Last::None | Last::Other => None,
        }
    }
}

words! {
    /// Where the last words were addressed, against where the asker is now.
    Sent {
        /// No words, or words with no address.
        Nowhere = "nowhere",
        /// The asker's conversation as it is now.
        Current = "current",
        /// The asker's session, in a conversation it has since left.
        Moved = "moved",
        /// Another session, or an asker this board does not know.
        Other = "other",
    }
}

words! {
    /// The session that raised the hand, as this board knows it.
    Seat {
        /// No conversation of it is known here.
        Away = "away",
        /// The same, and another of the person's computers runs the ticket.
        Sibling = "sibling",
        /// A record here that is not the ticket's agent now: ended, only
        /// observed, or replaced.
        Idle = "idle",
        /// The ticket's agent, asleep.
        Parked = "parked",
        /// The ticket's agent, with a pane.
        Pane = "pane",
    }
}

words! {
    /// Who asks to act.
    Caller {
        /// The person at this computer.
        Board = "board",
        /// A paired phone on the typed-answer page.
        Phone = "phone",
        /// A paired phone on the page that only chooses a decision's option.
        PhoneV1 = "phone-v1",
    }
}

/// The road a reply arrives by: each has its own gate before the checks
/// they share.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Road {
    Board,
    /// A decision's chosen option, from the older page.
    PhoneDecision,
    PhoneAnswer,
    /// A held answer reworded, which its holder already checked.
    PhoneReply,
    /// A connected assistant's answer to the crown's own hand (T-2066).
    Assistant,
}

/// Why a write is refused: the first reason, in the order the writers give
/// their words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// The phone was not offered it.
    NotOffered,
    /// A hand of words alone takes a question back, or Lower.
    TakesLower,
    NoConversation,
    /// The hand is no longer at a status that takes the reply.
    Changed,
    NoAsker,
    /// The reply is not one this kind of ask takes.
    Mismatch,
    /// An ask is lowered only when stranded or, at the board, when its
    /// answer's delivery is unknown; with its revision.
    NeedsTyped,
    OnTheWay,
    /// The ticket, and a proposal's body, are on another of the person's
    /// computers: a phone acts through the one that holds them.
    Elsewhere,
    /// This computer only views the shared board.
    Viewer,
    /// The proposal's body is not one to act on; the body's check has the words.
    Body,
    /// Part of the proposal is written: it is approved or rejected, not asked about.
    Partial,
    /// The person's question gave the proposal back to the crown.
    WithCrown,
    /// The proposal is applied, rejected or undone: its receipt is
    /// dismissed, not cancelled.
    Decided,
    /// The words were addressed to no session this computer can find.
    Unsent,
    /// The asker left the conversation the words went to, and no crown
    /// carries them across.
    Moved,
}

/// What the rule reads of any open hand: an ask's facts, or a proposal's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hand {
    Ask(Facts),
    Change(Proposal),
}

impl Hand {
    pub fn phone_replies(&self) -> Acts {
        match self {
            Hand::Ask(f) => f.phone_replies(),
            Hand::Change(p) => p.phone_replies(),
        }
    }
    pub fn phone_decision(&self) -> bool {
        matches!(self, Hand::Ask(f) if f.phone_decision())
    }
    pub fn recovery(&self) -> Option<Act> {
        match self {
            Hand::Ask(f) => f.recovery(),
            Hand::Change(p) => p.recovery(),
        }
    }
    pub fn reply_refusal(&self, road: Road, act: Option<Act>) -> Option<Why> {
        match self {
            Hand::Ask(f) => f.reply_refusal(road, act),
            Hand::Change(p) => p.reply_refusal(road, act),
        }
    }
    pub fn desk_refusal(&self, act: Act) -> Option<Why> {
        match self {
            Hand::Ask(f) => f.desk_refusal(act),
            Hand::Change(p) => p.desk_refusal(act),
        }
    }
    pub fn lower_refusal(&self, caller: Caller) -> Option<Why> {
        match self {
            Hand::Ask(f) => f.lower_refusal(caller),
            Hand::Change(p) => p.lower_refusal(caller),
        }
    }
    /// The person's question back went to a conversation the crown has
    /// since left: only a new question restarts the exchange.
    pub fn asks_again(&self) -> bool {
        match self {
            Hand::Ask(f) => f.asks_again(),
            Hand::Change(p) => p.asks_again(),
        }
    }
    /// `typed` is the typed-answer page, `decides` the one that also
    /// decides proposals.
    pub fn phone_lower(&self, typed: bool, decides: bool) -> bool {
        match self {
            Hand::Ask(f) => f.phone_lower(typed),
            Hand::Change(p) => p.phone_lower(typed, decides),
        }
    }
}

/// Everything the rule reads. The daemon gathers it; nothing here does I/O.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Facts {
    pub kind: Kind,
    pub status: HandStatus,
    pub last: Last,
    pub sent: Sent,
    /// The hand names the conversation that raised it.
    pub conversation: bool,
    /// Open again because its last answer was declined before it was sent.
    pub declined: bool,
    /// An undelivered answer covers this hand alone. True where there is none.
    pub alone: bool,
    /// This computer only views the shared board.
    pub viewer: bool,
    /// This computer holds the ticket.
    pub held: bool,
    pub seat: Seat,
    /// The asker is still in the conversation that raised the hand.
    pub same: bool,
    /// The asker is the crowned ticket's agent, which takes a reply across
    /// its conversations.
    pub crown: bool,
    /// The undelivered words came from a paired phone. False where none
    /// are undelivered.
    pub phoned: bool,
}

impl Facts {
    fn seated(&self) -> bool {
        matches!(self.seat, Seat::Parked | Seat::Pane)
    }

    /// The phone types only into the seat that asked.
    fn phone_asker(&self) -> bool {
        self.seated() && (self.same || self.crown)
    }

    /// The person's question back was answered to a conversation the crown
    /// has since left: only a new question restarts the exchange.
    fn asks_again(&self) -> bool {
        self.status == HandStatus::Waiting
            && self.last == Last::Clarify
            && matches!(self.sent, Sent::Moved | Sent::Other)
            && self.crown
    }

    /// No asker here can take an answer, so the person may retire the ask.
    fn stranded(&self) -> bool {
        self.status == HandStatus::AskerUnavailable
            || matches!(
                self.status,
                HandStatus::Unset
                    | HandStatus::Open
                    | HandStatus::Waiting
                    | HandStatus::DeliveryUnknown
                    | HandStatus::UnsafeInput
            ) && !(self.seated() && self.same)
                && !self.crown
    }

    /// The replies the phone's page lists, which is also its write allowlist.
    pub fn phone_replies(&self) -> Acts {
        if self.viewer || !self.held || !self.phone_asker() {
            return Acts::NONE;
        }
        if self.asks_again() {
            return Acts::of(&[Act::Clarify]);
        }
        // A hand of words alone carries no status until it is asked about;
        // an ask is open.
        let open = match self.status {
            HandStatus::Open => true,
            HandStatus::Unset => self.kind == Kind::Plain,
            _ => false,
        };
        if !open {
            return Acts::NONE;
        }
        match self.kind {
            Kind::Plain => Acts::of(&[Act::Clarify]),
            Kind::Decision | Kind::Question => Acts::of(&[Act::Answer, Act::Clarify]),
            Kind::Notice => Acts::of(&[Act::Acknowledge, Act::Clarify]),
            Kind::Step => Acts::of(&[Act::Done, Act::Answer, Act::Clarify]),
            Kind::DecisionOdd | Kind::DecisionEmpty | Kind::Unknown => Acts::NONE,
        }
    }

    /// The replies a connected assistant gives a hand the crown's own
    /// session raised (T-2066), which is also its write allowlist: a
    /// decision's option, a question's answer, a step reported done, a
    /// notice acknowledged, on an ask that is open on the computer that
    /// holds its ticket. Never a question back, an answer in a step's
    /// place, a hand of words alone, or anything about words on their way.
    /// Whose hand it is and where its agent sits are the daemon's to judge
    /// (`assistant_crown_seat`): a notice is acknowledged whatever the seat.
    pub fn assistant_replies(&self) -> Acts {
        if self.viewer || !self.held || self.status != HandStatus::Open {
            return Acts::NONE;
        }
        match self.kind {
            Kind::Decision | Kind::Question => Acts::of(&[Act::Answer]),
            Kind::Notice => Acts::of(&[Act::Acknowledge]),
            Kind::Step => Acts::of(&[Act::Done]),
            Kind::Plain | Kind::DecisionOdd | Kind::DecisionEmpty | Kind::Unknown => Acts::NONE,
        }
    }

    /// The older page's one button: a decision's option, typed into the pane
    /// of the conversation that asked.
    pub fn phone_decision(&self) -> bool {
        self.kind == Kind::Decision
            && self.status == HandStatus::Open
            && self.seat == Seat::Pane
            && self.same
            && self.phone_replies().has(Act::Answer)
    }

    /// What the phone may do about an answer that did not arrive: what its
    /// page offers, and all of it the writers take but Inspect, a read.
    pub fn recovery(&self) -> Option<Act> {
        if self.viewer || !self.held {
            return None;
        }
        let eligible = self.phone_asker() && (self.sent == Sent::Current || self.crown);
        // The batch writer finds the words by the session they went to, and
        // a decision with no choices has no answer to resend.
        let resends = matches!(self.sent, Sent::Current | Sent::Moved)
            && !(self.kind == Kind::DecisionEmpty && self.last == Last::Answer);
        // The held reply reworded is still one this ask takes.
        let edits = || {
            self.last.act().is_some_and(|a| self.reply_refusal(Road::PhoneReply, Some(a)).is_none())
        };
        match self.status {
            HandStatus::Stale => Some(Act::Inspect),
            HandStatus::UnsafeInput
            | HandStatus::DeliveryUnknown
            | HandStatus::AskerUnavailable
                if self.last == Last::None || !self.alone =>
            {
                None
            }
            HandStatus::AskerUnavailable => Some(Act::Cancel),
            HandStatus::DeliveryUnknown if eligible && self.seat == Seat::Pane && resends => {
                Some(Act::Resend)
            }
            HandStatus::UnsafeInput if eligible && edits() => Some(Act::Edit),
            _ => None,
        }
    }

    /// Why the writer refuses reply `act` by `road`; `None` admits it. An
    /// `act` of `None` is a reply word no hand takes.
    pub fn reply_refusal(&self, road: Road, act: Option<Act>) -> Option<Why> {
        let offered = match road {
            Road::PhoneAnswer => act.is_some_and(|a| self.phone_replies().has(a)),
            Road::PhoneDecision => act == Some(Act::Answer) && self.phone_decision(),
            Road::Assistant => act.is_some_and(|a| self.assistant_replies().has(a)),
            Road::Board | Road::PhoneReply => true,
        };
        if !offered {
            return Some(Why::NotOffered);
        }
        let plain = self.kind == Kind::Plain;
        if plain && act != Some(Act::Clarify) {
            return Some(Why::TakesLower);
        }
        if plain && !self.conversation {
            return Some(Why::NoConversation);
        }
        let open = match self.status {
            HandStatus::Open => true,
            HandStatus::Unset => plain,
            HandStatus::UnsafeInput => !plain || road == Road::PhoneReply,
            _ => false,
        };
        if !(open || act == Some(Act::Clarify) && self.asks_again()) {
            return Some(Why::Changed);
        }
        let routed = match self.seat {
            Seat::Parked | Seat::Pane => self.same || self.crown,
            Seat::Idle => self.same,
            Seat::Sibling => road == Road::Board,
            Seat::Away => false,
        };
        if !routed {
            return Some(Why::NoAsker);
        }
        let fits = matches!(
            (act, self.kind),
            (Some(Act::Clarify), _)
                | (Some(Act::Acknowledge), Kind::Notice)
                | (
                    Some(Act::Answer),
                    Kind::Question | Kind::Step | Kind::Decision | Kind::DecisionOdd
                )
                | (Some(Act::Done), Kind::Step)
        );
        (!fits).then_some(Why::Mismatch)
    }

    /// Why the desk's own Cancel or Resend of undelivered words is
    /// refused, in the batch writers' order; `None` admits it.
    pub fn desk_refusal(&self, act: Act) -> Option<Why> {
        if act == Act::Cancel {
            return (self.status != HandStatus::AskerUnavailable).then_some(Why::Changed);
        }
        if self.sent == Sent::Nowhere {
            return Some(Why::Unsent);
        }
        // Another of the person's computers runs the asker: the words wait
        // in the hand for it, as a send does. A phone's words are its own
        // computer's to send again.
        let remote = self.seat == Seat::Sibling && !self.phoned;
        if !remote {
            if self.sent == Sent::Moved && !self.crown {
                return Some(Why::Moved);
            }
            // Words that left the hand's own conversation go only to a crown.
            let astray = self.conversation && !self.same && !self.crown;
            if self.seat != Seat::Pane || self.sent == Sent::Other || astray {
                return Some(Why::NoAsker);
            }
        }
        (self.status != HandStatus::DeliveryUnknown).then_some(Why::Changed)
    }

    /// Why the writer refuses Lower from `caller`; `None` admits it. A
    /// phone lowers only through the computer that holds the ticket.
    pub fn lower_refusal(&self, caller: Caller) -> Option<Why> {
        let lowers = lets_go(&self.status, caller) || self.held && self.stranded();
        if self.kind != Kind::Plain && !lowers {
            return Some(Why::NeedsTyped);
        }
        if caller != Caller::Board && !self.held {
            return Some(Why::Elsewhere);
        }
        matches!(self.status, HandStatus::Queued | HandStatus::Sending).then_some(Why::OnTheWay)
    }

    /// Whether the phone's page shows Lower.
    pub fn phone_lower(&self, typed: bool) -> bool {
        let plain_open = self.kind == Kind::Plain
            && match self.status {
                HandStatus::Unset | HandStatus::Waiting => true,
                HandStatus::Open => !self.declined,
                _ => false,
            };
        !self.viewer
            && !self.phone_decision()
            && self.held
            && (plain_open || typed && self.recovery().is_none() && self.stranded())
    }
}

/// The person at the board may always let go of words whose delivery is
/// unknown, whoever asked and wherever the asker is now (the person's
/// decision, T-2074): nothing is on its way any more, and only they or the
/// asker can say it arrived. A phone keeps its own rule and offers Resend.
fn lets_go(status: &HandStatus, caller: Caller) -> bool {
    caller == Caller::Board && *status == HandStatus::DeliveryUnknown
}

/// What the writers admit from `caller`. A viewer of a shared board is
/// turned away before any writer: at the desk and on the phone alike.
pub fn allowed(f: &Facts, caller: Caller) -> Acts {
    if f.viewer {
        return Acts::NONE;
    }
    let replies = |road| {
        REPLIES
            .into_iter()
            .filter(|&a| f.reply_refusal(road, Some(a)).is_none())
            .fold(Acts::NONE, Acts::with)
    };
    let mut acts = match caller {
        Caller::Board => [Act::Cancel, Act::Resend]
            .into_iter()
            .filter(|&a| f.last != Last::None && f.desk_refusal(a).is_none())
            .fold(replies(Road::Board), Acts::with),
        Caller::PhoneV1 => replies(Road::PhoneDecision),
        Caller::Phone => {
            let recovery = f.recovery().filter(|a| *a != Act::Inspect);
            recovery.into_iter().fold(replies(Road::PhoneAnswer), Acts::with)
        }
    };
    if f.lower_refusal(caller).is_none() {
        acts = acts.with(Act::Lower);
    }
    acts
}

/// Whether a hand of `kind` takes an answer from the person at the board
/// now: an ask open or held, a hand of words alone not yet asked about.
pub fn answerable(kind: Kind, status: &HandStatus) -> bool {
    match kind {
        Kind::Plain => matches!(status, HandStatus::Unset | HandStatus::Open),
        _ => matches!(status, HandStatus::Open | HandStatus::UnsafeInput),
    }
}

/// A status the open hand recovers at the board: delivery unknown, its
/// asker gone, its target stale.
pub fn recovers(status: &HandStatus) -> bool {
    matches!(status, HandStatus::DeliveryUnknown | HandStatus::AskerUnavailable | HandStatus::Stale)
}

/// The one row the open hand offers about words that did not arrive.
pub fn recovery_row(status: &HandStatus) -> Option<Act> {
    match status {
        HandStatus::DeliveryUnknown => Some(Act::Resend),
        HandStatus::AskerUnavailable => Some(Act::Cancel),
        _ => None,
    }
}

impl Facts {
    /// The board offers the question back: an ask that takes an answer, a
    /// hand of words alone whose raising conversation the board knows, or
    /// a question to ask again.
    pub fn board_clarifies(&self) -> bool {
        self.asks_again()
            || answerable(self.kind, &self.status)
                && (self.kind != Kind::Plain || self.conversation)
    }

    /// The rows of the hand Enter opens at the board, and what its answer
    /// field sends; none where Enter opens nothing to answer.
    pub fn board_rows(&self) -> Acts {
        if let Some(row) = recovery_row(&self.status) {
            return Acts::of(&[row]);
        }
        let own = match (&self.status, self.kind) {
            _ if !answerable(self.kind, &self.status) => return Acts::NONE,
            // A hand of words alone is lowered from its own row.
            (_, Kind::Plain) => Acts::of(&[Act::Lower]),
            // A held answer's words, and a question's answer: the field.
            (HandStatus::UnsafeInput, _) | (_, Kind::Question) => return Acts::of(&[Act::Answer]),
            (_, Kind::Decision | Kind::DecisionOdd) => Acts::of(&[Act::Answer]),
            (_, Kind::Notice) => Acts::of(&[Act::Acknowledge]),
            (_, Kind::Step) => Acts::of(&[Act::Done, Act::Answer]),
            (_, Kind::DecisionEmpty | Kind::Unknown) => Acts::NONE,
        };
        let mut rows = own;
        if self.board_clarifies() {
            rows = rows.with(Act::Clarify);
        }
        if self.kind != Kind::Plain && self.lower_refusal(Caller::Board).is_none() {
            rows = rows.with(Act::Lower);
        }
        rows
    }
}

/// What the board's own page offers: its hints and the open hand's rows.
pub fn shown_on_board(f: &Facts) -> Acts {
    let mut acts = f.board_rows();
    if f.board_clarifies() {
        acts = acts.with(Act::Clarify);
    }
    if f.lower_refusal(Caller::Board).is_none() {
        acts = acts.with(Act::Lower);
    }
    acts
}

/// What a paired phone's page is offered. `typed` is the typed-answer page.
pub fn shown_on_phone(f: &Facts, typed: bool) -> Acts {
    let mut acts = Acts::NONE;
    if typed {
        acts = f.recovery().into_iter().fold(f.phone_replies(), Acts::with);
    }
    if f.phone_decision() {
        acts = acts.with(Act::Answer);
    }
    if f.phone_lower(typed) {
        acts = acts.with(Act::Lower);
    }
    acts
}

#[cfg(test)]
mod tests {
    use super::table::{self, Space};

    /// Every cell of the fact space has exactly one row, and the rule says
    /// of it what the entry points did before they read the rule. This is
    /// the phone's allowlist and the writers' admission: a set that grew is
    /// a widening, and no cell changes without the person's decision.
    fn walk(space: &Space, file: &str) {
        let rows = space.expand(&space.parse(file));
        let cells = space.cells();
        assert_eq!(rows.len(), cells.len(), "rows cover cells the fact space lacks");
        let mut wrong = Vec::new();
        for c in &cells {
            let Some(row) = rows.get(c) else {
                wrong.push(format!("no row: {}", space.words(c)));
                continue;
            };
            for line in space.differences(row, &(space.ruled)(c)) {
                wrong.push(format!("{line}: {}", space.words(c)));
            }
        }
        wrong.sort();
        let total = wrong.len();
        wrong.dedup_by_key(|w| w.split(": ").next().map(str::to_owned));
        assert!(wrong.is_empty(), "{total} cells differ, one of each kind:\n{}", wrong.join("\n"));
    }

    #[test]
    fn the_rule_allows_and_shows_exactly_what_the_table_pins_in_every_cell() {
        walk(&table::asks(), include_str!("../../testdata/hand_rule_asks.tsv"));
    }

    /// An assistant's replies (T-2066) in every cell of the fact space, read
    /// against what the table pins for the board and the phone: never an
    /// act beyond the three, never one the board's own writer would refuse
    /// for the hand's kind and status, and wherever the phone is offered
    /// replies, the phone's without the question back and without a typed
    /// answer in a step's place. A set that grew fails here.
    #[test]
    fn an_assistants_replies_are_the_phones_without_the_question_back_in_every_cell() {
        use super::super::HandStatus;
        use super::{Act, Acts, Kind, Road};
        let space = table::asks();
        let three = Acts::of(&[Act::Answer, Act::Done, Act::Acknowledge]);
        let mut offered = 0;
        for c in space.cells() {
            let f = table::facts(&c);
            let ours = f.assistant_replies();
            assert!(ours.beyond(three).is_empty(), "{}: {ours:?}", space.words(&c));
            if !ours.is_empty() {
                offered += 1;
                assert!(
                    f.status == HandStatus::Open && f.held && !f.viewer && f.kind != Kind::Plain,
                    "{}",
                    space.words(&c)
                );
            }
            for act in Act::ALL {
                let admitted = f.reply_refusal(Road::Assistant, Some(*act)).is_none();
                // Its road admits nothing it is not offered.
                assert!(!admitted || ours.has(*act), "{} {act:?}", space.words(&c));
            }
            let phone = f.phone_replies();
            if phone.is_empty() || phone == Acts::of(&[Act::Clarify]) {
                continue;
            }
            let mut want = phone.beyond(Acts::of(&[Act::Clarify]));
            if f.kind == Kind::Step {
                want = want.beyond(Acts::of(&[Act::Answer]));
            }
            assert_eq!(ours, want, "{}", space.words(&c));
        }
        assert!(offered > 0);
    }

    #[test]
    fn the_proposal_rule_allows_and_shows_exactly_what_its_table_pins_in_every_cell() {
        walk(&table::proposals(), include_str!("../../testdata/hand_rule_proposals.tsv"));
    }
}
