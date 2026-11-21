//! A raised hand, its ask and what is owed after it (T-1421): the contract.
//!
//! One record per hand, saved whole in its ticket's file in one write. A hand
//! ends only by an event that names its token; nothing here reads a
//! transcript, and a turn starting or ending is not an event that changes
//! anything. The daemon's whole part is: build an [`Env`] from facts it
//! holds, call [`apply`], save the returned [`Hands`], and only then replace
//! its own copy (save, then commit).
//!
//! **The contract is slice 0's, the rules slice 1's.** The persisted types,
//! the events, [`check`] (the invariants) and the three definitions the plan
//! fixes ([`crown_claims`], [`crown_can_act`], [`route`]) are the contract.
//! The bodies of [`apply`] and [`view`] are the rules, judged by `hand/tests`
//! (the explorer, the expected-outcome table and the named scripts), which
//! the rules' author does not edit. Nothing is wired in yet.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use ulid::Ulid;
use uuid::Uuid;

/// How long an idle crown keeps a hand before it becomes the person's (the
/// person's first question; the default until they say otherwise).
pub const CROWN_IDLE_MS: u64 = 15 * 60 * 1000;
/// How long a hand stays with a crown that cannot act on it.
pub const CROWN_UNABLE_MS: u64 = 60 * 1000;
/// The undo window of the person's answer, kept by the board.
pub const UNDO_MS: u64 = 2_500;
/// How long a submitted answer waits for its receipt before it reads
/// unconfirmed.
pub const UNCONFIRMED_MS: u64 = 30_000;
/// How many closed hands keep their raise's key for a late retry.
pub const CLOSED_KEYS: usize = 16;

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn is_zero64(n: &u64) -> bool {
    *n == 0
}

/// Who a hand waits on.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum HandTo {
    #[default]
    Person,
    Crown,
}

impl HandTo {
    pub fn is_person(&self) -> bool {
        *self == HandTo::Person
    }
}

/// The kinds of answer an ask takes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AskKind {
    #[default]
    YesNo,
    Pick,
    Text,
    /// The person did something. Never a crown's to give.
    Tick,
}

/// What a hand asks for, beyond its words.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Ask {
    pub kind: AskKind,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub why: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub done_when: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<String>,
}

/// The person's answer inside its undo window.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Pending {
    /// Which attempt this is: the hand's `attempts` when it was accepted.
    pub attempt: u32,
    /// The answer as the words that will be sent.
    pub words: String,
    /// When the person gave it, by the wall clock. A record; no rule reads
    /// it. The hold is the daemon's own elapsed time ([`Event::Commit`]).
    pub at: u64,
}

/// The `[raised]` table. `at`, `by` and `reason` are main's and are always
/// written, so an older build reads any open hand as the person's.
///
/// Scalars first, tables last: a scalar serialized after a table is an
/// error in TOML.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Raised {
    pub at: String,
    pub by: String,
    pub reason: String,
    /// Minted per raise by the daemon. Empty only in a file an older build
    /// wrote; a load mints one.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// The shim's per-call key, empty for a protocol-1 shim.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub key: String,
    /// The ticket's worker conversation when the hand was made, if any. For
    /// a crown's line it is named then and is never the author.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worker: Option<Uuid>,
    #[serde(skip_serializing_if = "HandTo::is_person")]
    pub to: HandTo,
    /// The crown ticket it is with. Set exactly while `to` is the crown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crown: Option<Ulid>,
    /// Bumped at every owner change. With `id` it is the hand's token.
    #[serde(skip_serializing_if = "is_zero")]
    pub rev: u32,
    /// When it came to the person, or first to a crown. A move from one
    /// crown to another does not restart it, so the fifteen minutes run from
    /// when a hand first came to any crown; the person handing it back
    /// starts them again. Never zero on an open hand: a hand read from an
    /// older build's file takes that build's own stamp.
    #[serde(skip_serializing_if = "is_zero64")]
    pub since: u64,
    /// The crown session that read a sentence naming this id at this `rev`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub told: Option<Uuid>,
    /// When a settle first found the crown unable to act on it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unable_since: Option<u64>,
    /// The crown that passed it: the one the person may hand it back to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub passed_by: Option<Ulid>,
    /// Handed back; the crown's next sentence says so.
    #[serde(skip_serializing_if = "is_false")]
    pub returned: bool,
    /// The person has handed this hand back once. It is offered once per
    /// hand, not once per pass: a hand passed again is answered.
    #[serde(skip_serializing_if = "is_false")]
    pub back_spent: bool,
    /// The words are the crown's own line. Never handed back.
    #[serde(skip_serializing_if = "is_false")]
    pub crown_line: bool,
    /// Whose line it is: the crown ticket that wrote it. Set exactly when
    /// `crown_line` is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_of: Option<Ulid>,
    /// Not raised by this build. Display only; no rule reads it.
    #[serde(skip_serializing_if = "is_false")]
    pub legacy: bool,
    /// How many answers the person has started on this hand. The next
    /// answer names this number, so a replayed one is stale.
    #[serde(skip_serializing_if = "is_zero")]
    pub attempts: u32,
    /// The words of the hand this one replaced, one level.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replaced: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ask: Option<Ask>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending: Option<Pending>,
}

impl Raised {
    pub fn token(&self) -> Token {
        Token { id: self.id.clone(), rev: self.rev }
    }

    pub fn is_tick(&self) -> bool {
        self.ask.as_ref().is_some_and(|a| a.kind == AskKind::Tick)
    }
}

/// What every act on a hand names: the hand and its owner change.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Token {
    pub id: String,
    pub rev: u32,
}

impl std::fmt::Display for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.id, self.rev)
    }
}

/// How a hand ended.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ended {
    Answered,
    TakenUp,
    Dismissed,
    Lowered,
    #[default]
    Replaced,
    Archived,
}

/// A closed hand's raise, kept so its late retry is not a new hand.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct ClosedKey {
    pub key: String,
    pub id: String,
    pub ended: Ended,
}

/// Who ended a hand.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Closer {
    #[default]
    Person,
    Crown,
}

/// Words owed to a worker conversation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Debt {
    /// The conversation they were meant for.
    pub session: Uuid,
    /// Bumped whenever the person has the words sent again or to another
    /// conversation. Every act on a debt and every send names it.
    #[serde(skip_serializing_if = "is_zero")]
    pub rev: u32,
    /// Saved before the words are sent. None: not sent yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub submitted_at: Option<u64>,
    /// The person asked for them to be sent again.
    #[serde(skip_serializing_if = "is_false")]
    pub repeat: bool,
}

