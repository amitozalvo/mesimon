//! A connected assistant's own surface (T-2047): what it may ask and what it
//! is told. Nothing here is a phone's type with parts removed. An assistant
//! is a model in someone else's cloud, the relay reads what it asks and what
//! it is answered, and its maker receives it, so every answer is built field
//! by field from the short list below and nothing else can ride along:
//!
//! - **the board**: a ticket's key, title, column and tags, its agent's
//!   state and since when, and one fixed word for why it needs the person;
//! - **behind the notes switch**: descriptions, notes and latest lines;
//! - **behind the crown switch** (T-2062): what the crown's agent wrote in
//!   answer to this assistant's own ask, text alone;
//! - **behind the hands switch** (T-2066): what the open hands the crown's
//!   own session raised ask, with their choices and detail and without
//!   their pictures;
//! - **never**: uploads and attachment data, prompts, queued words,
//!   dialogs, permission inputs, any other agent's hand text, a setup
//!   proposal's body, crown documents, transcripts, screens.
//!
//! A phone's request does not read as one of these and one of these does not
//! read as a phone's: the envelopes name different fields and both refuse a
//! field they do not know.
use serde::{Deserialize, Serialize};

/// How long a pairing code lives, and how long a paired assistant may wait
/// for its confirmation words to be typed at the Mac before it is dropped.
pub const PAIRING_SECS: u64 = 600;
/// The oldest offline copy an assistant is still answered from.
pub const OFFLINE_MAX_AGE_MS: u64 = 7 * 24 * 60 * 60 * 1000;
/// Wrong confirmation words typed at the Mac before the waiting assistant
/// is dropped and the person starts again with a new code.
pub const CONFIRM_TRIES: u8 = 5;
/// The most assistants one board holds, waiting ones included.
pub const GRANTS_MAX: usize = 8;
/// What an assistant's pairing code is spelled with in front, so it is
/// never read as a phone's and a phone's is never read as one.
pub const CODE_PREFIX: &str = "ASSIST-";
/// The name an assistant is shown under when its own does not read, or
/// spells a word the board already uses for someone else.
pub const UNNAMED: &str = "assistant";
/// The most agents assistants hold started on one board at a time, across
/// every assistant on it (T-2050).
pub const STARTS_MAX: usize = 3;
/// How long a ticket an assistant filed answers an identical filing under a
/// new operation: a model that timed out may ask again with a new id.
pub const SAME_TICKET_MS: u64 = 24 * 60 * 60 * 1000;
/// The longest answer the crown gives an assistant. One past it is refused
/// to the crown in words, never cut.
pub const CROWN_ANSWER_MAX_BYTES: usize = 8 * 1024;
/// How long the crown's answer is kept to be read again, and how long an
/// ask the crown was handed waits for one.
pub const CROWN_ANSWER_KEPT_MS: u64 = 24 * 60 * 60 * 1000;

/// What the person allowed one assistant, beyond reading the board's cards
/// and filing tickets, which connecting gives. The default is every switch
/// off: it is also what a field missing from a saved grant reads as, so no
/// grant from before is ever allowed more. What the Mac's page starts a new
/// assistant with is [`Switches::AT_CONNECT`], sent by name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Switches {
    /// Descriptions, notes and agents' latest lines: free text.
    pub notes: bool,
    /// A copy at the relay, read while this Mac is away.
    pub offline: bool,
    /// Starting agents without asking each time.
    pub starts: bool,
    /// Sending words to the board's crown, and reading what it answers
    /// (T-2062). The answer is the crown's free text, whatever `notes` says.
    pub crown: bool,
    /// Reading the open hands the crown's own session raised, and giving
    /// one the person's answer (T-2066). No other agent's hand.
    pub hands: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Switch {
    Notes,
    Offline,
    Starts,
    Crown,
    Hands,
}

impl Switch {
    pub const ALL: [Switch; 5] =
        [Switch::Notes, Switch::Offline, Switch::Starts, Switch::Crown, Switch::Hands];

    /// The row's words in the Mac's dialog.
    pub fn label(self) -> &'static str {
        match self {
            Switch::Notes => "Notes, descriptions and latest lines",
            Switch::Offline => "Offline copy while this Mac is away",
            Switch::Starts => "Starting agents",
            Switch::Crown => "Words to the crown",
            Switch::Hands => "Answers to the crown's raised hands",
        }
    }

    /// Its word in `Switches::words`, which `mesimon-relay` uses.
    pub fn word(self) -> &'static str {
        match self {
            Switch::Notes => "notes",
            Switch::Offline => "offline copy",
            Switch::Starts => "starting agents",
            Switch::Crown => "crown",
            Switch::Hands => "crown's hands",
        }
    }
}

impl Switches {
    /// What the Remote Control page starts a new assistant with (T-2071):
    /// notes on, and the four that do more off. The page sends it with the
    /// code or the press; the daemon has no default of its own.
    pub const AT_CONNECT: Switches =
        Switches { notes: true, offline: false, starts: false, crown: false, hands: false };

    pub fn get(&self, switch: Switch) -> bool {
        match switch {
            Switch::Notes => self.notes,
            Switch::Offline => self.offline,
            Switch::Starts => self.starts,
            Switch::Crown => self.crown,
            Switch::Hands => self.hands,
        }
    }

    pub fn set(&mut self, switch: Switch, on: bool) {
        match switch {
            Switch::Notes => self.notes = on,
            Switch::Offline => self.offline = on,
            Switch::Starts => self.starts = on,
            Switch::Crown => self.crown = on,
            Switch::Hands => self.hands = on,
        }
    }

    /// What the assistant may do: the two every connection has, then each
    /// switch that is on. `mesimon-relay` uses it, in `list_boards`.
    pub fn words(&self) -> String {
        let mut words = vec!["board", "filing"];
        words.extend(Switch::ALL.into_iter().filter(|s| self.get(*s)).map(Switch::word));
        words.join(", ")
    }
}

/// Where a grant stands. A waiting assistant may ask for its confirmation
/// words and nothing else.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    #[default]
    Waiting,
    Active,
}

/// One assistant as the Mac's dialog lists it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Row {
    pub grant: String,
    pub name: String,
    pub stage: Stage,
    pub switches: Switches,
    /// When it last asked anything, epoch ms; `None` if it never has.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_asked_ms: Option<u64>,
    /// Seconds left to type a waiting assistant's words.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waits_secs: Option<u64>,
    /// When that wait ends, epoch ms, so a page counts down by itself.
    /// This and the three below are `None` or empty from a daemon from
    /// before them (T-2071).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub until_ms: Option<u64>,
    /// The length of each of a waiting assistant's words, never the words:
    /// the page draws that many places. Words made before every word was
    /// five letters long have other lengths and are typed in a plain field.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub word_lens: Vec<u8>,
    /// Wrong words a waiting assistant may still take before it is dropped.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tries_left: Option<u8>,
    /// The other boards of this Mac a connected assistant is on, where this
    /// Mac knows; empty where this is its only one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub also: Option<Vec<String>>,
}

/// Whether words of these lengths fill the page's fifteen places.
pub fn word_places(lens: &[u8]) -> bool {
    lens == [WORD_LEN as u8; 3]
}

/// The length of every confirmation word.
pub const WORD_LEN: usize = 5;

