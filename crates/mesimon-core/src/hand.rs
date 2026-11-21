//! A raised hand, its ask and what is owed after it (T-1421): the contract.
//!
//! One record per hand, saved whole in its ticket's file in one write. A hand
//! ends only by an event that names its token; nothing here reads a
//! transcript, and a turn starting or ending is not an event that changes
//! anything. The daemon's whole part is: build an [`Env`] from facts it
//! holds, call [`apply`], save the returned [`Hands`], and only then replace
//! its own copy (save, then commit).
//!
//! **Slice 0 holds the contract and no rules.** The persisted types, the
//! events, [`check`] (the invariants) and the three definitions the plan
//! fixes ([`crown_claims`], [`crown_can_act`], [`route`]) are final here.
//! [`apply`] and [`view`] are signatures: `apply` refuses everything with
//! [`Refusal::NotBuilt`] and `view` shows nothing. Their bodies are slice 1,
//! judged by `hand/tests` (the explorer, the expected-outcome table and the
//! named scripts), which slice 1 does not edit.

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
    /// When this owner got it.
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
    /// The words are the crown's own line. Never handed back.
    #[serde(skip_serializing_if = "is_false")]
    pub crown_line: bool,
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
    /// Words sent to the agent through the board; the event carries them.
    BoardWords,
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
    /// The submitted, unresolved debts the archive would drop.
    pub debts: Vec<String>,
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
    Pass {
        by: Ulid,
        token: Token,
    },
    CrownLower {
        by: Ulid,
        token: Token,
    },
    CrownAnswer {
        by: Ulid,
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
        road: Road,
        words: Option<String>,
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
    /// Saved before the words go to the worker.
    Submitted {
        done: String,
    },
    /// A receipt tying these words to this conversation.
    Received {
        done: String,
        session: Uuid,
    },
    /// Send the saved words again, to the conversation the screen showed
    /// as their recipient. Refused if the ticket's worker is no longer
    /// that one: the person never addresses a conversation they did not
    /// see.
    Resend {
        done: String,
        to: Uuid,
    },
    Arrived {
        done: String,
    },
    Drop {
        done: String,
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
    AlreadySubmitted,
    NotSubmitted,
    WrongSession,
    WorkerParked,
    /// Neither unconfirmed nor meant for a conversation that is gone.
    NotUnconfirmed,
    NoWorker,
    /// A bulk or crown archive over a hand, a pending answer or a debt.
    Unfinished,
    OpenItems,
    /// The person's archive needs this shown and confirmed first.
    Confirm(Shown),
}

/// What a raise or a crown's line is told.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Receipt {
    /// The hand's token, none when a retried raise's hand has ended.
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
/// Slice 0: no rule is written. Every event is refused, so each script
/// fails at its first expected change and none by a panic.
pub fn apply(_hands: &Hands, _event: &Event, _env: &Env) -> Result<Applied, Refusal> {
    Err(Refusal::NotBuilt)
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
    /// What a bulk or crown archive must not remove.
    pub unfinished: bool,
    pub news: CrownNews,
    /// The debts the board sends now.
    pub due: Vec<String>,
    pub shown: Shown,
}

/// Slice 0: shows nothing.
pub fn view(_hands: &Hands, _env: &Env) -> View {
    View::default()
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
        if crown != h.crown.is_some() {
            bad(0, "`crown` is set exactly while the hand is with a crown".into());
        }
        if !crown && (h.told.is_some() || h.unable_since.is_some() || h.returned) {
            bad(0, "a person's hand carries a crown's marks".into());
        }
        if crown && (h.passed_by.is_some() || h.pending.is_some()) {
            bad(0, "a crown's hand carries a pass or a pending answer".into());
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