/// A closed hand whose outcome is still owed to somebody.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Done {
    pub id: String,
    pub reason: String,
    pub ended: Ended,
    pub by: Closer,
    /// How a person took up a plain hand, retained until its news is heard.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub road: Option<Road>,
    /// The hand was a crown's own line, and this is the crown ticket that
    /// wrote it. That crown is owed the answer with or without a claim on
    /// the ticket: the person answered a question they could see was its.
    /// Any other crown is told of it only as it is told of any outcome.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_of: Option<Ulid>,
    /// The answer in words, where the board carried one.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub words: String,
    /// The worn crown has not been told yet.
    #[serde(skip_serializing_if = "is_false")]
    pub owe_crown: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owe_worker: Option<Debt>,
}

/// Whose an item is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemBy {
    #[default]
    Person,
    Agent,
}

/// A short item that holds archive while open.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Item {
    pub id: String,
    pub text: String,
    pub by: ItemBy,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub done_at: Option<u64>,
}

/// Everything this feature keeps on a ticket. Scalars first, tables last.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Hands {
    /// Bumped at any change to `items`.
    #[serde(skip_serializing_if = "is_zero")]
    pub items_rev: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raised: Option<Raised>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub closed_keys: Vec<ClosedKey>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hand_done: Vec<Done>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<Item>,
}

impl Done {
    /// The debt as an act or a send names it, if words are still owed.
    pub fn debt_ref(&self) -> Option<DebtRef> {
        self.owe_worker.as_ref().map(|w| DebtRef {
            done: self.id.clone(),
            rev: w.rev,
            to: w.session,
        })
    }
}

/// A dispatch may go on the road: the record still holds this debt, at this
/// revision, for this conversation, saved as submitted. The daemon asks at
/// the moment of sending and discards a dispatch this refuses, so no words
/// reach a recipient with no saved submission for it.
pub fn may_send(hands: &Hands, dispatch: &DebtRef) -> bool {
    hands.hand_done.iter().any(|d| {
        d.id == dispatch.done
            && d.owe_worker.as_ref().is_some_and(|w| {
                w.rev == dispatch.rev && w.session == dispatch.to && w.submitted_at.is_some()
            })
    })
}

/// A ticket holding state an older build would lose is stamped schema 8,
/// which that build leaves untouched and off its board. Every other ticket
/// stays 7, where it shows any open hand as the person's.
pub fn needs_schema_8(hands: &Hands) -> bool {
    !hands.hand_done.is_empty() || !hands.items.is_empty()
}

/// The facts about the worn crown that decide what it may do on one ticket.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CrownTerms {
    /// The crown started this ticket's agent.
    pub started: bool,
    /// The crown watches this ticket. A hold alone is neither.
    pub watches: bool,
    /// Crown mode autonomous: its words go without the person's release.
    pub autonomous: bool,
    /// Its column grants annotate or more.
    pub tools: bool,
    /// Mesimon spawned the session (not adopted to be watched).
    pub spawned: bool,
    /// The session was launched on this build's tool contract.
    pub contract: bool,
    /// It holds a seat that is neither parked, exited nor on a limit.
    pub live: bool,
}

/// The worn crown, never this ticket's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Crown {
    pub ticket: Ulid,
    /// Its conversation now. A new one has been told nothing.
    pub session: Option<Uuid>,
    pub terms: CrownTerms,
}

/// What the daemon knows when it calls in. No fact here is read from a
/// transcript.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Env {
    pub now: u64,
    /// The ticket is on the board (not archived or snoozed).
    pub on_board: bool,
    /// The ticket's worker conversation now, parked or awake.
    pub worker: Option<Uuid>,
    /// Parked workers keep their answers until an explicit wake.
    pub worker_parked: bool,
    pub crown: Option<Crown>,
}

/// This ticket's news is the crown's: it started the agent or watches it.
pub fn crown_claims(terms: &CrownTerms) -> bool {
    terms.started || terms.watches
}

/// The one predicate: the crown takes this ticket's hands exactly where its
/// hand calls are admitted, authority to send words included.
pub fn crown_can_act(crown: &Crown) -> bool {
    let terms = &crown.terms;
    crown.session.is_some()
        && crown_claims(terms)
        && terms.autonomous
        && terms.tools
        && terms.spawned
        && terms.contract
        && terms.live
}

/// Who a hand with this ask goes to under these facts. A tick is the
/// person's. A raise is routed at once; a held hand gets
/// [`CROWN_UNABLE_MS`] before a settle moves it.
pub fn route(ask: Option<&Ask>, env: &Env) -> (HandTo, Option<Ulid>) {
    if ask.is_some_and(|a| a.kind == AskKind::Tick) {
        return (HandTo::Person, None);
    }
    match &env.crown {
        Some(c) if crown_can_act(c) => (HandTo::Crown, Some(c.ticket)),
        _ => (HandTo::Person, None),
    }
}

/// An answer as a screen or a crown gives it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Answer {
    Yes,
    No,
    Pick(u32),
    Text(String),
    /// A tick: "I did it".
    Done,
}

/// The roads by which the person takes up a plain hand, each a command of
/// theirs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Road {
    PageLeft,
    PaneEntered,
    PaneLeft,
    /// Words sent to the agent through the board.
    BoardWords,
}

/// How the person took a plain hand up. Words exist on the board road and on
/// no other: a pane road cannot carry any, so the crown is never quoted
/// words the board did not carry.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Taken {
    PageLeft,
    PaneEntered,
    PaneLeft,
    BoardWords(String),
}

impl Taken {
    pub fn road(&self) -> Road {
        match self {
            Taken::PageLeft => Road::PageLeft,
            Taken::PaneEntered => Road::PaneEntered,
            Taken::PaneLeft => Road::PaneLeft,
            Taken::BoardWords(_) => Road::BoardWords,
        }
    }

    pub fn words(&self) -> Option<&str> {
        match self {
            Taken::BoardWords(words) => Some(words),
            _ => None,
        }
    }
}

/// A debt as a screen drew it or as a dispatch saved it: which answer, at
/// which revision, to which conversation. An act or a send that names one the
/// record no longer holds is stale: nothing is sent, dropped or archived.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DebtRef {
    pub done: String,
    pub rev: u32,
    pub to: Uuid,
}

/// Things the daemon sees that are not events of a hand. Listed so the
/// table can say so, row by row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Witness {
    TurnBegan,
    TurnEnded,
    BoardNotice,
    QuestionOpened,
    /// Words typed into a pane with no board step.
    PaneWords,
    ScreenGone,
}

/// Who asks for an archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Archiver {
    Person,
    Crown,
    Bulk,
}