/// `asked 12 min ago`, `asked yesterday`, or `not asked yet`.
pub fn asked(last_asked_ms: Option<u64>, now_ms: u64) -> String {
    const DAY: u64 = 24 * 60 * 60 * 1000;
    match last_asked_ms.map(|at| now_ms.saturating_sub(at)) {
        Some(ms) if (DAY..2 * DAY).contains(&ms) => "asked yesterday".into(),
        Some(ms) => format!("asked {}", age(ms)),
        None => "not asked yet".into(),
    }
}

/// The most boards one assistant's sign-in holds at the relay.
pub const CONNECTION_BOARDS: usize = 8;

/// An assistant this Mac connected on another of its boards, which this
/// board can turn on with one press (T-2072): no new code and no words.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Offer {
    /// What the press names: opaque, and this Mac's alone.
    pub connection: String,
    pub name: String,
    /// The boards of this Mac it is on, oldest connection first.
    pub boards: Vec<String>,
    /// When it last asked any of them anything, epoch ms.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_asked_ms: Option<u64>,
}

/// An age in the page's words.
pub fn age(ms: u64) -> String {
    let secs = ms / 1000;
    match secs {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", secs / 60),
        3600..=86_399 => format!("{} h ago", secs / 3600),
        _ => format!("{} d ago", secs / 86_400),
    }
}

/// What an assistant asks. A `file` and a `start` each carry an operation
/// id the assistant mints (T-2050): the Mac keeps it with the request's
/// fingerprint before acting, so the same id with the same content is
/// answered with the first result and never acts twice, and the same id
/// with other content is refused. `status` asks where one stands. An
/// `ask_crown` (T-2062) carries one too: its words go to the board's crown
/// and to no other agent, and `status` under the same id reads the answer.
/// An `answer_hand` (T-2066) carries one as well: the person's answer to an
/// open hand the crown's own session raised, named by the hand's id and the
/// revision the assistant read it at.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "ask", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    /// The three words the person types at the Mac. (Braces, here and on
    /// `Board`: serde refuses an unknown field only on a variant with them.)
    Confirm {},
    Board {},
    Ticket {
        ticket: String,
    },
    Note {
        ticket: String,
        note: String,
    },
    File {
        operation: uuid::Uuid,
        title: String,
        #[serde(default)]
        description: String,
        #[serde(default)]
        column: Option<String>,
        #[serde(default)]
        tags: Vec<String>,
    },
    Start {
        operation: uuid::Uuid,
        ticket: String,
    },
    Status {
        operation: uuid::Uuid,
    },
    /// Words for the board's crown. The Mac picks the seat: the request
    /// names no ticket, no session and no agent. `kind` says whether the
    /// assistant waits for an answer (T-2172); a question is left off the
    /// wire, so a Mac from before the field reads it as it always did.
    AskCrown {
        operation: uuid::Uuid,
        text: String,
        #[serde(default, skip_serializing_if = "MessageKind::is_question")]
        kind: MessageKind,
    },
    /// The open hands the crown's own session raised (T-2066). The Mac
    /// picks the crown: the request names no ticket.
    CrownHands {},
    /// One of those hands' detail, and a step's command, at the revision
    /// the list gave.
    CrownHand {
        hand: String,
        revision: u64,
    },
    /// The person's answer to one of those hands. `text` is a decision's
    /// chosen option exactly or a question's answer, and is left out for
    /// `done` and `acknowledge`; `note` is one line beside a chosen option
    /// or a step's report.
    AnswerHand {
        operation: uuid::Uuid,
        hand: String,
        revision: u64,
        reply: HandReply,
        #[serde(default)]
        text: String,
        #[serde(default)]
        note: Option<String>,
    },
}

/// What an `ask_crown` is (T-2172), in the raised hand's own two words. A
/// `question` waits for the crown's answer and reads `delivered` until it
/// has one. A `notice` is finished once the crown's session has it: no
/// answer is owed, and the crown may still give one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageKind {
    #[default]
    Question,
    Notice,
}

impl MessageKind {
    /// What a request without the field means, and what is left off the
    /// wire: an older Mac refuses a field it does not know.
    pub fn is_question(&self) -> bool {
        *self == MessageKind::Question
    }

    pub fn word(self) -> &'static str {
        match self {
            MessageKind::Question => "question",
            MessageKind::Notice => "notice",
        }
    }

    /// The kind an MCP argument names; `None` for any other word.
    pub fn parse(word: &str) -> Option<Self> {
        match word {
            "question" => Some(MessageKind::Question),
            "notice" => Some(MessageKind::Notice),
            _ => None,
        }
    }
}

/// What an assistant answers a hand with: a decision's option or a
/// question's words, a step reported done, a notice acknowledged. Never a
/// question back, a Lower, a resend or a cancel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandReply {
    Answer,
    Done,
    Acknowledge,
}

impl HandReply {
    /// The reply's word, the one a hand's response is kept under.
    pub fn word(self) -> &'static str {
        match self {
            HandReply::Answer => "answer",
            HandReply::Done => "done",
            HandReply::Acknowledge => "acknowledge",
        }
    }
}

impl Request {
    /// The request's own word, for a refusal and the feed.
    pub fn word(&self) -> &'static str {
        match self {
            Request::Confirm {} => "confirm",
            Request::Board {} => "board",
            Request::Ticket { .. } => "ticket",
            Request::Note { .. } => "note",
            Request::File { .. } => "file",
            Request::Start { .. } => "start",
            Request::Status { .. } => "status",
            Request::AskCrown { .. } => "ask_crown",
            Request::CrownHands {} => "crown_hands",
            Request::CrownHand { .. } => "crown_hand",
            Request::AnswerHand { .. } => "answer_hand",
        }
    }
}

/// One request on an assistant's sealed connection. A phone's command names
/// `request`, which this refuses, and lacks `ask`, which this requires.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    pub incarnation: String,
    pub id: u64,
    pub ask: Request,
}

/// A letter an assistant left at the relay for a Mac that was away: a
/// request under a `letter` word, so a phone's letter never reads as one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Letter {
    pub letter: LetterKind,
    pub ask: Request,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LetterKind {
    Assistant,
}

/// Why an agent needs the person, in one of four fixed words. Never the
/// dialog, the permission's input, the question or the hand's text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Needs {
    Permission,
    Question,
    Plan,
    Hand,
}

/// A ticket's agent in one fixed word.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// No agent on the ticket.
    #[default]
    None,
    Starting,
    Working,
    NeedsYou,
    Idle,
    Asleep,
    Exited,
    Failed,
    RateLimited,
    Unknown,
}

/// One ticket on the board. Every field is listed here; there is no other.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Card {
    pub key: String,
    pub title: String,
    pub column: String,
    pub tags: Vec<String>,
    pub state: State,
    /// When that state began, epoch ms; absent with no agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs: Option<Needs>,
    /// The agent's latest line. Only behind the notes switch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<String>,
}

/// One note in a ticket's list. Its text is asked for by id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteLine {
    pub id: String,
    pub name: String,
    pub by: String,
    /// When it was last written, epoch ms.
    pub at: u64,
}

