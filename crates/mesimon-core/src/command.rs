//! The typed command envelope (D22/D32c): every mutation, from any client,
//! travels as one of these, carries its principal, and passes `authorize()`.
//! Wire: newline-delimited JSON over the daemon's unix socket.

use crate::authorize::Action;
use serde::{Deserialize, Serialize};

use crate::board::{
    AgentProvider, Board, ColumnSettings, SessionKind, SortBy, TagRef, WorkspaceStrategy,
};
use crate::tier::{MachineTiers, Tier, TierScope};
use crate::Principal;

// Codex session variants and provider settings must not be sent to a v1
// client, which cannot deserialize their enum values. Storage has separate
// forward-version barriers so a downgraded writer cannot erase provider data.
pub const PROTOCOL_VERSION: u32 = 2;

pub const ASKER_UNAVAILABLE: &str = "The original agent is unavailable.";

/// A build fingerprint for the executable a process runs from: the mtime (ms
/// since epoch) and length of that file, read when the process started. Not a
/// content hash — hashing a 30 MB debug binary on every connect is not free,
/// and (mtime, len) is precisely the signal `tui/src/update.rs` already trusts
/// for the `update ready` offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExeStamp {
    pub mtime_ms: u64,
    pub len: u64,
}

/// One non-fatal thing the user should know about persisted state (13 §13.10.3's
/// quarantine banner, 16 §6.2's schema banner). Standing, not transient: it
/// describes a condition still true on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    /// Machine tag — a WORD, not an enum, exactly as `WorktreeItem.status` is.
    /// An unknown enum variant from a newer daemon would fail the whole
    /// `Response::Board` deserialize, and the client DROPS a line it cannot
    /// parse (tui/src/client.rs) — one new notice kind would blank the board
    /// on an older client. One of:
    /// `quarantined` | `future_version` | `worktrees_barred` | `build_skew` |
    /// `shell_env` | `merge_train_suspended` | `merge_train_blocked` |
    /// `automation_suspended` | `server_cut_off` | `forge_unreachable` | `crown_upgrade`.
    pub kind: String,
    /// The headline, in mesimon's voice, ready to render. Never raw serde text.
    pub text: String,
    /// The file this is about (absolute), when there is one.
    #[serde(default)]
    pub path: Option<String>,
    /// The parser's own words — file:line:column. For the log and the detail
    /// line, never the headline (13 §13.10.3).
    #[serde(default)]
    pub detail: Option<String>,
    /// Which one of its kind this is (T-2177): `forge:host:gitlab.com`,
    /// `box_held:T-12`. Stable while the condition stands, so a re-check
    /// names it and a client keeps its row. Empty is the kind's only one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// Why, as a word `warning::row` reads (T-2177): a kind's reasons each
    /// have their own words and their own action. Empty is the kind's own.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    /// The host, repository or file it is about, as a person names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// The tickets it names, by key: the dialog opens the first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tickets: Vec<String>,
    /// A shell line that fixes it, for the dialog to show and copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Unix ms since which it has stood; zero where nobody timed it.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub since_ms: u64,
}

/// How one asked re-check of a standing warning stands (T-2177), on the
/// snapshot until a while after it settles. `attempt` is the asker's own
/// number, so a client reads only the answer to the press it made, and a
/// warning that merely vanished between two reads is never taken for one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recheck {
    pub id: String,
    pub attempt: u64,
    /// A WORD, as `Notice.kind` is: `checking` | `cleared` | `failing` |
    /// `unread`.
    pub state: String,
    /// For `unread`, why its target was not read, a clause; empty where
    /// the daemon has no more to say than that.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
}

pub const RECHECK_CHECKING: &str = "checking";
pub const RECHECK_CLEARED: &str = "cleared";
pub const RECHECK_FAILING: &str = "failing";
/// The pass begun for the press did not read the warning's target (its
/// host is lost, or it came under a rate limit while the press waited):
/// nothing was learned, and neither `cleared` nor `failing` is said.
pub const RECHECK_UNREAD: &str = "unread";

impl Notice {
    pub fn new(kind: &str, text: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            text: text.into(),
            path: None,
            detail: None,
            id: String::new(),
            reason: String::new(),
            target: None,
            tickets: Vec::new(),
            command: None,
            since_ms: 0,
        }
    }

    /// The id a re-check and a client's row go by: its own, else its kind.
    pub fn key(&self) -> &str {
        if self.id.is_empty() {
            &self.kind
        } else {
            &self.id
        }
    }

    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.id = id.into();
        self
    }

    pub fn with_reason(mut self, reason: &str) -> Self {
        self.reason = reason.into();
        self
    }

    pub fn with_target(mut self, target: impl Into<String>) -> Self {
        self.target = Some(target.into());
        self
    }

    pub fn with_tickets(mut self, keys: Vec<String>) -> Self {
        self.tickets = keys;
        self
    }

    pub fn with_command(mut self, command: Option<String>) -> Self {
        self.command = command;
        self
    }

    pub fn since(mut self, ms: u64) -> Self {
        self.since_ms = ms;
        self
    }

    pub fn with_path(mut self, p: impl std::fmt::Display) -> Self {
        self.path = Some(p.to_string());
        self
    }

    pub fn with_detail(mut self, d: impl Into<String>) -> Self {
        self.detail = Some(d.into());
        self
    }
}

pub const CROWN_UPGRADE: &str = "crown_upgrade";
pub const CROWN_UPGRADE_TEXT: &str = "Supervised crown mode is gone. The crown may already be acting. It now sends words, takes linked boards' words, answers workers' questions, accepts plans and merges eligible branches. Ctrl+O on its ticket takes the crown off.";
pub const CROWN_UPGRADE_UNCROWNED: &str =
    "Supervised crown mode is gone. A crowned ticket's agent acts on its own.";

/// The notice kind that says macOS has cut the private tmux server off from
/// the checkout's folder (T-690): a process under the server may not read
/// it, so every agent dies at launch. The daemon raises it when a spawn
/// dies at launch and the probe fails; the TUI's `Ctx::server_cut_off` is
/// its presence, and the Esc menu then offers [`Command::RestartServer`].
pub const SERVER_CUT_OFF: &str = "server_cut_off";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Envelope {
    pub principal: Principal,
    pub command: Command,
}

/// MCP response contract, independent of the binary's release version.
/// Zero (including an absent field) is the unversioned beta.13 contract.
/// One adds compact ticket receipts, optional vocabulary and crown-rule blocks.
/// Two adds `Response::AgentBoardAskUnknown` for ambiguous peer-board sends.
/// Three understands a shortened crown peer index and its `notes_omitted` count.
/// Four also understands a worker's shortened self and peer indexes.
/// Five understands AgentNoteWritten on own-ticket writes, with no seen stamp.
/// Six understands the compact crown self-read and its resolved ask count.
/// Seven reads a JPEG picture; an older reader is given its path, as a file's.
///
/// The number says what a session's binary can READ. An installed binary is
/// replaced under a running daemon, so both skews are ordinary (T-1889):
/// - A newer reader reads every answer an older daemon gives. An answer gains
///   only fields that default when absent, and loses or retypes none. A raise
///   of the number adds `testdata/mcp_replies/<n>.jsonl` in `mesimon`.
/// - A request keeps every field it ever had. A field whose loss would change
///   what the request does goes in a command of its own, which an older
///   daemon refuses by name. `command/frozen_fields.rs` holds the daemons
///   beta.24 to beta.32 to this; a later one refuses an unknown field.
///
/// The floor is v0.1.0-beta.24: an older daemon tells a newer reader to sleep
/// and wake, which does not help, and only `U` does.
pub const MCP_PROTOCOL: u32 = 7;

/// Per-request capabilities: MCP opens a new socket for every call, and a
/// daemon can be replaced between calls. Older daemons ignore this field.
/// This advertises a reader, never an authorization grant.
#[derive(Debug, Serialize, Deserialize)]
pub struct WireRequest<T = Envelope> {
    #[serde(flatten)]
    pub envelope: T,
    #[serde(default)]
    pub mcp_protocol: u32,
    /// A local reader that understands FocusUnavailable. Per request.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub focus_v1: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub setup_v1: bool,
}

/// One note named across the wire: the ticket it is on and its id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteRef {
    pub ticket: ulid::Ulid,
    pub note: ulid::Ulid,
}

/// One note's body as `ReadNotes` answers it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteBody {
    pub note: ulid::Ulid,
    pub rev: u64,
    pub text: String,
}

/// Which user-authored `CROWN.md` file a row or command names (T-1515):
/// machine-wide (`~/.local/state/mesimon/CROWN.md`) or this board's
/// (`<repo>/.mesimon/CROWN.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CrownScope {
    Global,
    Board,
}

impl CrownScope {
    pub const ALL: [Self; 2] = [Self::Global, Self::Board];

    pub const fn word(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Board => "board",
        }
    }

    pub const fn rail_label(self) -> &'static str {
        match self {
            Self::Global => "global CROWN.md",
            Self::Board => "board CROWN.md",
        }
    }

    pub const fn heading(self) -> &'static str {
        match self {
            Self::Global => "GLOBAL CROWN.MD",
            Self::Board => "BOARD CROWN.MD",
        }
    }

    pub const fn display_path(self) -> &'static str {
        match self {
            Self::Global => "~/.local/state/mesimon/CROWN.md",
            Self::Board => ".mesimon/CROWN.md",
        }
    }

    pub const fn control_id(self) -> &'static str {
        match self {
            Self::Global => "crown:global",
            Self::Board => "crown:board",
        }
    }

    pub fn from_control_id(id: &str) -> Option<Self> {
        match id {
            "crown:global" => Some(Self::Global),
            "crown:board" => Some(Self::Board),
            _ => None,
        }
    }
}

/// One present, non-empty `CROWN.md` file as the snapshot reports it (T-1515):
/// bodies stay off the snapshot (`Command::ReadCrownDoc`), while `rev` keys
/// the TUI's body and markdown caches and `modified_ms` feeds the rail's age.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrownDocMeta {
    #[serde(default)]
    pub inline_truncated: bool,
    /// The bounded read is suitable only for preview.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_clipped: bool,
    pub scope: CrownScope,
    #[serde(default)]
    pub rev: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified_ms: Option<u64>,
}