/// What an archive confirmation showed the person, and so what it covers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Shown {
    pub hand: Option<Token>,
    pub items_rev: u32,
    /// The submitted, unresolved debts the archive would drop, each with
    /// its recipient and revision.
    pub debts: Vec<DebtRef>,
    /// Unsent answers whose conversation is gone. They hold a bulk archive,
    /// so the person's own names them too: as kept, not dropped. They
    /// return with the ticket.
    pub kept: Vec<DebtRef>,
}

/// Everything that can happen to a ticket's hands. Ids are minted by the
/// daemon and arrive here; this crate makes none.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Event {
    /// A worker's raise. Always lands; never refused as stale.
    Raise {
        id: String,
        key: Option<String>,
        by: Uuid,
        words: String,
        ask: Option<Ask>,
    },
    /// The crown's own line on a worker's card.
    CrownLine {
        id: String,
        key: Option<String>,
        by: Ulid,
        session: Uuid,
        words: String,
        ask: Option<Ask>,
    },
    /// Every crown event names the conversation that sent it. One that is
    /// not the crown's live conversation is refused: the daemon
    /// authenticates the caller, and this is the second lock.
    Pass {
        by: Ulid,
        session: Uuid,
        token: Token,
    },
    /// A plain hand only. An ask leaves a crown by an answer or a pass.
    CrownLower {
        by: Ulid,
        session: Uuid,
        token: Token,
    },
    CrownAnswer {
        by: Ulid,
        session: Uuid,
        token: Token,
        answer: Answer,
    },
    /// The person's answer; `attempt` is the hand's `attempts` as the
    /// screen read it.
    Answer {
        token: Token,
        attempt: u32,
        answer: Answer,
    },
    Undo {
        token: Token,
        attempt: u32,
    },
    /// The board's timer firing. `elapsed_ms` is how long this daemon has
    /// itself run since it accepted the answer: never wall time, so a clock
    /// set back cannot lengthen the hold. A restart keeps no timer; its
    /// load clears the pending answer.
    Commit {
        token: Token,
        attempt: u32,
        elapsed_ms: u64,
    },
    TakeUp {
        token: Token,
        how: Taken,
    },
    Dismiss {
        token: Token,
    },
    HandBack {
        token: Token,
    },
    /// The board's own pass: every tick, every load, after every event.
    Settle,
    /// A crown sentence was received by `session`; it named these. A ticket
    /// holds one hand, so a sentence names at most one.
    Told {
        session: Uuid,
        hand: Option<Token>,
        done: Vec<String>,
    },
    /// Saved before the words go to the worker. Names the debt as the
    /// board selected it; the send that follows is gated by [`may_send`].
    Submitted {
        debt: DebtRef,
    },
    /// A receipt tying these words to this conversation.
    Received {
        done: String,
        session: Uuid,
    },
    /// Send the saved words again, to the conversation the screen showed
    /// as their recipient (`to`; none if it showed none). Stale whenever
    /// that is not the ticket's worker now, none included; `NoWorker` only
    /// when the screen itself showed none. The person never addresses a
    /// conversation they did not see. Makes a new revision of the debt.
    Resend {
        debt: DebtRef,
        to: Option<Uuid>,
    },
    /// "It arrived": for a submitted debt only.
    Arrived {
        debt: DebtRef,
    },
    Drop {
        debt: DebtRef,
    },
    Archive {
        by: Archiver,
        shown: Option<Shown>,
    },
    ItemAdd {
        id: String,
        text: String,
        by: ItemBy,
    },
    ItemTick {
        id: String,
        by: ItemBy,
    },
    ItemUntick {
        id: String,
        by: ItemBy,
    },
    ItemRemove {
        id: String,
        by: ItemBy,
    },
    /// A hand main lowered for its crown and kept only in its ledger.
    Import {
        id: String,
        reason: String,
        told_ms: u64,
    },
    /// What a load does to the record; `mint` names a hand read without
    /// an id.
    Load {
        mint: String,
    },
    /// Seen, and not an event of a hand.
    Witnessed(Witness),
}

/// Why an event changed nothing.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Refusal {
    /// Slice 0: the rule is not written yet.
    NotBuilt,
    OffBoard,
    /// The token or attempt named is not the current one.
    Stale,
    /// The hand is with the other owner, or the item is the person's.
    NotYours,
    CrownCannotAct,
    /// An answer is inside its undo window: wait or undo.
    Pending,
    NothingPending,
    TooEarly,
    /// A plain hand takes no typed answer; it is taken up.
    NoAsk,
    /// A hand with an ask is answered or dismissed, never taken up.
    HasAsk,
    BadValue,
    NotOffered,
    Unknown,
    /// An item with this id is already on the ticket.
    Duplicate,
    AlreadySubmitted,
    NotSubmitted,
    WrongSession,
    WorkerParked,
    /// Neither unconfirmed nor meant for a conversation that is gone.
    NotUnconfirmed,
    NoWorker,
    /// A bulk or crown archive over a hand, a pending answer or a debt.
    Unfinished,
    /// A bulk or crown archive held by open items: their ids. The words are
    /// the surface's, by id.
    OpenItems(Vec<String>),
    /// The person's archive needs this shown and confirmed first.
    Confirm(Shown),
}

/// What a raise or a crown's line is told.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Receipt {
    /// Which hand: the one made, the open one a retry found, or the closed
    /// one a retry found (then with `ended`).
    pub id: String,
    /// The hand's token as it stands now, none when a retried raise's hand
    /// has ended. A retry reads the owner and revision of now, not of then.
    pub token: Option<Token>,
    pub with: HandTo,
    /// False for a retry: nothing was made.
    pub fresh: bool,
    pub ended: Option<Ended>,
}

/// What leaves `apply` beside the state.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Effect {
    Receipt(Receipt),
    /// The ticket leaves the board in this same save.
    Archived,
}

/// An accepted event: the state to save, then what to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub hands: Hands,
    pub effects: Vec<Effect>,
}