/// What an assistant is told. `board_name` is the Mac's display name for
/// this board, absent from replies produced by older Macs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Reply {
    /// The connection's first words: where the grant stands and what it
    /// may do.
    Ready {
        incarnation: String,
        stage: Stage,
        switches: Switches,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        board_name: Option<String>,
        /// This Mac reads an `ask_crown`'s `kind` (T-2172). Absent from a
        /// Mac before it, which refuses the field: a notice is sent only
        /// where this is said.
        #[serde(default, skip_serializing_if = "is_false")]
        notices: bool,
    },
    /// A waiting assistant's three words, to show its own person, who types
    /// them at the Mac.
    Confirm {
        words: Vec<String>,
        expires_secs: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        board_name: Option<String>,
    },
    /// `confirm` on a grant already turned on.
    Connected {
        switches: Switches,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        board_name: Option<String>,
    },
    /// The board. `at` is when this Mac built it, epoch ms. `omitted` counts
    /// tickets left out to fit, so a cut board never reads as a whole one.
    Board {
        at: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        board_name: Option<String>,
        columns: Vec<String>,
        tickets: Vec<Card>,
        #[serde(default, skip_serializing_if = "is_zero")]
        omitted: usize,
    },
    /// One ticket. The description and the note list only behind the notes
    /// switch; without it both are absent, never empty.
    Ticket {
        at: u64,
        card: Card,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        notes: Option<Vec<NoteLine>>,
    },
    /// One note's text. Only behind the notes switch.
    Note {
        ticket: String,
        note: NoteLine,
        text: String,
    },
    Refused {
        reason: Refusal,
        message: String,
    },
    /// The open hands the crown's own session raised (T-2066), oldest
    /// first. `omitted` counts hands left out to fit. Only behind the hands
    /// switch.
    CrownHands {
        at: u64,
        hands: Vec<CrownHand>,
        #[serde(default, skip_serializing_if = "is_zero")]
        omitted: usize,
    },
    /// One hand's detail and, on a step, the line the person runs. Only
    /// behind the hands switch.
    CrownHand {
        hand: String,
        revision: u64,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        detail: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        command: String,
        /// A picture was taken out of the detail.
        #[serde(default, skip_serializing_if = "is_false")]
        pictures_removed: bool,
    },
    /// Where a `file` or a `start` stands: the answer to each, and to
    /// `status`.
    Operation(Operation),
    /// Nothing to answer from: this is never an empty board.
    Unavailable {
        message: String,
    },
    /// The grant is gone.
    Revoked,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// One open hand the crown's own session raised, as an assistant reads it
/// (T-2066). Every field is listed here; there is no other. No field holds
/// anything of an attachment: a reason, a why or a detail has its pictures
/// taken out (`pictures_removed`), and a hand whose choice, recommendation
/// or command held one is listed with no `replies` and without that field.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrownHand {
    pub id: String,
    /// What an answer names: the hand as it was read.
    pub revision: u64,
    /// `decision`, `question`, `step`, `notice`, `plain` for words alone,
    /// or `setup_proposal`.
    pub kind: String,
    pub reason: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// When it was raised, epoch ms.
    pub raised_ms: u64,
    /// The bytes of detail `crown_hand` returns; zero where there is none.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub detail_bytes: u64,
    /// A step with a line the person runs, which `crown_hand` returns.
    #[serde(default, skip_serializing_if = "is_false")]
    pub has_command: bool,
    /// The replies `answer_hand` takes for it now; none where it takes
    /// none from an assistant.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replies: Vec<HandReply>,
    /// Why it takes none, in a sentence.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why_not: String,
    /// `open`; `answer_on_its_way` while an answer waits for the crown's
    /// session, is going in or is of unknown delivery; `waiting_on_crown`
    /// after the person's question back.
    pub status: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub pictures_removed: bool,
}

fn is_zero_u64(n: &u64) -> bool {
    *n == 0
}

/// What was asked under an operation id.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Asked {
    #[default]
    File,
    Start,
    AskCrown,
    AnswerHand,
}

/// Where an operation stands on the Mac, in one of seven fixed words. The
/// last is an `ask_crown`'s alone (T-2062); `delivered` is also said of an
/// `answer_hand` the crown's session took (T-2066).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpStatus {
    /// Taken and not finished: a start whose worktree is being cut, or
    /// words for the crown not yet confirmed in its session.
    Queued,
    /// Done: the ticket is on the board, the agent launched, or a notice
    /// was acknowledged.
    Applied,
    /// Taken, and it did not happen and will not by itself: the Mac
    /// stopped or restarted first. A start is never tried again.
    Expired,
    /// The Mac holds no record of this id. The board says whether it
    /// happened; sending it again could do it twice.
    Unknown,
    /// Refused, with `reason`. Nothing happened.
    Refused,
    /// The crown's session confirmed it took the words. Never said before.
    Delivered,
    /// The crown answered: `answer` holds its words while they are kept.
    Answered,
}

/// One operation's standing. Every field is listed here; there is no other.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Operation {
    pub operation: uuid::Uuid,
    pub status: OpStatus,
    /// `file` or `start`; absent where the Mac holds no record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked: Option<Asked>,
    /// The ticket's key: the one filed, or the one whose agent was started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<String>,
    /// The column a filed ticket landed in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<String>,
    /// The ticket named was already on the board: this assistant filed an
    /// identical one within a day, and nothing new was filed.
    #[serde(default, skip_serializing_if = "is_false")]
    pub existing: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<Refusal>,
    /// What the status means here, in a sentence.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub message: String,
    /// The crown's answer to an `ask_crown`: text alone, and only while the
    /// crown switch is on and the Mac still keeps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    /// What an `ask_crown` was taken as (T-2172): a `notice` owes no
    /// answer, so `delivered` is where it rests. Absent for every other
    /// operation and from a Mac before the field. Not `kind`, which is the
    /// reply's own tag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_kind: Option<MessageKind>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    /// The person has not typed this assistant's words at the Mac yet.
    Waiting,
    /// A switch the person left off.
    SwitchOff,
    /// No such ticket, note or column.
    NotFound,
    /// What a Mac on a version before filing and starting answers them.
    NotYet,
    /// The request did not read, or belongs to another connection.
    Invalid,
    /// The operation id was already used for a different request.
    Conflict,
    /// The ticket is not one an assistant starts: it has or had an agent,
    /// wears the crown, works in the shared checkout, or waits for the
    /// person at the keyboard.
    Seat,
    /// Assistants already hold as many started agents as this board allows.
    Limit,
    /// The Mac could not do it: a save or a launch failed.
    Failed,
    /// The grant was revoked before the start launched.
    Revoked,
    /// The crown cannot take the words now: the person's own words go
    /// first, or it waits on the person. The ask can be made again.
    Busy,
}

impl Reply {
    pub fn refused(reason: Refusal, message: impl Into<String>) -> Self {
        Reply::Refused { reason, message: message.into() }
    }
}

/// One answer on the sealed connection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub id: u64,
    pub reply: Reply,
}

/// The copy an assistant reads while the Mac is away: the board as the Mac
/// built it for that assistant alone, and when.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfflineCopy {
    pub at: u64,
    pub held: Reply,
    /// Whether the copy was built with the notes switch on, and so holds
    /// latest lines. Absent, as a copy from before wrote it, it does not
    /// say: such a copy may hold them, and is read as holding them.
    #[serde(default)]
    pub words: Option<bool>,
}