/// What `Command::AgentHelper` asks of the helper it names (T-2036).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HelperAct {
    /// Started on its prompt with `text` after it; one on the ticket already
    /// is woken, or takes `text` as its next words.
    Start {
        #[serde(default)]
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expect_secs: Option<u64>,
    },
    /// Words for one already on the ticket, as `AgentAskTicket`'s.
    Ask {
        text: String,
        #[serde(default)]
        plan: bool,
        #[serde(default)]
        deliver: Deliver,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expect_secs: Option<u64>,
    },
    Sleep,
    Sample,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Command {
    /// First message on every connection. Reserved fields are the D32c/D33a
    /// seams: identity & caps travel even when both are trivial.
    Hello {
        version: u32,
        client: String,
    },
    ResolveSetup {
        ticket: ulid::Ulid,
        attempt: ulid::Ulid,
        choice: SetupChoice,
        start: Box<Command>,
    },
    Mesophon {
        action: crate::mesophon::LocalAction,
    },
    Snapshot,
    Subscribe,
    CreateTicket {
        column: String,
        title: String,
        /// The composer's workspace choice, riding the mint (T-117) so a
        /// Shift+Enter's spawn, sent right after it, never races a later
        /// `SetWorkspace` into the lock. Absent means the column's own default.
        #[serde(default)]
        workspace: Option<WorkspaceStrategy>,
        /// The composer's tier pick (T-443, `^r` in the field), a tier id
        /// riding the mint for the `workspace` reason: a Shift+Enter starts
        /// the agent before a later `SetTicketTier` could land.
        /// Absent means the default.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tier: Option<String>,
    },
    /// A trusted local adapter materializes owner-delegated external content.
    /// Same-UID local trust only: origin is correlation, never remote authority.
    /// No agent MCP tool may call this; it never starts a session or workspace.
    ImportTicket {
        column: String,
        content: crate::content::TicketContent,
        origin: crate::content::ImportOrigin,
    },
    /// Board sharing (T-215). Every one of these is a person's gesture on
    /// the board and is answered `Ok` at once; the work happens on the
    /// daemon's relay thread and its outcome is read from `Snapshot.team`.
    /// `relay` is `host[:port] [pin]`; `display_name` is what teammates see;
    /// `code` is an access code, which a relay gating registration needs
    /// (T-515) and any relay stamps a grant from.
    TeamSignIn {
        relay: String,
        display_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
    },
    TeamSignOut,
    /// An access code on the signed-in device (T-515): a renewal, or a
    /// friend's code on a Mac that registered before the relay's gate.
    RedeemCode {
        code: String,
    },
    /// Publish this board: mint a key, create the board on the relay, send
    /// every ticket — and every note, unless `notes` is off, in which case
    /// members see titles, columns and order and the notes stay on this
    /// machine. The daemon becomes the board's owner.
    ShareBoard {
        #[serde(default = "default_true")]
        notes: bool,
    },
    /// Stop sharing: the board vanishes for every member.
    UnshareBoard,
    /// Mint a one-time invite code for `role` (`contributor` or `viewer`);
    /// the code lands in `Snapshot.team.invite`.
    MintInvite {
        role: String,
    },
    /// Remove a member (by device id, hex) and rotate the board key.
    RevokeMember {
        device: String,
    },
    /// Redeem an invite code. The daemon creates a board root for the joined
    /// board and lists it in `Snapshot.team.boards` with its path.
    JoinBoard {
        code: String,
    },
    LeaveBoard,
    /// Ask the relay for the list of boards this device belongs to.
    TeamRefresh,
    /// "Link my computer" (T-1612), on a computer already in this board's
    /// seat: mint a `LINK-` code another of the person's computers types.
    /// The code lands in the snapshot; no byte of it reaches the relay.
    /// Every seat command is `Action::Seat`: the person's, at this keyboard.
    TeamMintLink,
    /// On the new computer: claim a `LINK-` code. `allow_empty_repo` opens
    /// the board over a checkout with no commit yet, which no repository
    /// fingerprint can match.
    TeamClaimLink {
        code: String,
        #[serde(default)]
        allow_empty_repo: bool,
    },
    /// Admit a claimer (by device id, hex) once the person compared both
    /// screens' six characters.
    TeamConfirmLink {
        device: String,
    },
    /// Let one of the person's computers go from the seat (device id, hex).
    TeamReleaseSeatDevice {
        device: String,
    },
    /// `SpawnSession` with the seat's takeover: start the ticket's agent on
    /// this computer although another computer of the seat runs it. A
    /// command of its own, never a field any other start can set, so a
    /// start from an agent, a phone or a rule never takes a seat over.
    SpawnSessionTakeover {
        ticket: ulid::Ulid,
        kind: SessionKind,
        #[serde(default)]
        submit_prompt: bool,
        #[serde(default)]
        plan: bool,
    },
    /// Copy a ticket's content into a fresh, sessionless card immediately below it.
    DuplicateTicket {
        id: ulid::Ulid,
    },
    /// A separate command so an older daemon cannot ignore the choices and
    /// silently copy all content with a fresh workspace.
    DuplicateTicketWithOptions {
        id: ulid::Ulid,
        title: String,
        notes: bool,
        worktree: bool,
    },
    RenameTicket {
        id: ulid::Ulid,
        title: String,
    },
    /// Starts the grace band; the ticket vanishes from snapshots immediately
    /// and is destroyed when the band expires (D21). `discard_worktree` is the
    /// delete-gate's red "remove": the user confirmed losing unmerged work, so
    /// teardown may delete the branch with `-D` (M4).
    DeleteTicket {
        id: ulid::Ulid,
        #[serde(default)]
        discard_worktree: bool,
    },
    /// M4 layering: set the per-ticket workspace strategy. Refused once the
    /// ticket has any session or a worktree binding (the choice is locked).
    SetWorkspace {
        id: ulid::Ulid,
        workspace: Option<WorkspaceStrategy>,
    },
    /// Set (or with `name: None`, clear) the ticket's tag on one axis.
    /// One tag per group, so this REPLACES rather than appends — the digit
    /// that names the group is the same digit that cycles it.
    ///
    /// `group` is a `u8` and `name` a `String` on purpose: neither may be an
    /// enum, or an unknown value from a newer daemon would fail the whole
    /// `Response::Board` deserialize and the client would drop the line.
    /// The daemon sanitizes and length-caps the name (`board::sanitize_tag`).
    SetTag {
        id: ulid::Ulid,
        group: u8,
        name: Option<String>,
    },
    /// Retire a tag: remove it from the registry and from every ticket
    /// wearing it. The counterpart to create-on-the-fly — a vocabulary that
    /// only ever grows collects every typo forever.
    ForgetTag {
        group: u8,
        name: String,
    },
    /// Put a new name in the registry without putting it on any ticket.
    /// Creating and wearing are separate gestures in the picker.
    RegisterTag {
        group: u8,
        name: String,
    },
    /// Rename a tag, carrying every ticket wearing it along.
    RenameTag {
        group: u8,
        from: String,
        to: String,
    },
    /// Reposition a tag in the registry — along its own axis, or onto
    /// another one, carrying every wearer with it (`board::move_tag`).
    ///
    /// `to_index` is a slot in the DESTINATION row and is clamped there, so a
    /// client that has just watched a row change under it lands the tag at
    /// the end rather than being refused.
    MoveTag {
        group: u8,
        name: String,
        to_group: u8,
        to_index: usize,
    },
    /// Pick a tag's tint (Tab in the picker). `color` indexes the tag ramp,
    /// `board::NO_TINT` (one past it) for no colour, and is taken modulo
    /// `board::TAG_COLOR_STEPS`, so an out-of-range value from a newer
    /// client wraps rather than being refused.
    SetTagColor {
        group: u8,
        name: String,
        color: u8,
    },
    /// Merge the ticket's branch into the default branch — fast-forward ONLY.
    /// A branch the default moved past answers `NeedsRebase`: the agent
    /// rebases + tests in its worktree first (`MergeToAgent`), so mesimon
    /// never mints merge commits and tests ran on the merged state.
    MergeTicket {
        id: ulid::Ulid,
    },
    /// Promote the configured integration branch to the repository's default
    /// branch, fast-forward only. Local person action; never agent-facing.
    PromoteMain,
    /// Paste one of the merge-flow requests into the ticket's live claude
    /// session (explicit user gesture — the m key's staged progression).
    MergeToAgent {
        id: ulid::Ulid,
        request: MergeRequest,
    },
    /// Put a prompt the USER typed in front of the ticket's live claude and
    /// submit it, without the user going to the pane (the board's
    /// Shift+Enter). `MergeToAgent` is the same delivery with mesimon's own
    /// words; this one carries only the user's, which is why it may be
    /// reached from an ordinary key while that one is a staged confirmation.
    ///
    /// README promise 3 survives literally: `sanitize_prompt` only ever
    /// REMOVES characters, and nothing — no prefix, no marker, no trailing
    /// note — is appended on the way to the pane. The text Claude reads is a
    /// subsequence of the text the user typed; past `PROMPT_MAX_BYTES` it is
    /// refused in words, never cut (T-896).
    PromptSession {
        /// A person's reply opened on a specific asking session. Absent on ordinary ticket asks.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        recipient: Option<crate::person_hand::Recipient>,
        ticket: ulid::Ulid,
        text: String,
        /// Wait for idle and a quiet checkout, including approvals and questions.
        /// One in-memory entry per ticket, drained in board order.
        /// Absent from an older client = send now.
        #[serde(default)]
        queued: bool,
        /// Sent now by Claude Code's own send-now (T-601,
        /// `Deliver::Immediately`): a working agent reads the words before
        /// its running tool call ends. Meaningful only with `queued` false,
        /// on a Claude pane. Absent from an older client = `now`.
        #[serde(default)]
        immediately: bool,
        /// Accept the agent's plan on the way (T-420): the daemon presses
        /// Enter on the harness's own plan dialog, at the row the harness
        /// highlights by default — it chooses no option label — and the
        /// words (if any) go in the moment the harness confirms the press,
        /// at the head of the approved turn. Meaningful only
        /// on a live pane: the flag is parked with the ask and spent on the
        /// dialog when it shows, so an ask queued while the agent is still
        /// planning accepts the plan it ends on. Blank words are legal
        /// with it: "accept the plan, ask nothing". Absent from an older
        /// client = no accept.
        #[serde(default)]
        accept_plan: bool,
        /// Put the agent in PLAN MODE for the turn these words start
        /// (T-434): an empty seat starts claude with `--permission-mode
        /// plan`, a parked one wakes with it, and a live IDLE pane is parked
        /// and woken with it — Claude Code has no absolute keystroke for
        /// the mode, only a relative Shift+Tab ring mesimon cannot read, so
        /// the launch flag is the one road that is a fact the board can
        /// hold (`SessionRecord.argv`). A pane mid-turn is refused sent now
        /// and waits its idle queued. Codex has no launch flag: its start,
        /// wake or idle pane types `/plan` into the composer and sends the
        /// words once the thread is seen planning (T-847). Ignored beside
        /// `accept_plan`, which is about a plan that already exists. Absent
        /// from an older client = no plan.
        #[serde(default)]
        plan: bool,
        /// The ask field's tier pick (T-443, `^r`): applied to the ticket
        /// first (`SetTicketTier`'s rules), then the words go the way a
        /// tier switch goes — an idle pane is parked and woken on the new
        /// tier with the words held, and a pane mid-turn waits for its idle
        /// queued, whatever `queued` said, because the switch has to. Absent
        /// from an older client = no change.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tier: Option<String>,
        /// Send again what a launch could not deliver (T-570): the seat's
        /// `SessionRecord.unsent` — the ticket's brief read anew, and any
        /// words that rode with it — through the owed road, `text` unused.
        /// The composer is cleared first when it holds stray text. A seat
        /// with nothing unsent refuses. Absent from an older client = no
        /// resend.
        #[serde(default)]
        resend: bool,
        /// Pictures the sender uploaded for these words (T-853), each
        /// linked from `text` as a note links one (`[Image #N]` with a
        /// `mesimon-attachment:` target), which the daemon keeps with the
        /// ticket before the words go, where the agent's `read_attachment`
        /// finds them. An upload `text` does not name is refused; a refused
        /// send keeps none. Absent from an older client = no pictures.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        uploads: Vec<ulid::Ulid>,
    },
    /// `PromptSession` for one agent of the ticket and no other (T-2034): the
    /// ticket page's field, bound to the session picked in the rail. A command
    /// of its own, so an older daemon refuses it rather than hand a helper's
    /// words to the primary agent. Refused, with nothing sent, once `session`
    /// no longer holds its seat on `ticket`.
    PromptSessionBound {
        ticket: ulid::Ulid,
        session: uuid::Uuid,
        text: String,
        #[serde(default)]
        queued: bool,
        #[serde(default)]
        immediately: bool,
        #[serde(default)]
        accept_plan: bool,
        #[serde(default)]
        plan: bool,
        /// The tier these words are for, by `SetSessionTier`'s rules.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tier: Option<String>,
        /// The field was opened on a session that had already ended, whose
        /// key says `resume + ask`. Without it, words for one that ended
        /// since are refused rather than start its conversation again.
        #[serde(default)]
        resume: bool,
        #[serde(default)]
        resend: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        uploads: Vec<ulid::Ulid>,
    },
    /// Atomically remove a waiting prompt and return its words for editing.
    TakeQueuedAsk {
        ticket: ulid::Ulid,
    },
    /// Confirm the crown's displayed words at the delivery level selected on the ticket page.
    ConfirmQueuedAsk {
        ticket: ulid::Ulid,
        text: String,
        accept_plan: bool,
        plan: bool,
        deliver: Deliver,
    },
    /// Deliver the waiting words now, bypassing idle and checkout waits.
    SendQueuedAsk {
        ticket: ulid::Ulid,
        /// The entry the client drew (`Pending::entry`, T-1872): the daemon
        /// sends that entry or nothing, never the one now in its place.
        /// Absent from an older client: the ticket's actionable head.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        entry: Option<u64>,
    },
    /// Discard a waiting prompt without delivering it.
    DropQueuedAsk {
        ticket: ulid::Ulid,
        /// As `SendQueuedAsk`'s.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        entry: Option<u64>,
    },
    /// The board's Shift+Enter on a COLUMN HEADER (T-378): the user's words,
    /// once, in front of every SEAT in that column — a pane is pasted into,
    /// a parked agent is woken with the words held for its first tick, and
    /// a ticket with no agent starts one on them (T-405, the same three
    /// roads `PromptSession` takes, with one receipt). Blank words reach
    /// the empty seats alone, where the Enter lands on the ticket title the
    /// spawn types; every seated agent is skipped, because an empty paste
    /// would press Enter on a turn nobody wrote.
    ///
    /// Promise 3 holds as it does there: `sanitize_prompt` runs once, only
    /// ever removes or refuses, and nothing is appended per ticket.
    PromptColumn {
        /// The agy reviews displayed when the column field opened.
        #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        requests: std::collections::BTreeMap<uuid::Uuid, String>,
        column: String,
        text: String,
        /// Wait for each session to become idle and its checkout to be quiet.
        /// Shared-checkout prompts are serialized in board order.
        #[serde(default)]
        queued: bool,
        /// Accept every plan in the column (T-429): each seat whose agent is
        /// on its plan dialog or known to be planning parks with the flag
        /// `PromptSession.accept_plan` carries, and the presses go one per
        /// quiet checkout as it goes quiet — the first now, the rest as each
        /// implementation ends. A seat that is not plan-able takes the words
        /// as the ordinary column ask. Blank words are legal with it where
        /// they are for the single ask. Absent from an older client = no
        /// accept.
        #[serde(default)]
        accept_plan: bool,
    },
    /// Release uncommitted uploads owned by this connection.
    DiscardAttachmentUploads {
        uploads: Vec<ulid::Ulid>,
    },
    /// A base64 PNG chunk. The first chunk mints a connection-owned handle.
    UploadAttachment {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<crate::attachment::FileUpload>,
        upload: Option<ulid::Ulid>,
        offset: usize,
        data: String,
        complete: bool,
    },
    /// Read a ticket-local PNG on demand; image bytes never ride snapshots.
    ReadAttachment {
        ticket: ulid::Ulid,
        attachment: ulid::Ulid,
    },
    /// Commit completed upload handles before publishing the note references.
    SaveNoteWithAttachments {
        ticket: ulid::Ulid,
        note: Option<ulid::Ulid>,
        text: String,
        uploads: Vec<ulid::Ulid>,
        /// `WriteNote`'s `rev` (T-1892): the revision the writer read, a
        /// note past it refused. `None` skips the check.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rev: Option<u64>,
    },
    /// The composer's mint (T-243): title, workspace, tags, description and
    /// its pictures in one command, so the ticket exists with all of it or
    /// not at all, and a Shift+Enter spawns onto a card that already carries
    /// its brief. `CreateTicket` is the thin form for a title alone.
    CreateTicketWithNote {
        column: String,
        title: String,
        #[serde(default)]
        workspace: Option<crate::board::WorkspaceStrategy>,
        /// The description, the ticket's first note. Empty means no note.
        #[serde(default)]
        text: String,
        #[serde(default)]
        uploads: Vec<ulid::Ulid>,
        /// Registry references picked in the composer, worn at mint time.
        /// Two on one group are refused — the wearer rule, judged where the
        /// ticket is made rather than mirrored by the client.
        #[serde(default)]
        tags: Vec<TagRef>,
        /// The composer's tier pick (T-443), as on `CreateTicket`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tier: Option<String>,
    },
    /// One note's body, read whole. Bodies never ride the snapshot (a note
    /// can be 32 KiB and the board is cloned on every event), so the ticket
    /// page asks for the one it is showing.
    ReadNote {
        ticket: ulid::Ulid,
        note: ulid::Ulid,
    },
    /// One user-authored `CROWN.md` file's body, read whole on demand (T-1515).
    ReadCrownDoc {
        scope: CrownScope,
    },
    /// Create one user-authored `CROWN.md` file when no active rules exist yet
    /// in `scope` (T-1554). Distinct from [`Command::WriteCrownDoc`] so an older
    /// foreground daemon fails closed instead of ignoring a creation guard.
    CreateCrownDoc {
        scope: CrownScope,
        text: String,
    },
    /// Write or (when blank) unlink one user-authored `CROWN.md` file (T-1515).
    /// `ticket` is set when saving from a crowned ticket's page and `None` from
    /// Settings › Crown › Playbook (T-1554).
    WriteCrownDoc {
        scope: CrownScope,
        text: String,
        #[serde(default)]
        expected_rev: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ticket: Option<ulid::Ulid>,
    },
    TicketCostHistory {
        ticket: ulid::Ulid,
    },
    /// What each named ticket cost in each span of UTC hours (T-1894): the
    /// board's own calendar day or week, its first and last hours projected
    /// through the board's clock. Both ends bound it, so a clock set back
    /// never counts a later hour. Local only, at most `cost::WINDOW_BOUNDS`
    /// spans of at most `cost::WINDOW_REACH_HOURS` hours, none starting
    /// further back than that.
    TicketCostWindows {
        #[serde(default)]
        spans: Vec<crate::cost::HourSpan>,
        #[serde(default)]
        tickets: Vec<ulid::Ulid>,
    },
    /// The sessions, cost and worktree for one ticket. The page and picker
    /// preview request these details when showing an archived ticket.
    TicketSessions {
        ticket: ulid::Ulid,
    },
    /// Why one ticket's next forge arrival waits (T-2053), for its open
    /// page: asked when it opens and after each snapshot, answered from the
    /// daemon's memory. Never on the snapshot, whose size a phone's board
    /// pays for every card.
    ArrivalWait {
        ticket: ulid::Ulid,
    },
    /// All archived tickets, newest archive first, and their searchable PRs.
    /// A routine snapshot includes an archived ticket only while it has a pane.
    ArchivedTickets,
    /// Local-only, on-demand metadata for a PR link. Polls cannot start work.
    ReadPrPreview {
        identity: crate::forge::PrIdentity,
        #[serde(default)]
        start: bool,
    },
    /// The archived tickets wearing these keys (T-1584): what a page or a
    /// reader names that its snapshot lacks, a few hundred bytes instead of
    /// the whole archive. A key no archived ticket wears is left out; past
    /// `RESOLVE_KEYS_MAX` keys the rest go unanswered.
    ResolveTicketKeys {
        keys: Vec<String>,
    },
    /// Several notes' bodies at once (T-882): the picker's corpus, asked for
    /// when `/` is first typed into and again for the notes a snapshot shows
    /// edited since. One round-trip for a board's worth, so a keystroke
    /// never waits on the wire. A note that cannot be read is left out of
    /// the answer, never an error: the picker searches what it has.
    ReadNotes {
        notes: Vec<NoteRef>,
    },
    /// Create (`note: None`) or replace (`Some`) a note on a ticket — the
    /// whole file, never a section (docs/13 §13.3: prose is an opaque blob).
    /// Blank text on an existing note deletes it. The daemon mints the id,
    /// derives the name and stamps who and when; `sanitize_note` only ever
    /// removes.
    WriteNote {
        ticket: ulid::Ulid,
        #[serde(default)]
        note: Option<ulid::Ulid>,
        text: String,
        /// The revision the writer read (T-696): a note that moved on since
        /// is refused rather than overwritten — the summary dialog's tick
        /// rewrites a body it fetched a moment ago, and the ticket's agent
        /// may have rewritten it in between. `None` skips the check, which
        /// is every writer from before the field. The phone road's
        /// `Request::WriteNote` carries the same.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rev: Option<u64>,
    },
    /// Tell the ticket's live claude that a note changed: mesimon's own
    /// sentence, pasted and submitted like `MergeToAgent`. A human gesture
    /// (the editor's second `^s`); `mcp::agent_allows` denies it.
    NoteToAgent {
        ticket: ulid::Ulid,
        note: ulid::Ulid,
    },
    /// Undo within the grace band.
    RestoreTicket {
        id: ulid::Ulid,
    },
    /// Off the board, kept on disk (13: a field, not a directory move).
    /// Refused while any session holds a pane — archive means everything
    /// is asleep. Reversible: `UnarchiveTicket` restores to the same column.
    ArchiveTicket {
        id: ulid::Ulid,
    },
    UnarchiveTicket {
        id: ulid::Ulid,
    },
    /// Archive with a deadline (T-74): the daemon's tick wheel restores the
    /// ticket at `until` (unix seconds), at the top of its column, and with
    /// `needs_you` lights it until the cursor rests on it. Same gate as
    /// `ArchiveTicket`; refused when `until` is already past. Reversible the
    /// same way — `UnarchiveTicket` is also how a snooze is cancelled.
    SnoozeTicket {
        id: ulid::Ulid,
        until: u64,
        needs_you: bool,
    },
    /// The cursor rested on a ticket a snooze woke: clear its needs-you
    /// mark (`Ticket::woke_at`). A no-op on any other ticket.
    SeenTicket {
        id: ulid::Ulid,
    },
    /// The person is done with a raised hand (`Ticket::raised`, T-107): the
    /// mark comes off. Sent when the ticket's page is LEFT — the page is the
    /// look, and lowering on the way out rather than on the way in is what
    /// lets the reason be read. A no-op on a ticket holding no hand, so the
    /// TUI may send it whenever it likes.
    ///
    /// Deliberately not folded into `SeenTicket`: that one fires on every
    /// keypress that lands the board cursor on a card, and a hand discharged
    /// by `j`-ing past it would be a hand nobody read.
    LowerHand {
        id: ulid::Ulid,
    },
    /// The person's answers to typed asks (phase 2): one operation, its
    /// answers in order, for one asking conversation.
    SendHandAnswers {
        ticket: ulid::Ulid,
        operation: uuid::Uuid,
        answers: Vec<crate::person_hand::AnswerInput>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        uploads: Vec<ulid::Ulid>,
    },
    /// Recheck a failed local hand submission. Never pastes or changes seats.
    RetryHandDelivery {
        ticket: ulid::Ulid,
        operation: uuid::Uuid,
    },
    RetryPromptDelivery {
        ticket: ulid::Ulid,
        session: uuid::Uuid,
        text: String,
    },
    CancelUndeliveredHandAnswers {
        ticket: ulid::Ulid,
        operation: uuid::Uuid,
    },
    /// A crown's proposed setup change (T-1573), as this computer keeps it:
    /// the proposal's body, read from its file. Local only; refused where the
    /// body is on another of the person's computers.
    ReadProposal {
        ticket: ulid::Ulid,
        hand: String,
    },
    /// A hand's words as this computer keeps them (T-1884): its why, its
    /// detail and a step's command, at `revision` (the current one, or an
    /// earlier version, which keeps no detail). The board's snapshot carries
    /// no detail body; the open hand reads it here. Local only.
    ReadHandText {
        ticket: ulid::Ulid,
        hand: String,
        revision: u64,
    },
    /// The person's skips on a proposal (T-1573). Refused since T-1836: a
    /// proposal is approved or rejected whole. Kept so an older client's
    /// request is answered in words rather than dropped.
    SetProposalSkips {
        ticket: ulid::Ulid,
        hand: String,
        revision: u64,
        #[serde(default)]
        skipped: Vec<String>,
    },
    /// The person's Approve of a crown's proposal (T-1573, T-1836): `digest`
    /// is the proposal as the screen showed it (`Proposal::digest`) and
    /// `keep` every change's key, or none: a proposal is approved whole.
    /// Every change is checked against disk at this moment and written
    /// through the same checks a person's own edit passes.
    ApplyProposal {
        ticket: ulid::Ulid,
        hand: String,
        revision: u64,
        digest: String,
        /// What the screen showed (`proposal::shown_stamp`, T-1836): the
        /// daemon approves only while its own reading gives the same. A
        /// client from before T-1836 sends none and is told to reopen.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        review_stamp: Option<String>,
        #[serde(default)]
        keep: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
        operation: uuid::Uuid,
    },
    /// The person's undo of a crown's proposal they applied (T-1573 S5,
    /// D9): each change Apply wrote is put back from what it replaced,
    /// through the same checks; a target moved since is left as it is. One
    /// level, while the hand is open; the crown is told what was undone.
    UndoProposal {
        ticket: ulid::Ulid,
        hand: String,
        operation: uuid::Uuid,
    },
    /// Retire a completed setup receipt on the computer that holds its proposal.
    DismissProposal {
        ticket: ulid::Ulid,
        hand: String,
        revision: u64,
    },
    /// The person's Reject of a crown's proposal (T-1573): nothing written.
    RejectProposal {
        ticket: ulid::Ulid,
        hand: String,
        revision: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
        operation: uuid::Uuid,
    },
    ResendHandAnswers {
        ticket: ulid::Ulid,
        operation: uuid::Uuid,
        previous_operation: uuid::Uuid,
        accept_duplicate: bool,
    },
    /// The person lowers one selected hand (phase 1): the ticket and the
    /// hand's id, so neither a newer hand nor an equal clock retargets it.
    LowerHandById {
        ticket: ulid::Ulid,
        hand: String,
        /// Required for an unavailable typed ask. Plain hands still use the id alone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<u64>,
    },
    /// The person opened a ticket's page (T-497). A ticket a paired browser
    /// filed and nobody has picked up yet is picked up at the desk
    /// (`Ticket::picked`), and the browser that filed it turns its ticks
    /// teal. A no-op on any other ticket.
    ///
    /// Not `SeenTicket`: a cursor resting on a card is not the ticket read.
    OpenedTicket {
        id: ulid::Ulid,
    },
    /// Take a ticket off the merge train, or put it back (T-227, the `t`
    /// key): `on` sets `Ticket::manual_merge`, and the train then neither
    /// merges the branch nor asks its agent to rebase — `m` by hand still
    /// does both. Persisted on the ticket, so a restart cannot re-arm it.
    /// A person's gesture: an agent may not decide whether its own branch
    /// lands on its own, so the tier never gets it.
    SetManualMerge {
        id: ulid::Ulid,
        on: bool,
    },
    /// Set one of a ticket's pull requests aside, or take it back (T-2055,
    /// `x x` and `x` in `^h`): `url` is its address (`Ticket::prs_aside`).
    /// It lifts a merge gate, so it is the person's, at this machine.
    SetPrAside {
        ticket: ulid::Ulid,
        url: String,
        aside: bool,
    },
    /// Crown a ticket (T-411): its agent may then edit every other ticket
    /// through the keyed forms of its tools. One crown per board — crowning
    /// a second ticket displaces the first. A person's gesture (`^o`), and
    /// the never-tier holds both this and `Uncrown`: an agent that could
    /// crown itself would be deciding its own tier.
    CrownTicket {
        id: ulid::Ulid,
    },
    /// Take the crown off whichever ticket wears it.
    Uncrown,
    /// Make a crown (T-2079): a ticket named `board::CROWN_TITLE` where
    /// `Board::crown_spot` says, on the default tier and in the board's
    /// checkout, crowned in the same step. No agent starts. A person's
    /// gesture (`enter` on the board's *Add a crown*, or `^o` with no ticket
    /// under the cursor), and never-tier with `CrownTicket`.
    NewCrown,
    /// Link this board with the board at `path` (T-733): both crowns may
    /// then ask each other through `ask_board`. A person's gesture, from
    /// Settings → Crown → Reaches boards; the pair goes in the machine's
    /// `links.toml`, which the other board's daemon reads too, so one link
    /// reaches both ways. `path` is the other repository's root as the
    /// person picked or typed it; the daemon canonicalizes it.
    LinkBoard {
        path: String,
    },
    /// Take the link to the board at `path` off, for both boards.
    UnlinkBoard {
        path: String,
    },
    /// Re-read the user's shell environment (the Esc menu's shell-env row).
    ///
    /// Deliberately explicit rather than automatic on an rc-file change: the
    /// capture runs the user's rc files, and doing that unbidden every time an
    /// editor writes `~/.zshrc` would fork a shell on every keystroke-save.
    /// The daemon notices the change and OFFERS; the person decides.
    ///
    /// `shell` is the board's own `$SHELL` (T-1201): the daemon's is the one
    /// it was started with, so a login shell changed since then is read from
    /// the terminal the person pressed this in. Absent keeps the daemon's.
    ReloadShellEnv {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shell: Option<String>,
    },
    /// Restart the private tmux server (the Esc menu's row, T-690): every
    /// session parks the way `x` parks it, the `!` terminals close, the
    /// server is killed once the panes are reaped, and the next spawn or
    /// wake starts a fresh one — on macOS, one responsible for itself, so
    /// the folder access macOS grants it outlives the terminal that opened
    /// the board. Refused while any session is mid-turn. A person's gesture:
    /// the daemon says when it is needed (`server_cut_off`) and never does
    /// it unasked, because every pane ends.
    RestartServer,
    /// Test one standing warning's condition now (T-2177), the Warnings
    /// dialog's `r`: `id` is the notice's (`Notice::key`), `attempt` the
    /// asker's own number, echoed in the snapshot's `rechecks`. The daemon
    /// looks the warning up again, refuses one whose action is not a check
    /// (a rate limit, a ticket's own step) and asks its reader for a fresh
    /// read behind any already out. It merges nothing and moves no ticket.
    /// The person's alone, at this machine (`Action::RecheckWarning`): the
    /// read launches their own CLI under their sign-in.
    RecheckWarning {
        id: String,
        attempt: u64,
    },
    /// Fetch the checkout's upstream remote now (the Esc menu's `Fetch origin`
    /// row), whether or not the periodic opt-in is armed. A person's gesture:
    /// it reaches the network and writes remote-tracking refs, which is why
    /// the agent tier never gets it. A press while a sample is in flight
    /// queues rather than being refused.
    GitFetch,
    /// Arm or disarm the merge train (2026-09-04): while every claude on
    /// the board is idle, mesimon fast-forwards finished REVIEW branches and
    /// asks ONE idle agent whose branch fell behind to rebase + test. Held in
    /// daemon memory and tied to the CONNECTION that armed it — a closed board
    /// is a stopped train. Local only: it makes mesimon prompt an agent with
    /// no per-press gesture, which is why the Settings row is the opt-in.
    SetAutomation {
        merge_train: bool,
        /// After a train merge, paste the merged notice into that agent.
        #[serde(default)]
        merge_notice: bool,
    },
    /// Move the private tmux server's status line to the top or the bottom
    /// of every pane (T-264). A per-machine preference (`prefs.json`) the
    /// TUI pushes on every toggle and whenever a snapshot reads the daemon
    /// holding the other side — a daemon restart, an older daemon; the
    /// daemon reads no preference file. Held in memory, applied to the live
    /// server and to the conf the next one starts from. Local only: chrome
    /// over the user's own panes is nothing an agent has a say in.
    SetStatusLine {
        top: bool,
    },
    /// The theme the terminal wears now (T-1208), its flavor's word, for a
    /// paired phone set to follow it. The TUI pushes it at start, on every
    /// retheme and whenever a snapshot reads the daemon holding another; the
    /// daemon reads no preference file. Held in memory only. Local only:
    /// how the person's own screen looks is nothing an agent has a say in.
    SetWornTheme {
        flavor: String,
    },
    /// Which providers' subscription quota this board wants read (T-327) —
    /// the Usage settings' provider switches, while the line is on. Held per
    /// CONNECTION like the merge train: the daemon reads for the union of the
    /// boards attached and stops when the last one goes, so a daemon with no
    /// board open never launches a probe. The TUI pushes it at start and
    /// whenever a snapshot reads the daemon wanting something else (a
    /// restart forgets it). Local only: a probe is a launch of the user's
    /// own CLI, nothing an agent may start.
    SetUsageWants {
        #[serde(default)]
        claude: bool,
        #[serde(default)]
        codex: bool,
    },
    /// Read these providers' quota now (T-327): the Usage dialog's `r`, or
    /// its opening on a stale reading. At most every ten seconds a provider,
    /// whether or not the line wants it.
    RefreshUsage {
        #[serde(default)]
        claude: bool,
        #[serde(default)]
        codex: bool,
    },
    /// Turn the agent tool surface on or off for this board (T-217).
    ///
    /// Per repo, persisted in `columns.toml`, and read at every spawn: off
    /// means `claude_argv` omits `--mcp-config` and a wake drops it from the
    /// argv it replays. Local only — an agent that could switch its own tools
    /// off, or back on, would be deciding its own tier.
    SetMcpTools {
        on: bool,
    },
    /// The crown's spawn budget (`Board::crown_budget`, T-412): how many
    /// awake agents the crown's agent may have started at once. Zero means
    /// none. Local only — a tier that could raise its own budget is D10's
    /// money fire with the fuse removed.
    SetCrownBudget {
        budget: u8,
    },
    /// Where the board's worktree branches land (`Board::merge_into`,
    /// T-810): into main, or through pull requests. Local only: the
    /// workflow is the team's, and an agent choosing it would be choosing
    /// who merges its own branch.
    SetMergeInto {
        into: crate::board::MergeInto,
    },
    /// Where a ticket works when its composer and its column leave it
    /// alone (`Board::workspace`, T-816): Settings › Behaviour › Workspace.
    /// Never retroactive; local only, as Setup is.
    SetBoardWorkspace {
        workspace: crate::board::WorkspaceStrategy,
    },
    /// The person confirmed the notice before their first ticket in a folder
    /// no worktree can be cut from (`Board::shared_folder_seen`, T-2134).
    /// Local only: it is what the person has read.
    AckSharedFolder,
    /// Setup's answers, all at once (T-816): the template's columns (kept
    /// as they are on a board that already has a ticket), where branches
    /// land, where a ticket works, what an agent may do on its card, and the
    /// agent brief on. Clears `Board::setup_pending`, the skip included.
    /// Local only, as each of the settings it writes is.
    ApplySetup {
        template: crate::board::Template,
        /// The forge's word for one (`PR`, `MR`), naming the open column.
        noun: String,
        merge_into: crate::board::MergeInto,
        workspace: crate::board::WorkspaceStrategy,
        agent_tools: crate::board::AgentTools,
    },
    /// Setup's answers "like another board" (T-1532): `ApplySetup`'s, with
    /// the board open on this machine whose structure this one starts with,
    /// for what its switches bring. A command of its own (round 1, B7), so a
    /// daemon that does not know it refuses it rather than running the plain
    /// Setup. Local only (`Action::LayStructure`).
    ApplySetupLike {
        template: crate::board::Template,
        noun: String,
        merge_into: crate::board::MergeInto,
        workspace: crate::board::WorkspaceStrategy,
        agent_tools: crate::board::AgentTools,
        like: crate::structure::Like,
        /// The source as the daemon's connection thread read it, off the
        /// writer (round 1, B3). Never on the wire: a client cannot supply it.
        #[serde(skip)]
        read: Option<Box<crate::structure::SourceRead>>,
    },
    /// Settings › Behaviour › Import (T-1532): another board's columns,
    /// tags or settings laid on this one, by its repository's folder.
    /// Columns are refused while a ticket here would lose its column, and
    /// the whole import while the source differs from `digest`, what was
    /// shown. Local only (`Action::LayStructure`).
    ImportBoard {
        folder: String,
        parts: crate::structure::Parts,
        #[serde(default)]
        digest: String,
        /// As `ApplySetupLike`'s: the connection thread's read, never sent.
        #[serde(skip)]
        read: Option<Box<crate::structure::SourceRead>>,
    },
    /// Whether the crown may archive and restore tickets with
    /// `archive_ticket` (`Board::crown_archives`, T-590). Local only: taking
    /// a card off the board is the person's gesture, and only the person may
    /// hand it over.
    SetCrownArchives {
        on: bool,
    },
    /// Whether the crown may watch tickets it did not start with
    /// `watch_ticket` (`Board::crown_watches`, T-712). Local only: a watch
    /// spends the crown's turns on a person's tickets, and only the person
    /// hands that over. Turned off, every watch ends.
    SetCrownWatches {
        on: bool,
    },
    /// Whether the crown's `get_ticket` carries a session's context fill
    /// (`Board::crown_context`, T-969). Local only, as every crown switch.
    SetCrownContext {
        on: bool,
    },
    /// Whether the crown's `get_ticket` carries a ticket's cost
    /// (`Board::crown_cost`, T-969). Local only, as every crown switch.
    SetCrownCost {
        on: bool,
    },
    /// Whether the crown may sample an agent it started with
    /// `sample_agent` (`Board::crown_samples`, T-973). Local only, as every
    /// crown switch.
    SetCrownSamples {
        on: bool,
    },
    /// Whether the crown may propose setup changes with `propose_change`
    /// (`Board::crown_proposes`, T-1573), on unless a person turned it off.
    /// Local only, as every crown switch. A proposal writes nothing; only
    /// the person's Apply does.
    SetCrownProposes {
        on: bool,
    },
    /// Whether a pull request someone else opened is a ticket's when its
    /// agent reviewed it or a note's `Summary` names it
    /// (`Board::reviewed_prs`, T-859). Local only: whose pull requests a
    /// ticket carries is the team's workflow, as `SetMergeInto` is.
    SetReviewedPrs {
        on: bool,
    },
    /// Project default for newly accepted agent starts. Existing sessions
    /// retain their provider. Local only: agents cannot choose who runs
    /// subsequent sessions on the board.
    SetAgentProvider {
        provider: AgentProvider,
    },
    /// Pick a ticket's agent tier (T-443): a tier id, or `None` for the
    /// default. A ticket holding an agent seat may only pick its seat's
    /// provider's tiers — a conversation cannot move between CLIs. On a
    /// seat with a pane the switch is owed and happens at its next idle.
    /// Local only: an agent does not choose its own model.
    SetTicketTier {
        id: ulid::Ulid,
        #[serde(default)]
        tier: Option<String>,
        /// Direct `^r` on Board, Ticket page or Note editor (T-1535): refuse
        /// atomically on the daemon if the ticket is archived or already holds
        /// an agent seat or active worktree start (`T-1269` guard against
        /// stale-snapshot races). Ask-field switches leave this `false`.
        #[serde(default)]
        only_if_empty: bool,
    },
    /// Move one agent of the ticket to another tier of its provider, and no
    /// other (T-2034): refused once `session` no longer holds its seat on
    /// `ticket`. The primary's is the ticket's pick (`SetTicketTier`). A
    /// helper's is half of what it is on the ticket: a tier the same helper
    /// already has there refuses it, and the ticket's pick is untouched.
    SetSessionTier {
        ticket: ulid::Ulid,
        session: uuid::Uuid,
        tier: String,
    },
    /// Create or edit a tier on one layer (T-443), keyed by `tier.id`. A
    /// board-scope save of a machine tier's id is that board's override.
    SaveTier {
        scope: TierScope,
        tier: Tier,
    },
    /// Remove a tier from one layer. At board scope this drops the board's
    /// entry, so an override reverts to the machine's tier.
    DeleteTier {
        scope: TierScope,
        id: String,
    },
    /// Reposition a tier in one layer's order (T-562) — the order the
    /// tiers list draws and `^r` cycles. `to_index` is a slot among the
    /// tiers that layer orders: the machine's own, or a board's own (its
    /// versions of machine tiers stand where the machine puts them). It is
    /// clamped there, as `MoveTag`'s is.
    MoveTier {
        scope: TierScope,
        id: String,
        to_index: usize,
    },
    /// The default tier of one layer; `None` at board scope inherits the
    /// machine's, at machine scope falls back to `claude`.
    SetDefaultTier {
        scope: TierScope,
        #[serde(default)]
        id: Option<String>,
    },
    /// Read `agy models` into `<state root>/agy-models.tsv` now (T-1327):
    /// the tier page's `r` on an agy tier, after a sign-in change, without
    /// waiting out `MODELS_TTL_MS`. Runs on a daemon worker; local only.
    RefreshAgyModels,
    /// Turn the agent brief on or off for this board (T-224): `brief::TEXT`
    /// in the system prompt of every claude mesimon starts here, through
    /// `--append-system-prompt`. Per repo, persisted in `columns.toml`, read
    /// at every spawn and wake; off by default, and the dialog that offers it
    /// shows the text verbatim first. Local only — a tier that could write
    /// its own system prompt is not one.
    SetSystemPrompt {
        on: bool,
    },
    /// Choose the board's DEFAULT column (T-279): where an agent's
    /// `create_ticket` lands a card that names no column. `None` is the first
    /// column, the old behaviour; a name is validated against the board's
    /// real columns. Per repo, persisted in `columns.toml`, a Settings row.
    /// Local only — an agent that could choose where its own cards land
    /// would be choosing what the user sees first.
    SetDefaultColumn {
        #[serde(default)]
        column: Option<String>,
    },
    /// Per-board default for the person's follow-up composer.
    SetFollowUpMode {
        mode: crate::board::FollowUpMode,
    },
    /// Rewrite one of the three sentences mesimon types into an agent's box
    /// (T-353): the rebase ask, the merged notice, the note nudge, the crown
    /// wake (T-414). `None`
    /// puts mesimon's own words back — so does text that sanitizes to
    /// nothing, which is what an emptied field sends. The daemon sanitizes
    /// what it stores (`prompts::sanitize_template`, the ask sanitizer's
    /// one-line twin), so a template is one line and the stored bytes are
    /// the bytes the tty will receive; one past `PROMPT_MAX_BYTES` is
    /// refused in words (T-896). Per repo, persisted in `columns.toml`.
    /// Local only — an agent that could rewrite the sentence that starts its
    /// own next turn would be writing its own instructions.
    SetAgentPrompt {
        which: crate::prompts::AgentPrompt,
        #[serde(default)]
        text: Option<String>,
    },
    /// Create or edit one of the board's helpers (T-2039). `was` is the entry
    /// as the person was shown it, `None` for a new one: a save over an entry
    /// changed or removed since is refused. The id never changes.
    SaveHelper {
        #[serde(default)]
        was: Option<crate::helper::HelperDef>,
        helper: crate::helper::HelperDef,
    },
    /// Remove one of the board's helpers, as the person was shown it. New
    /// ones no longer start; those on a ticket stay and are still asked.
    DeleteHelper {
        helper: crate::helper::HelperDef,
    },
    /// Whether a committed worker receives the board's background task prompt.
    SetBackgroundTaskNotice {
        on: bool,
    },
    /// The column lifecycle (T-117). All local only: a tier that could add a
    /// column, rename the one it is in, or rewrite its own column's rules
    /// would be writing its own tier. A column's NAME is its identity —
    /// `Ticket.column`'s foreign key, there is no id — so a rename is a daemon
    /// transaction over every ticket file, archived ones included.
    AddColumn {
        name: String,
        /// The column it lands after, in board order; absent = at the end.
        #[serde(default)]
        after: Option<String>,
    },
    RenameColumn {
        name: String,
        to: String,
    },
    /// Refused while any live ticket is in it (`move its N tickets first`)
    /// and for the last column; an archived ticket keeps its string and the
    /// restore falls back to the first column.
    DeleteColumn {
        name: String,
    },
    ReorderColumn {
        name: String,
        /// The column it lands before, in board order; absent = at the end.
        #[serde(default)]
        before: Option<String>,
    },
    /// The whole struct, every time: one validation site for the
    /// `on_working`/`on_done` pair. Equal to what stands = no write.
    SetColumnSettings {
        name: String,
        settings: ColumnSettings,
    },
    /// One-shot: fresh `order`s for every live ticket in the column, once.
    /// Not a setting — nothing keeps a column sorted afterwards.
    SortColumn {
        column: String,
        by: SortBy,
    },
    /// Answer the agent-brief offer with "never": stamp the board so the chip
    /// and its menu row stop. Declining for now and copying send nothing.
    IgnoreBriefOffer,
    /// Take the header's archive offer: archive exactly the tickets the
    /// suggestion prices (the offer's own candidate set, nothing broader).
    ArchiveAll,
    MoveTicket {
        id: ulid::Ulid,
        column: String,
        before: Option<ulid::Ulid>,
    },
    /// Start a helper on a ticket beside its primary agent (T-2033): the
    /// board's definition `helper` by name, on `tier`, its prompt followed by
    /// `text`. One already there on that tier is told `text` instead, woken
    /// if it is parked. No `tier` is the one the helper is on here, else the
    /// board's default.
    StartHelper {
        ticket: ulid::Ulid,
        helper: String,
        #[serde(default)]
        tier: Option<String>,
        #[serde(default)]
        text: String,
    },
    SpawnSession {
        ticket: ulid::Ulid,
        kind: SessionKind,
        /// Submit the ticket title as the session's first prompt instead of
        /// only typing it into the box. The board's Shift+Enter compose sets
        /// it; nothing else does. Serde-additive: a frame from an older
        /// client parses as `false`, which is the prefill-only behaviour that
        /// has always been the default (README: zero token injection by
        /// default — this is the user asking, explicitly, per session).
        #[serde(default)]
        submit_prompt: bool,
        /// Start in plan mode (T-434): `--permission-mode plan` on this one
        /// launch, whatever the column says — the composer's `^p`. A wake
        /// later reads the column again, and names `auto` where neither the
        /// column nor the user names a mode (T-1641). Claude only.
        #[serde(default)]
        plan: bool,
    },
    KillSession {
        id: uuid::Uuid,
    },
    /// Re-run the external-session census (19 §4 tier 1). Lazy by design:
    /// fired when the drawer opens, never on a timer.
    RescanExternal,
    /// Tier 2: import a discovered foreign session as an `external` record —
    /// observe-only, no process, no hooks. `ticket: None` mints a fresh
    /// ticket named after the session (the drawer's default gesture).
    AttachExternal {
        claude_session_id: uuid::Uuid,
        ticket: Option<ulid::Ulid>,
    },
    /// Tier 3 in one step: import + take over via `claude --resume`.
    ResumeExternal {
        claude_session_id: uuid::Uuid,
        ticket: Option<ulid::Ulid>,
        confirm: bool,
    },
    /// Take over (or re-take) an attached record. `confirm` overrides the
    /// running-elsewhere refusal (double-resume guard, 09 §9).
    ResumeSession {
        id: uuid::Uuid,
        confirm: bool,
    },
    SleepSession {
        id: uuid::Uuid,
    },
    /// Park only if every waiting message was shown to the person.
    SleepSessionChecked {
        id: uuid::Uuid,
        discard: Vec<u64>,
    },
    WakeSession {
        id: uuid::Uuid,
    },
    /// Accept the folder or Codex hook trust dialog the ticket's agent stopped on
    /// (T-844): the board's `w`. The daemon walks the dialog's own keys
    /// toward its Yes row, the screen read before each, as a phone's
    /// `Dialog { Accept }` does, and refuses, naming why, when the pane
    /// shows no dialog it recognises. Never an automation: a person asked.
    AcceptTrust {
        ticket: ulid::Ulid,
        /// Only a client that showed the hook scope can request it.
        #[serde(default)]
        hooks: bool,
    },
    /// Decide the named agy plan. `accept` selects approve vs reject; when
    /// omitted by an older client, empty feedback accepts and non-empty rejects.
    /// Any non-empty words go to the continuing turn after agy reports the decision.
    ReviewPlan {
        ticket: ulid::Ulid,
        session: uuid::Uuid,
        request: String,
        feedback: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        accept: Option<bool>,
    },
    /// Take the header's sleep offer: sleep every eligible session on
    /// sleep-safe tickets (2026-08-30 rescope — was board-wide; the key must
    /// sleep exactly what the suggestion names, nothing broader).
    ReclaimAll,
    /// Exclusive-focus token (D22). Grants the attach argv for the handover.
    FocusStart {
        session: uuid::Uuid,
    },
    FocusEnd {
        session: uuid::Uuid,
    },
    /// The project's TERMINAL (T-273): a persistent shell on the private
    /// tmux server — the checkout root, or a ticket's attached worktree —
    /// that is no session of any ticket. Takes the focus token like
    /// `FocusStart` and answers with the attach argv; `TerminalEnd` gives
    /// the token back.
    OpenTerminal {
        ticket: Option<ulid::Ulid>,
    },
    TerminalEnd,
    /// End a ticket's `!` terminal (T-2030), as `x` on its row does.
    /// `pane_key` is the pane the board showed: the daemon reads it again
    /// and closes nothing where another has taken its place, nor one that
    /// is attached or still running a job. The person's, at this machine.
    CloseTerminal {
        ticket: ulid::Ulid,
        pane_key: String,
    },
    /// Local frozen preview of a shell session's bounded output.
    ShellCapture {
        session: uuid::Uuid,
    },
    /// The same preview of a ticket's `!` terminal.
    TerminalCapture {
        ticket: ulid::Ulid,
    },
    /// Asked by boards from before T-2162, around a first focus: the practice
    /// screen is gone, and the daemon answers passed and does nothing.
    GateStatus,
    GatePassed,
    Shutdown,
    /// The local CLI confirmed parking these agents before shutdown.
    ShutdownParking {
        agents: Vec<uuid::Uuid>,
    },
    /// Read-only diff viewer (M4b): the target's stable file list. Served on
    /// the connection thread, never the writer.
    DiffList {
        target: DiffTarget,
    },
    /// One file's hunks on demand. `context` is the -U density (1 | 3 | 8).
    DiffFile {
        target: DiffTarget,
        path: String,
        #[serde(default = "default_diff_context")]
        context: u32,
    },

    /// The ticket page's preview zone (M4b's read-only spirit, shells): the
    /// last non-empty lines a pane has on screen. Sessions are the daemon's
    /// to read — the backend is its alone — and `mcp::agent_allows` denies
    /// this outright, which is D10's "no session read at any tier".
    PaneTail {
        session: uuid::Uuid,
        /// How many non-empty lines to take from the bottom; clamped daemon-side.
        lines: u16,
    },

    /// `PaneTail` for the `!` terminal (T-366): the ticket page previews the
    /// ticket's terminal, which has no session id to ask by — the ticket names
    /// it, exactly as `OpenTerminal` finds it. Denied to agents by the same rule as `PaneTail`.
    TerminalTail {
        ticket: Option<ulid::Ulid>,
        lines: u16,
    },

    /// How long the person inside the FOCUSED pane has been quiet (T-299).
    ///
    /// The one question the board cannot answer about itself. While it is
    /// handed over, focus reporting is off and every keystroke reaches tmux
    /// instead of us, so "is anybody still there" has no source in the
    /// client at all — and the notification thread needs it, because the
    /// suppression it drives takes the sound as well as the banner. tmux
    /// knows: it is the program reading that terminal.
    ///
    /// Takes no argument. The subject is whatever the daemon holds the focus
    /// token on, which is the pane on the user's terminal by construction —
    /// asking about a session named by the client would let a stale id
    /// answer for a pane nobody is in. A read, and denied to agents like
    /// every other session read.
    FocusQuiet,
    /// Local TUI heartbeat. Reports the age of input without sending its contents.
    BoardPresence {
        token: uuid::Uuid,
        focused: bool,
        input_age_ms: Option<u64>,
        attached_pid: Option<u32>,
    },
    /// Ask one session's mod for a pong (T-574): queues a `ping` for the
    /// session's bridge and answers [`Response::ModPonged`] when the mod's
    /// `ModPong` frame comes back up through `mesimon hook`, or an error
    /// after five seconds. `mesimon state ping` and the parity harness send
    /// it; it proves the whole road, daemon to mod and back.
    ModPing {
        session: uuid::Uuid,
    },

    // ------------------------------------------------------------------
    // The agent tier (T-84). Seven commands now, reachable only by
    // `Principal::Agent`, and gated by `mcp::agent_allows` — which is an
    // exhaustive match, so a command added below this line will not compile
    // until someone decides whether an agent may send it.
    //
    // No agent command takes a ticket id. The ticket comes from the session
    // the connection is bound to, so an agent cannot address another ticket
    // even by guessing an id, and there is no ownership check to get wrong.
    // (`AgentCreateTicket` mints one and returns its KEY, never an id, and
    // nothing here accepts a key back.)
    // ------------------------------------------------------------------
    /// The caller's own brief. `full` also repeats the crown's rules;
    /// otherwise they arrive only while the context is owed them (T-1031).
    AgentGetTicket {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        full: bool,
    },
    /// `read_shell` and `request_close_shell`, retired in T-2030. Decoded
    /// for one release so a shim from before it is refused in words
    /// (`server/mcpcompat.rs`); no tool sends either.
    AgentReadShell {
        shell: uuid::Uuid,
        #[serde(default)]
        key: Option<String>,
    },
    AgentRequestCloseShell {
        shell: uuid::Uuid,
        key: String,
    },
    /// ANOTHER ticket, by key, as `get_ticket` renders it with a `key`
    /// (T-411). Every agent's since T-1089 (a worker reads, never writes,
    /// another ticket); what only the crown reads of it (cost, asks, its
    /// watch, a told hand) stays the crown's. A separate command rather than
    /// a field on `AgentGetTicket` so a shim from before the crown still
    /// parses on the wire.
    AgentReadTicket {
        key: String,
        /// Includes the brief, board vocabulary and field explanations (T-1031).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        full: bool,
        /// The plan its agent stopped on, whole (T-991): `needs_you.plan`
        /// is otherwise its head.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        plan: bool,
    },
    /// Board metadata only. Deliberately NOT `Snapshot`: no session, argv,
    /// transcript path, cwd or cost ever reaches an agent, at any tier.
    AgentListBoard,
    /// Move the caller's own ticket — or, with `key`, another ticket, which
    /// only the crown may (T-411). `to_column` is validated server-side
    /// against the board's real columns and the tier's permitted set.
    AgentMoveTicket {
        to_column: String,
        /// The client's `_meta["claudecode/toolUseId"]` when it has one.
        /// A mid-call transport drop hands the model the literal string
        /// `Connection closed` AFTER the move has already been persisted —
        /// the mutation happened and the agent believes it failed. Replaying
        /// the stored result is what stops the retry moving the card twice.
        #[serde(default)]
        idempotency_key: Option<String>,
        /// The ticket to move, by key; absent means the caller's own. Any
        /// key that is not the caller's own needs the crown.
        #[serde(default)]
        key: Option<String>,
        /// Land ABOVE this ticket (a key) in the destination — position is
        /// priority. Absent lands at the top, as every agent move did.
        #[serde(default)]
        before: Option<String>,
        /// The `seen` stamp `get_ticket` returned for the target: the move
        /// is refused when the ticket changed since it was read. Required
        /// with `key`, ignored without.
        #[serde(default)]
        seen: Option<String>,
    },
    /// One picture on the caller's own ticket. An id no note of that ticket
    /// links reads as "no picture with that id on this ticket".
    AgentReadAttachment {
        #[serde(default)]
        offset: Option<usize>,
        #[serde(default)]
        limit: Option<usize>,
        attachment: ulid::Ulid,
        /// A picture on another ticket, by key (T-609): the crown's road.
        #[serde(default)]
        key: Option<String>,
    },
    /// One of the caller's own ticket's notes, whole. A `note` id off the
    /// ticket reads as "no such note" — the binding, not the id, is the
    /// authority.
    AgentReadNote {
        note: ulid::Ulid,
        /// Another ticket's note, by key (T-411): the crown's road.
        #[serde(default)]
        key: Option<String>,
    },
    /// Create or replace a note on the caller's own ticket (D10 T1 ANNOTATE,
    /// the tier tags never had a home in). Same shape as `WriteNote` minus
    /// the ticket.
    AgentWriteNote {
        #[serde(default)]
        note: Option<ulid::Ulid>,
        text: String,
        /// A note on another ticket, by key (T-411): the crown's road.
        #[serde(default)]
        key: Option<String>,
    },
    /// Distinct commands so an older daemon cannot ignore a revision
    /// field and silently execute AgentWriteNote.
    AgentWriteNoteGuarded {
        note: ulid::Ulid,
        rev: String,
        text: String,
        key: Option<String>,
    },
    AgentEditNote {
        note: ulid::Ulid,
        rev: String,
        old_text: String,
        new_text: String,
        key: Option<String>,
    },
    /// Retitle a ticket by key (T-411): the caller's own, or another for the
    /// crown alone (T-1161); `seen` is the stamp `get_ticket` returned for
    /// it, checked only for another's. `sanitize_title` at the boundary
    /// as for the human's `RenameTicket`.
    AgentRenameTicket {
        key: String,
        title: String,
        #[serde(default)]
        seen: Option<String>,
    },
    /// Choose another ticket's workspace, by key (T-411): `worktree` or
    /// `shared_checkout`, a WORD validated server-side. Crown only, and the
    /// human's own lock applies — refused once a pane or a worktree exists
    /// ("only if pending").
    AgentSetWorkspace {
        key: String,
        workspace: String,
        #[serde(default)]
        seen: Option<String>,
    },
    /// Archive another ticket, by key, or with `restore` bring it back
    /// (T-411). Crown only. The reversible spelling of delete, which stays
    /// in the never-tier: nothing an agent does to a card is final.
    AgentArchiveTicket {
        key: String,
        #[serde(default)]
        restore: bool,
        #[serde(default)]
        seen: Option<String>,
    },
    /// Start the board's agent provider on another ticket, by key (T-412):
    /// what Shift+Enter does — the title and the brief submitted, a worktree
    /// provisioned lazily when the ticket asks for one. Crown only, behind
    /// `Board::crown_budget`; refused on a ticket that already holds an
    /// agent seat and on the crown's own — except a parked seat or a crown-owned
    /// resumable corpse. Waking a parked person-owned seat takes ownership. The daemon spawns; the agent
    /// only asks, and `SpawnSession` itself stays in the never-tier.
    AgentStartTicket {
        key: String,
        #[serde(default)]
        seen: Option<String>,
        /// Start it in plan mode (T-434): the composer's `^p`, for the crown.
        #[serde(default)]
        plan: bool,
        /// The tier to start it on (T-584): an id (or a name) from
        /// `list_board`'s `tiers`, applied first under `SetTicketTier`'s
        /// rules. A person-owned seat keeps its current tier, the
        /// person's pick. Absent starts it on the ticket's own tier.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tier: Option<String>,
        /// Where the agent works (T-583): `worktree` or `shared_checkout`, a
        /// WORD validated server-side and required — absent only from a
        /// shim older than the field, which the daemon refuses in words.
        /// Applied to a ticket nobody has started; matched against one with
        /// a worktree or a parked agent (`crown::judge`).
        #[serde(default)]
        workspace: Option<String>,
        /// How long the turn the start's words begin is expected to take,
        /// in seconds (T-973): past it, with the agent still working, the
        /// crown is woken once. Absent arms nothing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expect_secs: Option<u64>,
    },
    /// Park another ticket's agent, by key (T-539): what `x` on its card
    /// does — the conversation kept, the pane gone, a person's `c` wakes it.
    /// Crown only, and only an agent the crown started (`started_by`): a
    /// person's agent is the person's to park. Refused on a working agent in
    /// the words `x` would use, and on the crown's own ticket. The park
    /// frees its crown seat until a person wakes it (T-541).
    AgentSleepTicket {
        key: String,
        #[serde(default)]
        seen: Option<String>,
    },
    /// Start, ask, park or sample a helper on a ticket, by key and the
    /// helper's name (T-2036): `start_agent`, `ask_agent`, `sleep_agent` and
    /// `sample_agent` with `helper`. A command of its own, never a field on
    /// theirs: a daemon from before it ignores an unknown field and would act
    /// on the ticket's primary, and an unknown command it refuses. Crown
    /// only, on any ticket, its own too. `tier` names which of two helpers
    /// of one name; `seen` is the ticket's stamp, absent for a sample.
    AgentHelper {
        key: String,
        helper: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tier: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seen: Option<String>,
        act: HelperAct,
    },
    /// Watch another ticket, by key (T-712), or with `unwatch` stop: the
    /// board then wakes the crown for it as for a worker the crown started —
    /// delivered, finished its turn, raised its hand, merged — and the watch
    /// ends when no PR of the ticket, a reviewed one included, is still open
    /// after a merge under it (T-2054).
    /// Crown only, behind `Board::crown_watches`; refused
    /// on the crown's own ticket and on one whose agent the crown started,
    /// which already wakes it. A question or a plan a watched agent stops
    /// on stays the person's, as does the agent: nothing is sent to it.
    AgentWatchTicket {
        key: String,
        #[serde(default)]
        unwatch: bool,
        #[serde(default)]
        seen: Option<String>,
    },
    /// Sample another ticket's agent, by key (T-973): its turn's age, the
    /// tool in flight, its last tools and text, its background tasks and
    /// its pane's last rows, read off the writer thread. Crown only, behind
    /// `Board::crown_samples`, and only an agent the crown started
    /// (`Action::SampleAgent`); a person's agent and the crown's own are
    /// refused. Read-only: the agent is sent nothing.
    AgentSampleTicket {
        key: String,
    },
    /// Hold another ticket out of the merge train, or return it, by key
    /// (T-919): the `t` key's `Ticket::manual_merge`, with the state asked
    /// for spelled out — `hold` true keeps the train from merging the branch
    /// or asking its agent to rebase, false hands it back to the train's own
    /// gates. Never a toggle, so a retry cannot undo itself. Crown only
    /// (`Action::HoldFromTrain`); refused on the crown's own ticket, on a
    /// shared-checkout ticket and on return of a person's hold.
    /// `SetManualMerge` itself stays in the never-tier: no agent names a
    /// ticket id.
    AgentHoldTicket {
        key: String,
        hold: bool,
        #[serde(default)]
        seen: Option<String>,
    },
    /// Propose changes to this board's setup (T-1573): opens a hand of kind
    /// `change` on the crown's own ticket and writes nothing else. `changes`
    /// is the crown's shapes, read by `proposal::build`; `seen` is
    /// `list_board`'s `setup` stamp; `id` an open proposal this one renews.
    /// Crown only, behind `Board::crown_proposes`.
    AgentProposeChange {
        reason: String,
        #[serde(default)]
        why: String,
        #[serde(default)]
        changes: Vec<serde_json::Value>,
        #[serde(default)]
        seen: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// Merge another ticket's worktree branch, by key (T-613): the ff-only
    /// road a person's `m` and the merge train take (`Daemon::merge_ticket`),
    /// then the merged notice into its agent where the merged-notice pref is
    /// on, as the train's pass pastes it. Crown only. Refused on its own ticket, on a
    /// branch behind its base (the agent rebases first: `ask_agent`), merged
    /// or absent, and inside the rebase turn the train asked for.
    /// `MergeTicket` itself stays in the never-tier: no agent names a ticket
    /// id, and an uncrowned caller reads how a person grants the crown.
    AgentMergeTicket {
        key: String,
        #[serde(default)]
        seen: Option<String>,
    },
    /// Queue words for another ticket's agent, by key (T-413): the crown's
    /// road into the T-390 follow-up queue. The entry is HELD — never
    /// drained by the daemon's own clock — until a person presses send
    /// (`SendQueuedAsk`) or takes it back (`TakeQueuedAsk`), so no session
    /// ever steers another's turn without a person between them; the
    /// direct `PromptSession` stays in the never-tier. Crown only; refused
    /// on a ticket with no agent seat (`start_agent` first) and on the
    /// crown's own.
    AgentAskTicket {
        key: String,
        text: String,
        #[serde(default)]
        seen: Option<String>,
        /// The words start a plan-mode turn (T-434): the held entry carries
        /// the flag, and the person's `^y` delivers it the way the ask
        /// field's `^p` would have — a wake or a restart into plan mode.
        #[serde(default)]
        plan: bool,
        /// When the words go (T-600, T-601): `idle`, the queue's wait for
        /// the agent's idle; `now`, the road the ticket page's Shift+Enter
        /// takes with its send set to `now` — into a working agent at once,
        /// a `submit` on the mod road and the composer's paste on the hook
        /// set; `immediately`, Claude Code's own send-now over that
        /// (`Deliver::Immediately`). Refused while the agent is at a dialog,
        /// as the person's send is. Held for a person where the crown's
        /// asks are, with the send preset to the level. Absent from an
        /// older shim = the queue.
        #[serde(default)]
        deliver: Deliver,
        /// How long the turn these words begin is expected to take, in
        /// seconds (T-973), as `AgentStartTicket`'s.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expect_secs: Option<u64>,
    },
    /// Words for the crown of another board this board reaches (T-733):
    /// `ask_board`. Crown only. `board` names a linked board by its name
    /// (`list_board`'s `linked_boards`) or its path; the daemon carries the
    /// words to that board's daemon as `PeerAsk`, which puts them on its
    /// crown's card, and a reply comes back the same way.
    AgentAskBoard {
        board: String,
        text: String,
    },
    /// The crown's answer to a connected assistant's ask (T-2062):
    /// `answer_assistant`. Crown only. `reply` is the handle the daemon made
    /// for the ask it handed this crown's session, and the one thing that
    /// names the ask: no assistant, grant or operation id is the crown's to
    /// spell. One answer per handle; the text is what leaves this Mac.
    AgentAnswerAssistant {
        reply: String,
        text: String,
    },
    /// Answer the question another ticket's agent stopped on, by key
    /// (T-569): Remote Control's screen-verified dialog road, driven for the
    /// crown. Crown only, for an agent
    /// the crown started, only at `RequiresAction{Question}` on the dialog
    /// `request` names (get_ticket's `needs_you.request`), and only in a
    /// shape the phone answers. `index` picks an option of the one
    /// question; `text` types one in its place; `answers` carries one answer
    /// per question for a batch or a several-choice question (T-571).
    /// Exactly one of the three. The receipt waits for the hook edge
    /// (`Response::AgentAnswered`).
    AgentAnswerTicket {
        key: String,
        #[serde(default)]
        seen: Option<String>,
        request: String,
        #[serde(default)]
        index: Option<usize>,
        #[serde(default)]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answers: Option<Vec<crate::mesophon::QuestionAnswer>>,
    },
    /// Accept the plan another ticket's agent stopped on, by key (T-582):
    /// the board's own accept (T-420), Enter on the plan dialog's default
    /// row once the screen shows it there, pressed for the crown. Crown
    /// only, for an agent the crown
    /// started (a claude's plan rides the hook stream, a codex's its runtime
    /// snapshot, T-846), only at `RequiresAction{Plan}` on the dialog
    /// `request` names (get_ticket's `needs_you.request`). The receipt waits
    /// for the dialog's edge (`Response::AgentPlanAccepted`).
    AgentAcceptPlan {
        key: String,
        #[serde(default)]
        seen: Option<String>,
        request: String,
    },
    /// Send back the plan another ticket's agent stopped on, with words
    /// (T-943): `accept_plan` with its `change`, as a person's "Tell Claude
    /// what to change" does. The board walks the plan dialog to that row,
    /// pastes `text` into its empty field and presses Enter, the screen read
    /// before every key. The same gates as `AgentAcceptPlan`, Claude only. A
    /// command of its own, never a field on the accept: a daemon from before
    /// it ignores an unknown field and would ACCEPT the plan, and an unknown
    /// command it refuses. The receipt is `AgentPlanAccepted`, its outcome
    /// `input_sent` or `unknown`.
    AgentRevisePlan {
        key: String,
        #[serde(default)]
        seen: Option<String>,
        request: String,
        text: String,
    },
    /// Refuse the permission another ticket's agent stopped on, with words it
    /// goes on with (T-2083, `deny_permission`). Crown only, for an agent the
    /// crown started, only at `RequiresAction{Permission}` on the dialog
    /// `request` names. It carries no decision: there is no field, value or
    /// sibling command by which an agent allows one. `text` is never empty.
    /// The receipt is `Response::AgentPermissionDenied`.
    AgentDenyPermission {
        key: String,
        #[serde(default)]
        seen: Option<String>,
        request: String,
        text: String,
    },
    /// Mint a NEW ticket (`create_ticket`). The one agent command that is
    /// not about the caller's own ticket, and the one place the tier makes a
    /// second card: an agent that finds work outside its ticket's scope
    /// files it instead of doing it or losing it. `column` is a plain string
    /// validated against the board's real columns; absent means the board's
    /// default column (`Board::landing_column`, T-279) — the first column
    /// unless the user chose another in Settings. The
    /// caller's session stays bound to ITS ticket — a created ticket has no
    /// session, and no tool can give it one.
    AgentCreateTicket {
        title: String,
        #[serde(default)]
        column: Option<String>,
        /// Becomes the ticket's first note, its description.
        #[serde(default)]
        description: Option<String>,
        /// Tag NAMES, resolved against the board's registry server-side and
        /// worn by the new ticket. A name the registry does not hold is
        /// refused, never registered: the vocabulary stays the human's
        /// (`RegisterTag` is never-tier), and the tool only puts a card
        /// under a word somebody already chose.
        #[serde(default)]
        tags: Vec<String>,
        /// Same role as `AgentMoveTicket`'s: a retry after a dropped
        /// connection replays the first receipt instead of minting twice.
        #[serde(default)]
        idempotency_key: Option<String>,
        /// The new ticket's tier (T-584), an id (or a name) from
        /// `list_board`'s `tiers`, stored as the composer's `^r` pick is.
        /// The crown's alone: a worker's ticket is an idea for a person to
        /// pick up, and the person picks its tier.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tier: Option<String>,
        /// The new ticket's workspace (T-583), `worktree` or
        /// `shared_checkout`: required of the crown, which files what it may
        /// start; a worker's ticket is a person's to pick up, and absent
        /// leaves the column's default.
        #[serde(default)]
        workspace: Option<String>,
    },
    /// Put one of the board's EXISTING tags on the caller's own ticket, or
    /// take it off (`tag_ticket`). The registry is the human's vocabulary —
    /// which names exist, what each axis means, what colour each wears — and
    /// this command never touches it: a name the registry does not hold is
    /// refused, never registered. That is the difference from the human's
    /// `SetTag`, where using a name is what creates it. `group` is only
    /// needed when the same name sits on two axes. Idempotent by nature
    /// (wearing what is worn, removing what is absent, both succeed), so no
    /// idempotency key.
    AgentTagTicket {
        name: String,
        #[serde(default)]
        group: Option<u8>,
        #[serde(default)]
        remove: bool,
        /// Another ticket, by key (T-411): the crown's road.
        #[serde(default)]
        key: Option<String>,
    },
    /// Ask for a person on the caller's own ticket (`raise_hand`, T-107):
    /// the card wears the needs-you mark and `!N` counts it until somebody
    /// deals with it. The one channel an agent has into the loud register,
    /// and it reaches ONE card — its own.
    ///
    /// Deliberately not a `SessionState::RequiresAction` reason: the `Stop`
    /// that follows the tool call moments later would wipe it, the 15-minute
    /// stale demote would drop it silently, and a daemon restart re-derives
    /// every session as `Unknown{DaemonRestarted}`. The turn ending is the
    /// one thing that must NOT clear a raised hand, so it is the ticket's.
    AgentRaiseHand {
        /// One line, why. Required: a bare mark makes the user open the
        /// ticket to learn anything at all.
        reason: String,
    },
    /// `raise_hand` from a current tool reader (phase 1): a hand for the
    /// person that stays until the person lowers it or this session
    /// withdraws it, or with `id` this session's words replaced in place.
    /// `AgentRaiseHand` keeps the older receipt for older readers.
    AgentHand {
        #[serde(flatten, default)]
        edit: Box<crate::person_hand::HandEdit>,
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `AgentHand` with `ask.detail` or `ask.command` (T-1884). A command of
    /// its own because an older daemon would read `AgentHand` and drop the
    /// fields it does not know; this one it refuses by name, so the agent
    /// learns the detail was not kept.
    AgentHandDetail {
        #[serde(flatten, default)]
        edit: Box<crate::person_hand::HandEdit>,
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// `lower_hand` (phase 1): withdraw one of this session's open hands.
    AgentLowerHand {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        operation: Option<uuid::Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        id: String,
    },
    /// `mesimon mod-bridge`'s long poll (T-574), not a tool: the commands
    /// the daemon addressed to the caller's session, answered at once when
    /// some wait and parked until one is queued when none does. `ack` is the
    /// id of the last frame the bridge printed — every frame up to it is
    /// dropped, the rest come again — and `pane` is the bridge's tmux pane
    /// (`<server pid>:<pane id>`), refused when it is not the session's own,
    /// so a straggler from an older pane never takes the seat. `speaks` is
    /// what the session's mod declared it reads (`road::SPEAKS`, T-575): a
    /// session keeps the mod it was launched with across a daemon upgrade,
    /// and a T-574 mod declares nothing, so it is sent pings alone.
    ModNext {
        #[serde(default)]
        ack: Option<String>,
        #[serde(default)]
        pane: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        speaks: Vec<String>,
    },
    /// Another board's daemon carrying its crown's `ask_board` words
    /// (T-733), sent as `Principal::Peer { board }` over this board's
    /// `orch.sock`. Admitted only from a board a person linked with this
    /// one, and only onto this board's crown's card: the words are queued
    /// for the crown as its own asks are queued for a worker, through the
    /// board's `Board ask` template, with `crown_key` and `crown_title`
    /// naming the asking crown's ticket. Beside it a peer may send only
    /// `SettlePeerAsk`, about an ask of its own. `ask` is the asking
    /// daemon's id for these words (T-2078); one from before it sends none.
    PeerAsk {
        crown_key: String,
        crown_title: String,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ask: Option<ulid::Ulid>,
    },
    /// The daemon that sent `PeerAsk { ask }` had no answer in its wait
    /// (T-2078) and asks what became of the words. Answered off the writer,
    /// which may be what is slow. Words the writer has not come to are
    /// withdrawn by this, so they never land after the asking crown heard
    /// they did not. It carries no words and delivers none.
    SettlePeerAsk {
        ask: ulid::Ulid,
    },
}

fn default_true() -> bool {
    true
}

fn default_diff_context() -> u32 {
    3
}

/// Which diff a `DiffList`/`DiffFile` is about (T-221).
///
/// An `Option<ulid::Ulid>` whose `None` silently meant "the checkout" would be
/// exactly the implicit classification [`Command::meta`] and
/// [`crate::mcp::agent_allows`] exist to refuse: the two targets read
/// different things through different git plumbing, and one of them has no
/// ticket at all.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DiffTarget {
    /// The ticket's worktree branch, BASE...BRANCH — what this ticket changed,
    /// still right after base moved.
    Ticket { id: ulid::Ulid },
    /// The board's own checkout, HEAD vs the working tree — what is
    /// uncommitted here, right now. No ticket, no worktree binding.
    Checkout,
    /// One commit of the checkout's repository against its first parent (the
    /// empty tree for a root commit): a row of the push / pull lists, opened.
    /// `oid` is full hex and nothing else — the daemon refuses anything that
    /// could reach git's argv as an option or a revision expression.
    Commit {
        oid: String,
        /// The nested repository of a workspace the commit was listed under
        /// (T-455): a census name, checked against the census. `None` is the
        /// repository the board's own branch is sampled in.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repo: Option<String>,
    },
}

impl DiffTarget {
    /// The ticket this diff belongs to, if any. The checkout and its commits
    /// belong to none, which is what every screen-to-ticket map in the TUI
    /// has to say.
    pub fn ticket(&self) -> Option<ulid::Ulid> {
        match self {
            DiffTarget::Ticket { id } => Some(*id),
            DiffTarget::Checkout | DiffTarget::Commit { .. } => None,
        }
    }
}

/// The ceiling on one prompt: a person's ask, the crown's `ask_agent` and
/// `ask_board`, a linked board's ask, a phone's letter. The note cap
/// (T-896): a prompt is at most what one note holds, and words past it are
/// a note (`write_note`) and an ask that names it. 4 KiB until then, and
/// cut without a word; every road measured carries this much — the mod's
/// `submit` (a 10 KB brief whole, rig P1), tmux's paste buffer into Claude
/// Code's `[Pasted text]` chip and Codex's box, Remote Control's 256 KiB
/// control frame, and the 1 MiB line of `orch.sock` a board's ask to
/// another rides. The bound is here rather than on the field so a client
/// cannot lift it, and past it [`sanitize_prompt`] REFUSES in words, never
/// cuts: a sender told the count can split or write a note; one whose
/// words were cut never knows.
pub const PROMPT_MAX_BYTES: usize = crate::board::NOTE_MAX_BYTES;

/// Why text past [`PROMPT_MAX_BYTES`] is refused (T-896): what it is (`prompt`,
/// `template`), the count and the limit, so the sender can act on it. The
/// same shape as a note's refusal (`board::note_too_long`).
pub fn too_long_words(what: &str, bytes: usize) -> String {
    format!(
        "{what} is {bytes} bytes; the limit is {PROMPT_MAX_BYTES} bytes ({} KiB)",
        PROMPT_MAX_BYTES / 1024
    )
}

pub const PROMPT_UNCONFIRMED: &str = "We couldn’t confirm your message was sent.";
/// A new direct send was refused before writing to the occupied input.
pub const PROMPT_WAITING: &str = "a prompt is already waiting for this session";

/// Words bound to a session that lost its seat (T-2034): they go to nobody
/// else.
pub const BOUND_SESSION_GONE: &str = "that session is no longer on this ticket ∙ nothing was sent";

/// Words bound to a session that ended after they were begun (T-2034).
pub const BOUND_SESSION_ENDED: &str = "that session ended ∙ nothing was sent";

/// Why a send into a pane is refused while its agent waits on a person
/// (T-420): a paste there lands in the dialog as its answer.
pub const ANSWER_IN_PANE_FIRST: &str = "the agent is waiting on you ∙ answer it in the pane first";

/// Why words into a running turn are refused when no read of the pane found
/// its message box and none showed a dialog either (T-907): nothing is
/// waiting on the person, so [`ANSWER_IN_PANE_FIRST`] would send them to
/// answer a dialog that is not there.
pub const COMPOSER_NOT_FOUND: &str =
    "could not find the agent's message box ∙ try again, or send it after its turn";

/// The daemon-side boundary for a user-typed prompt, and the twin of
/// [`crate::board::sanitize_tag`]: user text about to leave mesimon for
/// somebody else's process.
///
/// It only ever REMOVES — that is what keeps the README's third promise
/// literally true for a command whose whole job is to put words in an agent's
/// box. Control characters go because a prompt rides a bracketed paste into a
/// live tty: a bare CR would submit the text early (splitting one prompt into
/// two turns), and an ESC would be read as a key, not as content. `\t` is not
/// spared — inside Claude's input box Tab is a completion, not whitespace.
/// A line break STAYS (T-380, the ask editor): inside a bracketed paste a
/// `\n` is a line of the same prompt, in claude's box and codex's alike, and
/// the Enter that submits is sent separately. Blank input is `Ok(None)` so
/// an empty paste can never press Enter on a turn the user did not write,
/// and text past [`PROMPT_MAX_BYTES`] once scrubbed is `Err` in words
/// ([`too_long_words`]), never cut (T-896): a cap that cut dropped a
/// brief's tail with no word to anyone. The `Result` is the whole
/// enforcement — no caller can forget the refusal, as one forgot the cap.
pub fn sanitize_prompt(raw: &str) -> Result<Option<String>, String> {
    bounded(crate::text::scrub_lines(raw), "prompt")
}

/// Scrubbed words held to `PROMPT_MAX_BYTES`: refused in words past it,
/// `None` when blank.
pub(crate) fn bounded(clean: String, what: &str) -> Result<Option<String>, String> {
    if clean.len() > PROMPT_MAX_BYTES {
        return Err(too_long_words(what, clean.len()));
    }
    Ok(crate::text::nonblank(&clean))
}

/// What the daemon must know about a command before running it: the D32c
/// action the chokepoint authorizes, whether the activity feed records it,
/// and the ticket it is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Meta {
    pub action: Action,
    pub logged: bool,
    pub subject: Option<ulid::Ulid>,
}

impl Command {
    /// The only local launches a setup choice may replay. A wake names its
    /// session instead of a ticket, so the caller resolves it on its board.
    pub fn setup_ticket(&self, board: &Board) -> Option<ulid::Ulid> {
        match self {
            Self::SpawnSession { ticket, kind, .. } if kind.is_agent() => Some(*ticket),
            Self::StartHelper { ticket, .. }
            | Self::PromptSession { ticket, recipient: None, resend: false, .. } => Some(*ticket),
            Self::PromptSessionBound { ticket, session, resend: false, .. } => board
                .session(*session)
                .filter(|s| s.ticket == *ticket && s.kind.is_agent())
                .map(|s| s.ticket),
            Self::ResumeSession { id, .. } | Self::WakeSession { id } => {
                board.session(*id).filter(|s| s.kind.is_agent()).map(|s| s.ticket)
            }
            _ => None,
        }
    }

    /// The name serde puts on the wire (`create_ticket`), which is also the
    /// name the activity feed records — one spelling, derived, never typed.
    pub fn wire_name(&self) -> String {
        serde_json::to_value(self)
            .ok()
            .and_then(|v| v.get("cmd")?.as_str().map(str::to_owned))
            .unwrap_or_default()
    }

    /// Exhaustive on purpose, like [`crate::mcp::agent_allows`]: a command
    /// added to the wire does not compile until it is classified here, in
    /// one place, instead of in parallel tables that drift apart.
    pub fn meta(&self) -> Meta {
        use Action::{Mutate, Read};
        use Command::*;
        let m = |action, logged, subject| Meta { action, logged, subject };
        match self {
            BoardPresence { .. } => m(Action::ReportPresence, false, None),
            Hello { .. }
            | Snapshot
            | Subscribe
            | GateStatus
            // Mutates only the daemon's discovery cache, never board state.
            | RescanExternal
            | DiffList { .. }
            | DiffFile { .. }
            | PaneTail { .. }
            | TerminalTail { .. }
            | FocusQuiet
            | ReadNote { .. }
            | ReadCrownDoc { .. }
            | ReadNotes { .. }
            | TicketCostHistory { .. }
            | TicketCostWindows { .. }
            | TicketSessions { .. }
            | ArrivalWait { .. }
            | ArchivedTickets
            | ReadPrPreview { .. }
            | ResolveTicketKeys { .. }
            | AgentGetTicket { .. }
            | AgentReadTicket { .. }
            | AgentReadAttachment { .. }
            | AgentReadShell { .. }
            | ReadAttachment { .. }
            | ShellCapture { .. }
            | TerminalCapture { .. }
            | AgentReadNote { .. }
            | AgentListBoard
            // The bridge's poll: a delivery ledger, never board state.
            | ModNext { .. } => m(Read, false, None),
            // Logged by its landing (`Daemon::sample_landed`), with the outcome.
            AgentSampleTicket { .. } | AgentHelper { act: HelperAct::Sample, .. } => {
                m(Read, false, None)
            }
            // A queued frame and a parked reply; nothing the board keeps.
            ModPing { .. } => m(Mutate, false, None),
            // The crown (T-411): a person's gesture the feed answers "who
            // crowned T-12" with.
            CrownTicket { id } => m(Mutate, true, Some(*id)),
            Uncrown => m(Mutate, true, None),
            NewCrown => m(Mutate, true, None),
            // Linking two boards (T-733) is a person's gesture the feed
            // keeps; a peer's words are logged by their handler with the
            // road they took, as the crown's asks are.
            LinkBoard { .. } | UnlinkBoard { .. } => m(Mutate, true, None),
            PeerAsk { .. } | SettlePeerAsk { .. } => m(Mutate, false, None),
            CreateTicketWithNote { .. } | CreateTicket { .. } => m(Mutate, true, None),
            DiscardAttachmentUploads { .. } | UploadAttachment { .. } => m(Mutate, false, None),
            ImportTicket { .. } => m(Action::ImportContent, true, None),
            // Another board's structure laid on this one (T-1532): every
            // board setting at once, the person's alone.
            ApplySetupLike { .. } | ImportBoard { .. } => m(Action::LayStructure, true, None),
            Mesophon { action: crate::mesophon::LocalAction::Status } => m(Read, false, None),
            Mesophon { .. } => m(Mutate, true, None),
            TeamRefresh => m(Read, false, None),
            // The person's own computers (T-1612): linking, releasing and
            // taking a ticket's agent from one to another.
            TeamMintLink
            | TeamClaimLink { .. }
            | TeamConfirmLink { .. }
            | TeamReleaseSeatDevice { .. } => m(Action::Seat, true, None),
            ResolveSetup { ticket, .. } => m(Action::ResolveSetup, true, Some(*ticket)),
            SpawnSessionTakeover { ticket, .. } => m(Action::Seat, true, Some(*ticket)),
            TeamSignIn { .. }
            | TeamSignOut
            | RedeemCode { .. }
            | ShareBoard { .. }
            | UnshareBoard
            | MintInvite { .. }
            | RevokeMember { .. }
            | JoinBoard { .. }
            | LeaveBoard => m(Mutate, true, None),
            DuplicateTicket { id }
            | DuplicateTicketWithOptions { id, .. }
            | RenameTicket { id, .. }
            | DeleteTicket { id, .. }
            | SetWorkspace { id, .. }
            | SetTag { id, .. }
            | MergeTicket { id }
            | MergeToAgent { id, .. }
            | RestoreTicket { id }
            | ArchiveTicket { id }
            | UnarchiveTicket { id }
            | SnoozeTicket { id, .. }
            | SetManualMerge { id, .. }
            | SetTicketTier { id, .. } => m(Mutate, true, Some(*id)),
            // A cursor landing is not news for the feed, and neither is
            // walking off the page a raised hand was read on.
            SeenTicket { id } | LowerHand { id } | OpenedTicket { id } => {
                m(Mutate, false, Some(*id))
            }
            SendHandAnswers { ticket,.. } | RetryPromptDelivery {ticket,..} | RetryHandDelivery {ticket,..} | ResendHandAnswers {ticket,..} | CancelUndeliveredHandAnswers {ticket,..} => m(Mutate,false,Some(*ticket)),
            // A crown's proposal (T-1573): the person's at this machine.
            // A skip is a toggle, no news; Apply and Reject answer a receipt
            // and write their own feed lines.
            SetProposalSkips { ticket, .. }
            | ApplyProposal { ticket, .. }
            | RejectProposal { ticket, .. }
            | DismissProposal { ticket, .. }
            | UndoProposal { ticket, .. } => m(Action::ApplySetup, false, Some(*ticket)),
            ReadProposal { .. } | ReadHandText { .. } => m(Read, false, None),
            LowerHandById { ticket, .. } => m(Action::LowerHand, false, Some(*ticket)),
            // Chrome over the panes, not the board's history: the feed says
            // what the board did, and where the status line sits is neither.
            SetStatusLine { .. } | SetWornTheme { .. } => m(Mutate, false, None),
            // The daemon's reading schedule, never board state: a viewer of a
            // shared board reads their own quota like anyone (T-327); the tier
            // page's `agy models` refresh (T-1327) updates the machine's model
            // list cache the same way.
            SetUsageWants { .. } | RefreshUsage { .. } | RefreshAgyModels => m(Read, false, None),
            // A standing warning's re-check (T-2177): the daemon's reading
            // schedule too, but never a viewer's, a phone's or a rule's.
            RecheckWarning { .. } => m(Action::RecheckWarning, false, None),
            // The ticket, never the text: the feed records that the user
            // asked, not what they asked.
            PromptSession { ticket, .. }
            | PromptSessionBound { ticket, .. }
            | SetSessionTier { ticket, .. }
            | TakeQueuedAsk { ticket }
            | ConfirmQueuedAsk { ticket, .. }
            | SendQueuedAsk { ticket, .. }
            | DropQueuedAsk { ticket, .. }
            | SpawnSession { ticket, .. }
            | StartHelper { ticket, .. }
            | SaveNoteWithAttachments { ticket, .. }
            | WriteNote { ticket, .. }
            | NoteToAgent { ticket, .. } => m(Mutate, true, Some(*ticket)),
            // A column's worth of tickets: `subject` names one, so the
            // handler writes the feed itself — a line per ticket delivered,
            // the way the ask queue does.
            // The offer's X is the same: a row per ticket archived (T-481).
            PromptColumn { .. } | ArchiveAll => m(Mutate, false, None),
            AttachExternal { ticket, .. } | ResumeExternal { ticket, .. } => {
                m(Mutate, true, *ticket)
            }
            ForgetTag { .. }
            | RegisterTag { .. }
            | RenameTag { .. }
            | SetTagColor { .. }
            | MoveTag { .. }
            | ReloadShellEnv { .. }
            | RestartServer
            | GitFetch
            | SetAutomation { .. }
            // Board-wide settings a person took a gesture to change — the
            // feed is where "who turned the agent tools off" and "who turned
            // the brief on" get answered later.
            | SetMcpTools { .. }
            | SetAgentProvider { .. }
            | SaveTier { .. }
            | DeleteTier { .. }
            | MoveTier { .. }
            | SetDefaultTier { .. }
            | SetCrownBudget { .. }
            | SetMergeInto { .. }
            | PromoteMain
            | ApplySetup { .. }
            | SetBoardWorkspace { .. }
            | AckSharedFolder
            | SetCrownArchives { .. }
            | SetCrownWatches { .. }
            | SetCrownContext { .. }
            | SetCrownCost { .. }
            | SetCrownSamples { .. }
            | SetCrownProposes { .. }
            | SetReviewedPrs { .. }
            | SetSystemPrompt { .. }
            | SetFollowUpMode { .. }
            | SetDefaultColumn { .. }
            | SetAgentPrompt { .. }
            | SaveHelper { .. }
            | DeleteHelper { .. }
            | SetBackgroundTaskNotice { .. }
            | IgnoreBriefOffer
            | CreateCrownDoc { .. }
            | WriteCrownDoc { .. }
            // The column lifecycle (T-117): a person's gesture, and the feed
            // is where "who renamed TODO" gets answered.
            | AddColumn { .. }
            | RenameColumn { .. }
            | DeleteColumn { .. }
            | ReorderColumn { .. }
            | SetColumnSettings { .. }
            | SortColumn { .. }
            | KillSession { .. }
            | ResumeSession { .. }
            | SleepSession { .. }
            | SleepSessionChecked { .. }
            | WakeSession { .. }
            | ReclaimAll => m(Mutate, true, None),
            AcceptTrust { ticket, .. } | ReviewPlan { ticket, .. } => m(Mutate, true, Some(*ticket)),
            CloseTerminal { ticket, .. } => m(Action::CloseTerminal, true, Some(*ticket)),
            SetPrAside { ticket, .. } => m(Action::SetPrAside, true, Some(*ticket)),
            // Moves are recorded by `place_ticket` itself, with the mover;
            // the rest are session plumbing the feed does not narrate.
            MoveTicket { .. }
            | FocusStart { .. }
            | FocusEnd { .. }
            | OpenTerminal { .. }
            | TerminalEnd
            | GatePassed
            | Shutdown
            | ShutdownParking { .. }
            | AgentMoveTicket { .. }
            // Logged by `handle_agent` with the agent as actor.
            | AgentWriteNote { .. }
            | AgentWriteNoteGuarded { .. }
            | AgentEditNote { .. }
            | AgentCreateTicket { .. }
            | AgentTagTicket { .. }
            | AgentRenameTicket { .. }
            | AgentSetWorkspace { .. }
            | AgentArchiveTicket { .. }
            | AgentStartTicket { .. }
            | AgentRequestCloseShell { .. }
            | AgentSleepTicket { .. }
            | AgentHelper { .. }
            | AgentWatchTicket { .. }
            | AgentHoldTicket { .. }
            | AgentProposeChange { .. }
            | AgentMergeTicket { .. }
            | AgentAskTicket { .. }
            | AgentAskBoard { .. }
            | AgentAnswerAssistant { .. }
            | AgentAnswerTicket { .. }
            | AgentAcceptPlan { .. }
            | AgentRevisePlan { .. }
            | AgentDenyPermission { .. }
            | AgentRaiseHand { .. }
            | AgentHand { .. }
            | AgentHandDetail { .. }
            | AgentLowerHand { .. } => m(Mutate, false, None),
        }
    }
}

#[cfg(test)]
mod frozen_fields;

#[cfg(test)]
mod meta_tests {
    use super::*;

    #[test]
    fn duplicate_options_cannot_read_as_a_legacy_copy() {
        #[derive(Deserialize)]
        #[serde(tag = "cmd", rename_all = "snake_case")]
        enum OldCommand {
            DuplicateTicket { id: ulid::Ulid },
        }
        let id = ulid::Ulid::new();
        let legacy = serde_json::to_value(Command::DuplicateTicket { id }).unwrap();
        let OldCommand::DuplicateTicket { id: source } = serde_json::from_value(legacy).unwrap();
        assert_eq!(source, id);
        let cmd = Command::DuplicateTicketWithOptions {
            id,
            title: "New name".into(),
            notes: false,
            worktree: true,
        };
        assert_eq!(cmd.meta().subject, Some(id));
        assert_eq!(cmd.meta().action, Action::Mutate);
        assert!(cmd.meta().logged);
        let wire = serde_json::to_value(cmd).unwrap();
        assert_eq!(wire["cmd"], "duplicate_ticket_with_options");
        assert!(serde_json::from_value::<OldCommand>(wire).is_err());
    }

    /// T-943: a plan sent back with words must never read as an accept to a
    /// daemon from before it. That daemon's `Command`, frozen here as far as
    /// the plan goes, ignores a field it does not know, so a `change` riding
    /// `agent_accept_plan` would be accepted; `agent_revise_plan` is a
    /// command it has no variant for, which its envelope refuses.
    #[test]
    fn a_plan_sent_back_never_reads_as_an_accept_to_an_older_daemon() {
        #[derive(Debug, Deserialize)]
        #[serde(tag = "cmd", rename_all = "snake_case")]
        #[allow(dead_code)]
        enum OldCommand {
            AgentAcceptPlan {
                key: String,
                #[serde(default)]
                seen: Option<String>,
                request: String,
            },
        }
        let revise = Command::AgentRevisePlan {
            key: "T-1".into(),
            seen: Some("s".into()),
            request: "toolu_1".into(),
            text: "Use echo, not Write.".into(),
        };
        let wire = serde_json::to_value(&revise).unwrap();
        assert_eq!(wire["cmd"], "agent_revise_plan");
        assert!(serde_json::from_value::<OldCommand>(wire).is_err(), "an old reader refuses it");
        // The hole the separate command closes: the same words as a field.
        let mut accept = serde_json::to_value(Command::AgentAcceptPlan {
            key: "T-1".into(),
            seen: Some("s".into()),
            request: "toolu_1".into(),
        })
        .unwrap();
        accept["change"] = serde_json::json!("Use echo, not Write.");
        assert!(matches!(
            serde_json::from_value::<OldCommand>(accept),
            Ok(OldCommand::AgentAcceptPlan { .. })
        ));
    }

    #[test]
    fn a_boards_other_shell_is_a_difference_only_where_both_sides_say() {
        let daemon = |shell: &str| ShellEnvStatus { shell: shell.into(), ..Default::default() };
        assert!(daemon("/bin/bash").shell_differs(Some("/bin/zsh")));
        assert!(!daemon("/bin/zsh").shell_differs(Some("/bin/zsh")));
        assert!(!daemon("").shell_differs(Some("/bin/zsh")), "an older daemon does not say");
        assert!(!daemon("/bin/zsh").shell_differs(None), "a board with no $SHELL");
        assert!(!daemon("/bin/zsh").shell_differs(Some("")));
        // The reload a board of this build sends is one an older daemon reads,
        // and an older board's is one this daemon reads.
        let old: Command = serde_json::from_str(r#"{"cmd":"reload_shell_env"}"#).unwrap();
        assert!(matches!(old, Command::ReloadShellEnv { shell: None }));
        let wire = serde_json::to_string(&Command::ReloadShellEnv { shell: None }).unwrap();
        assert_eq!(wire, r#"{"cmd":"reload_shell_env"}"#);
    }

    #[test]
    fn the_feed_name_is_the_wire_name() {
        let c = Command::CreateTicket {
            column: "a".into(),
            title: "b".into(),
            workspace: None,
            tier: None,
        };
        assert_eq!(c.wire_name(), "create_ticket");
        assert_eq!(Command::ReloadShellEnv { shell: None }.wire_name(), "reload_shell_env");
        assert_eq!(Command::RestartServer.wire_name(), "restart_server");
    }

    /// T-601: the three levels' words are the tool's, the feed's and the
    /// wire's, and an older sender's missing level is the queue's.
    #[test]
    fn deliver_words_round_trip_and_default_to_idle() {
        for d in Deliver::ALL {
            assert_eq!(Deliver::from_word(d.word()), Some(d));
            assert_eq!(serde_json::to_string(&d).unwrap(), format!("\"{}\"", d.word()));
        }
        assert_eq!(Deliver::from_word("soon"), None);
        assert_eq!(Deliver::default(), Deliver::Idle);
        assert!(!Deliver::Idle.at_once() && Deliver::Now.at_once());
        assert!(Deliver::Immediately.at_once());
        let ask: Command =
            serde_json::from_str(r#"{"cmd":"agent_ask_ticket","key":"T-1","text":"x"}"#).unwrap();
        assert!(matches!(ask, Command::AgentAskTicket { deliver: Deliver::Idle, .. }), "{ask:?}");
        assert_eq!(AskRoad::SentImmediately.word(), "sent_immediately");
    }

    #[test]
    fn routine_reads_are_unlogged() {
        assert_eq!(
            Command::Snapshot.meta(),
            Meta { action: Action::Read, logged: false, subject: None }
        );
        assert!(!Command::ShellCapture { session: uuid::Uuid::nil() }.meta().logged);
        let id = ulid::Ulid::new();
        assert!(!Command::TerminalCapture { ticket: id }.meta().logged);
        assert_eq!(
            Command::CloseTerminal { ticket: id, pane_key: "1:%1".into() }.meta(),
            Meta { action: Action::CloseTerminal, logged: true, subject: Some(id) }
        );
        let m = Command::PromptSession {
            ticket: id,
            text: "x".into(),
            queued: false,
            immediately: false,
            accept_plan: false,
            plan: false,
            tier: None,
            recipient: None,
            resend: false,
            uploads: Vec::new(),
        }
        .meta();
        assert_eq!(m, Meta { action: Action::Mutate, logged: true, subject: Some(id) });
        // A column's ask names no single ticket, so the handler logs per
        // ticket itself (T-378) and the chokepoint logs nothing.
        let m = Command::PromptColumn {
            requests: Default::default(),
            column: "TODO".into(),
            text: "x".into(),
            queued: true,
            accept_plan: false,
        }
        .meta();
        assert_eq!(m, Meta { action: Action::Mutate, logged: false, subject: None });
    }

    /// The two board-ask answers share one struct and keep their bytes
    /// (T-875): the receipt's fields sit beside `board`, flat, as when each
    /// variant spelled its own.
    #[test]
    fn board_ask_answers_keep_their_bytes() {
        let asked = PeerAnswer { road: AskRoad::Queued, crown: "T-1".into(), reply: true };
        let peer = serde_json::to_string(&Response::PeerAsked(asked.clone())).unwrap();
        assert_eq!(peer, r#"{"resp":"peer_asked","road":"queued","crown":"T-1","reply":true}"#);
        let mine = Response::AgentAskedBoard { board: "web".into(), asked };
        let line = serde_json::to_string(&mine).unwrap();
        assert_eq!(
            line,
            r#"{"resp":"agent_asked_board","board":"web","road":"queued","crown":"T-1","reply":true}"#
        );
        // An older daemon's answer without `reply` still reads.
        let bare = r#"{"resp":"peer_asked","road":"held_for_person","crown":"T-2"}"#;
        let Response::PeerAsked(p) = serde_json::from_str(bare).unwrap() else { panic!() };
        assert_eq!((p.road, p.reply), (AskRoad::HeldForPerson, false));
        let back: Response = serde_json::from_str(&line).unwrap();
        let Response::AgentAskedBoard { board, asked } = back else { panic!() };
        assert_eq!((board.as_str(), asked.crown.as_str(), asked.reply), ("web", "T-1", true));

        // An older daemon's ask carries no id (T-2078).
        let bare = r#"{"cmd":"peer_ask","crown_key":"T-1","crown_title":"x","text":"y"}"#;
        let ask: Command = serde_json::from_str(bare).unwrap();
        assert!(matches!(ask, Command::PeerAsk { ask: None, .. }));
        assert_eq!(serde_json::to_string(&ask).unwrap(), bare);

        let uncertain = Response::AgentBoardAskUnknown {
            board: "web".into(),
            reply: false,
            reason: "closed the connection without answering".into(),
            detail: "the ask was written before the connection closed".into(),
        };
        let wire = serde_json::to_string(&uncertain).unwrap();
        let parsed: Response = serde_json::from_str(&wire).unwrap();
        let Response::AgentBoardAskUnknown { board, reply, reason, detail } = parsed else {
            panic!("unexpected response: {parsed:?}");
        };
        assert_eq!(
            (board.as_str(), reply, reason.as_str(), detail.as_str()),
            (
                "web",
                false,
                "closed the connection without answering",
                "the ask was written before the connection closed",
            )
        );
        let touch: TouchAction = serde_json::from_str(r#""uncertain""#).unwrap();
        assert_eq!(touch, TouchAction::Uncertain);
    }

    /// The column ask's receipt from a daemon that knows fewer of its
    /// fields still parses: every count defaults to zero (T-378).
    #[test]
    fn a_bare_asked_receipt_reads_as_all_zero() {
        let r: Response = serde_json::from_str(r#"{"resp":"asked"}"#).unwrap();
        let Response::Asked { sent, woke, started, queued, skipped, failed, accepts } = r else {
            panic!("not asked: {r:?}");
        };
        assert_eq!((sent, woke, started, queued, skipped, failed, accepts), (0, 0, 0, 0, 0, 0, 0));
    }
}

/// What the person can do after a failed attempt to open a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FocusUnavailableReason {
    Ended,
    TryAgain,
    #[serde(other)]
    CannotOpen,
}

impl FocusUnavailableReason {
    pub fn message(self) -> &'static str {
        match self {
            Self::Ended => "This session has ended.",
            Self::TryAgain => "Couldn’t open this session yet. Try again in a moment.",
            Self::CannotOpen => "This session can’t be opened here.",
        }
    }
}

// `Board` is the snapshot — the whole board, its bindings and what the
// daemon owes — and it is the one variant a client holds; every other reply
// is a receipt. Boxing it to please the lint would put a heap hop on the road
// every event takes and change nothing on the wire.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "resp", rename_all = "snake_case")]
pub enum Response {
    StoppedWithPark {
        parked: usize,
        running: usize,
        pending: usize,
    },
    /// Interim, only for a local focus_v1 reader. Keep reading for the
    /// final response on this same request.
    FocusRepairing,
    FocusUnavailable {
        reason: FocusUnavailableReason,
    },
    ShellOutput {
        output: ShellOutput,
    },
    /// `sample_agent`'s reading (T-973).
    AgentSample {
        sample: AgentSampleView,
    },
    TerminalOutput {
        text: String,
        truncated: bool,
    },
    Mesophon {
        info: crate::mesophon::Info,
    },
    /// Every field added here after `daemon_pid` MUST be `#[serde(default)]`.
    /// The TUI's reader thread drops a line it cannot deserialize, so a
    /// required field would turn "an older daemon answered" into a silent
    /// 10 s response timeout — a refusal to launch on exactly the version
    /// skew these fields exist to detect.
    Hello {
        version: u32,
        daemon_pid: u32,
        /// This connection checks the optional original recipient on prompt_session.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        bound_prompts: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        presence_token: Option<uuid::Uuid>,
        /// The daemon's own CARGO_PKG_VERSION (docs/02 §5.2's `server_build`).
        /// Empty = a daemon predating this field.
        #[serde(default)]
        build: String,
        /// (mtime_ms, len) of the daemon's executable, captured at startup.
        /// `None` = unknown; callers must read that as "unknown", never as
        /// "changed" (D26 fails closed).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exe_stamp: Option<ExeStamp>,
        /// True only for a daemon mesimon spawned detached. A human's
        /// foreground `mesimon daemon --repo` is never restarted under them.
        #[serde(default)]
        detached: bool,
        /// The repository this daemon serves, canonical (T-733): what the
        /// board picker lists for each daemon it finds on the machine.
        /// Empty from an older daemon.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        repo_root: String,
        /// The key of the ticket wearing this board's crown, if one does
        /// (T-733): the picker says whether an ask there has a taker.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        crown: Option<String>,
        /// Whether a terminal has this board open now (T-2133): one that does
        /// starts the daemon again within seconds, so `mesimon clean` stops
        /// for it. `None` from an older daemon.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        board_open: Option<bool>,
    },
    Ok,
    /// CreateTicket's receipt: the minted id, so the client can select it.
    /// A mint never starts an agent (T-499 removed the column's `auto_run`);
    /// an older daemon's `started` is ignored on the way in.
    Created {
        id: ulid::Ulid,
    },
    /// Durable import acceptance. Exact retries retain the original identity,
    /// including after the ticket was deleted; `created` is false on replay.
    Imported {
        id: ulid::Ulid,
        key: String,
        created: bool,
    },
    Spawned {
        id: uuid::Uuid,
        /// The spawn started a NEW conversation where a resume was asked for,
        /// because the record had none to come back to. Defaulted rather than
        /// required: an added field is the only safe way to grow this enum —
        /// a client that cannot parse a `Response` line DROPS it and then
        /// waits forever for a reply that already came (see `Notice::kind`).
        #[serde(default)]
        fresh: bool,
    },
    /// The words removed by TakeQueuedAsk.
    PromptTakenBack {
        text: String,
    },
    /// PromptSession's receipt when the words wait for idle or the checkout.
    /// Only a client that sent `queued: true` can receive it.
    Queued {
        #[serde(default)]
        behind: Vec<String>,
        /// The keys in `behind` whose agent stopped on a question (T-565),
        /// as `Pending::asking` reads them.
        #[serde(default)]
        asking: Vec<String>,
        /// The ask parked HELD: its agent is on a question, so the words
        /// wait for a person's send (T-565); the card's word for why.
        #[serde(default)]
        held: Option<String>,
        /// As `Pending::behind_helper` reads it (T-2114).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        behind_helper: bool,
    },
    /// ReclaimAll's receipt: how many actually slept, and why others did not.
    Reclaimed {
        slept: usize,
        skipped: usize,
    },
    /// ArchiveAll's receipt: the honest split (skipped = woke since pricing).
    Archived {
        archived: usize,
        skipped: usize,
    },
    /// PromptColumn's receipt (T-378), per seat: pasted into a pane now,
    /// a parked agent woken with the words held, an empty seat started on
    /// them (T-405), parked in the ask queue, skipped, or refused on the way
    /// (a paste that failed, a spawn the PTY budget turned down). `skipped`
    /// is an adopted external session, or — under a BLANK ask, which only an
    /// empty seat can take — a seat that already has its agent. Every field
    /// defaulted so a client one build behind still reads the line.
    Asked {
        #[serde(default)]
        sent: usize,
        #[serde(default)]
        woke: usize,
        #[serde(default)]
        started: usize,
        #[serde(default)]
        queued: usize,
        #[serde(default)]
        skipped: usize,
        #[serde(default)]
        failed: usize,
        /// Parked to accept a plan (T-429): pressed this tick or waiting on
        /// the checkout, which the cards tell apart.
        #[serde(default)]
        accepts: usize,
    },
    Board {
        board: Board,
        /// Total archived tickets, including any still on the snapshot for
        /// an open pane. Older daemons omit the count and carry every ticket.
        #[serde(default)]
        archived: usize,
        /// Equality token for archived key lookups, including misses. Older
        /// daemons supply no token. Never compare across connections.
        #[serde(default)]
        archive_generation: Option<u64>,
        grace: Vec<GraceItem>,
        #[serde(default)]
        external: Vec<ExternalItem>,
        /// An external census is running off the writer thread (T-437):
        /// `external` is the previous answer until it lands and a
        /// `BoardChanged` follows. Absent from an older daemon parses as
        /// not scanning — that daemon answered `RescanExternal` inline.
        #[serde(default)]
        external_scanning: bool,
        #[serde(default)]
        resources: Resources,
        /// Per-ticket worktree bindings (M4). Serde-additive: absent from an
        /// older daemon parses as empty.
        #[serde(default)]
        worktrees: Vec<WorktreeItem>,
        /// Standing advisories about persisted state — a quarantined file, a
        /// file newer than this build. Serde-additive: absent from an older
        /// daemon parses as empty.
        #[serde(default)]
        notices: Vec<Notice>,
        /// The re-checks a person asked for (T-2177), each until a while
        /// after it settles. Absent from an older daemon: none.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        rechecks: Vec<Recheck>,
        /// What the user's shell environment is doing (see [`ShellEnvStatus`]).
        /// Serde-additive: absent from an older daemon parses as "fresh and
        /// empty", which shows no offer — the right way to fail.
        #[serde(default)]
        shell_env: ShellEnvStatus,
        /// How the daemon's `agy models` read stands (T-1327): whether a
        /// worker is reading it right now, and why the last read failed when
        /// it did. Absent from an older daemon parses as idle.
        #[serde(default, skip_serializing_if = "AgyModelsStatus::is_idle")]
        agy_models: AgyModelsStatus,
        /// Where the checkout the board sits in stands against its upstream
        /// (see [`RepoGit`]). Serde-additive: absent from an older daemon parses
        /// as "not sampled", which draws nothing.
        #[serde(default)]
        git: RepoGit,
        /// What mesimon will do next, per ticket (see [`Pending`]): a queued
        /// ask, a merge the train will make, a rebase it will ask for. Absent
        /// from an older daemon parses as nothing owed.
        #[serde(default)]
        pending: Vec<Pending>,
        /// Whether the merge train is ARMED (a connection holds it), and what
        /// it has asked. Absent from an older daemon parses as off.
        #[serde(default)]
        automation: AutomationStatus,
        /// Whether the repo's `CLAUDE.md` already tells a session to read its
        /// ticket (see [`ClaudeMdStatus`]). Absent from an older daemon parses
        /// as "not sampled", where `present: false` would offer — so the
        /// TUI reads `path` being empty as "no answer yet" and offers nothing.
        #[serde(default)]
        claude_md: ClaudeMdStatus,
        /// Board sharing (T-215): who this device is, whether this board is
        /// shared and how the sync stands. Absent from an older daemon parses
        /// as "not signed in", which offers sign-in and nothing else.
        #[serde(default)]
        team: crate::team::TeamInfo,
        #[serde(default)]
        mesophon: crate::mesophon::Info,
        /// The user's own `permissions.defaultMode`, what a column's
        /// `claude_mode: inherit` resolves to (T-117) — so the dialog can
        /// say `inherit (auto)`. Absent: unknown or unset.
        #[serde(default)]
        claude_default_mode: Option<String>,
        /// Where the daemon holds the tmux status line (T-264, see
        /// [`Command::SetStatusLine`]): the TUI pushes its preference when
        /// this disagrees. Absent from an older daemon parses as bottom.
        #[serde(default)]
        status_top: bool,
        /// The theme the daemon last heard the terminal wear (T-1208, see
        /// [`Command::SetWornTheme`]): the TUI pushes its own when this
        /// disagrees. Absent from an older daemon, or before any push.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        worn_theme: Option<String>,
        /// The `!` terminals alive on the private server (T-366): one per
        /// directory, named by ticket. What the ticket page's ghost row and
        /// the card's spinner read; none of it is persisted, the panes are
        /// the record. Absent from an older daemon parses as none.
        #[serde(default)]
        terminals: Vec<TerminalItem>,
        /// The crown's edits of the last ten seconds (T-411), for the board
        /// to light the touched cards as they happen. Absent from an older
        /// daemon parses as none.
        #[serde(default)]
        crown_touches: Vec<CrownTouch>,
        /// The last words the crown sent each ticket's agent, and the last
        /// news the crown was woken with (T-783), for the receiving card's
        /// line under its title. Absent from an older daemon parses as none.
        #[serde(default)]
        crown_said: Vec<CrownSaid>,
        /// The machine's agent tiers (T-443), `tiers.toml` as this daemon
        /// last read it — the layer under `board.tiers`. Absent from an older
        /// daemon parses as none, which resolves every ticket to `claude`.
        #[serde(default)]
        machine_tiers: MachineTiers,
        /// Subscription quota per provider (T-327), the machine's one reading
        /// as this daemon holds it. Absent from an older daemon parses as
        /// nothing read and nothing wanted, which draws no line.
        #[serde(default)]
        usage: crate::usage::Usage,
        /// Board-wide rolling estimates, including archived tickets. Older daemons
        /// send all cost rows and the client sums them locally.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        board_cost: Option<crate::cost::BoardCost>,
        /// What each snapshot ticket's agents have spent (T-327): tokens off their
        /// transcripts, priced at the API list price where this build knows
        /// the model. An estimate, and the board says so. Absent from an
        /// older daemon parses as none.
        #[serde(default)]
        costs: Vec<crate::cost::TicketCost>,
        /// Each ticket's pull requests as the forge last said (T-739),
        /// newest first per ticket; empty with no forge or nothing bound.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        prs: Vec<PrItem>,
        #[serde(default)]
        forge: ForgeStatus,
        /// The boards this one reaches (T-733), as the machine's `links.toml`
        /// pairs them with this repository: what the header names and the
        /// Settings row lists. Absent from an older daemon parses as none.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        links: Vec<LinkView>,
        /// Words that went to or came from a linked board in the last ten
        /// seconds (T-733), for the header's bolt and its lit word. Absent
        /// from an older daemon parses as none.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        board_touches: Vec<BoardTouch>,
        /// Present, non-empty user-authored `CROWN.md` files (global then
        /// board, T-1515). Absent from an older daemon parses as none.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        crown_docs: Vec<CrownDocMeta>,
        /// This daemon is stopping to restart on the binary at its path, as
        /// a person asked from their paired device (T-1994): a board on it
        /// takes its own `U` road, without asking the daemon to stop again.
        /// Absent from an older daemon parses as false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        restarting: bool,
    },
    /// SpawnSession on a worktree ticket that is not provisioned yet: the
    /// worktree is being created off-thread; a BoardChanged follows when the
    /// session actually spawns.
    Provisioning,
    /// Only the local caller that began this attempt receives its receipt.
    SetupPending {
        ticket: ulid::Ulid,
        attempt: ulid::Ulid,
    },
    /// MergeTicket's receipt. `notified` (T-613): the merge delivered the
    /// merged notice to the ticket's agent in the same step — a worker the
    /// crown started, with the merged-notice pref on — so the `m` flow has
    /// no second press to offer. Absent from an older daemon: not told.
    Merge {
        outcome: MergeOutcome,
        detail: String,
        #[serde(default)]
        notified: bool,
    },
    /// Result of the person's integration-branch promotion action.
    Promotion {
        outcome: PromotionOutcome,
        detail: String,
    },
    /// argv the client should exec for the focus handover.
    Attach {
        argv: Vec<String>,
    },
    Gate {
        passed: bool,
        attach_argv: Option<Vec<String>>,
    },
    Err {
        message: String,
    },
    /// A refusal the same command sent again with `confirm: true` overrides
    /// (T-687): a resume onto a conversation another process holds, or onto
    /// a Codex record whose cleanup is unverified. Only `ResumeSession` and
    /// `ResumeExternal` answer it, and the TUI arms its second press on this
    /// variant alone, never on the message's words. A wake or a prompt that
    /// resumes on the way carries no `confirm`, so those roads turn it into
    /// a plain `Err` before it leaves the daemon.
    NeedsConfirm {
        message: String,
    },
    /// DiffList's answer: the stable file list plus display-only in-flight
    /// flags. `branch_oid` is the live tip at serve time; on a checkout
    /// target it is empty and `base_oid` is the HEAD the diff was taken
    /// against.
    DiffList {
        branch: String,
        base_oid: String,
        branch_oid: String,
        files: Vec<crate::diff::FileEntry>,
        /// false = evicted: no worktree directory, so no dirty/untracked
        /// flags and no `!` shell — the diff itself still renders from the
        /// object store. Always true on a checkout target, which IS the
        /// working tree; whether `!` is offered there is the TUI's to say.
        #[serde(default)]
        worktree_present: bool,
    },
    DiffFile {
        file: crate::diff::FileDiff,
    },
    /// PaneTail's answer: oldest line first, ready to draw in that order.
    /// Bounded daemon-side; the client still sanitizes, because a pane holds
    /// whatever a command decided to print. `cols` is the pane's width in
    /// cells (T-506), 0 when unknown — an older daemon, or tmux not saying.
    PaneTail {
        lines: Vec<String>,
        #[serde(default)]
        cols: u16,
    },
    /// FocusQuiet's answer: how long the client attached to the focused
    /// pane has been silent.
    ///
    /// `None` is every way of not knowing — nothing focused, the session
    /// gone, nobody attached, tmux unable to say — and it is deliberately
    /// the same answer as "away". No evidence reads as absent everywhere in
    /// this feature (`core::notify::Presence`), because the failure that
    /// makes it look broken is the silent one.
    FocusQuiet {
        #[serde(default)]
        quiet_ms: Option<u64>,
    },
    /// AgentGetTicket's answer.
    AgentTicket {
        ticket: AgentTicketView,
    },
    /// AgentListBoard's answer.
    AgentBoard {
        board: AgentBoardView,
    },
    CostHistory {
        ticket: ulid::Ulid,
        total: Option<crate::cost::TicketCost>,
        hours: Vec<crate::cost::CostHour>,
    },
    /// `TicketCostWindows`' answer: the spans it counted, and one row per
    /// ticket the ledger knows, a cost per span in the same order. A ticket
    /// with nothing counted in any span has no row.
    CostWindows {
        #[serde(default)]
        spans: Vec<crate::cost::HourSpan>,
        #[serde(default)]
        rows: Vec<crate::cost::TicketWindows>,
    },
    /// The records and details for a single ticket, read on demand.
    Sessions {
        sessions: Vec<crate::board::SessionRecord>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cost: Option<crate::cost::TicketCost>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        worktree: Option<WorktreeItem>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pr_repository: Option<PrRepository>,
    },
    /// `ArrivalWait`'s answer: the `held:` line's words, or nothing to say.
    ArrivalWait {
        ticket: ulid::Ulid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        words: Option<String>,
    },
    /// ArchivedTickets' answer: every archived ticket, newest archive first.
    Tickets {
        tickets: Vec<crate::board::Ticket>,
        /// The picker searches PRs across every archived ticket in the list.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        prs: Vec<PrItem>,
    },
    PrPreview {
        preview: PrPreview,
    },
    /// ResolveTicketKeys' answer (T-1584): the archived tickets found.
    TicketKeys {
        found: Vec<KeyedTicket>,
        /// Stamp even an empty reply. A lookup can see a temporary
        /// restore between two snapshots of the same archive.
        #[serde(default)]
        archive_generation: Option<u64>,
    },
    /// ReadNote / AgentReadNote's answer: the body and its metadata.
    Note {
        text: String,
        meta: crate::board::NoteMeta,
    },
    /// ReadCrownDoc's answer (T-1515): the live file's body and metadata.
    CrownDoc {
        meta: CrownDocMeta,
        text: String,
        /// The file as the daemon reads it, where that is not `text` with
        /// one final newline (a trailing blank line, a blank file, no final
        /// newline): a setup proposal is read against it (T-1836).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        disk: Option<String>,
    },
    /// WriteCrownDoc's receipt (T-1515): whether blank text unlinked the file,
    /// and the fresh metadata when written.
    CrownDocWritten {
        scope: CrownScope,
        #[serde(default)]
        deleted: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        meta: Option<CrownDocMeta>,
    },
    /// ReadNotes' answer (T-882): the bodies it could read, each with the
    /// `rev` the caller keys its cache on.
    Notes {
        notes: Vec<NoteBody>,
    },
    FileAttachment {
        name: String,
        #[serde(default)]
        mime_type: crate::attachment::FileType,
        bytes: usize,
        path: std::path::PathBuf,
        #[serde(skip_serializing_if = "Option::is_none")]
        part: Option<crate::attachment::FilePart>,
    },
    /// Receipt for one accepted upload chunk, including the first minted ID.
    AttachmentUploaded {
        upload: ulid::Ulid,
    },
    Attachment {
        meta: crate::attachment::Attachment,
        data: String,
    },
    /// WriteNote / AgentWriteNote's receipt: the note's id (minted on a
    /// create), or `None` when blank text deleted it.
    NoteWritten {
        #[serde(default)]
        note: Option<ulid::Ulid>,
    },
    /// An agent's note write includes the revision stamp after the write.
    AgentNoteWritten {
        note: Option<ulid::Ulid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seen: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rev: Option<String>,
    },
    /// The fields changed by a crown edit, and the resulting ticket stamp.
    AgentTicketUpdated {
        key: String,
        seen: String,
        change: AgentTicketChange,
    },
    /// AgentMoveTicket's receipt: where the ticket actually ended up.
    AgentMoved {
        column: String,
        #[serde(default)]
        board_version: u64,
        /// True when the key had already been used and the stored result was
        /// replayed instead of moving again.
        #[serde(default)]
        replayed: bool,
        /// The target's fresh `seen` stamp after a keyed move (T-411), so the
        /// next edit needs no second read. Absent on an own-ticket move.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seen: Option<String>,
    },
    /// AgentProposeChange's receipt (T-1573): the hand the proposal rides on
    /// (its id and revision), `opened`, `already_open` or `renewed`, each
    /// change in the crown's own terms, and those it named that are already
    /// so and were left out. Nothing was written but the proposal.
    AgentProposed {
        id: String,
        revision: u64,
        status: String,
        changes: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        already: Vec<String>,
        #[serde(default)]
        board_version: u64,
    },
    /// ReadProposal's answer (T-1573): the proposal's body as this computer
    /// keeps it, the hand's revision it belongs to, and the changes new in
    /// that revision (0-based), for the screen to mark.
    /// ReadHandText's answer (T-1884). `kept` is false where the hand had
    /// detail this computer no longer holds or never held (an earlier
    /// version, an old closed hand, a hand synced from another computer):
    /// then `detail` and `command` are empty and `detail_bytes` says how
    /// much there was.
    HandText {
        ticket: ulid::Ulid,
        hand: String,
        revision: u64,
        why: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        detail: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        command: String,
        #[serde(default)]
        detail_bytes: u64,
        #[serde(default)]
        kept: bool,
    },
    Proposal {
        ticket: ulid::Ulid,
        hand: String,
        revision: u64,
        proposal: crate::proposal::Proposal,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        new: Vec<usize>,
    },
    /// AgentCreateTicket's receipt: the new ticket's key (what an agent
    /// addresses a ticket by) and where it landed.
    AgentCreated {
        key: String,
        column: String,
        #[serde(default)]
        board_version: u64,
        /// True when the key had already been used and the first receipt
        /// was replayed instead of minting a second ticket.
        #[serde(default)]
        replayed: bool,
        /// The workspace the ticket was filed with (T-583), as
        /// `get_ticket` spells it.
        #[serde(default)]
        workspace: String,
        /// The new ticket's `seen` stamp on the crown's filing (T-1072), so
        /// its `start_agent` needs no read first. A replay hands back the
        /// first answer's, which the next write's check judges as it stands.
        /// Absent on a worker's filing and from a daemon before it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seen: Option<String>,
    },
    /// AgentTagTicket's receipt: what the ticket wears now, and the tag on
    /// the same axis that was taken off to make room, when there was one.
    AgentTagged {
        tags: Vec<AgentTagView>,
        #[serde(default)]
        replaced: Option<String>,
        #[serde(default)]
        board_version: u64,
        /// The target's fresh `seen` stamp after a keyed tag (T-411).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seen: Option<String>,
    },
    /// AgentRaiseHand's receipt: the words as the board kept them (scrubbed
    /// and capped, so a long line comes back short) and when they go away.
    AgentRaised {
        reason: String,
        #[serde(default)]
        board_version: u64,
    },
    /// `AgentHand`'s receipt (phase 1): the hand's id, the words as kept,
    /// `opened`, `already_open` or `replaced`, whole seconds since it was
    /// raised, this session's open count on the ticket and how long it stays.
    HandReceipt {
        #[serde(flatten)]
        receipt: crate::person_hand::HandReceipt,
    },
    AgentHandReceipt {
        id: String,
        reason: String,
        status: String,
        age_secs: u64,
        open_count: u64,
        stays: String,
        #[serde(default)]
        board_version: u64,
    },
    /// `AgentLowerHand`'s receipt: the hand withdrawn and this session's
    /// open count after it.
    AgentHandWithdrawn {
        id: String,
        status: String,
        open_count: u64,
    },
    /// ModNext's answer (T-574): every frame queued for the session, oldest
    /// first, as plain JSON — the bridge prints them without reading them,
    /// so an older bridge carries a kind a newer daemon added.
    ModFrames {
        frames: Vec<serde_json::Value>,
    },
    /// ModPing's answer: the mod's pong came back, `ms` after the ping was
    /// queued.
    ModPonged {
        ms: u64,
    },
    /// AgentStartTicket's receipt (T-412): which ticket, whether a session
    /// is running now (`false` while a worktree provisions — the start is
    /// accepted, parked and replays on ready; a refusal is `Err`, never this),
    /// and how many seats the budget still has after this one, a parked
    /// start's included. The shim renders the bool as a word (T-466).
    AgentStarted {
        key: String,
        /// The helper it is about (T-2036), `reviewer ∙ astra`; absent for
        /// the ticket's own agent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        helper: Option<String>,
        session_started: bool,
        #[serde(default)]
        budget_left: u8,
        /// At capacity, the seats held and what frees one (T-1048).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        budget_about: Option<String>,
        /// The name of the tier the agent launched on — or will, once its
        /// worktree is cut (T-584). Empty from a daemon before the field.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        tier: String,
        /// The crown's own parked agent was woken rather than a new one
        /// started (T-583): the conversation is the one it parked.
        #[serde(default)]
        woken: bool,
        /// The workspace the agent runs in, `worktree` or
        /// `shared_checkout` (T-583).
        #[serde(default)]
        workspace: String,
        /// What words reach the agent once it is up (T-920): a wake
        /// resumes the conversation and submits nothing, so a crown that
        /// read `woken` as the work going on ended its turn on a worker
        /// idle at its prompt box. `None` from a daemon before the field.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<StartPrompt>,
        /// The target's fresh stamp (T-936), as `AgentPlanAccepted` hands
        /// back: the start moved it, and a `hold_ticket` right after the
        /// start need not read the ticket again for it. It moves again as
        /// the agent's state does.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seen: Option<String>,
    },
    /// AgentHoldTicket's receipt (T-919): the state the ticket is in now.
    /// `held` is the train hold as it stands and `by` whose it is (`crown`
    /// or `person`, empty when not held); `changed` is false where the
    /// ticket already stood as asked, which is no error. `merge` is who
    /// merges the branch from here and why, absent with no branch; `detail`
    /// the one sentence that says what the hold does and does not do from
    /// here; `seen` the target's fresh stamp. Every refusal is `Err`.
    AgentHeld {
        key: String,
        held: bool,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        by: String,
        changed: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        merge: Option<AgentMergeView>,
        detail: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seen: Option<String>,
    },
    /// AgentMergeTicket's receipt (T-613): the branch landed. `detail` is
    /// the merge's own words (`<branch> merged into <base>`), `notice` what
    /// became of the merged notice to the worker — `sent`, `off` (the pref),
    /// `no_pane` (no live agent to tell), `failed` — and `seen` the target's
    /// fresh stamp. Every refusal is `Err`, in words.
    AgentMerged {
        key: String,
        detail: String,
        notice: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seen: Option<String>,
    },
    /// AgentAskTicket's receipt (T-413): which ticket holds the words,
    /// whether they replaced an earlier ask of the crown's, and the
    /// target's fresh stamp. `held_for_person` is the road: true, the
    /// words wait for a person's send, and `held_because` says why.
    /// Otherwise the queue delivers
    /// them once the agent is idle. A daemon from before T-550 sends no
    /// flag and always held, so the flag's default is true. `road` names
    /// the road in one word (T-600); a daemon from before it sends none,
    /// and `AskRoad::of` reads it from the flag. `wake` is set when the
    /// agent was asleep (T-880): the words woke it, or wake it when they
    /// are sent, so the crown does not reach for `start_agent` as well.
    AgentAsked {
        key: String,
        /// The helper the words are for (T-2036), as `AgentStarted`'s.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        helper: Option<String>,
        #[serde(default)]
        replaced: bool,
        #[serde(default)]
        seen: Option<String>,
        #[serde(default = "default_true")]
        held_for_person: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        held_because: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        road: Option<AskRoad>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wake: Option<AskWake>,
        /// The ask's record as it stands once the handler is done (T-938),
        /// the view `get_ticket`'s `asked` reads: the true word where `road`
        /// is the road chosen. A daemon from before it sends none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        asked: Option<AgentAskedView>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seat_before: Option<AgentSeatBefore>,
    },
    /// AgentAskBoard's receipt (T-733): which board took the words, by
    /// name, and the peer's answer beside it, flattened, so the bytes are
    /// the four fields side by side (T-875). Its `reply` is this board's
    /// reading: whether the words answer an ask the other crown made here.
    AgentAskedBoard {
        board: String,
        #[serde(flatten)]
        asked: PeerAnswer,
    },
    /// AgentAnswerAssistant's receipt (T-2062): whose ask was answered, by
    /// the name its dialog row wears, and how long the answer is kept for
    /// that assistant to read.
    AgentAnsweredAssistant {
        assistant: String,
        kept_secs: u64,
    },
    /// AgentAskBoard's receipt when transport failed after bytes were written
    /// to the peer's socket (T-1513): the peer may have accepted the ask
    /// already, so delivery is unknown rather than cleanly refused.
    AgentBoardAskUnknown {
        board: String,
        #[serde(default)]
        reply: bool,
        reason: String,
        detail: String,
    },
    /// PeerAsk's answer (T-733), daemon to daemon.
    PeerAsked(PeerAnswer),
    /// SettlePeerAsk's answer (T-2078): `asked` where the words were taken,
    /// `refused` where they went nowhere, neither where this daemon life
    /// never read that ask.
    PeerAskSettled {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        asked: Option<PeerAnswer>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        refused: Option<String>,
    },
    /// AgentAnswerTicket's receipt (T-569), sent once the delivery settles:
    /// `outcome` is `answered` only when the dialog's own hook edge came,
    /// `input_sent` when the keys went in and no edge followed inside the
    /// window, `unknown` with `reason` when no key could be chosen — the
    /// words Remote Control's receipt uses (T-567). `answer` is the option
    /// label or the text, as delivered; `seen` the target's fresh stamp.
    AgentAnswered {
        key: String,
        outcome: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        answer: String,
        #[serde(default)]
        seen: Option<String>,
    },
    /// AgentAcceptPlan's receipt (T-582), sent once the press settles:
    /// `accepted` only on the plan's own hook edge (`PostToolUse` on
    /// `ExitPlanMode`), `input_sent` when the Enter went in and no edge
    /// followed inside the window, `queued` with `reason` naming what holds
    /// the checkout when the press still waits for it, `unknown` with
    /// `reason` when no Enter went — `a_person_answered` among them.
    /// AgentRevisePlan's too (T-943): `input_sent` once its Enter went and
    /// the dialog left, `unknown` with `reason` for anything else. Nothing
    /// says the words were read: the dialog leaves the same way for an Esc.
    AgentPlanAccepted {
        key: String,
        outcome: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        #[serde(default)]
        seen: Option<String>,
    },
    /// AgentDenyPermission's receipt (T-2083), sent once the denial settles:
    /// `redirected` when the agent took the words, `denied` when the
    /// permission was refused and the words did not go in (`reason`),
    /// `input_sent` when the refusal or the words went out and nothing
    /// confirmed them in time, `unknown` with `reason` when nothing was sent:
    /// `a_person_answered` among them.
    AgentPermissionDenied {
        key: String,
        outcome: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        #[serde(default)]
        seen: Option<String>,
    },
    /// On the first structured piggyback, the composed rules and crown note
    /// index accompany the call's answer in content[0]. Subsequent replies
    /// carry CROWN_RULES_AT in the same wire slot with an empty index.
    CrownRules {
        rules: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        notes: Vec<CrownNoteView>,
        inner: Box<Response>,
    },
}

/// One note on the crown's own ticket, by id and name, carried beside
/// `crown_rules` when a refresh lands on another call (T-1511).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrownNoteView {
    pub id: ulid::Ulid,
    pub name: String,
}

/// A shell session's frozen output, for the person's preview.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShellOutput {
    pub shell: uuid::Uuid,
    pub captured_at_ms: u64,
    pub source: String,
    pub truncated: bool,
    pub text: String,
}

/// A focused crown receipt. The MCP renderer places these fields beside key/seen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AgentTicketChange {
    Rename {
        title: String,
    },
    Workspace {
        workspace: String,
    },
    Archive {
        archived: bool,
    },
    Sleep {
        state: Option<AgentStateView>,
    },
    /// `sleep_agent` with `helper` (T-2036): that helper parked, and nothing
    /// else on the ticket. Answered to a shim that sent `AgentHelper` alone.
    HelperSleep {
        helper: String,
        state: String,
    },
    Watch {
        watched: bool,
    },
}

impl AgentTicketView {
    pub fn recent_notes(&mut self) {
        let omitted = self.notes.len().saturating_sub(5);
        if omitted > 0 {
            self.notes.drain(..omitted);
            self.notes_omitted = Some(omitted);
        }
    }

    pub fn omit_field_explanations(&mut self) {
        self.context_about = None;
        if let Some(init) = &mut self.worktree_init {
            init.about.clear();
        }
        if let Some(summary) = &mut self.summary {
            summary.about.clear();
        }
    }

    /// Routine crown reads retain ticket facts; the brief, vocabulary and
    /// explanations remain available through `full: true` (T-1031). Since
    /// T-1279 they also say what is settled in fewer words: a workspace
    /// leg reading `clean` by its name alone (`repos_clean`), a ticked
    /// summary box as a count (`summary.ticked`), the init script only
    /// where this ticket ran it, and the column's automove only where it
    /// has a rule or a held move. Only omissions and new defaulted fields,
    /// so a shim from before them still reads the answer.
    pub fn compact(&mut self) {
        self.description = None;
        self.description_cut = None;
        self.key_about = None;
        self.omit_field_explanations();
        self.allowed_columns = None;
        self.column_descriptions.clear();
        self.allowed_tags = None;
        self.prs_about = None;
        self.cost_about = None;
        if self.worktree_init.as_ref().is_some_and(|init| init.last.is_none()) {
            self.worktree_init = None;
        }
        if self.automove.as_ref().is_some_and(AgentAutomoveView::is_empty) {
            self.automove = None;
        }
        let (clean, legs): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.repos).into_iter().partition(|r| r.merge_state == "clean");
        self.repos = legs;
        self.repos_clean = clean.into_iter().map(|r| r.name).collect();
        if let Some(summary) = &mut self.summary {
            let before = summary.rows.len();
            summary.rows.retain(|r| !r.done);
            summary.ticked = (before - summary.rows.len()) as u32;
        }
    }
}

/// The caller's own ticket, as an agent sees it.
///
/// A hand-written projection, not `Ticket` with fields skipped: a projection
/// that is a separate type cannot silently grow a field when the board model
/// does. Everything here is board data the agent could read off disk anyway.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentTicketView {
    /// The ticket's `!` terminal is open: the person's shell, which holds
    /// the ticket's archive.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub terminal_open: bool,
    pub key: String,
    /// On a session's read of its own ticket (T-715): that the person reads
    /// the session beside this ticket, so "this ticket" names it and the
    /// key names another (`mcp::KEY_ABOUT`). Beside `key`, where the key is
    /// learned. Absent on the crown's keyed read and from an older daemon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_about: Option<String>,
    pub title: String,
    pub column: String,
    /// `worktree` | `shared_checkout` | `adopt_existing`.
    pub workspace: String,
    /// The ticket's branch, when it has a worktree.
    #[serde(default)]
    pub branch: Option<String>,
    /// Merge state as a word: `merged` | `ahead` | `needs_rebase` | `clean`,
    /// or absent when the ticket has no worktree. A word, not an enum, for
    /// the same reason `WorktreeItem.status` is one.
    #[serde(default)]
    pub merge_state: Option<String>,
    /// Where a merged branch landed, as the worktree row says it (T-772):
    /// `main (MR !1)` where the forge merged it, so the crown ties the
    /// merge to its PR without reading `prs`, or the ref a squash was found
    /// on (`origin/main`). Absent until `merge_state` reads `merged`, and
    /// for a plain merge into the checkout's own branch, which the row
    /// calls just `merged`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_in: Option<String>,
    /// On a workspace ticket (T-368), every repository the branch lives in
    /// with its own merge state. Empty — and absent from the JSON — on a
    /// single repo.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repos: Vec<AgentRepoView>,
    /// On the crown's routine keyed read (T-1279), the legs `repos` leaves
    /// out because they read `clean`, by name; their base is on `full`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repos_clean: Vec<String>,
    /// Who merges this branch when it is ready (T-613), beside
    /// `merge_state`: the merge train, the crown or a person, with the one
    /// clause that decides it, and nobody once it is merged (T-772).
    /// Absent with no branch. The crown reads it
    /// on a worker's ticket and acts by it (`mcp::CROWN_WAKES`); a worker
    /// reads it on its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge: Option<AgentMergeView>,
    /// The ticket is out of the merge train (T-919): `crown` where the
    /// crown's `hold_ticket` took it out, `person` where a person's `t`
    /// did. Absent while the train may take it. On every read, the
    /// worker's own included, and before any branch exists, which is when
    /// a crown holds a ticket it means to review.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<String>,
    /// What the board does with `prs` (T-895), beside them: it reads the
    /// forge on its own and wakes the crown with each change, and a watch
    /// or a sleep loop on a pull request holds the merge train and that
    /// wake (`mcp::PRS_ABOUT`). On a board that merges through pull
    /// requests; absent elsewhere and from an older daemon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prs_about: Option<String>,
    /// The ticket's pull requests as the forge last said (T-739), newest
    /// first; empty, and absent from the JSON, with none bound or no forge.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prs: Vec<AgentPrView>,
    /// The repository's worktree init script (T-614): its name, whether
    /// the repository has one, what it is for, and how its last run for
    /// this ticket ended. On every read, so an agent asked how to make a
    /// cold worktree warm finds the road in its own first tool result,
    /// which is the agent's call and not a token the board adds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_init: Option<AgentWorktreeInitView>,
    /// Why the ticket's worktree could not be cut (T-777), in the card's
    /// words, which end on the fix: `no commits on main yet — make a first
    /// commit, then start again`. Absent while the tree is fine or none was
    /// asked for. The crown's `could not start` wake points here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_error: Option<String>,
    /// Where `move_ticket` will accept a move to, right now. This is why
    /// `to_column` needs no schema enum: the valid set travels as transient
    /// result data instead of permanent context.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_columns: Option<Vec<String>>,
    /// What each column is for, in the user's words (T-467), keyed by column
    /// name; a column with no description is absent. Beside
    /// `allowed_columns` because a move is where a column's meaning matters.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub column_descriptions: std::collections::BTreeMap<String, String>,
    /// What the board does to this ticket on its own (T-376): the automove
    /// rules of the column it sits in NOW, read off `ColumnSettings` (empty
    /// for the crowned ticket, which is pinned to its column, T-2021). An
    /// agent that sees `on_done: "REVIEW"` knows ending its turn IS the move,
    /// and a `move_ticket` is for what these rules do not do. Data only; the
    /// rules themselves live in `core::automove` and are not changed here.
    /// Absent on the crown's routine keyed read where the column has no
    /// rule and no move is held (T-1279); `full` carries it always.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automove: Option<AgentAutomoveView>,
    /// The tags this ticket wears, one per group at most, in group order.
    #[serde(default)]
    pub tags: Vec<AgentTagView>,
    /// The board's whole tag vocabulary — the names `create_ticket` and
    /// `tag_ticket` accept. Same reasoning as `allowed_columns`: transient
    /// result data, not a schema enum that would put the user's words into
    /// every request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_tags: Option<Vec<AgentTagView>>,
    #[serde(default)]
    pub board_version: u64,
    /// The first note's body — the ticket's description — whole up to
    /// `mcp::DESCRIPTION_MAX_BYTES`, and past it its head ending in `…`,
    /// with `description_cut` saying so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// That the description above is a head and not the whole (T-896): how
    /// long the whole is, how much of it is here, and that `read_note` on
    /// the note named returns all of it. Absent while the description
    /// arrived whole — the common case — and from an older daemon, whose
    /// cut said nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_cut: Option<String>,
    /// Provenance of an earlier agent’s description on a crown’s own read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_from: Option<String>,
    /// Note metadata in index order. Workers and crown peer reads default to the last five.
    #[serde(default)]
    pub notes: Vec<AgentNoteView>,
    /// Number of earlier index rows dropped from this answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes_omitted: Option<usize>,
    /// The ticket's summary as the board shows it (T-710): the rows under
    /// every note's `Summary` heading, derived by `core::summary::extract`
    /// over the bodies on every read, and the one line saying what the
    /// heading does. On every read, as `worktree_init` is: an agent asked
    /// for "a checklist on the ticket" finds the convention in its own
    /// first tool result and not by guessing, and sees a box the person
    /// ticked. Absent from an older daemon's answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<AgentSummaryView>,
    /// Whether THIS ticket wears the crown (T-411) — whether its agent may
    /// pass a `key` to the tools. On a session's read of its own ticket it
    /// is said either way: an absent key would leave the model guessing. On
    /// the crown's view of another ticket it is off the wire (T-916): that
    /// `false` was always so and said nothing, and a Codex crown read it as
    /// being about itself and declined to act.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crowned: Option<bool>,
    /// The crown watches this ticket (T-712): the board wakes it for the
    /// ticket as for a worker it started. On the crown's keyed read only,
    /// and off the wire while false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub watched: bool,
    /// On the crowned ticket only: the rules once per crown context, or
    /// on an explicit `full` read (T-1031). Other first calls carry them
    /// in `Response::CrownRules`. Absent from routine repeat reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crown: Option<String>,
    /// On the crowned ticket's own `full` read (T-1573): each `CROWN.md`,
    /// global and board, by its rev (`absent` where there is none) and size,
    /// the `base` a `propose_change` of it names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub crown_docs: Vec<AgentCrownDocView>,
    /// On a worker's own read, where the board's crown started it (T-599):
    /// who merges under a crown, and what a background task left running
    /// costs (`mcp::WORKER_UNDER_CROWN`). Absent for every other reader.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub under_crown: Option<String>,
    /// The ticket's agent is idle at its composer while background tasks
    /// run (T-599): how many, and for how long. Whether the wait is the work
    /// or a stall is the reader's to ask the agent; the board decides
    /// nothing by time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<AgentBackgroundView>,
    /// The card's words about the ticket's agent (T-411): the state the
    /// board shows, never the pane. Absent when the ticket has no agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<AgentStateView>,
    /// This session's own open hands for the person on its own read (phase
    /// 1), oldest first: `{id, reason, age_secs}`, an empty list when none.
    /// Absent on a keyed read of another ticket.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_hands: Option<Vec<serde_json::Value>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resolved_asks: Vec<serde_json::Value>,
    /// Additional visible answers in the full read's sixteen-entry window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_asks_omitted: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask_route: Option<String>,
    /// The worker's own context fill, also available to the crown while
    /// `Board::crown_context` is on. Measured from the transcript's last
    /// request against its model's window (`core::context`). Absent
    /// with no transcript read, or where the window is unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<AgentContextView>,
    /// What `context` is read from and what it is not (`mcp::CONTEXT_ABOUT`),
    /// beside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_about: Option<String>,
    /// What the ticket has cost (T-969), as its card says, on the crown's
    /// reads while `Board::crown_cost` is on. Absent with nothing counted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<AgentCostView>,
    /// That `cost.usd` is the board's price-table estimate
    /// (`mcp::COST_ABOUT`), beside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_about: Option<String>,
    /// What the stop is, while the agent is `needs-you` (T-566): the reason,
    /// and for a question the dialog as the board saw it. A crown reading a
    /// worker otherwise knew only that it waited, and guessed. `get_ticket`
    /// only — `list_board` keeps its one word.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs_you: Option<AgentNeedsYouView>,
    /// The other agents on this ticket (T-2036): name, tier and state for
    /// every reader, and for the crown each one's own facts as the ticket's
    /// fields give its primary's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub helpers: Vec<AgentHelperView>,
    /// On the crowned ticket's own `full` read: the helpers this board has,
    /// each with the prompt it starts on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub board_helpers: Vec<AgentHelperDefView>,
    /// On the crown's read of its own ticket (T-2062): the asks connected
    /// assistants made that this session was handed and has not answered,
    /// each by the handle `answer_assistant` takes. Never the words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assistant_asks: Vec<AgentAssistantAsk>,
    /// The crown's last ask to this ticket's agent (T-568, T-938): the same
    /// record the ask's receipt read, as it stands now. The crown's
    /// `get_ticket` with `key` only; its next ask to the ticket replaces it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked: Option<AgentAskedView>,
    /// The number of crown asks dispatched to this ticket. Crown keyed reads only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asks_sent: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_notice: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_flight: Option<usize>,
    /// The settings this ticket's agent launched on, visible to the crown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<crate::tier::ActiveTier>,
    /// Seconds elapsed in the worker's active turn, or since the crown's estimated ask began.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_secs: Option<u64>,
    /// The crown's estimate for that work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_secs: Option<u64>,
    /// The turn the crown's `expect_secs` was armed on (T-973) has run past
    /// it and has not ended: what was expected and how long it has run.
    /// The crown's `get_ticket` with `key` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overrun: Option<AgentOverrunView>,
    /// The hand this ticket's agent raised that the board told the crown of
    /// and so lowered (T-861), kept for its reason (T-922): the wake names
    /// the hand and never its words, and `state.raised` is gone by the time
    /// the woken crown reads. Not a hand up — nothing counts it, nothing
    /// lights — and kept until the agent's next turn starts (a prompt a
    /// restart's transcript dates after the telling included), the agent
    /// raises again, the ticket is archived, snoozed or deleted, or the
    /// crown changes. A watch ending keeps it: this crown was told. The
    /// crown's `get_ticket` with `key` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub told_hand: Option<AgentToldHandView>,
    /// An opaque stamp over everything a keyed edit may assume — column,
    /// order, title, tags, notes, workspace, the agent's state — returned
    /// to the daemon by every keyed mutation, which refuses when the ticket
    /// changed since it was read. Read-before-write as a check, not a claim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<String>,
}