/// The one transition function. Pure: the caller saves `Applied::hands` and
/// only then replaces its own copy.
///
/// A refusal changes nothing; an accepted event that changes nothing
/// returns the record as it was and no effect.
pub fn apply(hands: &Hands, event: &Event, env: &Env) -> Result<Applied, Refusal> {
    let mut out = hands.clone();
    let mut effects = Vec::new();
    match event {
        Event::Raise { id, key, by, words, ask } => {
            if !env.on_board {
                return Err(Refusal::OffBoard);
            }
            match retried(hands, key.as_deref()) {
                Some(receipt) => effects.push(Effect::Receipt(receipt)),
                None => {
                    let (to, crown) = route(ask.as_ref(), env);
                    let receipt = put_up(
                        &mut out,
                        Raised {
                            at: stamp(env.now),
                            by: format!("agent:{by}"),
                            reason: words.clone(),
                            id: id.clone(),
                            key: key.clone().unwrap_or_default(),
                            worker: Some(*by),
                            to,
                            crown,
                            since: env.now,
                            ask: ask.clone(),
                            ..Raised::default()
                        },
                    );
                    effects.push(Effect::Receipt(receipt));
                }
            }
        }
        Event::CrownLine { id, key, by, session, words, ask } => {
            if !env.on_board {
                return Err(Refusal::OffBoard);
            }
            acting_crown(*by, *session, env)?;
            match retried(hands, key.as_deref()) {
                Some(receipt) => effects.push(Effect::Receipt(receipt)),
                None => {
                    // The person's at once, addressed to the ticket's worker
                    // now, never to the crown that wrote it.
                    let receipt = put_up(
                        &mut out,
                        Raised {
                            at: stamp(env.now),
                            by: format!("agent:{session}"),
                            reason: words.clone(),
                            id: id.clone(),
                            key: key.clone().unwrap_or_default(),
                            worker: env.worker,
                            since: env.now,
                            crown_line: true,
                            line_of: Some(*by),
                            ask: ask.clone(),
                            ..Raised::default()
                        },
                    );
                    effects.push(Effect::Receipt(receipt));
                }
            }
        }
        Event::Pass { by, session, token } => {
            crowns_hand(hands, token, *by, *session, env)?;
            if let Some(h) = out.raised.as_mut() {
                to_person(h, env.now, Some(*by));
            }
        }
        Event::CrownLower { by, session, token } => {
            // An ask leaves a crown by an answer or a pass, never a lower.
            if crowns_hand(hands, token, *by, *session, env)?.ask.is_some() {
                return Err(Refusal::HasAsk);
            }
            close(&mut out, env, Close::quiet(Ended::Lowered, Closer::Crown));
        }
        Event::CrownAnswer { by, session, token, answer } => {
            let h = crowns_hand(hands, token, *by, *session, env)?;
            if h.is_tick() {
                return Err(Refusal::NotYours);
            }
            let words = answer_words(h.ask.as_ref(), answer).ok_or(Refusal::BadValue)?;
            close(
                &mut out,
                env,
                Close {
                    ended: Ended::Answered,
                    by: Closer::Crown,
                    words,
                    to_worker: true,
                    to_crown: false,
                    road: None,
                },
            );
        }
        Event::Answer { token, attempt, answer } => {
            let h = persons_hand(hands, token)?;
            if *attempt != h.attempts {
                return Err(Refusal::Stale);
            }
            if h.pending.is_some() {
                return Err(Refusal::Pending);
            }
            if h.ask.is_none() {
                return Err(Refusal::NoAsk);
            }
            let words = answer_words(h.ask.as_ref(), answer).ok_or(Refusal::BadValue)?;
            if let Some(h) = out.raised.as_mut() {
                h.pending = Some(Pending { attempt: *attempt, words, at: env.now });
                h.attempts += 1;
            }
        }
        Event::Undo { token, attempt } => {
            pending_attempt(hands, token, *attempt)?;
            if let Some(h) = out.raised.as_mut() {
                h.pending = None;
            }
        }
        Event::Commit { token, attempt, elapsed_ms } => {
            let p = pending_attempt(hands, token, *attempt)?;
            if *elapsed_ms < UNDO_MS {
                return Err(Refusal::TooEarly);
            }
            let words = p.words.clone();
            close(
                &mut out,
                env,
                Close {
                    ended: Ended::Answered,
                    by: Closer::Person,
                    words,
                    to_worker: true,
                    to_crown: true,
                    road: None,
                },
            );
        }
        Event::TakeUp { token, how } => {
            let h = persons_hand(hands, token)?;
            if h.pending.is_some() {
                return Err(Refusal::Pending);
            }
            if h.ask.is_some() {
                return Err(Refusal::HasAsk);
            }
            close(
                &mut out,
                env,
                Close {
                    ended: Ended::TakenUp,
                    by: Closer::Person,
                    words: how.words().unwrap_or_default().to_owned(),
                    to_worker: false,
                    to_crown: true,
                    road: Some(how.road()),
                },
            );
        }
        Event::Dismiss { token } => {
            let h = persons_hand(hands, token)?;
            if h.pending.is_some() {
                return Err(Refusal::Pending);
            }
            close(&mut out, env, Close::told(Ended::Dismissed));
        }
        Event::HandBack { token } => {
            let h = persons_hand(hands, token)?;
            if h.pending.is_some() {
                return Err(Refusal::Pending);
            }
            let Some(crown) = back_to(h, env) else {
                return Err(Refusal::NotOffered);
            };
            if let Some(h) = out.raised.as_mut() {
                to_crown(h, env.now, crown, true);
            }
        }
        Event::Settle => {
            if let Some(h) = out.raised.as_mut() {
                settle_hand(h, env);
            }
            // A clock set back behind a submission: its 30 s run from now.
            for w in out.hand_done.iter_mut().filter_map(|d| d.owe_worker.as_mut()) {
                if w.submitted_at.is_some_and(|t| t > env.now) {
                    w.submitted_at = Some(env.now);
                }
            }
            // News waits for a crown to be worn again; with none, nobody is
            // owed it.
            if env.crown.is_none() {
                for d in &mut out.hand_done {
                    d.owe_crown = false;
                }
                prune(&mut out);
            }
        }
        Event::Told { session, hand, done } => {
            if let (Some(t), Some(h), Some(c)) = (hand, out.raised.as_mut(), env.crown) {
                if *t == h.token() && h.crown == Some(c.ticket) && c.session == Some(*session) {
                    h.told = Some(*session);
                }
            }
            // Its receipt acknowledges what that crown may be told: all it
            // names under a claim, only the answers to its own lines without.
            if let Some(c) = env.crown.filter(|c| c.session == Some(*session)) {
                for d in out.hand_done.iter_mut().filter(|d| done.contains(&d.id)) {
                    if may_hear(&c, d.line_of) {
                        d.owe_crown = false;
                    }
                }
                prune(&mut out);
            }
        }
        Event::Submitted { debt: named } => {
            let d = drawn(&mut out, named)?;
            if !env.on_board {
                return Err(Refusal::OffBoard);
            }
            if env.worker_parked {
                return Err(Refusal::WorkerParked);
            }
            if d.submitted_at.is_some() {
                return Err(Refusal::AlreadySubmitted);
            }
            if env.worker != Some(d.session) {
                return Err(Refusal::WrongSession);
            }
            d.submitted_at = Some(env.now);
        }
        Event::Received { done, session } => {
            let d = debt(&mut out, done)?;
            if d.submitted_at.is_none() {
                return Err(Refusal::NotSubmitted);
            }
            if d.session != *session {
                return Err(Refusal::WrongSession);
            }
            settle_debt(&mut out, done);
        }
        Event::Resend { debt: named, to } => {
            let d = drawn(&mut out, named)?;
            if !needs_key(d, env) {
                return Err(Refusal::NotUnconfirmed);
            }
            // The recipient the screen showed must be the worker now, none
            // included; nobody to send to only when it showed nobody.
            let Some(to) = to.filter(|to| env.worker == Some(*to)) else {
                return Err(if to.is_none() && env.worker.is_none() {
                    Refusal::NoWorker
                } else {
                    Refusal::Stale
                });
            };
            d.repeat |= d.submitted_at.is_some();
            d.submitted_at = None;
            d.session = to;
            d.rev += 1;
        }
        Event::Arrived { debt: named } => {
            let done = &named.done;
            let d = drawn(&mut out, named)?;
            if d.submitted_at.is_none() {
                return Err(Refusal::NotSubmitted);
            }
            if !needs_key(d, env) {
                return Err(Refusal::NotUnconfirmed);
            }
            settle_debt(&mut out, done);
        }
        Event::Drop { debt: named } => {
            let done = &named.done;
            let d = drawn(&mut out, named)?;
            if !needs_key(d, env) {
                return Err(Refusal::NotUnconfirmed);
            }
            settle_debt(&mut out, done);
        }
        Event::Archive { by: Archiver::Person, shown } => {
            if !env.on_board {
                return Err(Refusal::OffBoard);
            }
            if hands.raised.as_ref().is_some_and(|h| h.pending.is_some()) {
                return Err(Refusal::Pending);
            }
            let now = shown_of(hands, env);
            let nothing = now.hand.is_none()
                && now.debts.is_empty()
                && now.kept.is_empty()
                && !open_items(hands);
            match shown {
                None if nothing => {}
                Some(s) if *s == now => {
                    close(&mut out, env, Close::told(Ended::Archived));
                    for d in &mut out.hand_done {
                        if d.owe_worker.as_ref().is_some_and(|w| w.submitted_at.is_some()) {
                            d.owe_worker = None;
                        }
                    }
                    prune(&mut out);
                }
                _ => return Err(Refusal::Confirm(now)),
            }
            effects.push(Effect::Archived);
        }
        Event::Archive { .. } => {
            if !env.on_board {
                return Err(Refusal::OffBoard);
            }
            if unfinished_now(hands, env) {
                return Err(Refusal::Unfinished);
            }
            let open: Vec<String> =
                hands.items.iter().filter(|i| i.done_at.is_none()).map(|i| i.id.clone()).collect();
            if !open.is_empty() {
                return Err(Refusal::OpenItems(open));
            }
            effects.push(Effect::Archived);
        }
        Event::ItemAdd { id, text, by } => {
            if !env.on_board {
                return Err(Refusal::OffBoard);
            }
            if hands.items.iter().any(|i| &i.id == id) {
                return Err(Refusal::Duplicate);
            }
            out.items.push(Item { id: id.clone(), text: text.clone(), by: *by, done_at: None });
            out.items_rev += 1;
        }
        Event::ItemTick { id, by } | Event::ItemUntick { id, by } => {
            let tick = matches!(event, Event::ItemTick { .. });
            let item = item_for(&mut out, id, *by)?;
            if item.done_at.is_some() != tick {
                item.done_at = tick.then_some(env.now);
                out.items_rev += 1;
            }
        }
        Event::ItemRemove { id, by } => {
            item_for(&mut out, id, *by)?;
            out.items.retain(|i| &i.id != id);
            out.items_rev += 1;
        }
        Event::Import { id, reason, told_ms } => {
            // A ticket that already holds a hand is skipped, so a second
            // import after a crash changes nothing.
            if env.on_board && out.raised.is_none() {
                out.raised = Some(Raised {
                    at: stamp(*told_ms),
                    reason: reason.clone(),
                    id: id.clone(),
                    worker: env.worker,
                    since: env.now,
                    legacy: true,
                    ..Raised::default()
                });
            }
        }
        Event::Load { mint } => {
            if let Some(h) = out.raised.as_mut() {
                h.pending = None;
                if h.id.is_empty() {
                    h.id = mint.clone();
                    h.legacy = true;
                }
                // Main's format keeps no owner-since: date it by main's own
                // stamp, else by this load. Never zero.
                if h.since == 0 {
                    h.since = crate::board::stamp_secs(&h.at)
                        .map(|secs| secs.saturating_mul(1000))
                        .filter(|ms| *ms > 0)
                        .unwrap_or(env.now);
                }
            }
        }
        Event::Witnessed(_) => {}
    }
    Ok(Applied { hands: out, effects })
}