/// What an assistant is answered from its offline copy. Off, missing or
/// older than seven days is `unavailable`, never an empty board; so is a
/// copy that holds anything but a board or a ticket, and one built with
/// the notes switch on once that switch is off (T-2047): what the person
/// took back is not served from a copy made before they did. A copy that
/// does not say how it was built is served only while that switch is on.
pub fn offline_answer(switches: Switches, copy: Option<&OfflineCopy>, now_ms: u64) -> Reply {
    let unavailable = |why: &str| Reply::Unavailable { message: why.into() };
    if !switches.offline {
        return unavailable("this board keeps no offline copy for this assistant");
    }
    let Some(copy) = copy else {
        return unavailable("this board's Mac is away and left no offline copy");
    };
    if !switches.notes {
        match copy.words {
            Some(false) => {}
            Some(true) => {
                return unavailable(
                    "this board's offline copy is from before its notes were turned off",
                );
            }
            None => {
                return unavailable(
                    "this board's offline copy does not say whether it holds notes",
                );
            }
        }
    }
    if now_ms.saturating_sub(copy.at) > OFFLINE_MAX_AGE_MS {
        return unavailable("this board's offline copy is more than seven days old");
    }
    match &copy.held {
        Reply::Board { .. } | Reply::Ticket { .. } => copy.held.clone(),
        _ => unavailable("this board's offline copy does not read"),
    }
}

/// A display name as the board shows it: scrubbed, capped, and never one of
/// the words the board already uses for someone else, so an assistant that
/// names itself `you` is not read as the person.
pub fn display_name(raw: &str) -> String {
    let name: String = crate::text::scrub_text(raw).trim().chars().take(40).collect();
    let name = name.trim();
    let taken = ["you", "phone", "mesimon", "agent", "local", crate::keymap::AGENT_WORD];
    if name.is_empty() || taken.iter().any(|t| t.eq_ignore_ascii_case(name)) {
        UNNAMED.into()
    } else {
        name.to_string()
    }
}

/// The pairing code as the person copies it.
pub fn spell_code(code: &str) -> String {
    format!("{CODE_PREFIX}{code}")
}

/// Three confirmation words from 24 random bits.
pub fn confirmation_words(bytes: [u8; 3]) -> Vec<String> {
    bytes.iter().map(|b| WORDS[usize::from(*b)].to_string()).collect()
}

/// Whether what the person typed is these words: any case, any spacing,
/// dashes or commas between them. Nothing else is forgiven.
pub fn words_match(typed: &str, words: &[String]) -> bool {
    let typed: Vec<String> = typed
        .split(|c: char| c.is_whitespace() || matches!(c, '-' | ',' | '.'))
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    words.len() == 3 && typed.len() == 3 && typed.iter().zip(words).all(|(t, w)| t == w)
}

/// One of every request a phone can send, as its page spells it. Tests here
/// and in the daemon send each on an assistant's grant and see it refused;
/// the test beside this keeps the list whole.
#[doc(hidden)]
pub fn phone_request_samples() -> Vec<serde_json::Value> {
    use serde_json::json;
    let op = "00000000-0000-0000-0000-000000000001";
    let session = "00000000-0000-0000-0000-000000000002";
    let input = json!({"id": "h", "revision": 1, "kind": "question", "text": "yes"});
    vec![
        json!({"op": "snapshot"}),
        json!({"op": "ticket_detail", "ticket": "T-1"}),
        json!({"op": "proposal", "ticket": "T-1"}),
        json!({"op": "proposal_diff", "ticket": "T-1", "hand": "h", "revision": 1,
               "digest": "d", "doc_rev": "r", "key": "k", "offset": 0}),
        json!({"op": "proposal_skips", "ticket": "T-1", "hand": "h", "revision": 1,
               "digest": "d", "target": {"kind": "group", "group": 0}, "skip": true}),
        json!({"op": "apply_proposal", "ticket": "T-1", "hand": "h", "revision": 1,
               "digest": "d", "review_stamp": "s", "keep": [], "operation": op}),
        json!({"op": "reject_proposal", "ticket": "T-1", "hand": "h", "revision": 1,
               "digest": "d", "operation": op}),
        json!({"op": "undo_proposal", "ticket": "T-1", "hand": "h", "operation": op}),
        json!({"op": "dismiss_proposal", "ticket": "T-1", "hand": "h", "revision": 1}),
        json!({"op": "review_hand", "ticket": "T-1", "hand": "h"}),
        json!({"op": "reply_hand", "ticket": "T-1", "operation": op, "input": input}),
        json!({"op": "answer_hand", "ticket": "T-1", "operation": op, "input": input}),
        json!({"op": "hand_text", "ticket": "T-1", "hand": "h", "revision": 1}),
        json!({"op": "hand_detail", "ticket": "T-1", "hand": "h"}),
        json!({"op": "answer_decision", "ticket": "T-1", "hand": "h", "revision": 1,
               "operation": op, "option": "yes"}),
        json!({"op": "lower_hand_by_id", "ticket": "T-1", "hand": "h"}),
        json!({"op": "foreground", "ticket": null}),
        json!({"op": "dialog", "ticket": "T-1", "session": session, "request": "r",
               "response": {"answer": "accept"}}),
        json!({"op": "permission", "ticket": "T-1", "session": session, "request": "r",
               "decision": "allow"}),
        json!({"op": "preview", "ticket": "T-1", "session": session}),
        json!({"op": "transcript", "ticket": "T-1", "session": session}),
        json!({"op": "prompt", "ticket": "T-1", "session": session, "text": "go"}),
        json!({"op": "send_now", "ticket": "T-1", "session": session}),
        json!({"op": "take_back", "ticket": "T-1", "session": session}),
        json!({"op": "status", "command": 1}),
        json!({"op": "create", "title": "A ticket"}),
        json!({"op": "start", "ticket": "T-1"}),
        json!({"op": "rename", "ticket": "T-1", "title": "New"}),
        json!({"op": "move", "ticket": "T-1", "column": "TODO"}),
        json!({"op": "tag", "ticket": "T-1", "group": 1}),
        json!({"op": "workspace", "ticket": "T-1", "worktree": true}),
        json!({"op": "archive", "ticket": "T-1"}),
        json!({"op": "park", "ticket": "T-1", "session": session}),
        json!({"op": "crown", "ticket": "T-1", "on": true}),
        json!({"op": "restart"}),
        json!({"op": "notes", "ticket": "T-1"}),
        json!({"op": "note", "ticket": "T-1", "note": "n"}),
        json!({"op": "write_note", "ticket": "T-1", "text": "words"}),
        json!({"op": "upload", "offset": 0, "data": ""}),
        json!({"op": "discard_uploads", "uploads": ["01J"]}),
        json!({"op": "tell_agent", "ticket": "T-1", "note": "n"}),
        json!({"op": "keys", "ticket": "T-1", "session": session, "key": "enter"}),
        json!({"op": "resume", "ticket": "T-1", "session": session}),
        json!({"op":"push_status"}),
        json!({"op":"push_configure","expected_revision":0,"subscription_id":"id","p256dh":"key","auth":"secret"}),
        json!({"op":"push_disable","expected_revision":1}),
        json!({"op":"push_test","expected_revision":1}),
    ]
}