/// The current column's automove rules, as an agent sees them (T-376): the
/// column a turn's start drags the ticket to and the column its end drags it
/// to, or `None` where the column carries no such rule. Both absent on a
/// column with no rules, and on a wire from before the field.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AgentAutomoveView {
    #[serde(default)]
    pub on_working: Option<String>,
    #[serde(default)]
    pub on_done: Option<String>,
    /// Where a merge of the ticket's branch moves it (T-1037). Absent where
    /// the column has no such rule, so the read every other column gets is
    /// unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_merged: Option<String>,
    /// Where the ticket goes when its last summary box is ticked while it
    /// sits in this column (T-2065). Absent where the column has no such
    /// rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_ticked: Option<String>,
    /// The board's last automatic move of this ticket that a column or the
    /// move gate refused (T-749), in the refusal's words, while it stands.
    /// Otherwise why the ticket's next forge arrival waits, where it has a
    /// reason (T-2053): `app-v2 !45 pipeline running — before STAGING`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<String>,
}

impl AgentAutomoveView {
    /// No rule on the column and no move held: what the board does to the
    /// ticket on its own is nothing.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// A ticket's agent as its card shows it (T-411). Words, never a session:
/// `agent_state_word`'s vocabulary, how long it has been so, and the raised
/// hand's own sentence when there is one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentStateView {
    pub state: String,
    /// Seconds in that state, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_secs: Option<u64>,
    /// The agent's `raise_hand` reason, while the hand is up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raised: Option<String>,
    /// What a `failed` turn ended on (T-936), `board::agent_fail_word`'s
    /// words, while the state is `failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
    /// How an `exited` agent ended (T-1190, T-1975),
    /// `SessionRecord::exit_words`: the ticket's agent left its pane, was not dismissed, and its
    /// row on the ticket's page still resumes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exited: Option<String>,
    /// A crashed agent's last pane rows (T-1975), on the crown's read of an
    /// agent it started, where the board lets it sample agents.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exit_rows: Vec<String>,
}