/// Main's stamp: `@<unix secs>`.
fn stamp(ms: u64) -> String {
    format!("@{}", ms / 1000)
}

/// A raise or a line whose key the ticket already knows: what its retry is
/// told. None: a new call.
fn retried(hands: &Hands, key: Option<&str>) -> Option<Receipt> {
    let key = key.filter(|k| !k.is_empty())?;
    if let Some(h) = hands.raised.as_ref().filter(|h| h.key == key) {
        return Some(Receipt {
            id: h.id.clone(),
            token: Some(h.token()),
            with: h.to,
            fresh: false,
            ended: None,
        });
    }
    let closed = hands.closed_keys.iter().find(|c| c.key == key)?;
    Some(Receipt {
        id: closed.id.clone(),
        token: None,
        with: HandTo::Person,
        fresh: false,
        ended: Some(closed.ended),
    })
}

/// A new hand replaces the open one, one level deep. Its receipt.
fn put_up(out: &mut Hands, mut hand: Raised) -> Receipt {
    if let Some(old) = out.raised.take() {
        keep_key(out, &old, Ended::Replaced);
        hand.replaced = Some(old.reason);
    }
    let receipt = Receipt {
        id: hand.id.clone(),
        token: Some(hand.token()),
        with: hand.to,
        fresh: true,
        ended: None,
    };
    out.raised = Some(hand);
    receipt
}

fn keep_key(out: &mut Hands, h: &Raised, ended: Ended) {
    if h.key.is_empty() {
        return;
    }
    out.closed_keys.push(ClosedKey { key: h.key.clone(), id: h.id.clone(), ended });
    let over = out.closed_keys.len().saturating_sub(CLOSED_KEYS);
    out.closed_keys.drain(..over);
}