/// 256 short, plain words, none a prefix of another's sound-alike: one byte
/// each.
pub const WORDS: [&str; 256] = [
    "acorn", "album", "alley", "amber", "angle", "anvil", "apple", "apron", "arena", "aroma",
    "arrow", "aspen", "atlas", "attic", "award", "bacon", "badge", "bagel", "baker", "banjo",
    "basil", "beach", "beard", "berry", "birch", "bison", "blaze", "bloom", "brick", "brook",
    "brush", "bugle", "bunny", "cabin", "camel", "candy", "canoe", "cargo", "cedar", "chain",
    "chalk", "chart", "chess", "chief", "choir", "cider", "cliff", "clock", "cloth", "cloud",
    "clown", "coach", "cobra", "cocoa", "comet", "coral", "craft", "crane", "curry", "daisy",
    "dance", "delta", "diary", "disco", "dough", "dozen", "dream", "dress", "drift", "drill",
    "eagle", "earth", "easel", "elbow", "entry", "envoy", "extra", "fancy", "feast", "fence",
    "field", "finch", "flame", "flint", "flute", "focus", "forge", "forum", "fresh", "frost",
    "fruit", "fudge", "gecko", "genie", "ghost", "giant", "glass", "globe", "grape", "gravy",
    "green", "guava", "guest", "guide", "habit", "happy", "haste", "hazel", "hedge", "heron",
    "hippo", "hobby", "honey", "horse", "hotel", "igloo", "index", "inlet", "ivory", "jelly",
    "jewel", "juice", "jumbo", "karma", "kayak", "kiosk", "knife", "koala", "label", "laser",
    "latch", "laugh", "leash", "legal", "lemon", "lemur", "level", "lilac", "limbo", "linen",
    "llama", "local", "logic", "lotus", "lucky", "lunar", "lunch", "lyric", "magic", "major",
    "mamba", "mango", "maple", "march", "medal", "minor", "model", "moose", "motor", "mural",
    "music", "nacho", "nerve", "ninja", "noble", "north", "novel", "nurse", "nylon", "oasis",
    "ocean", "olive", "onion", "opera", "orbit", "organ", "otter", "ounce", "owner", "oxide",
    "ozone", "paint", "panda", "paper", "pasta", "patio", "pearl", "pecan", "penny", "perch",
    "petal", "photo", "piano", "pilot", "pixel", "pizza", "plaza", "polka", "poppy", "pouch",
    "prism", "proud", "pulse", "queen", "quick", "quiet", "quill", "radar", "radio", "ranch",
    "raven", "relay", "ridge", "river", "robin", "robot", "rodeo", "royal", "ruler", "rumba",
    "salad", "salsa", "satin", "sauna", "scarf", "scout", "shark", "sheep", "shell", "shirt",
    "sigma", "siren", "skunk", "slate", "slide", "smile", "snail", "snake", "snowy", "solar",
    "south", "space", "spoon", "sport", "stone", "syrup", "table", "tiger", "toast", "topaz",
    "torch", "tulip", "water", "whale", "wheat", "zebra",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesophon as phone;

    /// Nothing in this repository calls it: `mesimon-relay` does.
    #[test]
    fn what_an_assistant_may_do_is_said_for_the_relay() {
        let mut s = Switches::default();
        assert_eq!(s.words(), "board, filing");
        s.set(Switch::Notes, true);
        s.set(Switch::Starts, true);
        s.set(Switch::Hands, true);
        assert_eq!(s.words(), "board, filing, notes, starting agents, crown's hands");
    }

    #[test]
    fn the_confirmation_words_are_256_distinct_plain_words() {
        let unique: std::collections::BTreeSet<&str> = WORDS.iter().copied().collect();
        assert_eq!(unique.len(), 256);
        for w in WORDS {
            assert!(w.bytes().all(|b| b.is_ascii_lowercase()) && w.len() == WORD_LEN, "{w}");
        }
    }

    #[test]
    fn typed_words_match_in_any_case_and_spacing_only() {
        let words = confirmation_words([0, 1, 2]);
        assert_eq!(words, WORDS[..3]);
        let [a, b, c] = [0, 1, 2].map(|i| WORDS[i]);
        assert!(words_match(&format!("{a} {b} {c}"), &words));
        assert!(words_match(&format!("  {a}-{},  {c} ", b.to_uppercase()), &words));
        assert!(!words_match(&format!("{b} {a} {c}"), &words));
        assert!(!words_match(&format!("{a} {b}"), &words));
        assert!(!words_match(&format!("{a} {b} {c} {a}"), &words));
        assert!(!words_match("", &words));
        // A grant with no words never matches, whatever is typed.
        assert!(!words_match("", &[]));
    }

    /// The default is what a grant saved before a switch existed reads as,
    /// so it stays every switch off: nothing already connected is allowed
    /// more by an update. What a new one starts with has its own name.
    #[test]
    fn a_saved_grant_reads_off_and_a_new_one_starts_with_notes() {
        assert!(Switch::ALL.iter().all(|s| !Switches::default().get(*s)));
        assert_eq!(serde_json::from_str::<Switches>("{}").unwrap(), Switches::default());
        let on: Vec<Switch> =
            Switch::ALL.into_iter().filter(|s| Switches::AT_CONNECT.get(*s)).collect();
        assert_eq!(on, [Switch::Notes], "the other four do more, and start off");
        let mut s = Switches::default();
        s.set(Switch::Hands, true);
        assert!(s.hands && !s.crown, "the fifth switch is its own");
    }

    /// A row from a daemon before the page's fields (T-2071) reads, with
    /// nothing said for them: its words go in a plain field.
    #[test]
    fn a_row_from_before_reads_without_the_pages_fields() {
        let row: Row =
            serde_json::from_str(r#"{"grant":"g","name":"Claude","waits_secs":300}"#).unwrap();
        assert_eq!((row.until_ms, row.tries_left, row.also), (None, None, None));
        assert!(!word_places(&row.word_lens));
        assert!(word_places(&[5, 5, 5]));
        assert!(!word_places(&[5, 6, 5]) && !word_places(&[5, 5]));
    }

    #[test]
    fn when_an_assistant_last_asked_reads_in_plain_words() {
        let min = 60_000;
        assert_eq!(asked(None, 5), "not asked yet");
        assert_eq!(asked(Some(1_000), 1_000 + 12 * min), "asked 12 min ago");
        assert_eq!(asked(Some(0), 30 * 60 * min), "asked yesterday");
        assert_eq!(asked(Some(0), 72 * 60 * min), "asked 3 d ago");
    }

    /// Which phone request this is. Exhaustive, so a new phone request does
    /// not compile until it has a number here, and `PHONE_REQUESTS` then
    /// asks `phone_request_samples` for a sample of it.
    fn phone_request_index(r: &phone::Request) -> usize {
        use phone::Request::*;
        match r {
            BoardSnapshot { .. } => 0,
            TicketDetail { .. } => 1,
            Proposal { .. } => 2,
            ProposalDiff { .. } => 3,
            ProposalSkips { .. } => 4,
            ApplyProposal { .. } => 5,
            RejectProposal { .. } => 6,
            UndoProposal { .. } => 7,
            DismissProposal { .. } => 8,
            ReviewHand { .. } => 9,
            ReplyHand { .. } => 10,
            AnswerHand { .. } => 11,
            HandText { .. } => 12,
            HandDetail { .. } => 13,
            AnswerDecision { .. } => 14,
            LowerHandById { .. } => 15,
            Foreground { .. } => 16,
            Dialog { .. } => 17,
            Permission { .. } => 18,
            Preview { .. } => 19,
            Transcript { .. } => 20,
            Prompt { .. } => 21,
            SendNow { .. } => 22,
            TakeBack { .. } => 23,
            Status { .. } => 24,
            Create { .. } => 25,
            Start { .. } => 26,
            Rename { .. } => 27,
            Move { .. } => 28,
            Tag { .. } => 29,
            Workspace { .. } => 30,
            Archive { .. } => 31,
            Park { .. } => 32,
            Crown { .. } => 33,
            Restart { .. } => 34,
            Notes { .. } => 35,
            Note { .. } => 36,
            WriteNote { .. } => 37,
            Upload { .. } => 38,
            TellAgent { .. } => 39,
            Keys { .. } => 40,
            Resume { .. } => 41,
            PushStatus => 42,
            PushConfigure { .. } => 43,
            PushDisable { .. } => 44,
            PushTest { .. } => 45,
            DiscardUploads { .. } => 46,
        }
    }
    const PHONE_REQUESTS: usize = 47;

    /// Every request a phone can send, as its page spells it, reads as a
    /// phone's and never as an assistant's: bare, in a phone's command, or
    /// dressed in an assistant's envelope.
    #[test]
    fn no_phone_request_reads_as_an_assistants() {
        let mut seen = std::collections::BTreeSet::new();
        for wire in phone_request_samples() {
            let request: phone::Request = serde_json::from_value(wire.clone())
                .unwrap_or_else(|e| panic!("{wire} is no phone request: {e}"));
            seen.insert(phone_request_index(&request));
            assert!(serde_json::from_value::<Request>(wire.clone()).is_err(), "{wire}");
            let command = serde_json::json!({"incarnation": "i", "id": 1, "request": wire});
            assert!(serde_json::from_value::<phone::Command>(command.clone()).is_ok());
            assert!(serde_json::from_value::<Command>(command.clone()).is_err(), "{command}");
            let dressed = serde_json::json!({"incarnation": "i", "id": 1, "ask": wire});
            assert!(serde_json::from_value::<Command>(dressed.clone()).is_err(), "{dressed}");
            let letter = serde_json::json!({"letter": "assistant", "ask": wire});
            assert!(serde_json::from_value::<Letter>(letter.clone()).is_err(), "{letter}");
        }
        assert_eq!(seen.len(), PHONE_REQUESTS, "a phone request has no sample");
        assert_eq!(seen.into_iter().max(), Some(PHONE_REQUESTS - 1));
    }

    /// The phone's tag word is `op` and the assistant's is `ask`, and both
    /// refuse a field they do not know: no JSON object reads as both, for
    /// any phone request at all, listed above or not.
    #[test]
    fn the_two_envelopes_share_no_object() {
        for ask in [
            serde_json::json!({"ask": "board"}),
            serde_json::json!({"ask": "confirm"}),
            serde_json::json!({"ask": "ticket", "ticket": "T-1"}),
            serde_json::json!({"ask": "note", "ticket": "T-1", "note": "n"}),
        ] {
            assert!(serde_json::from_value::<Request>(ask.clone()).is_ok(), "{ask}");
            assert!(serde_json::from_value::<phone::Request>(ask.clone()).is_err(), "{ask}");
            let command = serde_json::json!({"incarnation": "i", "id": 1, "ask": ask});
            assert!(serde_json::from_value::<Command>(command.clone()).is_ok());
            assert!(serde_json::from_value::<phone::Command>(command).is_err());
            // Both words at once read as neither.
            let mut both = ask.clone();
            both["op"] = "snapshot".into();
            assert!(serde_json::from_value::<Request>(both.clone()).is_err());
            assert!(serde_json::from_value::<phone::Request>(both).is_err());
        }
        let phone = serde_json::json!({"incarnation": "i", "id": 1, "request": {"op": "snapshot"}});
        assert!(serde_json::from_value::<phone::Command>(phone.clone()).is_ok());
        assert!(serde_json::from_value::<Command>(phone).is_err());
        // A phone's letter (a ticket, a note, a prompt) is not an assistant's.
        for letter in [
            serde_json::json!({"title": "x"}),
            serde_json::json!({"kind": "note", "ticket": "T-1", "text": "x"}),
            serde_json::json!({"kind": "prompt", "ticket": "T-1", "text": "x"}),
        ] {
            assert!(serde_json::from_value::<Letter>(letter.clone()).is_err(), "{letter}");
        }
        let ours = serde_json::json!({"letter": "assistant", "ask": {"ask": "board"}});
        assert!(serde_json::from_value::<Letter>(ours.clone()).is_ok());
        // Read by the phone's letter reader it is a ticket with no title.
        assert!(phone::read_letter(ours).is_none());
    }

    /// A card's JSON holds the listed fields and no other, whatever is on.
    #[test]
    fn a_card_serializes_only_its_listed_fields() {
        let card = Card {
            key: "T-1".into(),
            title: "Title".into(),
            column: "TODO".into(),
            tags: vec!["BUG".into()],
            state: State::NeedsYou,
            since: Some(7),
            needs: Some(Needs::Permission),
            latest: Some("done".into()),
        };
        let wire = serde_json::to_value(&card).unwrap();
        let mut keys: Vec<&str> = wire.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["column", "key", "latest", "needs", "since", "state", "tags", "title"]);
        assert_eq!(wire["needs"], "permission");
        assert_eq!(wire["state"], "needs_you");
        let bare = serde_json::to_value(Card::default()).unwrap();
        let mut keys: Vec<&str> = bare.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["column", "key", "state", "tags", "title"]);
    }

    #[test]
    fn board_names_round_trip_and_stay_absent_in_older_replies() {
        let switches = Switches::default();
        for mut body in [
            serde_json::json!({
                "kind": "ready", "incarnation": "one", "stage": "waiting", "switches": switches
            }),
            serde_json::json!({
                "kind": "confirm", "words": ["one", "two", "three"], "expires_secs": 60
            }),
            serde_json::json!({"kind": "connected", "switches": switches}),
            serde_json::json!({"kind": "board", "at": 10, "columns": [], "tickets": []}),
        ] {
            let old: Reply = serde_json::from_value(body.clone()).unwrap();
            assert_eq!(serde_json::to_value(old).unwrap(), body);

            body["board_name"] = "Studio".into();
            let named: Reply = serde_json::from_value(body.clone()).unwrap();
            assert_eq!(serde_json::to_value(named).unwrap(), body);
        }
    }

    #[test]
    fn an_offline_copy_off_missing_or_stale_is_unavailable_never_empty() {
        let board = Reply::Board {
            at: 10,
            board_name: Some("Studio".into()),
            columns: vec!["TODO".into()],
            tickets: vec![],
            omitted: 0,
        };
        let copy = OfflineCopy { at: 10, held: board.clone(), words: Some(false) };
        let copy: OfflineCopy =
            serde_json::from_value(serde_json::to_value(copy).unwrap()).unwrap();
        let unavailable = |r: Reply| matches!(r, Reply::Unavailable { .. });
        let on = Switches { offline: true, ..Default::default() };
        assert!(unavailable(offline_answer(Switches::default(), Some(&copy), 11)));
        assert!(unavailable(offline_answer(on, None, 11)));
        assert_eq!(offline_answer(on, Some(&copy), 10 + OFFLINE_MAX_AGE_MS), board);
        assert!(unavailable(offline_answer(on, Some(&copy), 11 + OFFLINE_MAX_AGE_MS)));
        // A copy that holds something else is not served as a board.
        let odd = OfflineCopy { at: 10, held: Reply::Revoked, words: Some(false) };
        assert!(unavailable(offline_answer(on, Some(&odd), 11)));
    }

    /// A copy built while notes were on is not served once they are off,
    /// however fresh; one built without them is served either way.
    #[test]
    fn a_copy_with_words_is_unavailable_once_notes_are_off() {
        let board = Reply::Board {
            at: 10,
            board_name: None,
            columns: vec!["TODO".into()],
            tickets: vec![],
            omitted: 0,
        };
        let with_words = OfflineCopy { at: 10, held: board.clone(), words: Some(true) };
        let bare = OfflineCopy { at: 10, held: board.clone(), words: Some(false) };
        let offline = Switches { offline: true, ..Default::default() };
        let both = Switches { offline: true, notes: true, ..Default::default() };
        assert_eq!(offline_answer(both, Some(&with_words), 11), board);
        assert!(matches!(
            offline_answer(offline, Some(&with_words), 11),
            Reply::Unavailable { .. }
        ));
        assert_eq!(offline_answer(offline, Some(&bare), 11), board);
        assert_eq!(offline_answer(both, Some(&bare), 11), board);
    }

    /// A copy from before `words` was written (`597677da`) does not say
    /// whether it was built with notes on, and one that was holds a latest
    /// line: with notes off it is unavailable, never that line; with notes
    /// on it is served as it stands.
    #[test]
    fn a_copy_that_does_not_say_is_unavailable_while_notes_are_off() {
        let old: OfflineCopy = serde_json::from_value(serde_json::json!({
            "at": 10,
            "held": {"kind": "board", "at": 10, "columns": ["TODO"], "tickets": [{
                "key": "T-1", "title": "Ship", "column": "TODO", "tags": [],
                "state": "working", "latest": "the secret plan is in the note"
            }]}
        }))
        .unwrap();
        assert_eq!(old.words, None, "the old copy does not say");
        let Reply::Board { tickets, board_name, .. } = &old.held else { panic!("{old:?}") };
        assert_eq!(*board_name, None);
        assert!(tickets[0].latest.is_some(), "and it holds a latest line");
        let offline = Switches { offline: true, ..Default::default() };
        let both = Switches { offline: true, notes: true, ..Default::default() };
        let answer = offline_answer(offline, Some(&old), 11);
        assert!(matches!(answer, Reply::Unavailable { .. }), "{answer:?}");
        assert!(!serde_json::to_string(&answer).unwrap().contains("secret"));
        assert_eq!(offline_answer(both, Some(&old), 11), old.held);
        // One that holds no line is no different: it cannot be told apart
        // by a reader that must not look for what it may not send.
        let bare: OfflineCopy = serde_json::from_value(serde_json::json!({
            "at": 10, "held": {"kind": "board", "at": 10, "columns": [], "tickets": []}
        }))
        .unwrap();
        assert!(matches!(offline_answer(offline, Some(&bare), 11), Reply::Unavailable { .. }));
        // A copy written now always says.
        let said =
            serde_json::to_value(OfflineCopy { at: 1, held: Reply::Revoked, words: Some(false) })
                .unwrap();
        assert_eq!(said["words"], false);
    }

    /// An operation's answer holds the listed fields and no other, and
    /// only those that say something.
    #[test]
    fn an_operation_serializes_only_its_listed_fields() {
        let id = uuid::Uuid::from_u128(7);
        let bare = Operation {
            operation: id,
            status: OpStatus::Unknown,
            asked: None,
            ticket: None,
            column: None,
            existing: false,
            reason: None,
            message: String::new(),
            answer: None,
            message_kind: None,
        };
        let wire = serde_json::to_value(Reply::Operation(bare.clone())).unwrap();
        let mut keys: Vec<&str> = wire.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["kind", "operation", "status"]);
        assert_eq!(wire["kind"], "operation");
        assert_eq!(wire["status"], "unknown");
        let full = Operation {
            status: OpStatus::Refused,
            asked: Some(Asked::Start),
            ticket: Some("T-1".into()),
            column: Some("TODO".into()),
            existing: true,
            reason: Some(Refusal::Limit),
            message: "three".into(),
            ..bare
        };
        let wire = serde_json::to_value(Reply::Operation(full.clone())).unwrap();
        let mut keys: Vec<&str> = wire.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "asked",
                "column",
                "existing",
                "kind",
                "message",
                "operation",
                "reason",
                "status",
                "ticket"
            ]
        );
        assert_eq!((&wire["asked"], &wire["reason"]), (&"start".into(), &"limit".into()));
        assert_eq!(serde_json::from_value::<Reply>(wire).unwrap(), Reply::Operation(full));
        for (status, word) in [
            (OpStatus::Queued, "queued"),
            (OpStatus::Applied, "applied"),
            (OpStatus::Expired, "expired"),
            (OpStatus::Unknown, "unknown"),
            (OpStatus::Refused, "refused"),
            (OpStatus::Delivered, "delivered"),
            (OpStatus::Answered, "answered"),
        ] {
            assert_eq!(serde_json::to_value(status).unwrap(), word);
        }
    }

    /// A `file` and a `start` each name their operation, and neither reads
    /// with a field the wire does not list: no prompt, tier or upload.
    #[test]
    fn a_file_and_a_start_carry_an_operation_and_nothing_unlisted() {
        let op = "00000000-0000-0000-0000-000000000001";
        let file = serde_json::json!({"ask": "file", "operation": op, "title": "A ticket"});
        assert!(serde_json::from_value::<Request>(file.clone()).is_ok());
        let start = serde_json::json!({"ask": "start", "operation": op, "ticket": "T-1"});
        assert!(serde_json::from_value::<Request>(start.clone()).is_ok());
        for (base, field) in [
            (&file, "uploads"),
            (&file, "tier"),
            (&file, "workspace"),
            (&start, "prompt"),
            (&start, "tier"),
            (&start, "uploads"),
            (&start, "host"),
        ] {
            let mut with = base.clone();
            with[field] = serde_json::json!([]);
            assert!(serde_json::from_value::<Request>(with).is_err(), "{field}");
        }
        for mut without in [file, start] {
            without.as_object_mut().unwrap().remove("operation");
            assert!(serde_json::from_value::<Request>(without).is_err());
        }
    }

    /// The three hand requests (T-2066) name no ticket, session or agent:
    /// the Mac picks the crown. An answer carries its operation, the hand
    /// and the revision it was read at, and nothing unlisted: no upload, no
    /// resend, no lower, no question back.
    #[test]
    fn a_hand_answer_names_the_hand_and_its_revision_and_nothing_unlisted() {
        let op = "00000000-0000-0000-0000-000000000001";
        let list = serde_json::json!({"ask": "crown_hands"});
        assert_eq!(
            serde_json::from_value::<Request>(list.clone()).unwrap(),
            Request::CrownHands {}
        );
        let one = serde_json::json!({"ask": "crown_hand", "hand": "h1", "revision": 2});
        assert!(serde_json::from_value::<Request>(one.clone()).is_ok());
        let answer = serde_json::json!({
            "ask": "answer_hand", "operation": op, "hand": "h1", "revision": 2,
            "reply": "answer", "text": "Ship it", "note": "after the gate"
        });
        let read: Request = serde_json::from_value(answer.clone()).unwrap();
        assert_eq!(read.word(), "answer_hand");
        let done = serde_json::json!({
            "ask": "answer_hand", "operation": op, "hand": "h1", "revision": 2, "reply": "done"
        });
        let Request::AnswerHand { text, note, reply, .. } =
            serde_json::from_value::<Request>(done).unwrap()
        else {
            panic!()
        };
        assert_eq!((text.as_str(), note, reply), ("", None, HandReply::Done));
        for (base, field) in [
            (&list, "ticket"),
            (&one, "ticket"),
            (&answer, "ticket"),
            (&answer, "session"),
            (&answer, "uploads"),
            (&answer, "previous"),
            (&answer, "kind"),
        ] {
            let mut with = base.clone();
            with[field] = serde_json::json!("x");
            assert!(serde_json::from_value::<Request>(with).is_err(), "{field}");
        }
        for reply in ["clarify", "lower", "resend", "cancel", "approve", "reject"] {
            let mut other = answer.clone();
            other["reply"] = reply.into();
            assert!(serde_json::from_value::<Request>(other).is_err(), "{reply}");
        }
        for field in ["operation", "hand", "revision", "reply"] {
            let mut without = answer.clone();
            without.as_object_mut().unwrap().remove(field);
            assert!(serde_json::from_value::<Request>(without).is_err(), "{field}");
        }
        // And no phone reads any of them.
        for ask in [list, one, answer] {
            assert!(serde_json::from_value::<phone::Request>(ask).is_err());
        }
    }

    /// A hand's JSON holds the listed fields and no other, and only those
    /// that say something.
    #[test]
    fn a_crown_hand_serializes_only_its_listed_fields() {
        let bare = CrownHand {
            id: "h1".into(),
            revision: 1,
            kind: "plain".into(),
            reason: "Look".into(),
            raised_ms: 5,
            status: "open".into(),
            ..Default::default()
        };
        let wire = serde_json::to_value(&bare).unwrap();
        let mut keys: Vec<&str> = wire.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["id", "kind", "raised_ms", "reason", "revision", "status"]);
        let full = CrownHand {
            kind: "decision".into(),
            why: "because".into(),
            options: vec!["A".into(), "B".into()],
            recommend: Some("A".into()),
            url: Some("https://example.com".into()),
            detail_bytes: 9,
            has_command: true,
            replies: vec![HandReply::Answer],
            why_not: "x".into(),
            pictures_removed: true,
            ..bare
        };
        let wire = serde_json::to_value(Reply::CrownHands { at: 1, hands: vec![full], omitted: 2 })
            .unwrap();
        assert_eq!((&wire["kind"], &wire["omitted"]), (&"crown_hands".into(), &2.into()));
        let hand = wire["hands"][0].as_object().unwrap();
        let mut keys: Vec<&str> = hand.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "detail_bytes",
                "has_command",
                "id",
                "kind",
                "options",
                "pictures_removed",
                "raised_ms",
                "reason",
                "recommend",
                "replies",
                "revision",
                "status",
                "url",
                "why",
                "why_not"
            ]
        );
        assert_eq!(hand["replies"], serde_json::json!(["answer"]));
        let one = Reply::CrownHand {
            hand: "h1".into(),
            revision: 1,
            detail: String::new(),
            command: String::new(),
            pictures_removed: false,
        };
        let wire = serde_json::to_value(one).unwrap();
        let mut keys: Vec<&str> = wire.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["hand", "kind", "revision"]);
    }

    #[test]
    fn a_display_name_is_never_a_word_the_board_uses_for_someone_else() {
        assert_eq!(display_name("Claude"), "Claude");
        assert_eq!(display_name("  ChatGPT\u{1b}[31m "), "ChatGPT[31m");
        for taken in ["you", "You", "phone", "mesimon", "agent", "", "   "] {
            assert_eq!(display_name(taken), UNNAMED, "{taken:?}");
        }
        assert_eq!(display_name(&"x".repeat(200)).len(), 40);
    }

    /// A grant row from a build before a field existed still reads.
    #[test]
    fn a_row_and_switches_read_with_fields_missing() {
        assert_eq!(serde_json::from_str::<Switches>("{}").unwrap(), Switches::default());
        let row: Row = serde_json::from_str(r#"{"grant":"g","name":"Claude"}"#).unwrap();
        assert_eq!(row.stage, Stage::Waiting);
        assert_eq!(row.switches, Switches::default());
    }

    #[test]
    fn ages_read_in_minutes_hours_and_days() {
        assert_eq!(age(0), "just now");
        assert_eq!(age(59_000), "just now");
        assert_eq!(age(60_000), "1 min ago");
        assert_eq!(age(2 * 3_600_000), "2 h ago");
        assert_eq!(age(3 * 86_400_000), "3 d ago");
    }

    /// T-2172: a question is what an `ask_crown` without a kind is, and is
    /// left off the wire, so a Mac from before kinds, which refuses a field
    /// it does not know, still takes it. A Mac says it reads kinds in its
    /// hello; one that does not say so is sent no notice.
    #[test]
    fn a_question_is_left_off_the_wire_and_a_mac_says_it_takes_notices() {
        let id = uuid::Uuid::from_u128(9);
        let ask = |kind| Request::AskCrown { operation: id, text: "x".into(), kind };
        let question = serde_json::to_value(ask(MessageKind::Question)).unwrap();
        assert_eq!(
            question,
            serde_json::json!({"ask": "ask_crown", "operation": id, "text": "x"}),
            "byte for byte what it was before kinds"
        );
        let notice = serde_json::to_value(ask(MessageKind::Notice)).unwrap();
        assert_eq!(notice["kind"], "notice");
        let read: Request = serde_json::from_value(question).unwrap();
        assert_eq!(read, ask(MessageKind::Question));
        let read: Request = serde_json::from_value(notice).unwrap();
        assert_eq!(read, ask(MessageKind::Notice));
        assert!(serde_json::from_value::<Request>(
            serde_json::json!({"ask": "ask_crown", "operation": id, "text": "x", "kind": "order"})
        )
        .is_err());
        assert_eq!(MessageKind::parse("notice"), Some(MessageKind::Notice));
        assert_eq!(MessageKind::parse("Notice"), None);

        // An older Mac's hello has no `notices`, and reads as it does not.
        let old = serde_json::json!({
            "kind": "ready", "incarnation": "i", "stage": "active", "switches": {}
        });
        match serde_json::from_value::<Reply>(old.clone()) {
            Ok(Reply::Ready { notices, .. }) => assert!(!notices),
            other => panic!("{other:?}"),
        }
        let Ok(Reply::Ready { incarnation, stage, switches, board_name, .. }) =
            serde_json::from_value::<Reply>(old)
        else {
            unreachable!()
        };
        let says = |notices| {
            serde_json::to_value(Reply::Ready {
                incarnation: incarnation.clone(),
                stage,
                switches,
                board_name: board_name.clone(),
                notices,
            })
            .unwrap()
        };
        assert!(says(false).get("notices").is_none());
        assert_eq!(says(true)["notices"], true);

        // A status says which it was taken as, under a name of its own.
        let op: Operation = serde_json::from_value(serde_json::json!({
            "operation": id, "status": "delivered", "message_kind": "notice"
        }))
        .unwrap();
        assert_eq!(op.message_kind, Some(MessageKind::Notice));
        let wire = serde_json::to_value(Reply::Operation(op)).unwrap();
        assert_eq!(
            (wire["kind"].as_str(), wire["message_kind"].as_str()),
            (Some("operation"), Some("notice"))
        );
    }
}