/// A session's context fill (T-969): `tokens` of its model's `window` the
/// last request took, and `pct` the share. `compacted` while the last thing
/// the transcript says is a compaction: the reply after it is what measures
/// the conversation again, so `tokens` and `pct` are absent until then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentContextView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
    pub window: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pct: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub compacted: bool,
}

/// A ticket's account (T-969), as its card and the Usage dialog say it:
/// `usd` the priced part in `cost::usd_word`'s words, every token counted,
/// and the tokens by how they are billed. `unpriced` is the part of models
/// this build has no price for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentCostView {
    pub usd: String,
    pub tokens: u64,
    pub input: u64,
    pub output: u64,
    pub cache_write: u64,
    pub cache_read: u64,
    #[serde(default, skip_serializing_if = "is_no_tokens")]
    pub unpriced: u64,
}

fn is_no_tokens(n: &u64) -> bool {
    *n == 0
}

/// A turn past its expected duration (T-973): `expected_secs` as the crown
/// armed it, `running_secs` since the turn its words began.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentOverrunView {
    pub expected_secs: u64,
    pub running_secs: u64,
}

/// What `sample_agent` read of an agent the crown started (T-973), facts
/// first, then text, each bounded. A field the board could not read is
/// absent: `turn_secs` before the daemon saw the turn begin (a restart), the
/// transcript's fields with no transcript or on a Codex seat, `pane_tail`
/// with no pane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSampleView {
    pub key: String,
    /// The helper read (T-2036), as `Response::AgentStarted`'s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub helper: Option<String>,
    /// `get_ticket`'s state word for the agent.
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_secs: Option<u64>,
    /// The newest tool call the transcript shows with no result yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_tool: Option<AgentToolView>,
    /// The last tool calls' names, newest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_tools: Vec<String>,
    /// The last text the agent wrote, its end kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<AgentBackgroundView>,
    /// The pane's last rows, its end kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_tail: Option<String>,
    pub captured_at_ms: u64,
}