/// How a hand ends and what is owed for it.
struct Close {
    ended: Ended,
    by: Closer,
    words: String,
    /// The answer goes to the conversation the hand named, if it named one.
    to_worker: bool,
    /// The worn crown hears of it if it claims the ticket, or if the hand
    /// was that crown's own line.
    to_crown: bool,
    road: Option<Road>,
}

impl Close {
    fn quiet(ended: Ended, by: Closer) -> Close {
        Close { ended, by, words: String::new(), to_worker: false, to_crown: false, road: None }
    }

    /// The person ended it; the crown is owed the news and nothing else.
    fn told(ended: Ended) -> Close {
        Close { to_crown: true, ..Close::quiet(ended, Closer::Person) }
    }
}

fn close(out: &mut Hands, env: &Env, how: Close) {
    let Some(h) = out.raised.take() else { return };
    keep_key(out, &h, how.ended);
    let owe_worker =
        h.worker.filter(|_| how.to_worker).map(|session| Debt { session, ..Debt::default() });
    let owe_crown = how.to_crown && env.crown.is_some_and(|c| may_hear(&c, h.line_of));
    if owe_worker.is_some() || owe_crown {
        out.hand_done.push(Done {
            id: h.id,
            reason: h.reason,
            ended: how.ended,
            by: how.by,
            road: how.road,
            line_of: h.line_of,
            words: how.words,
            owe_crown,
            owe_worker,
        });
    }
}

/// The outcome of a hand reaches this crown: by its claim on the ticket, or
/// because the hand was its own line.
fn may_hear(crown: &Crown, line_of: Option<Ulid>) -> bool {
    crown_claims(&crown.terms) || line_of == Some(crown.ticket)
}

/// A closed hand is kept only while it owes somebody something.
fn prune(out: &mut Hands) {
    out.hand_done.retain(|d| d.owe_crown || d.owe_worker.is_some());
}

fn settle_debt(out: &mut Hands, done: &str) {
    if let Some(d) = out.hand_done.iter_mut().find(|d| d.id == done) {
        d.owe_worker = None;
    }
    prune(out);
}

fn debt<'a>(out: &'a mut Hands, done: &str) -> Result<&'a mut Debt, Refusal> {
    out.hand_done
        .iter_mut()
        .find(|d| d.id == done)
        .and_then(|d| d.owe_worker.as_mut())
        .ok_or(Refusal::Unknown)
}

/// The debt an act or a send names, if the record still holds it as drawn:
/// the same revision, for the same conversation.
fn drawn<'a>(out: &'a mut Hands, named: &DebtRef) -> Result<&'a mut Debt, Refusal> {
    let d = debt(out, &named.done)?;
    if d.rev != named.rev || d.session != named.to {
        return Err(Refusal::Stale);
    }
    Ok(d)
}

/// The open hand, if the token is its current one.
fn current<'a>(hands: &'a Hands, token: &Token) -> Result<&'a Raised, Refusal> {
    hands.raised.as_ref().filter(|h| h.id == token.id && h.rev == token.rev).ok_or(Refusal::Stale)
}

fn persons_hand<'a>(hands: &'a Hands, token: &Token) -> Result<&'a Raised, Refusal> {
    let h = current(hands, token)?;
    if h.to == HandTo::Crown {
        return Err(Refusal::NotYours);
    }
    Ok(h)
}

/// The worn crown is `by`, passes the one predicate, and `session` is its
/// live conversation.
fn acting_crown(by: Ulid, session: Uuid, env: &Env) -> Result<(), Refusal> {
    if env.crown.is_some_and(|c| c.ticket == by && c.session == Some(session) && crown_can_act(&c))
    {
        Ok(())
    } else {
        Err(Refusal::CrownCannotAct)
    }
}

fn crowns_hand<'a>(
    hands: &'a Hands,
    token: &Token,
    by: Ulid,
    session: Uuid,
    env: &Env,
) -> Result<&'a Raised, Refusal> {
    let h = current(hands, token)?;
    if h.to != HandTo::Crown || h.crown != Some(by) {
        return Err(Refusal::NotYours);
    }
    acting_crown(by, session, env)?;
    Ok(h)
}

/// The pending answer an undo or a commit names.
fn pending_attempt<'a>(
    hands: &'a Hands,
    token: &Token,
    attempt: u32,
) -> Result<&'a Pending, Refusal> {
    let p = current(hands, token)?.pending.as_ref().ok_or(Refusal::NothingPending)?;
    if p.attempt != attempt {
        return Err(Refusal::Stale);
    }
    Ok(p)
}

/// The words an answer becomes against an ask; none if it does not fit. A
/// plain hand takes words only.
fn answer_words(ask: Option<&Ask>, answer: &Answer) -> Option<String> {
    let Some(ask) = ask else {
        return match answer {
            Answer::Text(s) if !s.trim().is_empty() => Some(s.clone()),
            _ => None,
        };
    };
    match (ask.kind, answer) {
        (AskKind::YesNo, Answer::Yes) => Some("yes".into()),
        (AskKind::YesNo, Answer::No) => Some("no".into()),
        (AskKind::Pick, Answer::Pick(i)) => ask.options.get(*i as usize).cloned(),
        (AskKind::Text, Answer::Text(s)) if !s.trim().is_empty() => Some(s.clone()),
        (AskKind::Tick, Answer::Done) => Some("done".into()),
        _ => None,
    }
}

/// The crown "crown decides" would hand it back to: the one that passed a
/// worker's hand, while `route()` still names it. Once per hand.
fn back_to(h: &Raised, env: &Env) -> Option<Ulid> {
    let crown = h.passed_by?;
    let ok = h.to == HandTo::Person
        && !h.crown_line
        && !h.back_spent
        && route(h.ask.as_ref(), env) == (HandTo::Crown, Some(crown));
    ok.then_some(crown)
}

fn to_person(h: &mut Raised, now: u64, passed_by: Option<Ulid>) {
    h.to = HandTo::Person;
    h.crown = None;
    h.passed_by = passed_by;
    owner_changed(h, now);
}

/// To a crown. From another crown the fifteen minutes keep running; from
/// the person (a hand-back, `returned`) they start again, and the one
/// hand-back is spent.
fn to_crown(h: &mut Raised, now: u64, crown: Ulid, returned: bool) {
    let since = if h.to == HandTo::Crown { h.since } else { now };
    h.to = HandTo::Crown;
    h.crown = Some(crown);
    h.passed_by = None;
    owner_changed(h, since);
    h.returned = returned;
    h.back_spent |= returned;
}