/// A tool in flight (T-973): its name, and how long since the transcript
/// recorded the call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentToolView {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secs: Option<u64>,
}

/// An agent idle with background tasks still running (T-599): `tasks` the
/// count Claude Code last listed, `since_secs` since the turn ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentBackgroundView {
    pub tasks: u32,
    /// Absent for the task registry; identifies observed hook processes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_secs: Option<u64>,
}

/// The stop a `needs-you` agent is at (T-566). `reason` is
/// `board::agent_reason_word`'s vocabulary, followed on an agy worktree trust stop by the checkout fact when applicable.
/// On a question stop whose dialog
/// the hook stream carried, the rest is the projection Remote Control
/// draws: `request` names that dialog (an answer binds to it), `questions`
/// lists every question it asks, in order (T-571; it was a count beside
/// the one `question`), and `answerable` says whether the board's own
/// answer road takes its shape. Absent where the board saw no dialog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentNeedsYouView {
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<AgentQuestionView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answerable: Option<bool>,
    /// On a plan stop (T-582): the plan's markdown as the pre-approval
    /// frames carry it (`tool_input.plan`), scrubbed, for the crown to read
    /// before `accept_plan`. `request` then names the plan's dialog. Its
    /// first `mcp::PLAN_HEAD_MAX_BYTES`, ending in `…` when cut (T-991);
    /// whole to the daemon's 64 KiB, marked past it, on a keyed read with
    /// `plan`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    /// How long the plan is (T-991), in bytes as a read with `plan` carries
    /// it, wherever `plan` above is shorter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_bytes: Option<u64>,
    /// On a permission stop of an agent the crown started (T-2083): what it
    /// asks for. `request` then names that dialog for `deny_permission`, and
    /// is absent where the board cannot tell which dialog stands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission: Option<AgentPermissionView>,
}

/// What a permission stop asks for (T-2083), as far as its provider says:
/// the fields off its tool call, and `prompt` the dialog's own lines off the
/// pane where the board reads them there. An agent's words, scrubbed and
/// bounded.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentPermissionView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The agent's reason or description, or the call's arguments where it
    /// names no command and no path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prompt: Vec<String>,
}

/// The crown's last ask to a ticket's agent (T-568, T-938), one record read
/// by the receipt and by `get_ticket` alike. `status` is one word, a string
/// so an older client drops what it cannot read:
///
/// - `queued`: on the board, waiting for the agent's idle or a person's
///   `^y`; a new ask replaces it;
/// - `sent`: out of the queue, into the pane or down the mod, and no
///   receipt of the agent's has named these words yet (a paste's prompt
///   hook names none, so a paste stays `sent`);
/// - `handed`: a receipt that names them came: the mod's `entered` for
///   their frame, a Codex steer or launch counted;
/// - `taken`: the turn these words started, or were handed into, has ended;
/// - `dropped`: confirmed not to go, `by` whom: `person` (words of their
///   own over the crown's, taken back, or talked past in the pane),
///   `board` (the seat was gone when the queue reached it) or `agent` (its
///   Claude Code or mod refused them, T-894), with `why`;
/// - `unknown`: what became of them cannot be read, with `why`: keys that
///   failed after the words went in, a mod frame never acknowledged or
///   reported in a word the board does not read, a pane replaced under
///   them, or a restart. Never resent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentAskedView {
    /// A sent steer whose turn ended before its delivery could be confirmed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub released: bool,
    pub status: String,
    /// Always written, `""` where no one dropped it: a reader from before
    /// T-938 requires the field.
    #[serde(default)]
    pub by: String,
    /// Seconds since the status was reached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_secs: Option<u64>,
    /// The ask's id, as a refusal names it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ask: String,
    /// What dropped it, or why the board cannot say.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    /// The crown's other asks to this ticket's agent the board still holds,
    /// oldest first (T-974): an ask still out when a steer (`now` or
    /// `immediately` to a working agent) went beside it keeps its own word
    /// here. Empty for a single ask, and then not written.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub earlier: Vec<AgentAskedView>,
}

/// A raised hand the crown was told of (T-922): the reason as the agent
/// gave it, whole and sanitized (T-1715), and how long
/// ago the crown was told.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentToldHandView {
    pub reason: String,
    /// Seconds since the wake that named the hand reached the crown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub told_secs: Option<u64>,
}

/// One question a stopped agent asks (T-566): its words, its options'
/// labels in order, and whether more than one may be chosen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentQuestionView {
    pub text: String,
    pub options: Vec<String>,
    #[serde(default)]
    pub multi_select: bool,
}

/// One of the crown's recent edits (T-411), for the board to light the
/// touched card: which ticket, what was done (a WORD — `moved`, `renamed`,
/// `tagged`, `note`, `workspace`, `archived`, `restored`, `started`,
/// `asked`, `parked`, `merged`, `created`, `answered`, `accepted plan`, and `woke`
/// on the crown itself — so an
/// older client drops what it cannot read), and when. In memory only,
/// pruned after ten seconds; the feed is the record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrownTouch {
    pub ticket: ulid::Ulid,
    pub action: String,
    pub at_ms: u64,
    /// Whose agent did it (T-544): the crown's ticket, or for `woke` the
    /// worker whose news woke it. The board's bolt runs from this card to
    /// `ticket`'s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<ulid::Ulid>,
}

/// Words that went between the crown and an agent (T-783): the crown's
/// ask or answer to a worker's agent, or the news a crown wake carried to
/// the crown. One per receiving ticket, the latest, in memory only; the
/// board draws it under the card's title as it draws a new reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrownSaid {
    /// The card the words went to: a worker's for the crown's words, the
    /// crown's own for a wake's.
    pub ticket: ulid::Ulid,
    /// One line, capped at `CROWN_SAID_BYTES`.
    pub words: String,
    pub at_ms: u64,
}

/// How much of a crown message rides the snapshot (T-783): more than a
/// card is wide, so the card cuts it, never the wire.
pub const CROWN_SAID_BYTES: usize = 240;

/// Where another board put a crown's words (T-733): the road they took
/// there (queued for its crown's idle, or held for a person's `^y`), the
/// key of the crown that will read them, and whether they were read as a
/// reply to an ask that crown had made. `PeerAsked` carries it daemon to
/// daemon and `AgentAskedBoard` to the asking crown (T-875).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerAnswer {
    pub road: AskRoad,
    pub crown: String,
    #[serde(default)]
    pub reply: bool,
}

/// One board this board reaches (T-733): its name, the directory's, which
/// the header and `ask_board` spell, and its repository's canonical path,
/// which settles two boards of one name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkView {
    pub name: String,
    pub path: String,
}

/// What happened between two crowns, the word a `BoardTouch` carries: a
/// WORD on the wire, so an older client drops one it cannot read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TouchAction {
    /// This crown asked it.
    Sent,
    /// This crown answered its ask.
    Replied,
    /// Its crown asked this one.
    Received,
    /// Its crown answered this one's ask.
    GotReply,
    /// The ask could not go; `words` says why.
    Refused,
    /// The request was written before transport failed; `words` says why.
    Uncertain,
    /// A newer daemon's word.
    #[serde(other)]
    Unknown,
}

/// Words that went between this board's crown and a linked board's (T-733),
/// for the header to light: which board, by name and path; what happened;
/// this board's crown ticket at the time, the card the bolt leaves from or
/// lands on; and when. In memory only, pruned after ten seconds; the feed
/// is the record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardTouch {
    pub board: String,
    pub path: String,
    pub action: TouchAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub words: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crown: Option<ulid::Ulid>,
    pub at_ms: u64,
}

/// One tag as an agent sees it: the name, and the axis it lives on (the
/// digit that reaches it in the picker; 1–9, 0 = 10). No colour — a tint is
/// how a card paints it, not what it means.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentTagView {
    pub name: String,
    pub group: u8,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// One repository of a workspace ticket as the agent sees it (T-368).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentRepoView {
    /// `root` is the root repository (T-772), as the ticket page says it;
    /// `""` inside the daemon.
    pub name: String,
    /// The branch this leg is judged against: the repository's checked-out
    /// branch when the leg was cut.
    pub base: String,
    /// The same words as `merge_state`, for this repository alone.
    pub merge_state: String,
    /// Commits this leg holds that its base lacks (T-791), counted against
    /// the same ref the crown's wake counts: `origin/main` on a forge leg,
    /// the local base otherwise. Omitted at zero, and on a
    /// merged leg, whose count is only a base not pulled since (T-2053).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub ahead: u32,
    /// `merged_in`, for this repository alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_in: Option<String>,
}

/// One pull request of a ticket, as `get_ticket` says it (T-739): the
/// forge's own label (`#42`, `!7`), the repository, the URL, and four
/// words — `state` (`open` | `draft` | `merged` | `closed`), `pipeline`
/// (`unknown` | `none` | `passed` | `cancelled` | `running` | `waiting` |
/// `failed`, with the job it is about where the forge named one), `review`
/// (`none` | `required` | `approved` | `changes_requested`) — and whether
/// the forge reports a conflict.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentPrView {
    pub label: String,
    pub repo: String,
    pub url: String,
    pub state: String,
    pub pipeline: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
    #[serde(default)]
    pub conflict: bool,
    #[serde(default)]
    pub review: String,
    /// The environments the merge commit is deployed to, once merged: where
    /// the latest successful deployment is it or carries it (T-801).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deployed: Vec<String>,
    /// Someone else's PR this ticket's agent reviewed, commented on or named
    /// in its `Summary` (T-859): not the ticket's own work, so it holds no
    /// merge and no gate of the ticket's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reviewed: bool,
}

/// Who merges a worktree branch (T-613), as `get_ticket` says it beside
/// `merge_state`. `by` is `train` (the armed merge train will land it:
/// the ticket is on the train and its column's reach is merge), `crown`
/// (the crown's `merge_ticket`: the train is off, the ticket is out of it
/// by `t`, or its column's train setting stops short of a merge) or
/// `person` (the ticket's words came from
/// outside and a person executes for it), `forge` (a pull request is bound
/// to the ticket, open, merged or closed: its work goes through pull
/// requests and the board lands none of it, T-778) or `nobody` (the branch
/// is merged already, T-772). On a pull-request board a touched leg with
/// no remote is the person's to merge locally. Mixed work reads
/// `person and forge`; `why` names the outstanding legs and their routes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentMergeView {
    pub by: String,
    pub why: String,
}

/// The worktree init script as an agent reads it (T-614): the file's name
/// (`workspace::INIT_SCRIPT`), whether this repository has one, what it is
/// for (`mcp::WORKTREE_INIT_ABOUT`), and the last run's word on this
/// ticket's worktree (`InitRun::word`), absent while none ran.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentWorktreeInitView {
    pub script: String,
    pub present: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub about: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<String>,
}

/// The ticket's summary as an agent reads it (T-710): what the heading does
/// (`mcp::SUMMARY_ABOUT`) and the rows the card shows, in document order
/// across the notes. `rows` is empty — and off the wire — on a ticket with
/// no `Summary` section. The full read explains the convention in `about`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSummaryView {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub about: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<AgentSummaryRow>,
    /// On the crown's routine keyed read (T-1279), how many ticked boxes
    /// `rows` leaves out; `full` lists them.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub ticked: u32,
}

/// One row of the summary: the note it is in (what `read_note` and
/// `write_note` take to change it), its words, and whether its box is
/// ticked. Every row is a box (T-829).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSummaryRow {
    pub note: ulid::Ulid,
    /// Literal item text, including the spelling of a provisional key.
    pub text: String,
    /// Effective progress. The saved mark is inert for sub-tasks.
    #[serde(default)]
    pub done: bool,
    /// Current key after promotion, or the written key for a missing ticket.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_key: Option<String>,
    /// Bounded and sent at most once per child in this answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_title: Option<String>,
    /// live | archived | snoozed | missing | this_ticket
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_state: Option<String>,
}

/// One note as an agent lists it. No body: that is `read_note`'s answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentNoteView {
    pub id: ulid::Ulid,
    pub name: String,
    /// `local` | `agent:<session-uuid>`.
    pub by: String,
    pub edited_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub age_secs: Option<u64>,
}

/// One ask a connected assistant made of the crown, unanswered (T-2062):
/// the handle, the assistant's name as its dialog row wears it, and how
/// long ago the crown's session was handed the words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentAssistantAsk {
    pub reply: String,
    pub assistant: String,
    pub age_secs: u64,
}

/// Occupancy observed by the daemon before an authorized ask changes the queue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSeatBefore {
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<String>,
    pub state: String,
    pub queued: usize,
    pub in_flight: usize,
}

/// A helper on a ticket (T-2036), as `list_board` rows and any reader's
/// `get_ticket` name it: its name, its tier's name and the card's one word.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentHelperRow {
    pub name: String,
    pub tier: String,
    pub state: String,
}

/// A helper this board has, as the crown reads it (T-2036).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentHelperDefView {
    pub name: String,
    /// The prompt it starts on, a start's own words after it.
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentHelperNoteView {
    pub id: ulid::Ulid,
    pub name: String,
}

/// One helper of a ticket in `get_ticket` (T-2036). A reader that is not the
/// crown gets `name`, `tier` and `state` alone. `needs_you.request` names this
/// helper's dialog, whatever the primary beside it stands at; counts absent
/// are zero.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AgentHelperView {
    pub name: String,
    pub tier: String,
    pub state: String,
    /// `AgentStateView`'s, for this helper.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exited: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exit_rows: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// `crown` or `person`: who it answers to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_by: Option<String>,
    /// Its hand for the crown, up now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hand: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub told_hand: Option<AgentToldHandView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs_you: Option<AgentNeedsYouView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked: Option<AgentAskedView>,
    /// The crown's asks to it the board holds a record of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asks_sent: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_flight: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<AgentBackgroundView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overrun: Option<AgentOverrunView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<AgentHelperNoteView>,
}

impl From<AgentHelperRow> for AgentHelperView {
    fn from(row: AgentHelperRow) -> Self {
        let AgentHelperRow { name, tier, state } = row;
        Self { name, tier, state, ..Self::default() }
    }
}

/// One row of `list_board`. The card's words only: a ticket's session is
/// not an agent's business, and `state` is the same one word the card
/// shows (T-411), never anything off the pane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentTicketRow {
    /// The helpers on the ticket (T-2036), on the crown's read alone.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub helpers: Vec<AgentHelperRow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_flight: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<String>,
    /// Visible to this ticket's agent and the crown; no terminal contents here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shells: Option<usize>,
    pub key: String,
    pub title: String,
    pub column: String,
    /// `person` or `agent`: who filed the card, for a coordinator triaging
    /// what agents left behind. Absent on a ticket from before the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// The ticket's agent, as one word; absent when it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
}

/// The board as an agent sees it: columns in board order, tickets, nothing
/// else. `agent_board_view_leaks_no_session_data` in the daemon asserts the
/// serialized form carries no session key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentBoardView {
    pub columns: Vec<String>,
    /// What each column is for, in the user's words (T-467): `get_ticket`'s
    /// map, here for the `create_ticket` that `list_board` is the pre-check
    /// of. A map beside `columns` rather than objects in it, so a shim from
    /// before the field still parses the answer.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub column_descriptions: std::collections::BTreeMap<String, String>,
    pub tickets: Vec<AgentTicketRow>,
    /// Once per crown board containing seats, to explain sparse counts in its rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seats_about: Option<String>,
    #[serde(default)]
    pub board_version: u64,
    /// The key of the ticket wearing the crown (T-411), when one does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crown: Option<String>,
    /// The tiers a ticket may be started on (T-584), as `tier::Book`
    /// resolves them for this board (`Book::offered`), each with the
    /// person's words on when to use it: what the crown picks from for a
    /// ticket it files or starts. The crown's read alone (T-1092): a worker
    /// names no tier, and the words are the person's to the crown, so a
    /// worker's `list_board` carries none and the field is absent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tiers: Vec<AgentTierView>,
    /// The other tickets whose agent holds the shared checkout (T-583):
    /// working, idle, or parked with the checkout as its cwd. The crown's
    /// `start_agent` on `shared_checkout` is refused while one does, so it
    /// reads this before it chooses.
    #[serde(default)]
    pub checkout_held_by: Vec<String>,
    /// The boards this one reaches (T-733), each by the name `ask_board`
    /// takes and by its path, which settles two of one name. Empty where a
    /// person linked none; the crown then asks no other board.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub linked_boards: Vec<LinkView>,
    /// The daemon answering (T-941): its build, when it started, and whether
    /// the file at its own path is still the one it started from. A crown
    /// planned a night on fixes merged and rebuilt after the daemon began.
    /// Absent from a daemon before the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daemon: Option<AgentDaemonView>,
    /// The crown's read alone (T-1573): a stamp of the board's columns, its
    /// settings and tiers and the machine's tiers, the `seen` a
    /// `propose_change` names. It moves with any of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<String>,
    /// The crown's read alone (T-2036): the helpers this board has, by the
    /// name `start_agent`'s `helper` takes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub helpers: Vec<String>,
    /// The crown's read alone (T-1573): each column's settings that differ
    /// from a new column's, by the keys the column file spells, so a
    /// proposal can read what a column does before it changes it.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub column_settings:
        std::collections::BTreeMap<String, serde_json::Map<String, serde_json::Value>>,
}

/// One `CROWN.md` as the crown reads it for a proposal (T-1573).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentCrownDocView {
    pub scope: CrownScope,
    /// `proposal::rev_stamp` of the file, or `absent`.
    pub rev: String,
    #[serde(default)]
    pub bytes: u64,
}

/// `list_board`'s `daemon` (T-941). A fact, never advice: nothing here
/// restarts or warns, and `binary` is a stamp comparison, not a version
/// relation (an mtime does not say which code is newer).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentDaemonView {
    /// What `Hello` says the daemon's build is.
    pub build: String,
    /// When this daemon started, as notes' `edited_at` spells a time.
    pub started_at: String,
    /// The file `binary` compares; empty when the daemon could not name it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
    pub binary: BinaryStamp,
    /// `mcp::DAEMON_ABOUT`.
    pub about: String,
}

/// The file at the daemon's path now against the one it started from, by
/// (mtime, len) as `Hello`'s `exe_stamp` reads it (T-941).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BinaryStamp {
    Same,
    /// The file changed since the daemon started: replaced, rebuilt or
    /// touched. Not "newer code", which a stamp cannot establish.
    Differs,
    /// Either stamp could not be read (D26: unknown is never "changed").
    Unknown,
}

impl BinaryStamp {
    pub fn compare(started: Option<ExeStamp>, now: Option<ExeStamp>) -> BinaryStamp {
        match (started, now) {
            (Some(a), Some(b)) if a == b => BinaryStamp::Same,
            (Some(_), Some(_)) => BinaryStamp::Differs,
            _ => BinaryStamp::Unknown,
        }
    }
}

/// One tier as `list_board` shows it (T-584). `model` empty and `effort`
/// `default` leave the CLI's own; `description` is the person's words on
/// when to use the tier, empty where they wrote none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentTierView {
    pub id: String,
    pub name: String,
    pub provider: crate::board::AgentProvider,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    pub effort: crate::tier::Effort,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// What a ticket that picked no tier starts on.
    #[serde(default)]
    pub is_default: bool,
}

/// A ticket's worktree binding, as the board renders it (M4). Oids stay
/// daemon-side; the client gets words, flags, and (M4b) the worktree path —
/// carried solely so `!` on the diff screen can open a shell there.
/// What mesimon owes a ticket (`Pending::action`). On the wire it is the
/// snake_case word it always was (`ask` | `start` | `wake` | `merge` |
/// `rebase`), so no schema moves (T-248). `Notice::kind` stays a word
/// because an unknown variant fails the whole `Response::Board` and the
/// client drops a line it cannot parse; `Unknown` is how this enum keeps
/// that promise — a word a newer daemon mints lands here on an older
/// client, and the card says `owed` until the `U` reload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PendingAction {
    /// Words parked for a live pane.
    Ask,
    /// Words (or none) parked for an empty seat: the delivery starts a claude.
    Start,
    /// Words parked for a parked claude: the delivery wakes it.
    Wake,
    /// The train will merge this ticket's branch.
    Merge,
    /// The train will ask this ticket's claude to rebase.
    Rebase,
    /// The board's own sentence to the crown about a worker that delivered,
    /// answered its ask or raised its hand (T-414, T-469); the ticket is the
    /// crown's.
    CrownWake,
    /// A word this build does not know.
    #[serde(other)]
    Unknown,
}

/// When words reach an agent (T-601): the board's send has three levels,
/// the ticket page's ring and the crown's `ask_agent { deliver }` alike.
/// Measured on Claude Code 2.1.288 (STALE-MAP, T-601).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Deliver {
    /// mesimon's queue: the words wait for the agent's idle.
    #[default]
    Idle,
    /// Into Claude Code at once: a paste a working agent reads at its
    /// running turn's next step, a mod's `submit` the turn after it (the
    /// engine holds a plugin's prompt to the turn's end).
    Now,
    /// Claude Code's own send-now (`chat:sendNow`, Ctrl+X Ctrl+S) over the
    /// words in its composer: a working agent reads them at once, its
    /// running tool call moved to the background, not stopped, and the
    /// turn goes on. Claude only.
    Immediately,
}

impl Deliver {
    pub const ALL: [Deliver; 3] = [Deliver::Idle, Deliver::Now, Deliver::Immediately];

    /// The tool's word, the feed's and the receipt's.
    pub fn word(self) -> &'static str {
        match self {
            Deliver::Idle => "idle",
            Deliver::Now => "now",
            Deliver::Immediately => "immediately",
        }
    }

    pub fn from_word(word: &str) -> Option<Deliver> {
        Deliver::ALL.into_iter().find(|d| d.word() == word)
    }

    /// Not the queue's: the words go at once.
    pub fn at_once(self) -> bool {
        self != Deliver::Idle
    }
}

/// The road the crown's `ask_agent` words took (T-600), the receipt's word
/// and the feed line's outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AskRoad {
    /// Delivered at once (`now`): into the agent mid-turn, or a wake.
    SentNow,
    /// Delivered at once by Claude Code's send-now (`immediately`, T-601):
    /// a working agent reads them before its running tool call ends.
    SentImmediately,
    /// Parked for the queue, which delivers them once the agent is idle.
    Queued,
    /// Parked for a person's send (`^y` on the card).
    HeldForPerson,
}

impl AskRoad {
    /// The receipt's road, from the flag where an older daemon sent none.
    pub fn of(road: Option<AskRoad>, held_for_person: bool) -> AskRoad {
        road.unwrap_or(if held_for_person { AskRoad::HeldForPerson } else { AskRoad::Queued })
    }

    pub fn word(self) -> &'static str {
        match self {
            AskRoad::SentNow => "sent_now",
            AskRoad::SentImmediately => "sent_immediately",
            AskRoad::Queued => "queued",
            AskRoad::HeldForPerson => "held_for_person",
        }
    }
}

/// What the crown's `ask_agent` words do to an agent that was asleep
/// (T-880): a crown read `queued` on a parked worker as "still asleep" and
/// called `start_agent` after it, so the receipt says the wake outright.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AskWake {
    /// The words went, and woke the parked agent with them.
    Woken,
    /// The words wait (for the checkout, or a person's send), and wake
    /// the parked agent when they go.
    WhenSent,
}

/// What a `start_agent` sends its agent (T-920), read by the daemon at the
/// start: a start submits the ticket's own first prompt, a wake nothing of
/// its own, and words an ask already parked for it go as they would have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartPrompt {
    /// A new conversation: the ticket's title and description are its first
    /// prompt, submitted at launch (or once its worktree is cut).
    Brief,
    /// A wake, nothing submitted and nothing waiting: the agent sits at its
    /// prompt box until words reach it.
    None,
    /// Words of an ask wait for the agent and go at its idle, by the queue
    /// or with the wake itself: the turn they start is the next one.
    Queued,
    /// Words of an ask wait on its card for a person's send.
    HeldForPerson,
    /// The words the start named went in (T-2036, a helper's alone): the turn
    /// they start is running or about to.
    Sent,
}

/// One thing mesimon owes a ticket and will do on its own clock — the
/// card's slow mark and the cursor card's `queued ∙ after T-12` row read this.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pending {
    pub ticket: ulid::Ulid,
    pub action: PendingAction,
    /// Short keys of the tickets whose claudes still hold the checkout (or
    /// the board, for the train); may include this ticket's own key.
    #[serde(default)]
    pub waits_on: Vec<String>,
    /// The keys whose agent stopped on a question (T-565,
    /// `SessionState::question_stop`) among those this row waits on —
    /// `waits_on`, or a held ask's own ticket. A question does not end
    /// with a turn: a person answers it, so the row says whose answer it
    /// waits on rather than whose turn.
    #[serde(default)]
    pub asking: Vec<String>,
    /// The ask's words, so a second Shift+Enter reopens the field on them —
    /// and, on a `merge` row, the reason the checkout REFUSED it (T-289),
    /// which is what makes the row say `blocked` instead of promising a
    /// merge that will not happen. The local socket only — never the feed
    /// (D11), never a file.
    #[serde(default)]
    pub text: Option<String>,
    /// Pasted, waiting on the agent's `UserPromptSubmit` ack.
    #[serde(default)]
    pub in_flight: bool,
    /// The short key of the crown ticket whose agent queued these words
    /// (T-413). `Some` is a HELD ask unless `sends`: the daemon never
    /// delivers it on its own clock, only a person's send does, and the
    /// card says who wrote it so the person reads the words before they
    /// reach a pane. `None` is a person's own ask.
    #[serde(default)]
    pub by: Option<String>,
    /// The queue may deliver this crown or linked board ask automatically,
    /// subject to the independent holds below.
    #[serde(default)]
    pub sends: bool,
    /// The ask will accept the agent's plan on the way (T-420) and has not
    /// yet: the card says `accepts plan` while the agent works and
    /// `accepting plan` once the dialog is up. Spent — false — the moment
    /// the daemon has pressed.
    #[serde(default)]
    pub accept_plan: bool,
    /// `Some` is an ask the daemon HELD because the agent stopped on a
    /// question (T-420): the answer may change what the follow-up should
    /// say, so the words wait for a person's `^y` the way a crown's ask
    /// does, and the reason is the row's word (`agent asked`). On the
    /// crown's wake (T-918) it is why the wake waits on a person rather than
    /// a turn — `leave or 10m idle` (T-945), `idle unknown ∙ leave`,
    /// `after your draft` — or
    /// `sending`, a Codex
    /// box holding it for its Enter; nobody's send is asked for: the wake
    /// goes when the reason does.
    #[serde(default)]
    pub held: Option<String>,
    /// The ask starts a plan-mode turn (T-434): the card's row says
    /// `∙ plan mode`, and the field reopens on the flag.
    #[serde(default)]
    pub plan: bool,
    /// The level the crown asked these words to go at (T-600, T-601) while
    /// they are held for a person: the field reopens at it, as the crown
    /// meant them. `idle` on every other row.
    #[serde(default)]
    pub deliver: Deliver,
    /// Why a person at the pane holds a queued ask the queue would type
    /// (T-966), in the crown's wake's words: `leave or 10m idle`, `idle
    /// unknown ∙ leave`, `after your draft`. Not `held`: nobody's send is
    /// asked for, and the ask goes when the reason does. Absent from an
    /// older daemon parses as none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    /// The linked board whose crown's words these are (T-733), by name:
    /// the crown's page counts them as words still to arrive (T-1486).
    /// Absent from an older daemon parses as none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_board: Option<String>,
    /// The helper these words are for, by session (T-2034): its own row on
    /// the ticket page shows them and the card's row does not. Absent for the
    /// primary agent, and from an older daemon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub helper: Option<uuid::Uuid>,
    /// On the crown's wake row (T-414): the short keys of the tickets whose
    /// news it will carry, still to land in the crown's session — a
    /// worker's turn, hand or answer, its pull request's forge news. The
    /// crown's page counts them (T-1486). Empty on every other row.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub news_from: Vec<String>,
    /// The queue entry this row is (T-1872): a client's `^y`, `^u` and
    /// blank Enter name it, so a key pressed on words that have since gone
    /// acts on nothing. Zero on rows that are not a queued entry, and from
    /// an older daemon.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub entry: u64,
    /// The board's own words (T-1872): a Codex seat's relaunch carrying
    /// words that were not the person's. Never the person's to edit.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub boards: bool,
    /// What is known of words already sent (T-2077), on a row that is
    /// `in_flight`: [`DELIVERY_IN_TURN`] or [`DELIVERY_UNCONFIRMED`]. Absent
    /// while the send is under way, and from an older daemon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<String>,
    /// The ticket's own agent is free and only a helper of the ticket holds
    /// the words (T-2114): a `!` line, a plan, a wake. `waits_on` names the
    /// ticket for both, and the row says which. False from an older daemon.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub behind_helper: bool,
}