/// A new owner: a new token, `since` as the move sets it, and nothing told
/// yet.
fn owner_changed(h: &mut Raised, since: u64) {
    h.rev += 1;
    h.since = since;
    h.told = None;
    h.unable_since = None;
    h.returned = false;
}

/// The board's pass over the open hand.
fn settle_hand(h: &mut Raised, env: &Env) {
    // A pass is spent once its crown no longer claims the ticket.
    if let Some(by) = h.passed_by {
        if !env.crown.is_some_and(|c| c.ticket == by && crown_claims(&c.terms)) {
            h.passed_by = None;
            return;
        }
    }
    if h.to != HandTo::Crown {
        return;
    }
    let now = env.now;
    if now < h.since || now - h.since >= CROWN_IDLE_MS {
        to_person(h, now, None);
        return;
    }
    let named = route(h.ask.as_ref(), env);
    if named == (HandTo::Crown, h.crown) {
        h.unable_since = None;
        return;
    }
    match h.unable_since {
        None => h.unable_since = Some(now),
        Some(t) if now >= t && now - t < CROWN_UNABLE_MS => {}
        _ => match named {
            (HandTo::Crown, Some(crown)) => to_crown(h, now, crown, false),
            _ => to_person(h, now, None),
        },
    }
}

/// Sent 30 s ago with no receipt. A stamp later than now is not: the next
/// settle re-stamps it, and the 30 s run from there.
fn unconfirmed(d: &Debt, now: u64) -> bool {
    d.submitted_at.is_some_and(|t| now >= t && now - t >= UNCONFIRMED_MS)
}

fn gone(d: &Debt, env: &Env) -> bool {
    env.worker != Some(d.session)
}

/// Only the person's key moves a debt that reads unconfirmed or whose
/// conversation is gone.
fn needs_key(d: &Debt, env: &Env) -> bool {
    unconfirmed(d, env.now) || gone(d, env)
}

fn open_items(hands: &Hands) -> bool {
    hands.items.iter().any(|i| i.done_at.is_none())
}

/// An open hand, or a debt submitted or meant for a conversation that is
/// gone: what a bulk or crown archive must not remove.
fn unfinished_now(hands: &Hands, env: &Env) -> bool {
    hands.raised.is_some()
        || hands
            .hand_done
            .iter()
            .filter_map(|d| d.owe_worker.as_ref())
            .any(|w| w.submitted_at.is_some() || gone(w, env))
}

/// What the person's archive names now.
fn shown_of(hands: &Hands, env: &Env) -> Shown {
    Shown {
        hand: hands.raised.as_ref().map(Raised::token),
        items_rev: hands.items_rev,
        debts: hands
            .hand_done
            .iter()
            .filter(|d| d.owe_worker.as_ref().is_some_and(|w| w.submitted_at.is_some()))
            .filter_map(Done::debt_ref)
            .collect(),
        kept: hands
            .hand_done
            .iter()
            .filter(|d| {
                d.owe_worker.as_ref().is_some_and(|w| w.submitted_at.is_none() && gone(w, env))
            })
            .filter_map(Done::debt_ref)
            .collect(),
    }
}

/// The item an act names, if `by` may change it.
fn item_for<'a>(out: &'a mut Hands, id: &str, by: ItemBy) -> Result<&'a mut Item, Refusal> {
    let item = out.items.iter_mut().find(|i| i.id == id).ok_or(Refusal::Unknown)?;
    if by == ItemBy::Agent && item.by == ItemBy::Person {
        return Err(Refusal::NotYours);
    }
    Ok(item)
}

/// [`apply`] with [`Event::Settle`].
pub fn settle(hands: &Hands, env: &Env) -> Result<Applied, Refusal> {
    apply(hands, &Event::Settle, env)
}

/// How far a debt to a worker has got.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum DebtState {
    /// Saved, not sent: a parked agent's "enter wakes it".
    #[default]
    Saved,
    /// Sent, inside [`UNCONFIRMED_MS`].
    Sent,
    /// Sent and no receipt: the person's key.
    Unconfirmed,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DebtView {
    pub done: String,
    pub words: String,
    pub state: DebtState,
    /// The conversation it was meant for is not the ticket's worker now.
    pub gone: bool,
    pub repeat: bool,
    /// Its revision and its recipient as saved: with `done`, what an act on
    /// it names.
    pub rev: u32,
    pub to: Uuid,
    /// Who a resend would address: the ticket's worker now. A screen shows
    /// it, and its resend names it.
    pub resend_to: Option<Uuid>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HandView {
    pub token: Token,
    pub words: String,
    pub from_crown: bool,
    pub with: HandTo,
    pub since: u64,
    pub ask: Option<Ask>,
    pub pending: Option<Pending>,
    /// The number the next answer names.
    pub attempt: u32,
    /// "Crown decides" is offered exactly where it would be accepted.
    pub back: bool,
    pub legacy: bool,
    pub replaced: Option<String>,
}

/// What a sentence to the worn crown would name now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CrownNews {
    pub session: Option<Uuid>,
    /// A hand with this crown that this conversation has not been told of.
    pub hand: Option<Token>,
    pub returned: bool,
    pub done: Vec<String>,
}

/// The one projection every surface reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct View {
    pub hand: Option<HandView>,
    pub debts: Vec<DebtView>,
    /// A hand of the person's, an unconfirmed answer, or an answer whose
    /// conversation is gone.
    pub needs_person: bool,
    /// The ticket holds an archive: true exactly when a bulk or crown
    /// archive would be refused, open items included. One predicate; no
    /// preview disagrees with the refusal.
    pub unfinished: bool,
    pub news: CrownNews,
    /// The debts the board sends now, each as it would be dispatched.
    pub due: Vec<DebtRef>,
    pub shown: Shown,
}