/// `Pending::delivery`: the agent's Claude Code holds the words behind the
/// running turn.
pub const DELIVERY_IN_TURN: &str = "in_turn";
/// `Pending::delivery`: sent, and nothing says whether the agent took them.
pub const DELIVERY_UNCONFIRMED: &str = "unconfirmed";

fn is_zero_u64(n: &u64) -> bool {
    *n == 0
}

impl Pending {
    /// Is this row a queued ASK — words parked for the ticket's claude,
    /// whatever seat it is in? `ask` is a live pane, `wake` a parked claude
    /// the delivery wakes, `start` an empty seat where the delivery starts
    /// one (T-294). The three live here so no screen spells the vocabulary
    /// itself; the train's `merge` and `rebase` rows are not asks, and
    /// neither is the crown's wake (T-414) — nobody's words to send or take
    /// back, so `^y`/`^u` leave it alone.
    pub fn is_queued_ask(&self) -> bool {
        matches!(self.action, PendingAction::Ask | PendingAction::Start | PendingAction::Wake)
    }

    /// Is this a queued ask that waits on a PERSON's send — the crown's
    /// words (T-413, `by`) or a follow-up stopped by the agent's question
    /// (T-420, `held`)? Nothing delivers it on the queue's own clock, so the
    /// card says `you send` and names `^y` / `^u` beside it (T-551). The one
    /// predicate for it: an ask the daemon delivers by itself, attributed or
    /// not, must answer false here — the crown's ask the board lets it send
    /// (T-550, `sends`) among them.
    ///
    /// After a crown change, a linked board's queued words (`from_board`)
    /// also wait for the person, as in the daemon's `held_for_person` (T-1872).
    pub fn is_held(&self) -> bool {
        self.is_queued_ask()
            && !self.in_flight
            && (((self.by.is_some() || self.from_board.is_some()) && !self.sends)
                || self.held.is_some())
    }

    /// Are these the person's own queued words (T-1872)? Neither the
    /// crown's (`by`) nor a linked board's (`from_board`). The ticket page's
    /// box and field hold only these, the person's rule: "ticket page input
    /// is only for user messages to the agent". Anyone else's queued words
    /// wait in the page's corner (T-1486), or on the owed row when held.
    pub fn is_persons(&self) -> bool {
        self.is_queued_ask()
            && !self.in_flight
            && self.by.is_none()
            && self.from_board.is_none()
            && !self.boards
    }
}

/// The merge train as the board sees it (see `Command::SetAutomation`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AutomationStatus {
    /// ARMED — a connection holds it — not the preference.
    #[serde(default)]
    pub merge_train: bool,
    #[serde(default)]
    pub merge_notice: bool,
    /// Rebase asks the train (or a hand `m`) delivered, so the ticket page
    /// can say `rebase requested` without a TUI-local memory.
    #[serde(default)]
    pub train_asked: Vec<TrainAsk>,
    /// Tickets the train's fuse suspended it for.
    #[serde(default)]
    pub train_suspended: Vec<ulid::Ulid>,
    /// Tickets whose finished turn the train has yet to finish (T-678): it
    /// will ask the rebase or make the merge, its words to the agent are on
    /// their way or running, or the turn just ended and the branch has not
    /// been looked at since. The person's banner waits until it is over.
    /// Absent from an older daemon parses as none.
    #[serde(default)]
    pub holding: Vec<ulid::Ulid>,
    /// Tickets an automatic move was refused for (T-749), the last refusal
    /// each, while it stands. Absent from an older daemon parses as none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held: Vec<HeldMove>,
    /// Unix ms the train last acted (T-811): a merge, a rebase ask, a
    /// refusal it now holds. The board's workflow mark lights for a beat
    /// after it. Zero before the first; absent from an older daemon too.
    #[serde(default)]
    pub acted_at_ms: u64,
}

/// The last automatic move a ticket was refused (T-749), in the refusal's
/// own words — `pipeline running — before REVIEW` — and when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldMove {
    pub ticket: ulid::Ulid,
    pub words: String,
    pub at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrainAsk {
    pub ticket: ulid::Ulid,
    /// Asked at the CURRENT base tip — the agent has not caught up yet.
    pub current: bool,
    pub at_ms: u64,
    /// `train` or `local` — a word, `Principal::actor`'s vocabulary.
    pub by: String,
}

/// One alive `!` terminal (T-366). `ticket: None` is the checkout's.
/// `foreground` is the name of the command running in it — `None` at a
/// prompt, `Some("cargo")` mid-build — read off `#{pane_current_command}`
/// on the daemon's poll bucket; it is what makes a busy shell spin the card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalItem {
    pub ticket: Option<ulid::Ulid>,
    #[serde(default)]
    pub foreground: Option<String>,
    /// Which pane it is (`<server pid>:<pane id>`), what `CloseTerminal`
    /// names. `None` until the daemon has read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_key: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetupChoice {
    Retry,
    StartAnyway,
}

/// A launch attempt while queued/running, or the failure blocking an attached folder.
/// Historical InitRun records alone never block starts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectSetup {
    pub attempt: ulid::Ulid,
    pub failed: Vec<String>,
    pub output: Vec<String>,
    pub timed_out: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorktreeItem {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<ProjectSetup>,
    pub ticket: ulid::Ulid,
    /// Why a duplicate cannot start from this branch, before the Git checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duplicate_unavailable: Option<String>,
    pub branch: String,
    /// Status word: queued | provisioning | attached | evicted | error.
    pub status: String,
    /// The branch's work is on the default branch — its tip an ancestor of
    /// it, or its patch already up there under a squash or a rebase-merge
    /// somebody made on a forge (T-267).
    pub merged: bool,
    /// Where it landed, when that is worth saying: `origin/main`, or `main`
    /// where a squash and not a fast-forward is what put it there. Empty for
    /// the ordinary ancestor merge — the word for that is just `merged` —
    /// and empty while unmerged.
    #[serde(default)]
    pub merged_in: String,
    /// The commit on that ref carrying the branch's patch, when patch
    /// equality is what found it. Empty for a plain ancestor merge — there
    /// is no one commit to name.
    #[serde(default)]
    pub merged_oid: String,
    /// Duplicate-branch blocker (12 §12.6.7): another worktree holds this
    /// branch — commits will delete each other.
    pub conflict: bool,
    /// Commits on the branch not yet in the default branch — merge available
    /// when > 0.
    #[serde(default)]
    pub ahead: u32,
    /// The default branch moved past this branch: no fast-forward — the m
    /// flow's rebase stage comes first.
    #[serde(default)]
    pub needs_rebase: bool,
    /// The upstream `ahead` and `needs_rebase` are counted against where it
    /// is not the local base (T-786): `origin/main` on a repository a forge
    /// merges into, while the local base is behind it. Empty otherwise, and
    /// then left off the wire.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub counted: String,
    /// Error detail when status == "error" (names the failing stage), a
    /// workspace provision's `7/19` while it runs, or on an attached binding
    /// how its init script went wrong (T-614, `InitRun::detail`): `init
    /// failed ∙ exit 2`, `init timed out`. The ticket page draws it beside
    /// the branch; a run that went well says nothing.
    #[serde(default)]
    pub detail: Option<String>,
    /// Worktree directory — Some only while attached (M4b, `!` handover).
    #[serde(default)]
    pub path: Option<String>,
    /// Per-repository flags on a workspace binding (T-368), in leg order,
    /// the root leg first when there is one. Empty on a single-repo
    /// binding, and left off the wire then, so a single-repo snapshot is
    /// byte-identical to what it was.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repos: Vec<WorktreeRepoItem>,
}

impl WorktreeItem {
    pub fn setup_failure(&self) -> Option<&ProjectSetup> {
        self.setup.as_ref().filter(|s| self.status == "attached" && !s.failed.is_empty())
    }

    /// `detail` while a provisioning worktree's init script runs (T-614).
    pub const INIT_RUNNING: &'static str = "init script running";

    /// Still being made: waiting for its cut, or cut and being provisioned.
    pub fn making(&self) -> bool {
        matches!(self.status.as_str(), "queued" | "provisioning")
    }
}

/// The most keys one `ResolveTicketKeys` answers (T-1584): a screen's
/// worth and then some, never an unbounded read.
pub const RESOLVE_KEYS_MAX: usize = 256;

/// An archived ticket found by its key (T-1584, T-2017). The desktop
/// evaluates the retained column against its current column settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyedTicket {
    /// Current short key, as on the original wire.
    pub key: String,
    pub id: ulid::Ulid,
    #[serde(default)]
    pub title: String,
    /// A provisional key can still name a promoted ticket. Only present
    /// when the lookup spelling differs from the current key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_key: Option<String>,
    #[serde(default)]
    pub column: Option<String>,
    /// All hits are in the archive. False means a real archive, true a
    /// snooze. An old reply leaves this unknown and cannot imply a tick.
    #[serde(default)]
    pub snoozed: Option<bool>,
}

impl Response {
    /// Apply the limit to the request, before filtering out misses or
    /// tickets the ordinary snapshot already carries.
    pub fn resolve_ticket_keys(board: &Board, keys: &[String]) -> Self {
        let found = keys
            .iter()
            .take(RESOLVE_KEYS_MAX)
            .filter_map(|key| {
                let ticket = board.ticket_by_key(key)?;
                let archive = ticket.archived.as_ref()?;
                Some(KeyedTicket {
                    key: ticket.short_key.clone(),
                    id: ticket.id,
                    title: ticket.title.clone(),
                    requested_key: (key != &ticket.short_key).then(|| key.clone()),
                    column: Some(ticket.column.clone()),
                    snoozed: Some(archive.until.is_some()),
                })
            })
            .collect();
        Self::TicketKeys { found, archive_generation: Some(board.visit_archived(|_| {})) }
    }
}

/// One pull request of a ticket, as the forge last said it (T-739). Words,
/// not enums, for `Notice.kind`'s reason: a word a newer daemon adds must
/// not blank an older client's board.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrItem {
    pub ticket: ulid::Ulid,
    /// `github` | `gitlab`.
    pub forge: String,
    /// `owner/repo` as the remote spells it.
    pub repo: String,
    pub number: u64,
    /// The forge's title, scrubbed (T-805); empty from an older daemon.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    pub url: String,
    /// `open` | `draft` | `merged` | `closed`.
    pub state: String,
    /// `unknown` | `none` | `passed` | `cancelled` | `running` | `waiting` |
    /// `failed`.
    pub pipeline: String,
    /// The job the pipeline word is about, where the forge named one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
    #[serde(default)]
    pub conflict: bool,
    /// `none` | `required` | `approved` | `changes_requested`.
    #[serde(default)]
    pub review: String,
    /// The commit the merge landed as, once merged.
    #[serde(default)]
    pub merged_oid: String,
    /// The environments the merge commit is deployed to, as the forge names
    /// them: where the latest successful deployment is it or carries it (T-801).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deployed: Vec<String>,
    /// The environments its repository was proven not to have (T-2052), so
    /// the ticket's arrival there does not wait for this PR.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lacks: Vec<String>,
    /// Someone else's PR the ticket's agent reviewed (T-859): shown and
    /// followed, holding no merge and no gate of the ticket's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reviewed: bool,
    /// The person set it aside (T-2055): nothing on the ticket waits for it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub set_aside: bool,
    /// Unix ms the forge last touched it (T-805); zero when unknown.
    #[serde(default)]
    pub updated_ms: u64,
}

impl PrItem {
    /// The forge by its word; one this build does not know spells as
    /// GitHub does.
    pub fn forge_kind(&self) -> crate::forge::Forge {
        crate::forge::Forge::from_word(&self.forge).unwrap_or(crate::forge::Forge::GitHub)
    }

    /// The number as its forge spells it: `#42` or `!7`.
    pub fn label(&self) -> String {
        self.forge_kind().label(self.number)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum PrPreview {
    Hit { pr: Box<PrItem> },
    Gone,
    Pending,
    Busy,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PrRepository {
    pub host: String,
    pub path: String,
    #[serde(default)]
    pub forge: Option<crate::forge::Forge>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrInventory {
    #[serde(default)]
    pub complete: bool,
    #[serde(default)]
    pub repositories: std::collections::BTreeSet<PrRepository>,
    #[serde(default)]
    pub tickets: std::collections::BTreeMap<ulid::Ulid, PrRepository>,
}

/// The forge road's standing (T-739): whether a CLI reads one at all, and
/// the trouble while a repository cannot be read.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForgeStatus {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pr_preview: bool,
    #[serde(default)]
    pub pr_inventory: PrInventory,
    #[serde(default)]
    pub pr_epoch: u64,
    /// A signed-in `gh` or `glab` reads some repository of this board.
    #[serde(default)]
    pub present: bool,
    /// The last failed call's words, `repo: why`; `None` while every
    /// repository answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trouble: Option<String>,
    /// Unix ms of the last pass that answered; zero before the first.
    #[serde(default)]
    pub sampled_at_ms: u64,
    /// Unix ms of the last read that found an edge (T-811): a PR opened or
    /// bound, a pipeline, a conflict, a review, a merge, a deployment. The
    /// board's workflow mark lights for a beat after it. Zero before the
    /// first; absent from an older daemon too.
    #[serde(default)]
    pub acted_at_ms: u64,
}

/// One leg of a workspace binding (T-368): the ticket's branch in one
/// nested repository. `name == ""` is the root repository. The flags mean
/// what `WorktreeItem`'s mean, for this repository alone.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeRepoItem {
    pub name: String,
    /// The branch this leg is judged against: the repository's checked-out
    /// branch when the leg was cut (`main`, `master`, …).
    pub base: String,
    pub ahead: u32,
    pub merged: bool,
    pub needs_rebase: bool,
    pub conflict: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeOutcome {
    Merged,
    AlreadyMerged,
    /// The default branch moved past this branch — no fast-forward. The next
    /// stage asks the agent to rebase + test (`MergeToAgent`).
    NeedsRebase,
    /// Not performed; `detail` says why (sessions active, dirty checkout, …).
    Refused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromotionOutcome {
    Promoted,
    Refused,
}

/// What `MergeToAgent` pastes into the agent's session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeRequest {
    /// "Rebase onto <base>, resolve conflicts, run the tests" — the
    /// pre-merge stage when the default branch moved.
    Rebase,
    /// "Your branch was merged into <base>" — the post-merge notice.
    MergedNotice,
}

impl MergeRequest {
    /// Which of the board's templates writes this one (T-353). The two
    /// enums stay apart because `MergeRequest` is the stage of the merge
    /// flow and `AgentPrompt` is a row in Settings; this is the one seam.
    pub fn prompt(self) -> crate::prompts::AgentPrompt {
        match self {
            MergeRequest::Rebase => crate::prompts::AgentPrompt::Rebase,
            MergeRequest::MergedNotice => crate::prompts::AgentPrompt::Merged,
        }
    }
}

/// A deleted ticket riding out its grace band (D21): shown as a ghost row.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraceItem {
    pub id: ulid::Ulid,
    pub short_key: String,
    pub title: String,
    pub expires_in_secs: u64,
    pub live_sessions: usize,
}

/// A discovered foreign session (19 §4 tier 1) — daemon-computed on rescan,
/// never persisted; only attach/takeover mints a `SessionRecord` from one.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExternalItem {
    /// Mesimon drawer selector. The legacy wire name remains accepted; this
    /// is not necessarily the provider's conversation identifier.
    #[serde(rename = "claude_session_id")]
    pub id: uuid::Uuid,
    #[serde(default)]
    pub provider: AgentProvider,
    #[serde(default)]
    pub conversation_id: String,
    pub cwd: String,
    pub transcript_path: String,
    pub mtime_ms: u64,
    /// Last assistant text, truncated by the daemon.
    pub preview: Option<String>,
    /// Display name from `sessions/<pid>.json`, when one matched (11 §11.3).
    pub name: Option<String>,
    /// A possible live owner requires takeover confirmation. Positive
    /// ownership or an unavailable provider inventory cannot establish that
    /// another writer is absent (09 §9).
    pub running_elsewhere: bool,
}

/// The header resource figures (D33e). Real measurements only — RSS is a
/// `ps` aggregate over tracked sessions, never a constant times a count
/// (spike ASK-23); the PTY count is the allocation high-water mark (B-D16).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Resources {
    pub live: usize,
    pub asleep: usize,
    pub rss_bytes: u64,
    /// How many sessions the RSS aggregate actually saw.
    pub rss_measured: usize,
    pub pty_used: u32,
    pub pty_total: u32,
    /// Remaining spawn budget before the OS boundary (14 §5.1).
    pub pty_budget: u32,
    /// The header's sleep suggestion (suggestions over shortcuts, dogfood
    /// 2026-08-29): sessions on sleep-safe tickets passing the D23 floors
    /// right now, and the RSS they hold. Zero sessions = no suggestion.
    #[serde(default)]
    pub reclaim_bytes: u64,
    #[serde(default)]
    pub reclaim_sessions: usize,
    /// The header's archive suggestion: tickets whose sessions are all asleep
    /// and untouched past the hour threshold. Zero tickets = no suggestion.
    #[serde(default)]
    pub archive_tickets: usize,
    /// The disk the archive offer gives back (T-679): the worktrees of
    /// those tickets whose work has landed, which the archive tears down.
    /// A tree still being measured is not in it yet; zero = say no figure.
    #[serde(default)]
    pub archive_bytes: u64,
}

/// The state of the environment mesimon hands to new panes.
///
/// A Claude pane is exec'd directly by tmux, so it reads no shell startup file
/// of its own and gets exactly what the daemon passes it. This is how the board
/// says whether that is still current.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShellEnvStatus {
    /// None until the launch environment has been sampled, or on older daemons.
    #[serde(default)]
    pub installed_agents: Option<Vec<crate::board::AgentProvider>>,
    /// A shell startup file has changed since the environment new panes are
    /// getting was captured. What the header offers to act on.
    #[serde(default)]
    pub stale: bool,
    /// A capture is running right now.
    #[serde(default)]
    pub reloading: bool,
    /// The last capture failed and the previous environment is still in force.
    /// Offered the same way staleness is — a capture that failed once (a slow
    /// rc file, a shell that was mid-edit) otherwise leaves the user with the
    /// fallback environment and no way to ask again.
    #[serde(default)]
    pub failed: bool,
    /// How many variables the current environment carries — the menu row spends
    /// it as the concrete thing the reload would change.
    #[serde(default)]
    pub vars: usize,
    /// The shell the daemon runs for a capture and a `!` terminal. Empty
    /// from a daemon that does not say.
    #[serde(default)]
    pub shell: String,
}

impl ShellEnvStatus {
    /// Is the board's own `$SHELL` another shell than the daemon's (T-1201)?
    /// The daemon keeps the one it was started with, so a board opened in a
    /// terminal with a new login shell offers the reload that hands it over.
    /// Never on a side that does not say.
    pub fn shell_differs(&self, board: Option<&str>) -> bool {
        board.is_some_and(|b| !b.is_empty() && !self.shell.is_empty() && b != self.shell)
    }
}

/// How the daemon's `agy models` cache read stands (T-1327): whether a worker
/// is reading `agy models` right now, and why the last read left the file as
/// it was. Absent from an older daemon parses as idle with no error.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgyModelsStatus {
    #[serde(default)]
    pub reading: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl AgyModelsStatus {
    pub fn is_idle(&self) -> bool {
        !self.reading && self.error.is_none()
    }
}

/// Whether the repo's `CLAUDE.md` already tells a session to read its ticket
/// (T-217). A user who wrote the instruction into their own file has done the
/// thing the agent-brief offer (T-224) is for, and is not offered it.
///
/// A FILESYSTEM fact, which is why it rides the snapshot rather than the board:
/// the ignore stamp is board state (`Board::claude_md_ignored`) and travels with
/// it, but whether the file says the words is something only a `stat` and a read
/// can answer. The daemon samples it behind an mtime+len gate — a repo's
/// CLAUDE.md can be a hundred kilobytes and a snapshot happens on every change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClaudeMdStatus {
    /// `<repo>/CLAUDE.md`, whether or not it exists — the file `doctor` names.
    #[serde(default)]
    pub path: String,
    /// The daemon has looked at least once. False before the first sample
    /// (and from a build predating the field), which offers nothing: an
    /// unknown must never read as "missing" — that would offer to write a
    /// file on a guess. The same idiom as `RepoGit::sampled`.
    #[serde(default)]
    pub sampled: bool,
    /// `claudemd::MARKER` was found — here, or in `.claude/CLAUDE.md`. True
    /// withdraws the offer, however the words got there.
    #[serde(default)]
    pub present: bool,
    /// Whether the header offers the agent brief (T-247): computed ONCE, by
    /// the daemon, from this sample and the board's three switches
    /// (`offered`), so the chip and every other reader agree. A build
    /// predating the field sends `false`, the safe direction.
    #[serde(default)]
    pub offer: bool,
}

impl ClaudeMdStatus {
    /// The one predicate behind `offer`: a sampled repo whose file does not
    /// say the words, on a board with the tools on, the brief off, and no
    /// "never ask again" stamp. Every clause is a fact the daemon owns, so
    /// the daemon answers and the TUI reads.
    pub fn offered(&self, board: &Board) -> bool {
        self.sampled
            && !self.present
            && board.mcp_tools
            && !board.system_prompt
            && !board.claude_md_ignored
    }

    /// `self` with `offer` answered for `board` — what a snapshot carries.
    pub fn for_board(self, board: &Board) -> Self {
        let offer = self.offered(board);
        Self { offer, ..self }
    }
}

/// A commit in one direction of the checkout's upstream comparison.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitCommit {
    pub oid: String,
    pub subject: String,
}

/// The git state of the checkout the board sits in — the REPO's, not a
/// ticket's worktree (that is [`WorktreeItem`]). Sampled by the daemon off its
/// writer thread from one `git status --porcelain=v2 --branch`; the header
/// draws the branch, the arrows and the change count from it, and the Esc
/// menu's `Fetch origin` row spells the same facts in words.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoGit {
    /// A sample has landed and the directory is a git checkout. False draws
    /// nothing at all — no sample yet, or not a repository.
    #[serde(default)]
    pub sampled: bool,
    /// No ticket's worktree can be cut here yet (T-2134): the folder is no
    /// repository and holds none, or its repository has no commit. A ticket
    /// set to a worktree starts on the shared checkout meanwhile. False
    /// before the first sample.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_worktree: bool,
    /// The branch name, or the short oid while HEAD is detached.
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub detached: bool,
    /// `origin/main` — the tracking ref. None means no arrows and nothing to
    /// fetch.
    #[serde(default)]
    pub upstream: Option<String>,
    /// Commits on the branch the upstream lacks: a push is due.
    #[serde(default)]
    pub ahead: u32,
    /// Commits on the upstream the branch lacks: a pull is due. Only ever
    /// moves after a fetch, mesimon's (opt-in) or the user's own.
    #[serde(default)]
    pub behind: u32,
    /// Newest commits first, capped at 100 per direction. None means the
    /// list is unavailable (including snapshots from older daemons).
    #[serde(default)]
    pub to_push: Option<Vec<GitCommit>>,
    #[serde(default)]
    pub to_pull: Option<Vec<GitCommit>>,
    /// Entries `git status` lists: modified, staged, unmerged and untracked.
    /// On a workspace (`repos` non-empty) it is the SUM over the root and
    /// every nested repo — the number the board's checkout diff then lists.
    #[serde(default)]
    pub changed: u32,
    /// The root's immediate children that are repositories of their own
    /// (T-225, `workspace::nested_repos`), sorted. Empty on an ordinary
    /// checkout. Non-empty means the board sits on a WORKSPACE — a meta repo
    /// over its children, or a plain folder of them (then `branch` is empty:
    /// the root itself has no HEAD) — and the header names the count where
    /// it would name a branch; the branch, arrows and upstream here are the
    /// root's own and speak for nothing under it.
    #[serde(default)]
    pub repos: Vec<String>,
    /// Each nested repo's own branch against its remote, in census order
    /// (T-455) — the push / pull lists of a workspace. Filled only where the
    /// header names the workspace by its count (`repos` holds two or more);
    /// a folder of one takes that one's comparison as its own, above.
    #[serde(default)]
    pub nested: Vec<RepoSync>,
    /// A fetch is running right now.
    #[serde(default)]
    pub fetching: bool,
    /// The periodic fetch cadence (`MESIMON_GIT_FETCH`, minutes → seconds);
    /// 0 = the opt-in is off and only the menu row fetches.
    #[serde(default)]
    pub fetch_every_secs: u64,
    /// When the last fetch succeeded (unix ms); 0 = never, this daemon.
    #[serde(default)]
    pub fetched_at_ms: u64,
    /// The last fetch failed — its first stderr line. The previous
    /// remote-tracking refs stand, so `behind` is simply older than it looks.
    #[serde(default)]
    pub fetch_error: Option<String>,
}

impl RepoGit {
    /// The nested repos' arrows summed: what the workspace as a whole has
    /// to push and to pull, beside the root's own.
    pub fn nested_ahead_behind(&self) -> (u32, u32) {
        self.nested.iter().fold((0, 0), |(a, b), r| (a + r.ahead, b + r.behind))
    }
}

/// One nested repository of a workspace against its remote (T-455): the
/// fields of [`RepoGit`] that the push / pull lists read, for a child.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoSync {
    /// The census name: the child directory under the board root.
    #[serde(default)]
    pub name: String,
    /// The branch name, or the short oid while HEAD is detached.
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub detached: bool,
    /// The remote branch this one is measured against. None means no
    /// comparison, and then the counts and lists are empty.
    #[serde(default)]
    pub upstream: Option<String>,
    /// No upstream is configured, so `upstream` is the one remote branch
    /// with this branch's name. `git status` and a bare `git push` see no
    /// link; the lists compare against it all the same.
    #[serde(default)]
    pub by_name: bool,
    #[serde(default)]
    pub ahead: u32,
    #[serde(default)]
    pub behind: u32,
    /// As on [`RepoGit`]: newest first, capped at 100, None = unavailable.
    #[serde(default)]
    pub to_push: Option<Vec<GitCommit>>,
    #[serde(default)]
    pub to_pull: Option<Vec<GitCommit>>,
    /// When this repo was last fetched (unix ms): its `FETCH_HEAD`'s mtime,
    /// which every `git fetch` and `git pull` rewrites, or mesimon's own
    /// fetch, which writes no `FETCH_HEAD` — whichever is newer. 0 = never,
    /// or not known. Incoming commits are only as fresh as this.
    #[serde(default)]
    pub fetched_at_ms: u64,
    /// A fetch press is fetching this repo right now. Stamped by the daemon
    /// from its bookkeeping, like [`RepoGit::fetching`], never sampled.
    #[serde(default)]
    pub fetching: bool,
    /// mesimon's last fetch of this repo failed, and nothing has fetched it
    /// since: git's first stderr line. Stamped, like `fetching`.
    #[serde(default)]
    pub fetch_error: Option<String>,
}

/// Pushed to subscribed clients whenever board state changes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    BoardChanged,
}

#[cfg(test)]
mod tests {

    #[test]
    fn agent_hand_round_trips_the_flat_wire_bytes() {
        for wire in [
            r#"{"cmd":"agent_hand","reason":"Ready?"}"#,
            r#"{"cmd":"agent_hand","ask":{"kind":"question","why":"Choose","options":["A","B"]},"revision":2,"operation":"00000000-0000-0000-0000-000000000001","reason":"Ready?","id":"hand"}"#,
        ] {
            let command: super::Command = serde_json::from_str(wire).unwrap();
            assert_eq!(serde_json::to_string(&command).unwrap(), wire);
        }
    }

    /// T-941: the stamp comparison says only what a stamp establishes. A
    /// same-version rebuild moves the mtime alone and reads `differs`; an
    /// unreadable stamp on either side is `unknown`, never `differs`.
    #[test]
    fn a_binary_stamp_says_same_differs_or_unknown() {
        use super::{BinaryStamp, ExeStamp};
        let s = |mtime_ms, len| Some(ExeStamp { mtime_ms, len });
        assert_eq!(BinaryStamp::compare(s(5, 100), s(5, 100)), BinaryStamp::Same);
        assert_eq!(BinaryStamp::compare(s(5, 100), s(6, 100)), BinaryStamp::Differs);
        assert_eq!(BinaryStamp::compare(s(5, 100), s(5, 101)), BinaryStamp::Differs);
        assert_eq!(BinaryStamp::compare(s(6, 100), s(5, 100)), BinaryStamp::Differs, "not ordered");
        assert_eq!(BinaryStamp::compare(None, s(5, 100)), BinaryStamp::Unknown);
        assert_eq!(BinaryStamp::compare(s(5, 100), None), BinaryStamp::Unknown);
        assert_eq!(BinaryStamp::compare(None, None), BinaryStamp::Unknown);
        for (b, w) in [
            (BinaryStamp::Same, "same"),
            (BinaryStamp::Differs, "differs"),
            (BinaryStamp::Unknown, "unknown"),
        ] {
            assert_eq!(serde_json::to_string(&b).unwrap(), format!("\"{w}\""));
        }
    }

    /// T-920: a start receipt's `prompt` is the same word on the wire and on
    /// the crown's receipt, and a daemon from before it sends none.
    #[test]
    fn a_start_prompt_is_its_own_word_and_absent_from_an_older_daemon() {
        use super::StartPrompt::*;
        for (p, w) in [
            (Brief, "brief"),
            (None, "none"),
            (Queued, "queued"),
            (HeldForPerson, "held_for_person"),
        ] {
            assert_eq!(serde_json::to_string(&p).unwrap(), format!("\"{w}\""));
        }
        let old: super::Response = serde_json::from_str(
            r#"{"resp":"agent_started","key":"T-1","session_started":true,"woken":true}"#,
        )
        .unwrap();
        match old {
            super::Response::AgentStarted { prompt, budget_about, .. } => {
                assert_eq!(prompt, Option::None);
                assert_eq!(budget_about, Option::None);
            }
            other => panic!("{other:?}"),
        }
    }