/// Read off the record and the facts alone; no surface recomputes any of it.
pub fn view(hands: &Hands, env: &Env) -> View {
    let hand = hands.raised.as_ref().map(|h| HandView {
        token: h.token(),
        words: h.reason.clone(),
        from_crown: h.crown_line,
        with: h.to,
        since: h.since,
        ask: h.ask.clone(),
        pending: h.pending.clone(),
        attempt: h.attempts,
        back: h.pending.is_none() && back_to(h, env).is_some(),
        legacy: h.legacy,
        replaced: h.replaced.clone(),
    });
    let mut debts = Vec::new();
    let mut due = Vec::new();
    for d in &hands.hand_done {
        let Some(w) = &d.owe_worker else { continue };
        let state = match w.submitted_at {
            None => DebtState::Saved,
            Some(_) if unconfirmed(w, env.now) => DebtState::Unconfirmed,
            Some(_) => DebtState::Sent,
        };
        let gone = gone(w, env);
        if state == DebtState::Saved && !gone && env.on_board && !env.worker_parked {
            due.push(DebtRef { done: d.id.clone(), rev: w.rev, to: w.session });
        }
        debts.push(DebtView {
            done: d.id.clone(),
            words: d.words.clone(),
            state,
            gone,
            repeat: w.repeat,
            rev: w.rev,
            to: w.session,
            resend_to: env.worker,
        });
    }
    let needs_person = env.on_board
        && (hands.raised.as_ref().is_some_and(|h| h.to == HandTo::Person)
            || debts.iter().any(|d| d.state == DebtState::Unconfirmed || d.gone));
    View {
        hand,
        debts,
        needs_person,
        unfinished: unfinished_now(hands, env) || open_items(hands),
        news: news(hands, env),
        due,
        shown: shown_of(hands, env),
    }
}

/// What a sentence to the worn crown would name now, if it has a
/// conversation to tell. A crown with a claim hears of the hand it holds and
/// of every outcome; one without, only the answers to its own lines.
fn news(hands: &Hands, env: &Env) -> CrownNews {
    let Some(c) = &env.crown else { return CrownNews::default() };
    let mut news = CrownNews { session: c.session, ..CrownNews::default() };
    if c.session.is_none() {
        return news;
    }
    news.done = hands
        .hand_done
        .iter()
        .filter(|d| d.owe_crown && may_hear(c, d.line_of))
        .map(|d| d.id.clone())
        .collect();
    if !crown_claims(&c.terms) {
        return news;
    }
    if let Some(h) = hands
        .raised
        .as_ref()
        .filter(|h| h.to == HandTo::Crown && h.crown == Some(c.ticket) && h.told != c.session)
    {
        news.hand = Some(h.token());
        news.returned = h.returned;
    }
    news
}

/// One broken invariant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    /// The invariant's number in the plan; 0 is the record's own shape.
    pub inv: u8,
    pub what: String,
}

/// A crown sentence that was received: the conversation, and the hand and
/// owner change it named.
pub type Named = BTreeSet<(Uuid, String, u32)>;

/// The invariants a settled record must hold, read off the record and the
/// facts alone. `named` is the evidence of invariant 3 where the caller has
/// it; without it that invariant is not judged.
pub fn check(hands: &Hands, env: &Env, named: Option<&Named>) -> Vec<Violation> {
    let mut out = Vec::new();
    let mut bad = |inv: u8, what: String| out.push(Violation { inv, what });
    let fits = |n: u64| n <= i64::MAX as u64;

    if let Some(h) = &hands.raised {
        let crown = h.to == HandTo::Crown;
        if h.id.is_empty() {
            bad(0, "an open hand has no id".into());
        }
        if h.reason.is_empty() {
            bad(0, "an open hand has no words".into());
        }
        if h.since == 0 {
            bad(0, "an open hand has no owner-since".into());
        }
        if h.returned && !h.back_spent {
            bad(8, "a hand reads as handed back and its one hand-back unspent".into());
        }
        if crown != h.crown.is_some() {
            bad(0, "`crown` is set exactly while the hand is with a crown".into());
        }
        if !crown && (h.told.is_some() || h.unable_since.is_some() || h.returned) {
            bad(0, "a person's hand carries a crown's marks".into());
        }
        if crown && (h.passed_by.is_some() || h.pending.is_some()) {
            bad(0, "a crown's hand carries a pass or a pending answer".into());
        }
        if h.crown_line != h.line_of.is_some() {
            bad(0, "a crown's line names the crown that wrote it, and no other hand does".into());
        }
        if h.crown_line && (crown || h.passed_by.is_some()) {
            bad(8, "a crown's own line is with a crown or was passed".into());
        }
        if h.is_tick() && crown {
            bad(8, "a tick is with a crown".into());
        }
        if let Some(p) = &h.pending {
            if h.ask.is_none() {
                bad(0, "a plain hand holds a pending answer".into());
            }
            if p.attempt >= h.attempts {
                bad(14, "a pending answer is not an attempt the hand counted".into());
            }
        }
        if !fits(h.since) || h.unable_since.is_some_and(|t| !fits(t)) {
            bad(10, "a time does not fit the file".into());
        }
        if hands.closed_keys.iter().any(|k| k.id == h.id)
            || hands.hand_done.iter().any(|d| d.id == h.id)
        {
            bad(4, format!("the open hand reuses a closed hand's id {}", h.id));
        }
        if env.on_board && crown {
            let c = h.crown.unwrap_or_default();
            let named_now = route(h.ask.as_ref(), env) == (HandTo::Crown, Some(c));
            let in_grace =
                h.unable_since.is_some_and(|t| env.now >= t && env.now - t < CROWN_UNABLE_MS);
            if !named_now && !in_grace {
                bad(1, "a hand is with a crown that cannot act, past its minute".into());
            }
            if named_now && h.unable_since.is_some() {
                bad(13, "an able crown's hand still counts its minute".into());
            }
            if env.now < h.since || env.now - h.since >= CROWN_IDLE_MS {
                bad(13, "a hand is with a crown past its fifteen minutes".into());
            }
            if let (Some(s), Some(named)) = (h.told, named) {
                if !named.contains(&(s, h.id.clone(), h.rev)) {
                    bad(3, format!("told, and no sentence to {s} named {}", h.token()));
                }
            }
        }
    }
    if hands.closed_keys.len() > CLOSED_KEYS {
        bad(15, format!("more than {CLOSED_KEYS} closed keys are kept"));
    }
    let mut seen = BTreeSet::new();
    for d in &hands.hand_done {
        if !seen.insert(d.id.as_str()) {
            bad(4, format!("two closed hands share the id {}", d.id));
        }
        if !d.owe_crown && d.owe_worker.is_none() {
            bad(7, format!("the closed hand {} is kept and owes nothing", d.id));
        }
        if d.owe_worker.as_ref().and_then(|w| w.submitted_at).is_some_and(|t| !fits(t)) {
            bad(10, "a time does not fit the file".into());
        }
        // A settle re-stamps a submission the clock was set back behind, so
        // no wait is stretched or cut by more than itself.
        if d.owe_worker.as_ref().and_then(|w| w.submitted_at).is_some_and(|t| t > env.now) {
            bad(13, format!("the submission of {} is stamped later than now", d.id));
        }
    }
    let mut items = BTreeSet::new();
    for i in &hands.items {
        if !items.insert(i.id.as_str()) {
            bad(12, format!("two items share the id {}", i.id));
        }
    }
    out
}

#[cfg(test)]
mod tests;