    /// T-1072: a create receipt's `seen` round-trips, a worker's receipt
    /// spells none, and a daemon from before it sends none.
    #[test]
    fn a_create_receipt_s_seen_is_absent_from_an_older_daemon() {
        let old: super::Response = serde_json::from_str(
            r#"{"resp":"agent_created","key":"T-1","column":"TODO","board_version":3,"replayed":false,"workspace":"worktree"}"#,
        )
        .unwrap();
        assert!(matches!(old, super::Response::AgentCreated { seen: None, .. }), "{old:?}");
        let new = super::Response::AgentCreated {
            key: "T-1".into(),
            column: "TODO".into(),
            board_version: 3,
            replayed: false,
            workspace: "worktree".into(),
            seen: Some("receipt:x".into()),
        };
        let wire = serde_json::to_string(&new).unwrap();
        assert!(wire.contains(r#""seen":"receipt:x""#), "{wire}");
        assert!(matches!(
            serde_json::from_str(&wire).unwrap(),
            super::Response::AgentCreated { seen: Some(s), .. } if s == "receipt:x"
        ));
        let worker = wire.replace(r#","seen":"receipt:x""#, "");
        let worker: super::Response = serde_json::from_str(&worker).unwrap();
        assert!(!serde_json::to_string(&worker).unwrap().contains("seen"));
    }

    /// `Pending::action` is the wire word it was as a string (T-248): the
    /// five words round-trip byte for byte, and a word this build does not
    /// know parses as `Unknown` rather than failing the snapshot.
    #[test]
    fn pending_action_is_the_same_wire_word_and_tolerates_a_new_one() {
        use super::PendingAction::*;
        for (a, w) in
            [(Ask, "ask"), (Start, "start"), (Wake, "wake"), (Merge, "merge"), (Rebase, "rebase")]
        {
            assert_eq!(serde_json::to_string(&a).unwrap(), format!("\"{w}\""));
            assert_eq!(
                serde_json::from_str::<super::PendingAction>(&format!("\"{w}\"")).unwrap(),
                a
            );
        }
        let p: super::Pending =
            serde_json::from_str(r#"{"ticket":"01ARZ3NDEKTSV4RRFFQ69G5FAV","action":"squash"}"#)
                .unwrap();
        assert_eq!(p.action, Unknown);
        assert!(!p.is_queued_ask());
    }

    /// HELD is an ask a person must send (T-551): the crown's words or a
    /// question stop, never in flight, never a train row — and an older
    /// daemon's snapshot without either field reads as not held.
    #[test]
    fn held_is_a_queued_ask_that_waits_on_a_person() {
        use super::PendingAction::*;
        let p: super::Pending =
            serde_json::from_str(r#"{"ticket":"01ARZ3NDEKTSV4RRFFQ69G5FAV","action":"ask"}"#)
                .unwrap();
        assert!(!p.is_held(), "a person's ask goes by itself");
        let crown = super::Pending { by: Some("T-9".into()), ..p.clone() };
        assert!(crown.is_held());
        let asked = super::Pending { held: Some("agent asked".into()), ..p.clone() };
        assert!(asked.is_held());
        for action in [Start, Wake] {
            assert!(super::Pending { action, ..crown.clone() }.is_held());
        }
        assert!(!super::Pending { in_flight: true, ..crown.clone() }.is_held());
        // T-550: the crown's words the board lets it send go by the queue,
        // unless a question stopped them.
        let sends = super::Pending { sends: true, ..crown.clone() };
        assert!(!sends.is_held(), "the queue delivers it");
        assert!(super::Pending { held: Some("agent asked".into()), ..sends.clone() }.is_held());
        // T-565: parked while the agent was ALREADY on its question — a
        // person's ask, the phone's, or the crown's the board lets it send
        // — the ask arrives held, with its own key the one asking.
        let parked = super::Pending {
            held: Some("agent asked".into()),
            asking: vec!["T-3".into()],
            ..p.clone()
        };
        assert!(parked.is_held() && parked.waits_on.is_empty());
        assert!(super::Pending { by: Some("T-9".into()), sends: true, ..parked }.is_held());
        assert!(p.asking.is_empty(), "a daemon from before T-565 names no question");
        assert!(!super::Pending { action: Merge, ..crown }.is_held());
        // T-1872: changing crown holds a linked board's queued words.
        let board = super::Pending { from_board: Some("simbly".into()), ..p.clone() };
        assert!(board.is_held(), "the person sends them after a crown change");
        assert!(!super::Pending { sends: true, ..board.clone() }.is_held());
    }

    /// The person's own queued words, never the crown's or a linked
    /// board's (T-1872): only these sit in the ticket page's box.
    #[test]
    fn persons_words_are_neither_the_crown_s_nor_a_board_s() {
        let p: super::Pending =
            serde_json::from_str(r#"{"ticket":"01ARZ3NDEKTSV4RRFFQ69G5FAV","action":"ask"}"#)
                .unwrap();
        assert!(p.is_persons());
        assert!(!super::Pending { by: Some("T-9".into()), sends: true, ..p.clone() }.is_persons());
        assert!(!super::Pending { from_board: Some("simbly".into()), ..p.clone() }.is_persons());
        assert!(!super::Pending { boards: true, ..p.clone() }.is_persons(), "the board's relaunch");
        assert!(!super::Pending { in_flight: true, ..p.clone() }.is_persons(), "already going in");
        let wake = super::Pending { action: super::PendingAction::CrownWake, ..p };
        assert!(!wake.is_persons(), "not an ask at all");
    }
    use super::*;

    /// T-1532, round 1 (B3, B7): Setup like another board has a wire name of
    /// its own, which a daemon without it refuses, and the source a command
    /// carries is the daemon's own read: never written to the wire, and a
    /// client that sends one has it ignored.
    #[test]
    fn a_laid_structure_carries_no_read_on_the_wire() {
        let read = Some(Box::new(Err::<crate::structure::Source, String>("x".into())));
        let like = Command::ApplySetupLike {
            template: crate::board::Template::Kanban,
            noun: "PR".into(),
            merge_into: crate::board::MergeInto::Main,
            workspace: crate::board::WorkspaceStrategy::Worktree,
            agent_tools: crate::board::AgentTools::Full,
            like: crate::structure::Like {
                folder: "/b".into(),
                parts: Default::default(),
                digest: "d".into(),
            },
            read,
        };
        let json = serde_json::to_value(&like).unwrap();
        assert_eq!(json["cmd"], "apply_setup_like");
        assert!(json.get("read").is_none(), "{json}");
        let forged = serde_json::json!({
            "cmd": "import_board", "folder": "/b",
            "parts": { "columns": true, "tags": true, "settings": true },
            "digest": "d", "read": { "Ok": { "name": "x" } }
        });
        match serde_json::from_value::<Command>(forged).unwrap() {
            Command::ImportBoard { read, .. } => {
                assert!(read.is_none(), "a client cannot supply it")
            }
            other => panic!("{other:?}"),
        }
    }

    /// Every clause of the brief offer, one at a time (T-247: computed here,
    /// once, and read everywhere). Four are the feature's own logic; the
    /// fifth — UNSAMPLED — is the one that matters most: an older daemon and
    /// a first sample still in flight both report it, and an unknown that
    /// read as "missing" would offer on a guess.
    #[test]
    fn the_offer_stands_only_when_every_clause_holds() {
        // Off, as a board a person turned it off on would be (T-816: on by
        // default); an older TUI still reads the offer.
        let mut board = Board { system_prompt: false, ..Board::default() };
        let mut md = ClaudeMdStatus { sampled: true, ..Default::default() };
        assert!(md.offered(&board), "sampled, missing, tools on, not ignored");
        assert!(md.clone().for_board(&board).offer, "and the snapshot carries it");

        // The file already says it — however it got there.
        md.present = true;
        assert!(!md.offered(&board));
        md.present = false;

        // The tools it names are switched off, so the brief would be a lie.
        board.mcp_tools = false;
        assert!(!md.offered(&board));
        board.mcp_tools = true;

        // Already on: there is nothing left to offer.
        board.system_prompt = true;
        assert!(!md.offered(&board));
        board.system_prompt = false;

        // Answered "never".
        board.claude_md_ignored = true;
        assert!(!md.offered(&board));
        board.claude_md_ignored = false;

        // And no answer at all is not the same as "missing".
        md.sampled = false;
        assert!(!md.offered(&board), "unsampled is an unknown, not a no");
        // A daemon predating the fields sends neither, and offers nothing.
        let old: ClaudeMdStatus = serde_json::from_str(r#"{"path":"/r/CLAUDE.md"}"#).unwrap();
        assert!(!old.sampled && !old.offer);
        assert!(!old.offered(&board));
    }

    #[test]
    fn old_git_sample_has_unavailable_commit_lists() {
        let g: RepoGit = serde_json::from_str(
            r#"{"sampled":true,"branch":"main","upstream":"origin/main","ahead":2}"#,
        )
        .unwrap();
        assert_eq!(g.ahead, 2);
        assert!(g.to_push.is_none());
        assert!(g.to_pull.is_none());
    }

    /// The force-resume offer is a reply of its own (T-687): a client arms a
    /// second press on `needs_confirm` alone, so the daemon may reword the
    /// message freely and an `err` with the same words arms nothing.
    #[test]
    fn needs_confirm_is_its_own_reply_not_a_wording_of_err() {
        let offer = Response::NeedsConfirm { message: "running elsewhere".into() };
        let line = serde_json::to_string(&offer).unwrap();
        assert_eq!(line, r#"{"resp":"needs_confirm","message":"running elsewhere"}"#);
        assert!(matches!(
            serde_json::from_str::<Response>(&line).unwrap(),
            Response::NeedsConfirm { message } if message == "running elsewhere"
        ));
        assert!(matches!(
            serde_json::from_str::<Response>(r#"{"resp":"err","message":"running elsewhere"}"#)
                .unwrap(),
            Response::Err { .. }
        ));
    }

    /// An older daemon's Hello — no `build`, no `exe_stamp`, no `detached` —
    /// must still parse. The client's reader thread DROPS a line it cannot
    /// deserialize, so a required field here would surface as a 10 s response
    /// timeout and a TUI that refuses to launch, on exactly the skew these
    /// fields exist to detect. This is the test that catches a missing default.
    #[test]
    fn old_hello_json_parses() {
        let old = r#"{"resp":"hello","version":1,"daemon_pid":7}"#;
        let r: Response = serde_json::from_str(old).unwrap();
        match r {
            Response::Hello { version, daemon_pid, build, exe_stamp, detached, .. } => {
                assert_eq!(version, 1);
                assert_eq!(daemon_pid, 7);
                assert!(build.is_empty(), "absent build reads as empty");
                assert!(exe_stamp.is_none(), "absent stamp is unknown, not changed");
                assert!(!detached, "absent detached reads as not-ours-to-restart");
            }
            other => panic!("expected hello, got {other:?}"),
        }
    }

    /// A `Response::Board` from a daemon with no `notices` key parses as empty
    /// — same drop-on-parse hazard, same rule as `worktrees` before it.
    #[test]
    fn old_board_json_parses() {
        let old = r#"{"resp":"board","board":{"columns":[],"tickets":[],"sessions":[],
            "next_key":0},"grace":[]}"#;
        let r: Response = serde_json::from_str(old).unwrap();
        match r {
            Response::Board { notices, worktrees, external, git, archive_generation, .. } => {
                assert_eq!(archive_generation, None);
                assert!(notices.is_empty());
                assert!(worktrees.is_empty());
                assert!(external.is_empty());
                assert_eq!(git, RepoGit::default(), "absent git state reads as unsampled");
                assert!(!git.sampled);
            }
            other => panic!("expected board, got {other:?}"),
        }
    }

    #[test]
    fn archive_wire_old_reply_has_no_completion_evidence() {
        let old = serde_json::json!({
            "resp":"ticket_keys",
            "found":[{"key":"T-7", "id":ulid::Ulid(7), "title":"old title"}]
        });
        let Response::TicketKeys { found, archive_generation } =
            serde_json::from_value(old).unwrap()
        else {
            panic!()
        };
        assert_eq!(archive_generation, None);
        assert_eq!(
            found,
            vec![KeyedTicket {
                key: "T-7".into(),
                id: ulid::Ulid(7),
                title: "old title".into(),
                ..Default::default()
            }]
        );
    }

    #[test]
    fn archive_wire_old_reader_keeps_the_original_fields() {
        #[derive(Deserialize)]
        #[serde(tag = "resp", rename_all = "snake_case")]
        enum OldResponse {
            Board { board: Box<Board>, archived: usize },
            TicketKeys { found: Vec<OldHit> },
        }
        #[derive(Deserialize)]
        struct OldHit {
            key: String,
            id: ulid::Ulid,
            title: String,
        }
        let mut board = Board::default();
        board.tickets.push(
            serde_json::from_value(serde_json::json!({
                "id":ulid::Ulid(7), "short_key":"T-7", "title":"old title",
                "column":"RETIRED", "order":"a", "created_at":"@0", "archived":{"at":"@1"}
            }))
            .unwrap(),
        );
        let keys = vec![crate::team::provisional_key_wide(ulid::Ulid(7), 8)];
        let reply = Response::resolve_ticket_keys(&board, &keys);
        let OldResponse::TicketKeys { found } =
            serde_json::from_slice(&serde_json::to_vec(&reply).unwrap()).unwrap()
        else {
            panic!()
        };
        assert_eq!(found.len(), 1);
        let hit = &found[0];
        assert_eq!((&*hit.key, hit.id, &*hit.title), ("T-7", ulid::Ulid(7), "old title"));
        let (snapshot, archived, generation) = board.for_snapshot();
        let OldResponse::Board { board, archived } = serde_json::from_value(serde_json::json!({
            "resp":"board", "board":snapshot, "archived":archived, "archive_generation":generation
        }))
        .unwrap() else {
            panic!()
        };
        assert!(board.tickets.is_empty());
        assert_eq!(archived, 1);
    }

    /// T-1279: the crown's routine keyed read names a clean leg and counts
    /// a ticked box, keeps every other leg and open box whole, and leaves
    /// out an unrun init script and a column with no rule; a shim from
    /// before it (no `repos_clean`, no `ticked`, `automove` defaulted)
    /// still reads the answer.
    #[test]
    fn a_compact_read_says_what_is_settled_in_fewer_words() {
        let leg = |name: &str, state: &str| AgentRepoView {
            name: name.into(),
            base: "main".into(),
            merge_state: state.into(),
            ahead: u32::from(state == "ahead"),
            merged_in: None,
        };
        let row = |text: &str, done: bool| AgentSummaryRow {
            note: ulid::Ulid::nil(),
            text: text.into(),
            done,
            child_key: None,
            child_title: None,
            child_state: None,
        };
        let json = serde_json::json!({"key": "T-1", "title": "t", "column": "PRODUCTION",
            "workspace": "worktree"});
        let mut t: AgentTicketView = serde_json::from_value(json).unwrap();
        t.repos = vec![leg("root", "clean"), leg("web", "merged"), leg("api", "ahead")];
        t.repos.push(leg("infra", "clean"));
        t.summary = Some(AgentSummaryView {
            about: "how".into(),
            rows: vec![row("cause", true), row("merge MR 53", false), row("tests", true)],
            ticked: 0,
        });
        t.worktree_init = Some(AgentWorktreeInitView {
            script: ".mesimon-worktree-init.sh".into(),
            present: false,
            about: "what".into(),
            last: None,
        });
        t.automove = Some(AgentAutomoveView::default());
        let mut lean = t.clone();
        lean.compact();
        let names: Vec<_> = lean.repos.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["web", "api"]);
        assert_eq!(lean.repos_clean, ["root", "infra"]);
        let summary = lean.summary.as_ref().unwrap();
        assert_eq!(
            summary.rows.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(),
            ["merge MR 53"]
        );
        assert_eq!(summary.ticked, 2);
        assert!(lean.worktree_init.is_none() && lean.automove.is_none());
        let wire = serde_json::to_value(&lean).unwrap();
        assert!(wire.get("automove").is_none() && wire.get("worktree_init").is_none());
        assert_eq!(
            wire["summary"],
            serde_json::json!({"rows": [{"note": ulid::Ulid::nil().to_string(),
            "text": "merge MR 53", "done": false}], "ticked": 2})
        );
        // What it keeps: a run of the script, and a column's rule.
        let mut ran = t.clone();
        ran.worktree_init.as_mut().unwrap().last = Some("failed ∙ 3 s".into());
        ran.automove =
            Some(AgentAutomoveView { on_done: Some("REVIEW".into()), ..Default::default() });
        ran.compact();
        assert_eq!(ran.worktree_init.unwrap().last.as_deref(), Some("failed ∙ 3 s"));
        assert_eq!(ran.automove.unwrap().on_done.as_deref(), Some("REVIEW"));
        // A reader from before T-1279: the same fields with none of the new.
        #[derive(serde::Deserialize)]
        #[allow(dead_code)]
        struct Old {
            repos: Vec<AgentRepoView>,
            #[serde(default)]
            automove: OldAutomove,
            summary: Option<OldSummary>,
        }
        #[derive(serde::Deserialize, Default)]
        #[allow(dead_code)]
        struct OldAutomove {
            on_working: Option<String>,
        }
        #[derive(serde::Deserialize)]
        #[allow(dead_code)]
        struct OldSummary {
            #[serde(default)]
            rows: Vec<AgentSummaryRow>,
        }
        let old: Old = serde_json::from_value(wire).unwrap();
        assert_eq!(old.repos.len(), 2);
        assert_eq!(old.summary.unwrap().rows.len(), 1);
    }

    /// `get_ticket`'s answer from before T-376 carried no `automove`; it
    /// parses as a column with no rules, which is what an older daemon meant.
    #[test]
    fn old_agent_ticket_json_parses() {
        let old = r#"{"resp":"agent_ticket","ticket":{"key":"T-1","title":"t","column":"VERIFY",
            "workspace":"shared_checkout","allowed_columns":["TODO"]}}"#;
        let r: Response = serde_json::from_str(old).unwrap();
        match r {
            Response::AgentTicket { ticket } => {
                // Absent reads as no rule, as on a crown's read since T-1279.
                let automove = ticket.automove.unwrap_or_default();
                assert!(automove.is_empty());
                assert_eq!(automove.on_working, None);
                assert_eq!(automove.on_done, None);
                assert!(ticket.repos.is_empty());
            }
            other => panic!("expected agent_ticket, got {other:?}"),
        }
    }

    /// A snapshot from before T-368 has no `repos` on its worktree rows.
    #[test]
    fn old_worktree_item_json_parses() {
        let old = r#"{"ticket":"00000000000000000000000001","branch":"msmn/T-1-x",
            "status":"attached","merged":false,"conflict":false}"#;
        let w: WorktreeItem = serde_json::from_str(old).unwrap();
        assert!(w.repos.is_empty());
        assert_eq!(w.duplicate_unavailable, None);
        assert!(!serde_json::to_string(&w).unwrap().contains("duplicate_unavailable"));
    }

    /// A single-repo binding's row and ticket view carry no `repos` key at
    /// all; a workspace one round-trips its legs.
    #[test]
    fn single_repo_items_leave_repos_off_the_wire() {
        let mut w = WorktreeItem {
            setup: None,
            duplicate_unavailable: None,
            ticket: ulid::Ulid(1),
            branch: "msmn/T-1-x".into(),
            status: "attached".into(),
            merged: false,
            merged_in: String::new(),
            merged_oid: String::new(),
            conflict: false,
            ahead: 0,
            needs_rebase: false,
            counted: String::new(),
            detail: None,
            path: None,
            repos: vec![],
        };
        assert!(!serde_json::to_string(&w).unwrap().contains("repos"));
        w.repos = vec![
            WorktreeRepoItem { name: String::new(), base: "master".into(), ..Default::default() },
            WorktreeRepoItem {
                name: "api".into(),
                base: "main".into(),
                ahead: 3,
                ..Default::default()
            },
        ];
        let back: WorktreeItem = serde_json::from_str(&serde_json::to_string(&w).unwrap()).unwrap();
        assert_eq!(back.repos, w.repos);
        let mut t = AgentTicketView {
            terminal_open: false,
            key: "T-1".into(),
            key_about: None,
            title: "t".into(),
            column: "TODO".into(),
            workspace: "worktree".into(),
            branch: Some("msmn/T-1-x".into()),
            merge_state: Some("ahead".into()),
            merged_in: None,
            repos: vec![],
            repos_clean: vec![],
            merge: None,
            held: None,
            prs_about: None,
            prs: vec![],
            worktree_init: None,
            worktree_error: None,
            allowed_columns: Some(vec![]),
            column_descriptions: Default::default(),
            automove: Some(AgentAutomoveView::default()),
            tags: vec![],
            allowed_tags: Some(vec![]),
            board_version: 1,
            description: None,
            description_cut: None,
            description_from: None,
            notes: vec![],
            notes_omitted: None,
            summary: None,
            crowned: None,
            watched: false,
            crown: None,
            crown_docs: vec![],
            under_crown: None,
            background: None,
            state: None,
            open_hands: None,
            ask_route: None,
            resolved_asks: Vec::new(),
            resolved_asks_omitted: None,
            context: None,
            context_about: None,
            cost: None,
            cost_about: None,
            needs_you: None,
            helpers: Vec::new(),
            board_helpers: Vec::new(),
            assistant_asks: Vec::new(),
            asked: None,
            asks_sent: None,
            provider: None,
            queued: None,
            in_flight: None,
            work_notice: None,
            tier: None,
            told_hand: None,
            turn_secs: None,
            expected_secs: None,
            overrun: None,
            seen: None,
        };
        let json = serde_json::to_value(&t).unwrap();
        assert!(json.get("terminal_open").is_none(), "said only while one is open");
        assert!(!serde_json::to_string(&t).unwrap().contains("repos"));
        assert!(!serde_json::to_string(&t).unwrap().contains("merged_in"));
        // An agent at no stop says nothing about one (T-566), nor a crown
        // whose ask nobody dropped about that (T-568).
        assert!(!serde_json::to_string(&t).unwrap().contains("needs_you"));
        assert!(!serde_json::to_string(&t).unwrap().contains("asked"));
        // A board with no column described says nothing about it (T-467).
        assert!(!serde_json::to_string(&t).unwrap().contains("column_descriptions"));
        t.repos = vec![AgentRepoView {
            name: "api".into(),
            base: "main".into(),
            merge_state: "ahead".into(),
            ahead: 1,
            merged_in: None,
        }];
        t.repos.push(AgentRepoView {
            name: "web".into(),
            base: "main".into(),
            merge_state: "clean".into(),
            ahead: 0,
            merged_in: None,
        });
        let rows = serde_json::to_value(&t).unwrap()["repos"].clone();
        assert_eq!(rows[0]["ahead"], 1, "api reads ahead: 1");
        assert!(rows[1].get("ahead").is_none(), "web at zero says nothing");
        t.column_descriptions.insert("BACKLOG".into(), "someday".into());
        t.asked = Some(AgentAskedView {
            released: false,
            status: "dropped".into(),
            by: "person".into(),
            since_secs: Some(4),
            ask: "01J".into(),
            why: String::new(),
            earlier: Vec::new(),
        });
        let json = serde_json::to_value(&t).unwrap();
        assert_eq!(
            json["asked"],
            serde_json::json!({"status": "dropped", "by": "person", "since_secs": 4, "ask": "01J"})
        );
        // A reader from before T-938 (`by` required, no `ask` or `why`)
        // reads a view this build writes, `by` empty included.
        #[derive(Deserialize)]
        #[allow(dead_code)]
        struct OldView {
            status: String,
            by: String,
            #[serde(default)]
            since_secs: Option<u64>,
        }
        let sent = AgentAskedView {
            released: false,
            status: "sent".into(),
            by: String::new(),
            since_secs: Some(0),
            ask: "01J".into(),
            why: String::new(),
            earlier: Vec::new(),
        };
        let old: OldView = serde_json::from_value(serde_json::to_value(&sent).unwrap()).unwrap();
        assert_eq!((old.status.as_str(), old.by.as_str()), ("sent", ""));
        // An older daemon's view, with no id: it reads.
        let old: AgentAskedView =
            serde_json::from_value(serde_json::json!({"status": "dropped", "by": "board"}))
                .unwrap();
        assert!(old.ask.is_empty() && old.why.is_empty());
        let back: AgentTicketView = serde_json::from_value(json).unwrap();
        assert_eq!(back.repos, t.repos);
        assert_eq!(back.column_descriptions, t.column_descriptions);
        assert_eq!(back.asked, t.asked);
    }

    /// `Notice.kind` is a String precisely so a kind this build has never heard
    /// of still parses. An enum would fail the whole Board deserialize and the
    /// client would drop the line — blanking the board on an older client.
    #[test]
    fn unknown_notice_kind_parses() {
        let n: Notice = serde_json::from_str(r#"{"kind":"something_new","text":"hello"}"#).unwrap();
        assert_eq!(n.kind, "something_new");
        assert!(n.path.is_none());
        assert!(n.detail.is_none());
    }

    /// The new Hello round-trips with every field populated.
    #[test]
    fn hello_roundtrips_with_identity() {
        let h = Response::Hello {
            presence_token: None,
            bound_prompts: false,
            version: PROTOCOL_VERSION,
            daemon_pid: 4711,
            build: "0.1.0-alpha.1".into(),
            exe_stamp: Some(ExeStamp { mtime_ms: 1_788_046_350_000, len: 30_000_000 }),
            detached: true,
            repo_root: "/home/me/code/mesimon".into(),
            crown: Some("T-12".into()),
            board_open: Some(true),
        };
        let s = serde_json::to_string(&h).unwrap();
        let back: Response = serde_json::from_str(&s).unwrap();
        match back {
            Response::Hello { build, exe_stamp, detached, repo_root, crown, .. } => {
                assert_eq!(build, "0.1.0-alpha.1");
                assert_eq!(exe_stamp.unwrap().len, 30_000_000);
                assert!(detached);
                assert_eq!(repo_root, "/home/me/code/mesimon");
                assert_eq!(crown.as_deref(), Some("T-12"));
            }
            other => panic!("expected hello, got {other:?}"),
        }
    }

    /// The sanitizer subtracts and never adds — the mechanical half of the
    /// README's zero-prompt-injection promise for a command that types into
    /// an agent's box.
    #[test]
    fn sanitize_prompt_only_ever_removes() {
        for raw in [
            "rebase onto main",
            "  padded  ",
            "run \u{1b}[31mthe\u{1b} tests\r\nnow",
            "tabs\there",
            &"é".repeat(9000),
        ] {
            let Ok(Some(out)) = sanitize_prompt(raw) else { continue };
            let mut src = raw.chars();
            for c in out.chars() {
                assert!(
                    src.any(|s| s == c),
                    "sanitize_prompt introduced {c:?} that {raw:?} did not have"
                );
            }
            assert!(out.len() <= PROMPT_MAX_BYTES, "{} bytes", out.len());
        }
    }

    /// The ask road (T-896): a 10 KiB ask arrives whole, and one past the
    /// note cap is refused in words that say the count and the limit, never
    /// cut. Multi-byte text is counted in bytes, as the field counts it.
    #[test]
    fn a_long_ask_arrives_whole_and_a_longer_one_is_refused_in_words() {
        assert_eq!(PROMPT_MAX_BYTES, crate::board::NOTE_MAX_BYTES, "a prompt is at most a note");
        let ten_kib =
            format!("do this\n\n{}\n\nthe fact is in the last paragraph", "x".repeat(10 * 1024));
        assert_eq!(sanitize_prompt(&ten_kib), Ok(Some(ten_kib.clone())));
        let exact = "y".repeat(PROMPT_MAX_BYTES);
        assert_eq!(sanitize_prompt(&exact), Ok(Some(exact.clone())));
        let over = "z".repeat(PROMPT_MAX_BYTES + 1);
        let why = sanitize_prompt(&over).expect_err("refused");
        assert!(why.contains(&format!("{} bytes", PROMPT_MAX_BYTES + 1)), "{why}");
        assert!(why.contains(&format!("limit is {PROMPT_MAX_BYTES} bytes (32 KiB)")), "{why}");
        // Bytes, not characters: the field and the daemon count the same.
        let hebrew = "ש".repeat(PROMPT_MAX_BYTES / 2 + 1);
        let why = sanitize_prompt(&hebrew).expect_err("refused");
        assert!(why.contains(&format!("{} bytes", PROMPT_MAX_BYTES + 2)), "{why}");
        // Measured after the scrub: a control character counts for nothing.
        let padded = format!("{}\r", "w".repeat(PROMPT_MAX_BYTES));
        assert!(sanitize_prompt(&padded).is_ok(), "the CR goes before the count");
    }

    /// The three characters that would turn one prompt into a different
    /// event: CR submits early, ESC is read as a key, Tab completes. A line
    /// break is content (T-380): it rides the bracketed paste as a line of
    /// the same prompt, and `"\r\n"` is one of them.
    #[test]
    fn sanitize_prompt_drops_what_a_tty_would_act_on() {
        assert_eq!(sanitize_prompt("a\rb"), Ok(Some("ab".into())));
        assert_eq!(sanitize_prompt("a\nb"), Ok(Some("a\nb".into())));
        assert_eq!(sanitize_prompt("a\r\nb\n\nc"), Ok(Some("a\nb\n\nc".into())));
        assert_eq!(sanitize_prompt("a\u{1b}b"), Ok(Some("ab".into())));
        assert_eq!(sanitize_prompt("a\tb"), Ok(Some("ab".into())));
        // Nothing blank ever presses Enter.
        assert_eq!(sanitize_prompt(""), Ok(None));
        assert_eq!(sanitize_prompt("   "), Ok(None));
        assert_eq!(sanitize_prompt("\r\n\t"), Ok(None));
        // Whole under the cap, never a character short (9,000 `é` is 18 KB).
        let long = sanitize_prompt(&"é".repeat(9000)).expect("under the cap").expect("non-empty");
        assert_eq!(long.chars().count(), 9000);
        assert!(long.chars().all(|c| c == 'é'));
    }
}

#[cfg(test)]
mod preview_wire {
    use super::*;

    #[test]
    fn an_old_snapshot_cannot_enable_preview_and_a_default_request_only_polls() {
        let old: ForgeStatus =
            serde_json::from_str(r#"{"present":true,"sampled_at_ms":123}"#).unwrap();
        assert!(old.present);
        assert!(!old.pr_preview);
        assert_eq!(old.pr_inventory, PrInventory::default());

        let request: Command = serde_json::from_str(
            r#"{
            "cmd":"read_pr_preview",
            "identity":{"forge":"github","host":"github.com","path":"o/r","number":7}
        }"#,
        )
        .unwrap();
        assert!(matches!(request, Command::ReadPrPreview { start: false, .. }));
        assert_eq!(request.meta().action, crate::authorize::Action::Read);
        assert!(!request.meta().logged);
        assert!(!crate::mcp::agent_allows(&request));
    }
}

#[cfg(test)]
#[test]
fn focus_capability_is_optional_and_reasons_are_extensible() {
    use FocusUnavailableReason::*;
    let request: WireRequest<serde_json::Value> = serde_json::from_str("{}").unwrap();
    assert!(!request.focus_v1);
    for (wire, expected) in [
        ("ended", Ended),
        ("try_again", TryAgain),
        ("cannot_open", CannotOpen),
        ("future", CannotOpen),
    ] {
        let response: Response =
            serde_json::from_value(serde_json::json!({"resp":"focus_unavailable", "reason":wire}))
                .unwrap();
        assert!(matches!(response, Response::FocusUnavailable {reason} if reason == expected));
    }
}
