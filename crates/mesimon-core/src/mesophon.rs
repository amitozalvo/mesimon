//! The bounded owner-control surface. No paths, native argv, or local envelopes.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// An explicit one-shot human answer, never a policy or input rewrite.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionDecision {
    Allow,
    Deny,
}
impl PermissionDecision {
    pub fn hook_output(self) -> serde_json::Value {
        serde_json::json!({"hookSpecificOutput": {
            "hookEventName": "PermissionRequest", "decision": {"behavior": self}
        }})
    }
}

/// What the daemon writes down a held `mesimon approve` (T-2083): a paired
/// person's decision, or the crown's refusal with the words the agent reads
/// as its reason. The second shape has no allow, and an `approve` from
/// before it reads no decision there, so the dialog stays the person's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PermissionReply {
    Decision(PermissionDecision),
    Deny(DenyWith),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DenyWith {
    pub deny_with: String,
}

impl PermissionReply {
    pub fn hook_output(&self) -> serde_json::Value {
        match self {
            PermissionReply::Decision(decision) => decision.hook_output(),
            PermissionReply::Deny(DenyWith { deny_with }) => {
                let mut out = PermissionDecision::Deny.hook_output();
                out["hookSpecificOutput"]["decision"]["message"] = deny_with.as_str().into();
                out
            }
        }
    }
}

/// The most of a reply `mesimon approve` reads.
pub const PERMISSION_REPLY_MAX_BYTES: u64 = 16 * 1024;

/// How long a paired phone may answer a permission dialog (T-632): as long
/// as the dialog stands, within a day. The hook set's `mesimon approve`
/// holds this long in one run; the daemon's wait ends here at the latest.
pub const PERMISSION_HOLD_SECS: u64 = 24 * 60 * 60;
/// One run of the mod's `mesimon approve`: a mod's process may live ten
/// minutes at most, so the mod runs it again and the daemon's wait passes
/// from one run to the next (`--renew`), the phone's card unchanged.
pub const PERMISSION_ROUND_SECS: u64 = 540;
/// `mesimon approve --renew` exits so when its round ran out with the
/// daemon still holding the dialog: the mod runs the next round. Any other
/// exit with no decision is the end of the hold.
pub const PERMISSION_RENEW_EXIT: i32 = 75;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Permission {
    pub request: String,
    pub tool: String,
    pub input: serde_json::Value,
    pub expires_at: u64,
    /// `Dialog::shown`, over the call as it was asked. A renewal moves
    /// `expires_at` and leaves this alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown: Option<String>,
}

/// Daemon-owned Remote Control keep-awake state (T-1527), projected onto
/// [`Info`] so the TUI header and Remote Control dialog reflect reality
/// without duplicating the hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteAwake {
    /// Global preference is off.
    Off,
    /// Preference is on, but nothing on this machine can hold it awake.
    Unavailable,
    /// Preference is on, waiting for interactive Remote Control use.
    Idle,
    /// Interactive Remote Control was used within the grace window, paused on battery.
    Battery,
    /// Interactive Remote Control was used within the grace window, paused
    /// because the host power source could not be determined.
    PowerUnknown,
    /// Actively holding the machine awake on AC power.
    Holding,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Info {
    pub enabled: bool,
    pub connected: bool,
    /// Why pairing is waiting even when the relay transport is connected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pairing_hold: Option<String>,
    pub origin: String,
    pub code: Option<String>,
    /// When that code runs out, epoch ms, so a page counts down by itself
    /// (T-2071). `None` with no code, or from a daemon from before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_until_ms: Option<u64>,
    pub error: Option<String>,
    pub devices: Vec<Device>,
    /// Whether the board keeps a sealed copy at the relay for its paired
    /// browsers to read while it is away (T-698). `None` from a daemon from
    /// before, which keeps none and offers no row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shelf: Option<bool>,
    /// Live state of the daemon's AC-gated Remote Control keep-awake hold
    /// (T-1527). `None` when Remote Control is disabled or from an older daemon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub awake: Option<RemoteAwake>,
    /// The assistants connected to this board, waiting ones included
    /// (T-2047). Empty from a daemon from before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assistants: Vec<crate::assistant::Row>,
    /// An assistant's pairing code while one stands, as the person copies it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assistant_code: Option<String>,
    /// When that code runs out, epoch ms, as `code_until_ms`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assistant_code_until_ms: Option<u64>,
    /// Why this board connects no assistant: it is linked to another
    /// computer or shared with a team.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assistant_hold: Option<String>,
    /// What the standing code's assistant would be allowed: the switches
    /// the code was minted with, and nothing chosen since.
    #[serde(default)]
    pub assistant_code_switches: crate::assistant::Switches,
    /// Every assistant this board ever paired, id to name, so a note one
    /// wrote keeps its name on the board after it is unpaired.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub assistant_names: std::collections::BTreeMap<String, String>,
    /// Assistants connected on other boards of this Mac that this board can
    /// turn on with one press (T-2072), one per connection. Empty where
    /// there is none, the relay takes no such press, or a daemon is from
    /// before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assistant_offers: Vec<crate::assistant::Offer>,
    /// Whether the offers above are known: the board is online and the relay
    /// has answered its list, or takes no such press (T-2071). Until then an
    /// empty list says nothing, so a page waits before it makes a code.
    /// `None` from a daemon from before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assistant_offers_known: Option<bool>,
    /// While Remote Control is off here: the names of the assistants this
    /// Mac's other boards hold, which one press may turn on once it is on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assistants_nearby: Vec<String>,
    /// The connection a press is waiting on the relay for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assistant_attaching: Option<String>,
    /// Why the last press turned nothing on, when the relay or the wait
    /// said so after the press was answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assistant_attach_refusal: Option<String>,
    /// The connection that press was for: the refusal says nothing of any
    /// other offer (T-2071). `None` with no refusal, or from a daemon from
    /// before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assistant_attach_refused: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Device {
    pub grant: String,
    pub name: String,
    /// It is connected to this board now (T-2071).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub here: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum LocalAction {
    Status,
    /// The local Codex runtime checks a paired start immediately before handoff.
    HandInputPermit {
        session: uuid::Uuid,
        generation: u64,
        dispatch: uuid::Uuid,
    },
    Enable,
    Disable,
    Pair,
    Revoke {
        grant: String,
    },
    /// Keep the sealed copy at the relay (T-698), or empty it and stop.
    Shelf {
        on: bool,
    },
    /// Mint an assistant's pairing code (T-2047): one use, ten minutes,
    /// with the switches the assistant it pairs starts with.
    AssistantPair {
        #[serde(default)]
        switches: crate::assistant::Switches,
    },
    /// Turn on here an assistant this Mac connected on another of its
    /// boards (T-2072), by an offer's `connection`, with exactly these
    /// switches: the daemon has no default of its own.
    AssistantAttach {
        connection: String,
        switches: crate::assistant::Switches,
    },
    /// Drop the assistant's pairing code that stands.
    AssistantCancel,
    /// Turn a waiting assistant on with the three words it showed.
    AssistantConfirm {
        grant: String,
        words: String,
    },
    /// Turn one switch of one assistant on or off.
    AssistantSwitch {
        grant: String,
        switch: crate::assistant::Switch,
        on: bool,
    },
    /// Disconnect one assistant, waiting or connected.
    AssistantRevoke {
        grant: String,
    },
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PushSecret(pub String);

impl std::fmt::Debug for PushSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PushTestResult {
    pub operation: uuid::Uuid,
    pub outcome: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    #[serde(rename = "snapshot")]
    BoardSnapshot {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        hand_decision_v1: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        hand_answers_v2: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        proposal_decisions_v1: bool,
        /// Whether this page reads `shown` on a waiting card (T-2106).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        answer_shown_v1: bool,
        /// Whether this page reads `Ticket.helpers` and scoped `TicketDetail` (T-2108).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        helper_agents_v1: bool,
        /// Whether this page takes helper answer cards bound to `shown` (T-2110).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        helper_answers_v1: bool,
        /// Whether this page reads helper awareness alerts and sends `Foreground.session` (T-2111).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        helper_alerts_v1: bool,
    },
    /// Read the details of an open ticket whose board card was compacted.
    TicketDetail {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        hand_answers_v2: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        proposal_decisions_v1: bool,
        ticket: String,
        /// One agent's session UUID (`helper_agents_v1`, T-2108), scoping the
        /// reply to that agent's dialog, permission, hands and queue.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
    },
    /// Read a crown's proposed setup change on a ticket (T-1573 S4, T-1755).
    Proposal {
        ticket: String,
        #[serde(default)]
        hand: String,
    },
    /// Read one 48 KiB-bounded page of a `CROWN.md` diff on an open setup
    /// proposal, bound to `(revision, digest, doc_rev)` (T-1755).
    ProposalDiff {
        ticket: String,
        hand: String,
        revision: u64,
        digest: String,
        doc_rev: String,
        key: String,
        offset: usize,
    },
    /// Toggle one group or row's skip state on the holding host (T-1755).
    ProposalSkips {
        ticket: String,
        hand: String,
        revision: u64,
        digest: String,
        #[serde(default)]
        expected_skipped: Vec<String>,
        target: ProposalSkipTarget,
        skip: bool,
    },
    /// Apply the kept changes of an open setup proposal on the holding host (T-1755).
    ApplyProposal {
        ticket: String,
        hand: String,
        revision: u64,
        digest: String,
        review_stamp: String,
        keep: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
        operation: uuid::Uuid,
    },
    /// Reject an open setup proposal on the holding host (T-1755).
    RejectProposal {
        ticket: String,
        hand: String,
        revision: u64,
        digest: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
        operation: uuid::Uuid,
    },
    /// Undo a previously applied setup proposal once while its hand stays open (T-1755).
    UndoProposal {
        ticket: String,
        hand: String,
        operation: uuid::Uuid,
    },
    /// Dismiss a completed setup proposal receipt (T-1710, T-1755).
    DismissProposal {
        ticket: String,
        hand: String,
        revision: u64,
    },
    ReviewHand {
        ticket: String,
        hand: String,
    },
    ReplyHand {
        ticket: String,
        operation: uuid::Uuid,
        #[serde(default)]
        previous: Option<uuid::Uuid>,
        input: crate::person_hand::AnswerInput,
    },
    AnswerHand {
        ticket: String,
        operation: uuid::Uuid,
        input: crate::person_hand::AnswerInput,
    },
    /// A hand's why and detail, and a step's command, read-only (T-1884):
    /// sent only when the person opens Details and the host lists
    /// `hand_text_v1`. `HandDetail` is left as it was: an older host refuses
    /// a field it does not know.
    HandText {
        ticket: String,
        hand: String,
        revision: u64,
    },
    HandDetail {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        hand_answers_v2: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        proposal_decisions_v1: bool,
        ticket: String,
        hand: String,
    },
    AnswerDecision {
        ticket: String,
        hand: String,
        revision: u64,
        operation: uuid::Uuid,
        option: String,
        #[serde(default)]
        note: Option<String>,
    },
    /// The owner lowers one open hand for the person by id (phase 1). An
    /// empty or missing id is refused by name, not by the parser.
    LowerHandById {
        ticket: String,
        #[serde(default)]
        hand: String,
        /// Required for an unavailable typed ask. Plain hands still use the id alone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<u64>,
    },
    PushStatus,
    PushConfigure {
        expected_revision: u64,
        subscription_id: String,
        p256dh: PushSecret,
        auth: PushSecret,
        #[serde(default)]
        hide_details: bool,
        #[serde(default)]
        finished_turns: bool,
    },
    PushDisable {
        expected_revision: u64,
    },
    PushTest {
        expected_revision: u64,
    },
    Foreground {
        ticket: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        visible: Option<bool>,
        /// The agent session currently on screen (`helper_alerts_v1`, T-2111).
        /// Absent on older pages, which cover the primary agent and ticket-level items.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
    },
    Dialog {
        ticket: String,
        session: String,
        request: String,
        response: DialogAnswer,
        /// The card's `shown`, sent back only to a host that lists
        /// `answer_shown_v1`: the answer is for that card and no other.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shown: Option<String>,
    },
    Permission {
        ticket: String,
        session: String,
        request: String,
        decision: PermissionDecision,
        /// As `Dialog`'s.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shown: Option<String>,
    },
    Preview {
        ticket: String,
        session: String,
    },
    /// A page of the agent's conversation, read from its transcript file
    /// (T-626): the newest page, the one ending at `before`, or with `after`
    /// and the `conversation` it belongs to, only what was written since.
    /// The pane's screen stays `Preview`, the page's raw view.
    Transcript {
        ticket: String,
        session: String,
        #[serde(default)]
        before: Option<u64>,
        #[serde(default)]
        after: Option<u64>,
        #[serde(default)]
        conversation: Option<String>,
        /// At most this many rows, and never more than `TRANSCRIPT_ROWS`.
        #[serde(default)]
        limit: Option<u16>,
    },
    Prompt {
        ticket: String,
        session: String,
        text: String,
        #[serde(default = "queue_by_default")]
        queued: bool,
        /// The composer's tier pick (T-643), the desk ask field's `^r`: a
        /// tier id from the board reply's `tiers`, applied to the ticket
        /// first. A pick the agent did not launch on relaunches it at its
        /// next idle with the words held, so the words queue whatever
        /// `queued` said. Sent only to a host that says `tiers`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tier: Option<String>,
        /// Pictures this browser uploaded for the words (T-853), each
        /// linked from `text` as a note links one, kept with the ticket
        /// before the words go. Sent only to a host that says
        /// `ask_pictures`: an older one refuses the field.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        uploads: Vec<String>,
    },
    SendNow {
        ticket: String,
        session: String,
        /// The queued row's entry the page drew (`Queue::entry`, T-1872):
        /// the host acts on that entry or on nothing. Sent only to a host
        /// whose row carries one: an older one refuses the field.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        entry: Option<u64>,
    },
    TakeBack {
        ticket: String,
        session: String,
        /// As `SendNow`'s.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        entry: Option<u64>,
    },
    Status {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command: Option<u64>,
        /// delivery_outcome_v1: instead of a connection's command number.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        operation: Option<uuid::Uuid>,
    },
    /// File a ticket (T-497). It lands quietly: no agent starts, whatever
    /// the column says. The description becomes `notes[0]`; a tag must be
    /// one the board already has.
    Create {
        title: String,
        #[serde(default)]
        description: String,
        /// `None` lands it in the board's default column.
        #[serde(default)]
        column: Option<String>,
        #[serde(default)]
        tags: Vec<TagPick>,
        /// Pictures this browser uploaded for the description (T-670), each
        /// linked from it as a note links one, and kept only with the ticket.
        /// Sent only to a host that says `filed_pictures`: an older one
        /// refuses the field.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        uploads: Vec<String>,
    },
    /// Start an agent on a ticket that has none, or wake the one asleep
    /// on it (T-498, T-510): the board's Shift+Enter from a phone. The
    /// provider is the one the board's tiers give the ticket; `prompt` is
    /// the first turn's words, and blank it is the ticket's title and
    /// description on an empty seat, or a plain wake on a sleeping one.
    /// Answered `starting` (or `provisioning` while a worktree is cut),
    /// and the receipt turns `started` once the session runs.
    Start {
        ticket: String,
        #[serde(default)]
        prompt: Option<String>,
        /// The tier to start or wake it on (T-643), a tier id from the board
        /// reply's `tiers`: applied to the ticket first, as the desk's `^r`
        /// is before its Shift+Enter. Absent, the ticket's own. Sent only to
        /// a host that says `tiers`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tier: Option<String>,
        /// Pictures this browser uploaded for the first words (T-853), as
        /// `Prompt`'s. Sent only to a host that says `ask_pictures`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        uploads: Vec<String>,
        /// The seat's computer to start it on (T-1612), a device id from the
        /// board reply's `peer_hosts`. Absent, this host. Sent only to a
        /// host that lists peer hosts.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
    },
    /// Retitle a ticket (T-530): the board's rename from a phone. A blank
    /// title is refused; the host scrubs and caps it as it does the desk's.
    Rename {
        ticket: String,
        title: String,
    },
    /// Move a ticket to a column (T-530), before the ticket `before` names,
    /// or at the column's end without one. In its own column it is a
    /// reorder. The board's own gates apply: a column that needs the work
    /// merged refuses an unmerged ticket.
    Move {
        ticket: String,
        column: String,
        #[serde(default)]
        before: Option<String>,
    },
    /// Put one of the board's tags on a ticket, replacing the one it wore on
    /// that group, or with no `name` take the group's tag off (T-530). A tag
    /// the board does not have is refused: a phone never adds a word.
    Tag {
        ticket: String,
        group: u8,
        #[serde(default)]
        name: Option<String>,
    },
    /// Where the ticket's next agent works (T-642): its own worktree, or
    /// the shared checkout. The board's Shift+Tab from a phone, and refused
    /// as the desk refuses it once an agent runs or a worktree is cut.
    Workspace {
        ticket: String,
        worktree: bool,
    },
    /// Take a ticket off the board into the archive (T-737), the desk's
    /// `a a` from a phone, or with `restore` bring it back to its column.
    /// The desk's gates apply: an awake session on it, or an unticked box
    /// where its column asks for them all, refuses.
    Archive {
        ticket: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        restore: bool,
    },
    /// Park the ticket's agent (T-1090), the desk's `x` from a phone: the
    /// session the phone's card names, kept to be woken by a `Start`. The
    /// desk's gate applies: only an idle agent, or one stopped on a limit,
    /// parks. Answered `edited`.
    Park {
        ticket: String,
        session: String,
    },
    /// Put the crown on a ticket, or with `on` false take it off (T-1182):
    /// the desk's `^o` from a phone. One ticket wears it, so crowning this
    /// one takes it from whichever wore it; taking it off a ticket that does
    /// not wear it writes nothing. The desk's gates apply: a ticket whose
    /// agent the crown started refuses. Answered `edited`.
    Crown {
        ticket: String,
        on: bool,
    },
    /// Restart mesimon on this computer (T-1994), the board's `U` from a
    /// phone: onto the file at its own path, or with `install` first onto
    /// that release, the one `host_update.release` offers, fetched and
    /// checked as the board's own install is. Refused where a person started
    /// the daemon by hand. Answered `delivery` `restarting`; what became of
    /// it is the next board's `host_update`.
    Restart {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        install: Option<String>,
    },
    /// A ticket's notes (T-532): every note's row, the description first,
    /// and the description's body, which the ticket page shows.
    Notes {
        ticket: String,
    },
    /// One note's whole body (T-532).
    Note {
        ticket: String,
        note: String,
    },
    /// Create (no `note`), replace, or with blank text delete one note
    /// (T-532), as the desk's note editor does. `rev` is the revision the
    /// browser opened: a note that moved on since is refused as stale.
    WriteNote {
        ticket: String,
        #[serde(default)]
        note: Option<String>,
        text: String,
        #[serde(default)]
        rev: Option<u64>,
        /// Pictures this browser uploaded for the note (T-629), each linked
        /// from `text` as the desk links one. They are kept only with it.
        /// Sent only to a host that says `pictures`: an older one refuses
        /// the field.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        uploads: Vec<String>,
    },
    /// One piece of a picture for a note on `ticket` (T-629), in order: no
    /// `upload` begins one at offset zero and the answer names it, and
    /// `complete` ends it, when the host checks it is a whole PNG, or a
    /// whole JPEG where it says `picture_jpeg_v1` (T-2145). `data`
    /// is base64 of at most `PICTURE_CHUNK_BYTES`. An upload that waits ten
    /// minutes unsaved is let go. No `ticket` is a picture for the
    /// description of a ticket not filed yet (T-670), which only a host
    /// that says `filed_pictures` reads.
    Upload {
        /// On a fresh attempt, release this grant's earlier staging for the same file.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        restart: Option<ulid::Ulid>,
        /// Basename of a regular file for a ticket prompt. Absent for a picture.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ticket: Option<String>,
        #[serde(default)]
        upload: Option<String>,
        offset: usize,
        data: String,
        #[serde(default)]
        complete: bool,
    },
    /// Uploads this browser gave up on (T-2145): a send that failed, was
    /// cancelled or never left. Only its own grant's are let go, and an id
    /// that is gone already is no error. Sent only to a host that says
    /// `discard_uploads_v1`.
    DiscardUploads {
        uploads: Vec<String>,
    },
    /// Point the ticket's awake agent at a note (T-532): the desk's second
    /// `^s`, mesimon's own sentence naming the note.
    TellAgent {
        ticket: String,
        note: String,
    },
    /// One key, or a line of typing, into the ticket's agent pane (T-1208):
    /// the ticket page's key bar. Only the agent session the card names, its
    /// pane alive; never a shell. Exactly one of `key` and `text`. Answered
    /// `edited` once tmux took it. Sent only to a host that says `keys`.
    Keys {
        ticket: String,
        session: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<PaneKey>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    /// Bring a stopped agent's conversation back (T-1208): the ticket's
    /// corpse (`Board::dead_agent`, an exited record the person has not
    /// dismissed) resumed as the desk's Enter on its rail row does, with
    /// `prompt` as the first words when given. Answered as `Start` is
    /// (`starting`/`provisioning`, then `started` by `status`). Sent only to
    /// a host that says `resume`.
    Resume {
        ticket: String,
        session: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tier: Option<String>,
        /// Pictures this browser uploaded for the first words, as `Start`'s
        /// (T-1218). Every host that says `resume` reads them.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        uploads: Vec<String>,
    },
}

/// The keys a phone's key bar sends an agent pane (T-1208), each one tmux
/// key name. A closed list: nothing a phone types reaches tmux as a key
/// spelling of its own. Shift+Tab is left out on purpose: in Claude Code it
/// cycles the permission mode, which the key bar never changes mid-session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaneKey {
    Escape,
    Tab,
    Enter,
    Up,
    Down,
    Left,
    Right,
    Backspace,
    CtrlC,
    CtrlD,
    CtrlR,
}

impl PaneKey {
    /// tmux's `send-keys` name for the key.
    pub const fn tmux(self) -> &'static str {
        match self {
            PaneKey::Escape => "Escape",
            PaneKey::Tab => "Tab",
            PaneKey::Enter => "Enter",
            PaneKey::Up => "Up",
            PaneKey::Down => "Down",
            PaneKey::Left => "Left",
            PaneKey::Right => "Right",
            PaneKey::Backspace => "BSpace",
            PaneKey::CtrlC => "C-c",
            PaneKey::CtrlD => "C-d",
            PaneKey::CtrlR => "C-r",
        }
    }
}

/// The longest line a phone's key bar types into a pane at once (T-1208).
pub const KEYS_TEXT_MAX_BYTES: usize = 512;

/// Why an agent stopped (T-1208), on an exited or failed agent: the
/// record's own reason word, and when it stopped where the record says.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentExit {
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
}

/// A ticket a paired browser sealed for the host's mailbox (T-497): the
/// create op's fields and when it was written. Unknown fields are ignored,
/// not refused: a host may be older than the page that wrote the ticket.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MailTicket {
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub column: Option<String>,
    #[serde(default)]
    pub tags: Vec<TagPick>,
    /// When it was written, in the browser's clock; shown, never trusted.
    #[serde(default)]
    pub written_at: u64,
}

/// A note edit a paired browser sealed while its terminal was away (T-532):
/// `WriteNote`'s fields and when it was written. The letter says
/// `"kind": "note"`; a ticket's letter has no kind, as phase 3's page wrote it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MailNote {
    pub ticket: String,
    #[serde(default)]
    pub note: Option<String>,
    pub text: String,
    #[serde(default)]
    pub rev: Option<u64>,
    #[serde(default)]
    pub written_at: u64,
}

/// Words for a ticket's agent, sealed while the terminal was away (T-881):
/// queued on its return as the phone's Queue would, never a steer. The
/// letter says `"kind": "prompt"`; `session` is the agent the page saw, a
/// hint only, since the words are the ticket's.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MailPrompt {
    /// Shared with a live prompt whose receipt was lost.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<uuid::Uuid>,
    pub ticket: String,
    #[serde(default)]
    pub session: Option<String>,
    pub text: String,
    #[serde(default)]
    pub written_at: u64,
}

/// What a sealed letter carries.
#[derive(Clone, Debug)]
pub enum Letter {
    Ticket(MailTicket),
    Note(MailNote),
    Prompt(MailPrompt),
}

/// Read an opened letter: a note edit or a prompt when it says so, else a
/// ticket. An older host reads either as a ticket with no title and
/// refuses it, so it never files one as the other.
pub fn read_letter(body: serde_json::Value) -> Option<Letter> {
    if body.get("op").and_then(|op| op.as_str()).is_some_and(|op| op.starts_with("push_")) {
        return None;
    }
    match body.get("kind").and_then(serde_json::Value::as_str) {
        Some("note") => serde_json::from_value(body).ok().map(Letter::Note),
        Some("prompt") => serde_json::from_value(body).ok().map(Letter::Prompt),
        _ => serde_json::from_value(body).ok().map(Letter::Ticket),
    }
}

/// An answer for one saved Summary line, valid only for this exact source.
/// An unavailable child has neither a title nor a tick. The phone cannot
/// infer a total from a partial list or from the literal marks.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SubtaskRow {
    pub note: String,
    pub rev: u64,
    pub line: usize,
    pub key: String,
    pub state: SubtaskState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub done: Option<bool>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub archived: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubtaskState {
    Linked,
    ThisTicket,
    #[default]
    Unavailable,
}

/// One note as the ticket page lists it (T-532).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteRow {
    pub id: String,
    /// The body's first line, as the desk names it.
    pub name: String,
    /// Who wrote it last, in the page's words: `you`, `agent`, a paired
    /// browser's name, or a teammate's.
    pub by: String,
    /// When, in milliseconds since the epoch, the host's clock.
    pub at: u64,
    pub rev: u64,
    /// The page this note opens (T-1410), an address
    /// [`crate::artifact::page_url`] accepts; the pane draws it as an Open
    /// page button. An agy file's note has none: no host path leaves the
    /// machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opens: Option<String>,
    /// Whether a live, unskipped, not-already-so setup proposal on this host
    /// targets this `CROWN.md` row (T-1755).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub proposed: bool,
    /// A helper's note (T-2033): never the ticket's description, and its
    /// boxes are no part of the ticket's Summary.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub helper: bool,
}

impl NoteRow {
    pub fn of(meta: &crate::board::NoteMeta, by: String) -> Self {
        Self {
            id: meta.id.to_string(),
            name: meta.name.clone(),
            by,
            at: crate::board::stamp_secs(&meta.edited_at).unwrap_or(0) * 1000,
            rev: meta.rev,
            opens: meta.artifact.as_ref().and_then(|a| a.opens.page()).map(str::to_owned),
            proposed: false,
            helper: meta.helper.is_some(),
        }
    }
}

/// A short digest of a ticket's notes, ids and revisions in order (T-532):
/// a page asks for them again only when it changes. Empty for no notes.
pub fn notes_stamp(notes: &[crate::board::NoteMeta]) -> String {
    notes_stamp_with_crown(&[], notes)
}

/// [`notes_stamp`] including any live `CROWN.md` rows projected onto the
/// crowned ticket for Remote Control (T-1515). Identical to [`notes_stamp`]
/// when `crown` is empty.
pub fn notes_stamp_with_crown(
    crown: &[crate::command::CrownDocMeta],
    notes: &[crate::board::NoteMeta],
) -> String {
    if crown.is_empty() && notes.is_empty() {
        return String::new();
    }
    let crown_bytes = crown.iter().flat_map(|c| {
        let tag = match c.scope {
            crate::command::CrownScope::Global => 0u8,
            crate::command::CrownScope::Board => 1u8,
        };
        [0xffu8, tag].into_iter().chain(c.rev.to_le_bytes())
    });
    let note_bytes =
        notes.iter().flat_map(|n| n.id.to_bytes().into_iter().chain(n.rev.to_le_bytes()));
    format!("{:016x}", crate::text::fnv1a(crown_bytes.chain(note_bytes)))
}

/// A tag a new ticket wears, spelled as the board's vocabulary spells it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TagPick {
    pub group: u8,
    pub name: String,
}

/// One agent tier a phone may pick (T-643), as the desk's `^r` offers it:
/// `provider` is `claude` or `codex`, the word `Agent::provider` spells, so
/// a seat that holds an agent is offered its own provider's tiers alone.
/// `summary` is the launch in words (`Claude Code ∙ opus ∙ high`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TierOption {
    pub id: String,
    pub name: String,
    pub provider: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
}

/// One tag of the board's vocabulary, as the New ticket sheet offers it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagOption {
    pub group: u8,
    pub name: String,
    /// Index into the tag tint ramp (`board::TAG_TINTS`), the TUI's colour,
    /// or `board::NO_TINT` for a tag with no colour: the page's `.tint-10`
    /// rule draws it in the page's second ink.
    pub tint: u8,
}

impl Request {
    /// Only mutations participate in paired write replay.
    pub fn is_write(&self) -> bool {
        use Request::*;
        match self {
            BoardSnapshot { .. }
            | TicketDetail { .. }
            | HandDetail { .. }
            | HandText { .. }
            | ReviewHand { .. }
            | Proposal { .. }
            | ProposalDiff { .. }
            | Preview { .. }
            | Transcript { .. }
            | Notes { .. }
            | Note { .. }
            | PushStatus
            | Foreground { .. }
            | Status { .. } => false,
            PushConfigure { .. }
            | PushDisable { .. }
            | PushTest { .. }
            | Create { .. }
            | WriteNote { .. }
            | TellAgent { .. }
            | Upload { .. }
            | DiscardUploads { .. }
            | Rename { .. }
            | Move { .. }
            | Tag { .. }
            | Workspace { .. }
            | Archive { .. }
            | Crown { .. }
            | Restart { .. }
            | Park { .. }
            | Start { .. }
            | Resume { .. }
            | Prompt { .. }
            | SendNow { .. }
            | TakeBack { .. }
            | Keys { .. }
            | Permission { .. }
            | Dialog { .. }
            | LowerHandById { .. }
            | AnswerDecision { .. }
            | AnswerHand { .. }
            | ReplyHand { .. }
            | ProposalSkips { .. }
            | ApplyProposal { .. }
            | RejectProposal { .. }
            | UndoProposal { .. }
            | DismissProposal { .. } => true,
        }
    }

    /// The original, durable hand operation is also the envelope identity.
    pub fn inner_operation(&self) -> Option<uuid::Uuid> {
        use Request::*;
        match self {
            AnswerDecision { operation, .. }
            | AnswerHand { operation, .. }
            | ReplyHand { operation, .. }
            | ApplyProposal { operation, .. }
            | RejectProposal { operation, .. }
            | UndoProposal { operation, .. } => Some(*operation),
            _ => None,
        }
    }

    /// Existing native clients request the original compatible board representation.
    #[allow(non_upper_case_globals)]
    pub const Snapshot: Self = Self::BoardSnapshot {
        hand_decision_v1: false,
        hand_answers_v2: false,
        proposal_decisions_v1: false,
        answer_shown_v1: false,
        helper_agents_v1: false,
        helper_answers_v1: false,
        helper_alerts_v1: false,
    };
}

/// Which row or group a Remote Control skip toggle acts on (T-1755).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProposalSkipTarget {
    Group { group: usize },
    Row { key: String },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    /// Stable across transport commands on hosts advertising write_operations_v1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<uuid::Uuid>,
    pub incarnation: String,
    pub id: u64,
    pub request: Request,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Ticket {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub file_tools_off: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crown_wake_notice: Option<String>,
    /// The words queued for the ticket's agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued: Option<String>,
    /// Whose those words are and what they wait on (T-568). Beside `queued`,
    /// never in its place: an older page reads `queued` as the words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue: Option<Queue>,
    /// Who else's words wait to land in this ticket's agent and go by
    /// themselves (T-1872): a linked board's crown's, or this board's
    /// crown's. Named, never their words, which are not the person's; the
    /// page's `queued` row is the person's own (or words held for their
    /// send). An older page reads nothing here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waiting: Vec<Waiting>,
    pub id: String,
    pub key: String,
    pub title: String,
    pub column: String,
    /// The agent holding the ticket's seat, awake or parked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<Agent>,
    /// The ticket's stopped agent (T-1218): the corpse the rail keeps, where
    /// no agent holds the seat, so a phone can resume it. Its own field: a
    /// page from before T-1208 reads any `agent` as a held seat and would
    /// offer no start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped: Option<Agent>,
    /// Standing helpers on the ticket (`helper_agents_v1`, T-2108): seated
    /// helpers first, then ended corpses in slot order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub helpers: Vec<HelperAgent>,
    /// How many standing helpers were dropped to keep the reply within 68 KiB.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub helpers_omitted: u32,
    /// The tags the ticket wears, each with the TUI's tint (T-497).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<TagOption>,
    /// A ticket a paired browser filed, once it was picked up at the desk
    /// (T-497): the browser that filed it turns its ticks teal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picked: Option<Picked>,
    /// How many notes the ticket has, the description included (T-532).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub notes: u32,
    /// Digest of note revisions and any visible sub-task results. The page
    /// asks for the notes again only when it changes.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub noted: String,
    /// The ticket wears the crown (T-623): its agent edits every ticket.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub crown: bool,
    /// The crown's latest edit of this ticket, within the hour (T-623).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crowned: Option<Crowned>,
    /// Where the ticket's code lives (T-642), when the TUI would say so or
    /// the choice is still open; absent for a shared checkout that is
    /// settled, and on a board with no repository on the host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<Workspace>,
    /// The tier id the ticket's next launch runs on (T-643): its pick, or
    /// the board's default. Absent from an older host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<String>,
    /// When the ticket was created (T-668): milliseconds since the epoch,
    /// the host's clock. Now lists a ticket created within the hour.
    /// Absent from an older host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<u64>,
    /// A shell open on the ticket (T-948): its `!` terminal or a saved
    /// shell session, which the TUI's card counts and `agent` never carries.
    /// Absent where none is open, and from an older host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<Shell>,
    /// The ticket's hands for the person on its card (phase 1): the newest
    /// open one's words and how many more are open. Absent with none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hand: Option<CardHand>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub person_hands: Vec<HandSummary>,
    /// Control board that projected these hands. A sibling cannot act on them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hand_board: Option<String>,
    /// This card has more detail available from `TicketDetail`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub detail_omitted: bool,
    /// Fingerprint of the ticket's full details, independent of live previews.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail_stamp: Option<String>,
    /// The seat computer that holds the ticket, device id hex (T-1627), as
    /// this host resolves it: where a start, a prompt or a letter for it
    /// goes. On a board of the person's own seat, for a paired browser.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holder_device: Option<String>,
    /// Since when that computer holds it, epoch ms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holder_since_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeated_asks: Option<crate::board::RepeatedAsks>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_notice: Option<String>,
}

/// A card's hands (phase 1): the newest open reason and the rest's count.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardHand {
    pub reason: String,
    #[serde(default)]
    pub more: u32,
}

/// A hand belongs to the ticket even after the asking session has left.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HandSummary {
    #[serde(flatten)]
    pub row: HandRow,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub receipt_omitted: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<String>,
    /// A newer page can inspect this hand through the holder before replying.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<HandReview>,
    pub session: String,
    pub asker: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub earlier_conversation: bool,
    pub kind: String,
    pub status: String,
    pub waits: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_undo_proposal: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub undo_busy: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_dismiss_proposal: bool,
    /// The host holds a detail or a step's command for this hand (T-1884):
    /// `HandText` reads it. The body is never in the board answer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_detail: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandReview {
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<uuid::Uuid>,
}

/// One open hand for the person in the asker's conversation (phase 1).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandRow {
    pub id: String,
    /// When it was raised, milliseconds since the epoch, the host's clock.
    pub ms: u64,
    pub reason: String,
    /// On a closed row: `person` when the person lowered it, `agent` when
    /// its asker withdrew it, and when.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_ms: Option<u64>,
    /// A crown's proposed setup change (T-1573 S4): the phone shows it
    /// (`Request::Proposal`) and applies nothing; the body is not here.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub setup: bool,
    /// The hand's revision, so a renewed proposal reads afresh.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub revision: u64,
}

fn is_zero_u64(n: &u64) -> bool {
    *n == 0
}

fn is_zero_usize(n: &usize) -> bool {
    *n == 0
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposalCounts {
    pub applied: usize,
    pub skipped: usize,
    pub held: usize,
    pub refused: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposalImpact {
    pub word: String,
    pub detail: String,
}

/// A crown's proposed setup change as a phone reads it (T-1573 S4, T-1755):
/// words the host composed, never the proposal's internal types, so a newer
/// host's word cannot fail an older page.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposalSheet {
    #[serde(default)]
    pub reason: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    #[serde(default)]
    pub count: usize,
    #[serde(default)]
    pub groups: Vec<SheetGroup>,
    /// Some diff rows were left off to fit the answer: the whole diff is
    /// fetched via `ProposalDiff` or shown on the board.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub diff_truncated: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub digest: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keep: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub review_stamp: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_decide: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_clarify: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counts: Option<ProposalCounts>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub arms: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub impacts: Vec<ProposalImpact>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proposed_docs: Vec<String>,
    /// T-1836: one line per change in the Settings dialog's words, as the
    /// board's sheet draws them. A page that reads `lines` draws them and
    /// approves or rejects the whole; an older page reads `groups`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<SheetLine>,
    /// The grey sentences under the lines, only those that apply.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// Why Approve is off: a target moved since the crown asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked: Option<String>,
}

/// One line of a proposal (T-1836), `proposal::Line` on the wire.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SheetLine {
    #[serde(default)]
    pub what: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub before: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub after: String,
    /// A heading over the indented lines of one place.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub head: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub indent: bool,
    /// `""`, `"already so"`, or what is there now since the crown asked.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub state: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changed: bool,
    /// A `CROWN.md` line's diff: added, removed and context rows, no hunk
    /// heads, no line numbers. Cut from its tail to fit the answer, the rest
    /// read by `ProposalDiff` pages at `key` and `doc_rev`, `diff_total` rows
    /// in all.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diff: Vec<SheetDiffRow>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc_rev: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub diff_total: usize,
}

/// Consecutive changes to one target: a column, a tier, a `CROWN.md`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SheetGroup {
    #[serde(default)]
    pub head: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub impact: Vec<String>,
    #[serde(default)]
    pub rows: Vec<SheetRow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diff: Vec<SheetDiffRow>,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub index: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc_rev: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub diff_total: usize,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tick: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub toggle: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unread_diff: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub states: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SheetRow {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub section: String,
    #[serde(default)]
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub before: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub after: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub impact: Vec<String>,
    /// The crown's own reason for this change.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    /// The person skipped it on the board.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skipped: bool,
    /// Where it stands now: empty while open, else `already so`,
    /// `held: …` or `unfinished`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub status: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tick: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub toggle: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub does: String,
}

/// One row of a `CROWN.md` diff: the mark (`@@`, ` `, `+`, `-`), the
/// file's line number and the text, each a cell of its own.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SheetDiffRow {
    #[serde(default)]
    pub mark: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    #[serde(default)]
    pub text: String,
}

/// A ticket's open shell as a phone reads it (T-948), the TUI card's law:
/// a command running in it is work and spins, a shell at its prompt is
/// only there. No command line: the card says no more than that.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shell {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub busy: bool,
}

/// A ticket's workspace as a phone reads it (T-642): the TUI card's
/// worktree mark and the ticket page's branch row. Words, never enums, so
/// a newer host's word does not fail an older page. No path: the branch
/// names the worktree.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Workspace {
    /// `worktree`, `shared` or `adopt`: the ticket's choice.
    pub kind: String,
    /// The choice may still change: no agent stands in the directory and
    /// no worktree is cut (the desk's `set_workspace` lock).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub open: bool,
    /// The worktree's branch, once it has one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub branch: String,
    /// The card's state word: `planned` (asked for, not cut yet),
    /// `provisioning`, `error`, `evicted`, `conflict`, `merged`, `behind`,
    /// `ahead` or `clean`. Empty for a shared checkout.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub state: String,
    /// Commits on the branch the default branch lacks.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub ahead: u32,
    /// A provision's progress (`7/19`, `init script running`) or how the
    /// init script failed; never a stage's error text, which may name a
    /// path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// A ticket's workspace for a phone (T-642), from the desk's own facts:
/// its strategy, whether `set_workspace` would take a change, and the
/// worktree row the TUI draws. `None` where the TUI's card and page say
/// nothing and nothing can be chosen.
pub fn workspace(
    strategy: crate::board::WorkspaceStrategy,
    open: bool,
    wt: Option<&crate::command::WorktreeItem>,
) -> Option<Workspace> {
    use crate::board::WorkspaceStrategy as S;
    let kind = match strategy {
        S::Worktree => "worktree",
        S::SharedCheckout => "shared",
        S::AdoptExisting => "adopt",
    };
    let Some(w) = wt else {
        let planned = strategy == S::Worktree;
        return (planned || open).then(|| Workspace {
            kind: kind.into(),
            open,
            state: if planned { "planned".into() } else { String::new() },
            ..Workspace::default()
        });
    };
    // The card's order (`card::worktree_mark`): what is wrong first.
    let state = match w.status.as_str() {
        _ if w.making() => "provisioning",
        _ if w.setup_failure().is_some() => "error",
        "error" => "error",
        "evicted" => "evicted",
        _ if w.conflict => "conflict",
        _ if w.merged => "merged",
        _ if w.needs_rebase => "behind",
        _ if w.ahead > 0 => "ahead",
        _ => "clean",
    };
    Some(Workspace {
        kind: kind.into(),
        open,
        branch: crate::text::scrub_text(&w.branch),
        state: state.into(),
        ahead: w.ahead,
        detail: if state == "error" {
            None
        } else {
            w.detail.as_deref().map(crate::text::scrub_text)
        },
    })
}

/// What the crown last did to a ticket (T-623), as the TUI's card says it
/// for a beat: `action` is the card's word (`moved`, `started`, `woke`…),
/// never an enum, so a newer host's word does not fail an older page; `by`
/// is the key of the ticket whose agent did it, or for `woke` the worker
/// whose news woke the crown.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Crowned {
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// Milliseconds since the epoch, the host's clock.
    pub at: u64,
}

fn is_false(b: &bool) -> bool {
    !b
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// A queued ask's facts as a phone reads them (T-568), the board's own row
/// (`command::Pending`) in its fields: whose words they are, whether they
/// wait on a person's send, and whose turn or answer they wait on.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Queue {
    /// The key of the crown ticket whose agent queued the words (T-413);
    /// absent for a person's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// The crown's words go by the queue like a person's (T-550); a crown's
    /// that does not send waits on a person's send.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sends: bool,
    /// Why the board held the words for a person's send: `agent asked`
    /// when the agent stopped on a question (T-420, T-565).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<String>,
    /// The keys whose turn the words wait for, the ticket's own among them
    /// while its own agent works (`Pending::waits_on`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waits: Vec<String>,
    /// The keys among those whose agent is on a question, which a person
    /// answers; for held words, the ticket's own while its agent asks
    /// (`Pending::asking`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asking: Vec<String>,
    /// The linked board whose crown's words these are (T-733, T-1872),
    /// held for a person's send.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board: Option<String>,
    /// `board` names a connected assistant, and no board (T-2062): its
    /// words to this board's crown. Absent from an older host.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub assistant: bool,
    /// The queue entry this row is (T-1872): a page's Send now and Take
    /// back name it, and the host acts on that entry or on nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<u64>,
}

/// Words waiting to land in a ticket's agent that are not the person's
/// and go by themselves (T-1872): whose, never what they say.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waiting {
    /// The linked board's name, or the crown ticket's key.
    pub from: String,
    /// `from` names a linked board, not this board's crown.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub board: bool,
    /// `from` names a connected assistant (T-2062), which `board` is then
    /// also set for, so a page from before this reads a row and not nothing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub assistant: bool,
}

/// Whose queued words a phone's prompt took the place of (T-568): `by` is
/// the crown ticket's key for its agent's words, `held` for a person's
/// words the board held on a question, and `you` for a person's own. A
/// word, never an enum, so a newer host's word does not fail an older page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Replaced {
    pub by: String,
}

/// How a phone's ticket was picked up, and when: `by` is `desk` (its page was
/// opened in the TUI) or `agent` (an agent started on it). A word, never an
/// enum, so a newer host's word does not fail an older browser's board.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Picked {
    pub by: String,
    /// Milliseconds since the epoch, the host's clock.
    pub at: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Agent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission: Option<Permission>,
    /// Ask for the full input in the ticket detail before offering approval.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub permission_omitted: bool,
    /// Why the person must review the current command in the terminal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_refusal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialog: Option<Dialog>,
    /// The dialog still stands and is available in the ticket detail.
    /// Older pages point the person to the Terminal tab.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dialog_omitted: bool,
    /// agy reported a review that can only be decided in its pane.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pane_review: bool,
    /// The folder trust dialog the agent stopped on before it started
    /// (T-844), while it stands. Its own field: a browser from before it
    /// draws nothing for a field it does not know, where an unknown
    /// `dialog` kind would have broken its page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust: Option<Trust>,
    /// A startup step the person completes in the pane.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub startup_notice: Option<String>,
    pub session: String,
    pub provider: String,
    pub state: String,
    pub promptable: bool,
    /// When the agent entered `state`: milliseconds since the epoch, the
    /// host's clock (T-497).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
    /// The step a working turn is on, one line: a tool call, or `thinking`.
    /// Read from the transcript, as the TUI's card reads it. Live only: a
    /// browser never keeps it with the remembered board.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doing: Option<String>,
    /// The conversation row `doing` was read from (T-1904), where the host
    /// knows it for certain: the conversation's rows draw the call and its
    /// live step as one by it. Absent where the step is not read from the
    /// record its row is (a Codex preview, an agy write with no row), and
    /// from an older host; a page then draws both. Live only, like `doing`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doing_row: Option<StepRow>,
    /// The first line of the agent's latest reply. Live only, like `doing`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said: Option<String>,
    /// The words the agent is writing now (T-1476): the sentence the mod
    /// heard displayed while the transcript has nothing as new, whole up to
    /// `LIVE_MAX_BYTES`, so the ticket page's conversation shows them as
    /// the TUI's ticket page does. Live only, like `doing`; absent once the
    /// file holds them, on any other road, and from an older host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live: Option<String>,
    /// The tier id this agent launched on (T-643). Beside a ticket `tier`
    /// that differs, the agent switches at its next idle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<String>,
    /// Why it stopped (T-1208), on an `exited` or `failed` agent alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<AgentExit>,
    /// Whether this host answers the agent's `dialog` from the phone's
    /// card (T-1218): its own test, per provider (a Codex seat takes one
    /// single-choice question, never a batch). Only beside a `dialog`; a
    /// host from before says nothing and the page judges by the shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_answers: Option<bool>,
    /// Words an earlier answer typed are still in the dialog's field, so it
    /// is finished in the pane (T-2106). Only for a page that reads `shown`;
    /// an older one reads `card_answers: false`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub text_left: bool,
    /// The ticket's raised hand, while it is up and this agent raised it
    /// (T-1304): the conversation draws it as the ticket page does (T-1155).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hand: Option<Hand>,
    /// This agent's own open hands for the person, raise order (phase 1).
    /// `hand` stays for a page from before it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hands: Vec<HandRow>,
}

/// One helper on a ticket (`helper_agents_v1`, T-2108): its role name, crown
/// ownership, write block reason, own queue and detail stamp, plus all `Agent`
/// fields (`agent.tier` carries the human-readable tier name).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HelperAgent {
    pub name: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub crown_started: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked: Option<String>,
    /// An answer already in progress. Independent of prompt eligibility.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_blocked: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue: Option<Queue>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waiting: Vec<Waiting>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub detail_omitted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail_stamp: Option<String>,
    #[serde(flatten)]
    pub agent: Agent,
}

/// A raised hand as a phone reads it (T-1304): its words, the board's own
/// (`board::Raised::reason`, already one capped line), and when it went up.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hand {
    /// Milliseconds since the epoch, the host's clock: the board's stamp is
    /// whole seconds.
    pub ms: u64,
    pub reason: String,
}

/// The page a pairing QR opens (T-497): the relay's browser origin with the
/// code in the fragment, which a browser never sends to the relay. The page
/// fills the code in and waits for Connect.
pub fn pair_link(origin: &str, code: &str) -> String {
    format!("{}/#pair={code}", origin.trim_end_matches('/'))
}

/// The longest line of an agent's words a phone is sent (T-497): one row.
pub const LINE_MAX_BYTES: usize = 200;
/// The most of an agent's live words a phone is sent (T-1476): a few
/// paragraphs, so a board of working agents stays well under its cap.
pub const LIVE_MAX_BYTES: usize = 1200;

/// Live words for a phone (T-1476): scrubbed where they leave for another
/// process, capped, and nothing when blank.
/// Its lines stay lines: the scrub runs on each, as a control character
/// the newline is not kept by it.
pub fn live_words(text: &str) -> Option<String> {
    let text: Vec<String> = text.lines().map(crate::text::scrub_text).collect();
    crate::text::nonblank(crate::text::cap_bytes(text.join("\n").trim(), LIVE_MAX_BYTES))
}

/// A reply's first line for a phone (T-497): the first line that says
/// something, without its heading, quote or bullet marker or its emphasis,
/// scrubbed where it leaves for another process and capped.
pub fn reply_line(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    let line = line.trim_start_matches(['#', '>']).trim_start();
    // A bullet needs its space: `*emphasis*` is not one.
    let line = ["- ", "* ", "+ "].iter().find_map(|b| line.strip_prefix(b)).unwrap_or(line);
    step_line(&line.replace("**", "").replace('`', ""))
}

/// A step's words on one row (T-497): scrubbed and capped, as `reply_line`.
pub fn step_line(step: &str) -> Option<String> {
    let flat = crate::text::scrub_text(&step.replace(['\n', '\t'], " "));
    crate::text::nonblank(crate::text::cap_bytes(&flat, LINE_MAX_BYTES))
}

/// Which conversation row a live step is (T-1904): the parts its row is
/// known by on a transcript page, the page's `conversation`, the record's
/// offset (`TranscriptRow::at`) and the row's place among that record's
/// rows (0 for the first), so one record's several calls are told apart.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepRow {
    pub conversation: String,
    pub at: u64,
    pub n: u32,
}

/// One row of a transcript page (T-626).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptRow {
    /// The byte offset of the record the row came from: its place in the
    /// file, the same for good. One record may give several rows.
    pub at: u64,
    pub kind: RowKind,
    pub text: String,
    /// When the record was written, epoch ms, where it says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RowKind {
    /// The person's words.
    Prompt,
    /// The agent's words: a reply, or a progress note between tool calls.
    Reply,
    /// An intermediate thought summary on a step with no reply yet (T-1536).
    Thought,
    /// One tool call, on one line.
    Tool,
    /// What happened to the conversation: interrupted, compacted, cleared.
    Notice,
}

/// The most rows a transcript page carries (T-626).
pub const TRANSCRIPT_ROWS: usize = 200;
/// The longest row a phone is sent (T-626); a longer reply is cut and says so.
pub const TRANSCRIPT_ROW_MAX_BYTES: usize = 8 * 1024;
/// A page's rows, serialized, stay under this (T-626): a sealed answer over
/// 48 KiB is refused whole.
pub const TRANSCRIPT_PAGE_BYTES: usize = 32 * 1024;

impl TranscriptRow {
    /// A row's words as a phone is sent them (T-626): lines kept, controls
    /// and format hazards gone. Whole: the page cuts them (`capped`). `None`
    /// for words that say nothing.
    pub fn new(at: u64, kind: RowKind, text: &str, ms: Option<u64>) -> Option<Self> {
        let text = crate::text::scrub_lines(&text.replace('\t', "  "));
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        Some(TranscriptRow { at, kind, text: text.to_string(), ms })
    }
    /// The row cut at `max` bytes, saying so: a phone's `TRANSCRIPT_ROW_MAX_BYTES`
    /// (T-626), or the more the ticket page reads (T-921's measure).
    pub fn capped(mut self, max: usize) -> Self {
        if self.text.len() > max {
            let cut = crate::text::cap_bytes(&self.text, max.saturating_sub(3)).trim_end();
            self.text = format!("{cut}…");
        }
        self
    }
    /// A tool call's row: one line, as `step_line` draws a working step.
    pub fn tool(at: u64, label: &str, ms: Option<u64>) -> Option<Self> {
        Some(TranscriptRow { at, kind: RowKind::Tool, text: step_line(label)?, ms })
    }
    /// A `raise_hand` call's rows (T-1155): the call's step, then its
    /// reason whole as the agent's words, so a raised hand stays in the
    /// conversation after it comes down. A reader knows the reason by the
    /// call right before it, in the same record (`is_hand_reason`).
    pub fn hand(at: u64, label: &str, reason: &str, ms: Option<u64>) -> Vec<Self> {
        let step = Self::tool(at, label, ms);
        let said = step.as_ref().and_then(|_| Self::new(at, RowKind::Reply, reason, ms));
        step.into_iter().chain(said).collect()
    }
}

/// One thing the crown did, as a conversation says it (T-1264): the ticket
/// page's line (`crownact::Line`) in a phone's words.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActRow {
    /// When it was done, epoch ms, the host's clock.
    pub ms: u64,
    /// The sentence: `crown moved this ticket to REVIEW`.
    pub text: String,
    /// Words across boards, which wear the bolt instead of the crown.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub road: bool,
    /// Words the act carried into this conversation: the row sits over the
    /// prompt that holds them, the first one dated at or after it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub prompt: bool,
    /// Those words' key (`crownact::words_key`, sixteen hex digits), so the
    /// page knows the prompt that holds them for the crown's, or the other
    /// board's crown's, not the person's (T-1309). Absent from an older host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub words: Option<String>,
    /// Words the act carries itself: the crown's answer.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body: String,
    /// What started the crown's turn: `after you asked the crown`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
}

/// The most a page's acts carry, serialized (T-1264): the newest that fit,
/// beside a page of rows (`TRANSCRIPT_PAGE_BYTES`) under a sealed answer's
/// 48 KiB.
pub const TRANSCRIPT_ACTS_BYTES: usize = 8 * 1024;

impl ActRow {
    /// A conversation's acts as a phone is sent them: scrubbed, each part
    /// capped, the newest that fit in `TRANSCRIPT_ACTS_BYTES`, oldest first.
    pub fn page(lines: &[crate::crownact::Line]) -> Vec<Self> {
        let mut out = Vec::new();
        let mut bytes = 0;
        for l in lines.iter().rev() {
            let Some(text) = step_line(&l.head) else { continue };
            let row = ActRow {
                ms: l.ms,
                text,
                road: l.road,
                prompt: l.words.is_some(),
                words: l.words.map(|w| format!("{w:016x}")),
                body: {
                    let clean = crate::text::scrub_lines(&l.body);
                    if l.rename {
                        crate::text::cap_bytes(&clean, crate::crownact::RENAME_BODY_BYTES)
                    } else {
                        crate::text::cap_bytes(&clean, crate::crownact::DETAIL_BYTES).trim()
                    }
                    .to_string()
                },
                cause: l.cause.as_deref().and_then(step_line),
            };
            bytes += serde_json::to_string(&row).map_or(usize::MAX, |s| s.len() + 1);
            if bytes > TRANSCRIPT_ACTS_BYTES {
                break;
            }
            out.push(row);
        }
        out.reverse();
        out
    }
}

/// One of the person's answers a conversation was sent (T-1610), as a phone
/// reads it: the page finds the prompt that holds the delivered words by
/// their key near their dispatch, as the ticket page does (T-1607), and
/// shows `text` in its place, the person's own words and `Note: …` lines,
/// never the quote or the tail the daemon composed around them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerRow {
    /// When the words went, epoch ms, the host's clock.
    pub ms: u64,
    /// The delivered words' key (`crownact::words_key`, sixteen hex digits,
    /// as `ActRow::words`).
    pub words: String,
    /// What the prompt shows instead.
    pub text: String,
}

/// The most a page's answers carry, serialized (T-1610): the newest that
/// fit, beside a page of rows and its acts under a sealed answer's 48 KiB.
pub const TRANSCRIPT_ANSWERS_BYTES: usize = 4 * 1024;
/// The longest answer a phone is sent; a longer one is cut and says so.
pub const ANSWER_MAX_BYTES: usize = 2 * 1024;

impl AnswerRow {
    /// A conversation's delivered answers as a phone is sent them: scrubbed
    /// with their lines kept, each capped, the newest that fit in
    /// `TRANSCRIPT_ANSWERS_BYTES`, oldest first.
    pub fn page(delivered: &[crate::person_hand::Delivered]) -> Vec<Self> {
        let mut out = Vec::new();
        let mut bytes = 0;
        for d in delivered.iter().rev() {
            let clean = crate::text::scrub_lines(&d.shown);
            let clean = clean.trim();
            let text = if clean.len() > ANSWER_MAX_BYTES {
                let cut = crate::text::cap_bytes(clean, ANSWER_MAX_BYTES - 3).trim_end();
                format!("{cut}…")
            } else {
                clean.to_string()
            };
            if text.is_empty() {
                continue;
            }
            let row = AnswerRow { ms: d.sent_ms, words: format!("{:016x}", d.key), text };
            bytes += serde_json::to_string(&row).map_or(usize::MAX, |s| s.len() + 1);
            if bytes > TRANSCRIPT_ANSWERS_BYTES {
                break;
            }
            out.push(row);
        }
        out.reverse();
        out
    }
}

/// The tool a step's line names (`Read src/main.rs`, `Bash(cargo test)`).
pub fn step_tool(text: &str) -> &str {
    let end = text
        .char_indices()
        .find(|(_, c)| !(c.is_alphanumeric() || matches!(c, '_' | '.' | '-')))
        .map_or(text.len(), |(i, _)| i);
    &text[..end]
}

/// Whether a tool's name is mesimon's `raise_hand` (T-1155), as Claude Code
/// (`mcp__mesimon__raise_hand`) or Codex names it.
pub fn is_raise_hand(name: &str) -> bool {
    name == "raise_hand" || name.ends_with("__raise_hand") || name.ends_with(".raise_hand")
}

/// Whether `rows[i]` is a raised hand's reason (`TranscriptRow::hand`): the
/// agent's words right after a `raise_hand` step of the same record.
pub fn is_hand_reason(rows: &[TranscriptRow], i: usize) -> bool {
    let (Some(row), Some(step)) = (rows.get(i), i.checked_sub(1).and_then(|j| rows.get(j))) else {
        return false;
    };
    row.kind == RowKind::Reply
        && step.kind == RowKind::Tool
        && step.at == row.at
        && is_raise_hand(step_tool(&step.text))
}

/// The computer's own mesimon as a paired browser's Settings shows it
/// (T-1994): the build its daemon runs, what a `Restart` would run instead,
/// and a restart under way or refused.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostUpdate {
    /// The running daemon's version.
    pub build: String,
    /// The file at the daemon's own path changed since it started (a
    /// rebuild, an install, a brew upgrade): a restart runs it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub rebuilt: bool,
    /// A newer published release this computer's board offers, its tag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<String>,
    /// Homebrew installed this mesimon, so `brew upgrade mesimon` installs
    /// the release and a `Restart` never does.
    #[serde(default, skip_serializing_if = "is_false")]
    pub brew: bool,
    /// The daemon takes a `Restart`: mesimon started it, not a person.
    #[serde(default, skip_serializing_if = "is_false")]
    pub restartable: bool,
    /// What a `Restart` is doing: `installing` or `restarting`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
    /// Why the last `Restart` restarted nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
}

/// One of the person's other computers in a board's seat (T-1612), as the
/// board reply lists it for a start to name.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerHost {
    /// The computer's device id, hex: what `Start`'s `host` names.
    pub device: String,
    pub display_name: String,
    /// It wrote its presence recently enough to take a start.
    #[serde(default, skip_serializing_if = "is_false")]
    pub online: bool,
    /// Tickets whose agents run there, by ULID.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tickets: Vec<String>,
    /// Its Remote Control board, hex (T-1620): with `host_sign`,
    /// `host_kex` and `grant`, the pin a paired page connects to it with,
    /// no second pairing. Absent where that computer runs none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control_board: Option<String>,
    /// Its Ed25519 public key, hex.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_sign: Option<String>,
    /// Its X25519 public key, hex.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_kex: Option<String>,
    /// The grant, hex, that computer holds for the browser this answer
    /// goes to. Absent until it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant: Option<String>,
    /// Its relay, where it is not this host's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Reply {
    PushStatus {
        revision: u64,
        subscription_id: Option<String>,
        hide_details: bool,
        finished_turns: bool,
        available: bool,
        status: String,
        last_test: Option<PushTestResult>,
    },
    Ready {
        incarnation: String,
        next: u64,
        #[serde(default)]
        features: Vec<String>,
    },
    Board {
        title: String,
        columns: Vec<String>,
        tickets: Vec<Ticket>,
        /// Where a ticket lands when it names no column (T-279).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default_column: Option<String>,
        /// What each column is for, in the owner's words (T-467).
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        column_descriptions: BTreeMap<String, String>,
        /// The columns that take no new tickets (T-764's `Filed here` off),
        /// in board order: a page files nothing into one (T-1476). Absent
        /// where every column takes them, and from an older host.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        closed_columns: Vec<String>,
        /// The board's tag vocabulary: every tag a new ticket may wear.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        allowed_tags: Vec<TagOption>,
        /// The tiers a start or a prompt may pick (T-643), the desk's `^r`
        /// ring for an empty seat, in its order.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tiers: Vec<TierOption>,
        /// The tickets paired browsers filed that are archived now (T-665),
        /// newest archive first, each with no agent: Sent says what became of
        /// its ticket instead of losing it. Never in `tickets`, which an
        /// older page draws on the board. Absent from an older host.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        archived: Vec<Ticket>,
        /// How many of the board's tickets this answer leaves out (T-1008):
        /// a board too big for one answer goes without the end of its board
        /// order. Zero and absent otherwise, and from an older host.
        #[serde(default, skip_serializing_if = "is_zero")]
        omitted: u32,
        /// The theme the terminal wears now (T-1208), its flavor's word
        /// (`graphite`, `nord`…), for a phone set to follow it. Absent while
        /// no board has said, and from an older host.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        theme: Option<String>,
        /// Whether at least one non-empty `CROWN.md` file (global or board)
        /// exists on the host (T-1554), projected to `Principal::Paired` only
        /// so the phone's crown sheet can note when no playbook exists yet while
        /// staying `None` for older hosts and `Principal::Remote`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        has_crown_docs: Option<bool>,
        /// This machine views a shared board it may not edit (T-1613): a
        /// page offers no edit, filing or start, which the host refuses.
        /// Absent when false, and from an older host.
        #[serde(default, skip_serializing_if = "is_false")]
        read_only: bool,
        /// A joined board with no repository here (T-1613): no agent,
        /// workspace or crown, which the host refuses. Absent when false,
        /// and from an older host.
        #[serde(default, skip_serializing_if = "is_false")]
        content_only: bool,
        /// The person's other computers in this board's seat (T-1612), which
        /// a start may name. Absent on a board with no seat, and from an
        /// older host.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        peer_hosts: Vec<PeerHost>,
        /// The team board this board is, hex (T-1620), on a board of the
        /// person's own seat, for a paired browser alone. Absent otherwise,
        /// and from an older host.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        team_board: Option<String>,
        /// This host's device id, hex, beside `team_board`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_device: Option<String>,
        /// This host's display name, beside `team_board`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_name: Option<String>,
        /// The seat computers revoked from this board's seat, device ids
        /// hex (T-1627): a paired browser marks its pairings to them
        /// revoked at once. Beside `team_board`; absent where none is.
        #[serde(default, skip_serializing_if = "<[String]>::is_empty")]
        revoked_hosts: Box<[String]>,
        /// This computer's own mesimon (T-1994), for a paired browser alone:
        /// what runs, and what a `Restart` would run. Absent otherwise, and
        /// from an older host.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_update: Option<HostUpdate>,
    },
    TicketDetail {
        ticket: Box<Ticket>,
    },
    HandDetail {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        review: Option<HandReview>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        original: Option<crate::person_hand::AnswerInput>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        actions: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resource_url: Option<String>,
        hand: String,
        revision: u64,
        why: String,
        options: Vec<String>,
        recommend: Option<String>,
        context_url: Option<String>,
    },
    HandState {
        summary: Box<HandSummary>,
    },
    /// `HandText`'s answer (T-1884), scrubbed as every word to the phone
    /// is. `kept` is false where the host no longer holds a detail the hand
    /// had (`detail_bytes`).
    HandText {
        hand: String,
        revision: u64,
        why: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        detail: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        command: String,
        #[serde(default, skip_serializing_if = "is_zero_u64")]
        detail_bytes: u64,
        kept: bool,
    },
    HandDecision {
        hand: String,
        operation: uuid::Uuid,
        receipt: crate::person_hand::HandReceipt,
        summary: Box<HandSummary>,
    },
    /// `Request::Proposal`'s answer: the sheet at the hand's revision.
    Proposal {
        ticket: String,
        hand: String,
        #[serde(default)]
        revision: u64,
        sheet: Box<ProposalSheet>,
    },
    /// `Request::ProposalDiff`'s answer: one contiguous slice of `CROWN.md` diff rows.
    ProposalDiff {
        ticket: String,
        hand: String,
        revision: u64,
        digest: String,
        doc_rev: String,
        key: String,
        offset: usize,
        total: usize,
        rows: Vec<SheetDiffRow>,
    },
    Preview {
        lines: Vec<String>,
        /// The pane's width in cells (T-506), so the browser draws the lines
        /// as the screen they came from. Absent from an older host.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cols: Option<u16>,
    },
    /// A page of a transcript (T-626). `rows` are the records in
    /// `[from, end)`, oldest first; the page before this one ends at
    /// `next_before`, absent when this page reaches the file's start. A
    /// page wholly before the file's end never changes, since the file is
    /// only appended to. `conversation` names the file without spelling
    /// its path, and changes when `/clear` or `/resume` starts a new one.
    Transcript {
        conversation: String,
        rows: Vec<TranscriptRow>,
        from: u64,
        end: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next_before: Option<u64>,
        /// What the crown did to the ticket (T-1264), every one the board
        /// keeps, oldest first, as the ticket page's conversation says them
        /// (T-1162): the page places each by its time. Present, empty or
        /// not, on every page a host reads live; absent from an older host
        /// and from a page the shelf kept.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        acts: Option<Vec<ActRow>>,
        /// The person's answers this conversation was sent (T-1610), each
        /// shown in place of the prompt that holds it. Present, empty or not,
        /// on every page a host reads live; absent from an older host and
        /// from a page the shelf kept.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answers: Option<Vec<AnswerRow>>,
    },
    /// Where a command stands. A dialog answer (T-567) waits at
    /// `awaiting_delivery` until it settles as `answered` (the hook edge said
    /// the dialog took it), `input_sent` (keys went in and nothing confirmed
    /// them) or `unknown`, which names its `reason`.
    Delivery {
        status: String,
        /// Why a dialog answer is `unknown`: `label_not_found`,
        /// `label_wrapped`, `shape_unrecognised`, `deadline`, `state_changed`,
        /// `pane_unreachable` or `agy_survey_open` (agy's feedback survey
        /// stood over the review after its skip, T-1593), and `; cursor
        /// moved` when keys had already gone in. Absent everywhere else,
        /// and from an older host.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        /// A prompt that took the place of queued words says whose (T-568).
        /// Absent everywhere else, and from an older host.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        replaced: Option<Replaced>,
    },
    Rejected {
        message: String,
    },
    TakenBack {
        text: String,
    },
    /// A filed ticket is on the board: its id, its key and where it landed.
    Created {
        ticket: String,
        key: String,
        column: String,
    },
    /// A rename, move or tag took (T-530); the board that follows shows it.
    Edited {
        ticket: String,
    },
    /// A ticket's notes (T-532), and the description's body when it has one.
    Notes {
        ticket: String,
        notes: Vec<NoteRow>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        /// Read-only `CROWN.md` rows projected at the top of Notes on a crowned
        /// ticket for the paired owner (`T-1515`). Kept out of `notes` so older
        /// browsers and `shelf_notes` never mistake `crown:global` for
        /// `notes[0]` (Description).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        crown_docs: Vec<NoteRow>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        subtasks: Vec<SubtaskRow>,
    },
    /// One note's body (T-532).
    Note {
        ticket: String,
        note: NoteRow,
        text: String,
    },
    /// A note was written (T-532): its id and revision now, or with no
    /// `note`, deleted.
    NoteWritten {
        ticket: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
        #[serde(default)]
        rev: u64,
    },
    /// A picture piece was taken (T-629): the upload it belongs to.
    Uploaded {
        upload: String,
    },
    /// The note moved on since the browser opened it (T-532): nothing was
    /// written, and this is the note as it stands.
    NoteStale {
        ticket: String,
        note: NoteRow,
    },
    Awareness {
        ticket: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        helper: Option<String>,
        awareness: Awareness,
        alert: bool,
    },
    Changed,
    Revoked,
}

impl Reply {
    /// A `Delivery` receipt with no reason.
    pub fn delivery(status: &str) -> Self {
        Reply::Delivery { status: status.into(), reason: None, replaced: None }
    }
}

/// What a phone's send is refused with while its agent waits on a person
/// (T-568): the sentence the board's own send gives (T-420), pointed at the
/// card the phone draws where it draws one it can answer.
pub fn answer_first(here: bool) -> &'static str {
    if here {
        "the agent is waiting on you ∙ answer it here first"
    } else {
        crate::command::ANSWER_IN_PANE_FIRST
    }
}

/// One thing a host leaves a paired browser to read while the host is away
/// (T-698), sealed to that browser alone: the board as its snapshot reads,
/// a ticket's notes, or the newest page of an agent's conversation. Each is
/// the answer the live channel gives, so the page draws it as it draws
/// those, marked as of `at`; nothing on it can be answered.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ShelfItem {
    /// When the host wrote it, epoch ms.
    pub at: u64,
    #[serde(flatten)]
    pub held: Shelved,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Shelved {
    /// A `Board` answer, every agent unpromptable and with no dialog or
    /// permission to answer.
    Board { board: Reply },
    /// A ticket's `Notes` answer and a `Note` answer per body it holds.
    Notes { ticket: String, notes: Reply, bodies: Vec<Reply> },
    /// The newest `Transcript` page of the ticket's agent.
    Transcript { ticket: String, session: String, page: Reply },
}
impl Shelved {
    /// The slot's name (`control::shelf_slot`): one board, and one of each
    /// kind per ticket.
    pub fn name(&self) -> String {
        match self {
            Shelved::Board { .. } => "board".into(),
            Shelved::Notes { ticket, .. } => format!("notes:{ticket}"),
            Shelved::Transcript { ticket, .. } => format!("transcript:{ticket}"),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Answer {
    pub id: u64,
    pub reply: Reply,
}

/// The most picture bytes one `Upload` carries (T-629). Sealed, a piece is
/// base64 and then hex, so 80 KiB is about 214 KiB on the wire, under the
/// control channel's 256 KiB frame.
pub const PICTURE_CHUNK_BYTES: usize = 80 * 1024;

fn queue_by_default() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn board_round_trips_the_tagged_wire_bytes() {
        for wire in [
            r#"{"result":"board","title":"B","columns":[],"tickets":[]}"#,
            r#"{"result":"board","title":"B","columns":["TODO"],"tickets":[],"revoked_hosts":["old"]}"#,
        ] {
            let reply: Reply = serde_json::from_str(wire).unwrap();
            assert_eq!(serde_json::to_string(&reply).unwrap(), wire);
        }
    }

    #[test]
    fn older_hosts_have_no_m2_features() {
        let Reply::Ready { features, .. } =
            serde_json::from_str::<Reply>(r#"{"result":"ready","incarnation":"old","next":1}"#)
                .unwrap()
        else {
            panic!("ready")
        };
        assert!(features.is_empty());
    }

    #[test]
    fn subtask_results_are_additive_in_both_directions() {
        #[derive(Deserialize, Serialize)]
        #[serde(tag = "result", rename_all = "snake_case")]
        enum OldReply {
            Notes { ticket: String, notes: Vec<NoteRow>, description: Option<String> },
        }
        let old = serde_json::json!({
            "result":"notes", "ticket":"t", "notes":[], "description":"# Summary\n- [ ] T-2"
        });
        let reply: Reply = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(serde_json::to_value(reply).unwrap(), old);
        let mut new = old.clone();
        new["subtasks"] = serde_json::json!([
            {"note":"n", "rev":1, "line":1, "key":"T-2", "state":"linked",
             "title":"Finish", "done":true, "archived":true}
        ]);
        let reply: Reply = serde_json::from_value(new.clone()).unwrap();
        assert_eq!(serde_json::to_value(reply).unwrap(), new);
        let old_reader: OldReply = serde_json::from_value(new).unwrap();
        assert_eq!(serde_json::to_value(old_reader).unwrap(), old);
    }

    /// T-571: a batch answer names each question's answer by the same tag
    /// the single answer uses, and a field the host does not know is refused.
    #[test]
    fn a_batch_answer_carries_one_answer_per_question() {
        let Request::Dialog { response: DialogAnswer::Answers { answers }, .. } =
            serde_json::from_str(
                r#"{"op":"dialog","ticket":"t","session":"s","request":"r","response":
                {"answer":"answers","answers":[{"answer":"choice","index":1},
                {"answer":"choices","indices":[0,2]},{"answer":"text","text":"Mauve"}]}}"#,
            )
            .unwrap()
        else {
            panic!("answers")
        };
        assert_eq!(
            answers,
            [
                QuestionAnswer::Choice { index: 1 },
                QuestionAnswer::Choices { indices: vec![0, 2] },
                QuestionAnswer::Text { text: "Mauve".into() },
            ]
        );
        assert!(serde_json::from_str::<QuestionAnswer>(
            r#"{"answer":"choice","index":1,"indices":[1]}"#
        )
        .is_err());
        // The single answer an older browser sends still reads.
        assert!(matches!(
            serde_json::from_str::<DialogAnswer>(r#"{"answer":"choice","index":0}"#).unwrap(),
            DialogAnswer::Choice { index: 0 }
        ));
    }

    #[test]
    fn approval_is_a_one_shot_native_decision_without_rules_or_input_changes() {
        for (decision, word) in
            [(PermissionDecision::Allow, "allow"), (PermissionDecision::Deny, "deny")]
        {
            assert_eq!(
                decision.hook_output(),
                serde_json::json!({"hookSpecificOutput": {
                    "hookEventName": "PermissionRequest", "decision": {"behavior": word}
                }})
            );
        }
        assert!(serde_json::from_str::<PermissionDecision>("\"ask\"").is_err());
    }

    #[test]
    fn awareness_requires_real_completion_and_preserves_attention_ranks() {
        use crate::board::{Reason as R, SessionState as S, StopReason as E};
        assert_eq!(Phase::of(&S::Idle { stop_reason: E::EndTurn }), Phase::Completed);
        for stop_reason in [E::Interrupted, E::Unknown] {
            assert_eq!(Phase::of(&S::Idle { stop_reason }), Phase::Stale);
        }
        for reason in [R::Permission, R::Plan, R::Trust] {
            assert_eq!(Phase::of(&S::RequiresAction { reason }), Phase::WaitingForApproval);
        }
        for reason in [
            R::Question,
            R::Secret,
            R::Elicitation,
            R::Auth,
            R::QuotaResume,
            R::StartupModal,
            R::ResumeDialog,
        ] {
            assert_eq!(Phase::of(&S::RequiresAction { reason }), Phase::WaitingForInput);
        }
        assert_eq!(Phase::of(&S::Running), Phase::Running);
        assert_eq!(Phase::of(&S::Spawning), Phase::Starting);
        assert_eq!(Phase::of(&S::Sleeping), Phase::Stale);
    }

    /// A filed ticket names only a title; everything else takes the board's
    /// default, and a field the host does not know is refused, not dropped.
    #[test]
    fn a_filed_ticket_needs_a_title_and_defaults_the_rest() {
        let Request::Create { title, description, column, tags, uploads } =
            serde_json::from_str(r#"{"op":"create","title":"Fix it"}"#).unwrap()
        else {
            panic!("create")
        };
        assert_eq!(
            (title.as_str(), description.as_str(), column, tags),
            ("Fix it", "", None, vec![])
        );
        assert!(uploads.is_empty());
        let full = r#"{"op":"create","title":"t","description":"d","column":"TODO","tags":[{"group":1,"name":"BUG"}]}"#;
        let Request::Create { column, tags, .. } = serde_json::from_str(full).unwrap() else {
            panic!("create")
        };
        assert_eq!(column.as_deref(), Some("TODO"));
        assert_eq!(tags, vec![TagPick { group: 1, name: "BUG".into() }]);
        for bad in [
            r#"{"op":"create"}"#,
            r#"{"op":"create","title":"t","autorun":true}"#,
            r#"{"op":"create","title":"t","tags":[{"group":1,"name":"BUG","tint":3}]}"#,
        ] {
            assert!(serde_json::from_str::<Request>(bad).is_err(), "{bad}");
        }
    }

    /// A note write names its ticket and words; a fresh note has no id or
    /// revision, and a field the host does not know is refused.
    #[test]
    fn a_note_write_needs_a_ticket_and_text_and_defaults_the_rest() {
        let Request::WriteNote { ticket, note, text, rev, uploads } =
            serde_json::from_str(r#"{"op":"write_note","ticket":"01J","text":"hi"}"#).unwrap()
        else {
            panic!("write_note")
        };
        assert_eq!((ticket.as_str(), note, text.as_str(), rev), ("01J", None, "hi", None));
        assert!(uploads.is_empty());
        for bad in [
            r#"{"op":"write_note","ticket":"01J"}"#,
            r#"{"op":"write_note","text":"hi"}"#,
            r#"{"op":"write_note","ticket":"01J","text":"hi","force":true}"#,
            r#"{"op":"tell_agent","ticket":"01J"}"#,
        ] {
            assert!(serde_json::from_str::<Request>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn uploads_a_page_gave_up_on_are_named() {
        let read: Request =
            serde_json::from_str(r#"{"op":"discard_uploads","uploads":["01J"]}"#).unwrap();
        assert!(read.is_write());
        assert!(matches!(read, Request::DiscardUploads { uploads } if uploads == ["01J"]));
    }

    /// A picture piece for a ticket not filed yet names no ticket, and is
    /// spelled without one (T-670); the filing that links it names it.
    #[test]
    fn a_picture_for_a_ticket_not_filed_yet_names_no_ticket() {
        let piece = r#"{"op":"upload","offset":0,"data":"AA=="}"#;
        let Request::Upload { ticket, upload, .. } = serde_json::from_str(piece).unwrap() else {
            panic!("upload")
        };
        assert_eq!((ticket, upload), (None, None));
        let filed = Request::Upload {
            restart: None,
            file: None,
            ticket: None,
            upload: None,
            offset: 0,
            data: "AA==".into(),
            complete: false,
        };
        assert!(!serde_json::to_string(&filed).unwrap().contains("ticket"));
        let create = r#"{"op":"create","title":"t","description":"[Image #1](mesimon-attachment:01J)","uploads":["01J"]}"#;
        let Request::Create { uploads, .. } = serde_json::from_str(create).unwrap() else {
            panic!("create")
        };
        assert_eq!(uploads, vec!["01J".to_string()]);
    }

    /// A letter is a note edit only when it says so: phase 3's tickets have
    /// no kind, and a note's letter is never read as a ticket.
    #[test]
    fn a_letter_is_a_note_only_when_it_says_so() {
        let ticket = serde_json::json!({"title": "Fix it", "written_at": 5});
        assert!(matches!(read_letter(ticket), Some(Letter::Ticket(t)) if t.title == "Fix it"));
        let note = serde_json::json!({"kind": "note", "ticket": "01J", "note": "01K",
            "text": "new words", "rev": 3, "written_at": 5});
        let Some(Letter::Note(n)) = read_letter(note) else { panic!("note") };
        assert_eq!(
            (n.note.as_deref(), n.rev, n.text.as_str()),
            (Some("01K"), Some(3), "new words")
        );
        assert!(read_letter(serde_json::json!({"kind": "note", "text": "no ticket"})).is_none());
        let prompt = serde_json::json!({"kind": "prompt", "ticket": "01J", "session": "5f",
            "text": "carry on", "written_at": 5});
        let Some(Letter::Prompt(p)) = read_letter(prompt) else { panic!("prompt") };
        assert_eq!((p.ticket.as_str(), p.text.as_str()), ("01J", "carry on"));
        assert!(read_letter(serde_json::json!({"kind": "prompt", "ticket": "01J"})).is_none());
        let body = serde_json::json!({"kind": "prompt", "ticket": "01J", "text": "x"});
        assert!(serde_json::from_value::<MailTicket>(body).is_err());
        // What an older host does with a note's letter: no title, no ticket.
        let body = serde_json::json!({"kind": "note", "ticket": "01J", "text": "x"});
        assert!(serde_json::from_value::<MailTicket>(body).is_err());
    }

    /// The stamp moves with any note's revision, an added or a removed one,
    /// and is empty with none, so a board without notes says nothing.
    #[test]
    fn the_notes_stamp_moves_with_every_write() {
        let meta = |rev| crate::board::NoteMeta {
            id: ulid::Ulid::from_parts(1, 1),
            name: "n".into(),
            rev,
            created_at: "@1".into(),
            created_by: "local".into(),
            edited_at: "@1790845550".into(),
            edited_by: "local".into(),
            helper: None,
            artifact: None,
        };
        let one = notes_stamp(&[meta(1)]);
        assert_eq!(one.len(), 16);
        assert_eq!(one, notes_stamp(&[meta(1)]));
        assert_ne!(one, notes_stamp(&[meta(2)]));
        let mut other = meta(1);
        other.id = ulid::Ulid::from_parts(2, 2);
        assert_ne!(one, notes_stamp(&[meta(1), other.clone()]));
        assert_eq!(notes_stamp(&[]), "");
        // The digest itself is pinned: a page compares a stamp it kept with
        // the one a newer daemon sends.
        assert_eq!(notes_stamp(&[meta(1), other]), "1cd92c07b848eadd");
        let row = NoteRow::of(&meta(4), "you".into());
        assert_eq!((row.at, row.rev, row.by.as_str()), (1_790_845_550_000, 4, "you"));
    }

    /// The key bar and the resume (T-1208) speak the shapes the page sends:
    /// a closed list of keys, one of key or text, and a resume with or
    /// without words; a key the list lacks is refused, never passed on.
    #[test]
    fn keys_and_resume_parse_the_page_s_shapes() {
        let keys: Request = serde_json::from_value(serde_json::json!(
            {"op":"keys","ticket":"t","session":"s","key":"ctrl_c"}
        ))
        .unwrap();
        let Request::Keys { key: Some(key), text: None, .. } = keys else { panic!("{keys:?}") };
        assert_eq!(key.tmux(), "C-c");
        // The permission mode's cycle is no key of the phone's.
        assert!(serde_json::from_value::<Request>(serde_json::json!(
            {"op":"keys","ticket":"t","session":"s","key":"back_tab"}
        ))
        .is_err());
        let typed: Request = serde_json::from_value(serde_json::json!(
            {"op":"keys","ticket":"t","session":"s","text":"yes"}
        ))
        .unwrap();
        assert!(matches!(typed, Request::Keys { key: None, text: Some(t), .. } if t == "yes"));
        assert!(serde_json::from_value::<Request>(serde_json::json!(
            {"op":"keys","ticket":"t","session":"s","key":"F12"}
        ))
        .is_err());
        for (key, word) in [(PaneKey::CtrlC, "ctrl_c"), (PaneKey::Escape, "escape")] {
            assert_eq!(serde_json::to_value(key).unwrap(), serde_json::json!(word));
        }
        let bare: Request = serde_json::from_value(serde_json::json!(
            {"op":"resume","ticket":"t","session":"s"}
        ))
        .unwrap();
        assert!(
            matches!(bare, Request::Resume { prompt: None, tier: None, ref uploads, .. } if uploads.is_empty())
        );
        // T-1218: pictures ride a resume as a start's do; before, the field
        // was unknown and the host dropped the browser.
        let pictured: Request = serde_json::from_value(serde_json::json!(
            {"op":"resume","ticket":"t","session":"s","prompt":"see","uploads":["u1"]}
        ))
        .unwrap();
        assert!(matches!(pictured, Request::Resume { uploads, .. } if uploads == ["u1"]));
        let worded: Request = serde_json::from_value(serde_json::json!(
            {"op":"resume","ticket":"t","session":"s","prompt":"go on","tier":"opus"}
        ))
        .unwrap();
        assert!(
            matches!(worded, Request::Resume { prompt: Some(p), tier: Some(_), .. } if p == "go on")
        );
        let exit = AgentExit { reason: "crashed".into(), at: Some(7) };
        assert_eq!(
            serde_json::to_value(&exit).unwrap(),
            serde_json::json!({"reason":"crashed","at":7})
        );
        let unknown = AgentExit { reason: "killed".into(), at: None };
        assert_eq!(serde_json::to_value(&unknown).unwrap(), serde_json::json!({"reason":"killed"}));
    }

    /// T-1994: the computer's own mesimon rides the board reply in a few
    /// words, a restart names a release only when it installs one, and an
    /// older host's board and an older page's restart still parse.
    #[test]
    fn the_host_update_and_its_restart_speak_few_words() {
        let fresh = HostUpdate { build: "0.1.0-beta.31".into(), ..HostUpdate::default() };
        assert_eq!(
            serde_json::to_value(&fresh).unwrap(),
            serde_json::json!({"build":"0.1.0-beta.31"})
        );
        let offered = HostUpdate {
            build: "0.1.0-beta.31".into(),
            rebuilt: true,
            release: Some("v0.1.0-beta.32".into()),
            restartable: true,
            stage: Some("installing".into()),
            ..HostUpdate::default()
        };
        let json = serde_json::to_value(&offered).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"build":"0.1.0-beta.31","rebuilt":true,"release":"v0.1.0-beta.32",
                "restartable":true,"stage":"installing"})
        );
        assert_eq!(serde_json::from_value::<HostUpdate>(json).unwrap(), offered);
        let Reply::Board { host_update, .. } = serde_json::from_value(
            serde_json::json!({"result":"board","title":"b","columns":[],"tickets":[]}),
        )
        .unwrap() else {
            panic!("board")
        };
        assert!(host_update.is_none(), "an older host says nothing of its build");
        let plain: Request = serde_json::from_value(serde_json::json!({"op":"restart"})).unwrap();
        assert!(matches!(plain, Request::Restart { install: None }));
        assert!(plain.is_write());
        assert_eq!(serde_json::to_value(&plain).unwrap(), serde_json::json!({"op":"restart"}));
        let install: Request =
            serde_json::from_value(serde_json::json!({"op":"restart","install":"v0.1.0-beta.32"}))
                .unwrap();
        assert!(matches!(install, Request::Restart { install: Some(t) } if t == "v0.1.0-beta.32"));
    }

    /// The sheet's facts ride the board reply beside what an older browser
    /// already reads, and a board without them still parses.
    #[test]
    fn the_board_reply_carries_the_sheet_facts_only_when_there_are_any() {
        let bare = Reply::Board {
            title: "b".into(),
            columns: vec!["TODO".into()],
            tickets: vec![],
            default_column: None,
            column_descriptions: BTreeMap::new(),
            closed_columns: vec![],
            allowed_tags: vec![],
            tiers: vec![],
            archived: vec![],
            omitted: 0,
            theme: None,
            has_crown_docs: None,
            read_only: false,
            content_only: false,
            peer_hosts: vec![],
            team_board: None,
            host_device: None,
            host_name: None,
            revoked_hosts: Default::default(),
            host_update: None,
        };
        let json = serde_json::to_value(&bare).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"result":"board","title":"b","columns":["TODO"],"tickets":[]})
        );
        let Reply::Board { default_column, allowed_tags, tiers, archived, omitted, .. } =
            serde_json::from_value(json).unwrap()
        else {
            panic!("board")
        };
        assert!(default_column.is_none() && allowed_tags.is_empty() && tiers.is_empty());
        assert!(archived.is_empty() && omitted == 0);
        let Reply::Board { read_only, content_only, .. } = serde_json::from_value(
            serde_json::json!({"result":"board","title":"b","columns":[],"tickets":[],"read_only":true,"content_only":true}),
        )
        .unwrap() else {
            panic!("board")
        };
        assert!(read_only && content_only, "a joined viewer's board says what it cannot do");
        let host = PeerHost {
            device: "ab".repeat(16),
            display_name: "Studio".into(),
            online: true,
            tickets: vec!["01J".into()],
            ..PeerHost::default()
        };
        let Reply::Board { peer_hosts, .. } = serde_json::from_value(serde_json::json!({
            "result":"board","title":"b","columns":[],"tickets":[],
            "peer_hosts":[serde_json::to_value(&host).unwrap()],
        }))
        .unwrap() else {
            panic!("board")
        };
        assert_eq!(peer_hosts, vec![host], "a seat's board names the other computers");
        // T-1620: the pin material and the seat's own words ride beside
        // it, and an older host's peer host reads with none.
        let pinned = PeerHost {
            device: "ab".repeat(16),
            control_board: Some("cd".repeat(16)),
            host_sign: Some("01".repeat(32)),
            host_kex: Some("02".repeat(32)),
            grant: Some("ef".repeat(16)),
            ..PeerHost::default()
        };
        let Reply::Board { peer_hosts, team_board, host_device, host_name, .. } =
            serde_json::from_value(serde_json::json!({
                "result":"board","title":"b","columns":[],"tickets":[],
                "peer_hosts":[serde_json::to_value(&pinned).unwrap()],
                "team_board":"aa","host_device":"bb","host_name":"Desk",
            }))
            .unwrap()
        else {
            panic!("board")
        };
        assert_eq!(peer_hosts, vec![pinned]);
        assert_eq!(
            (team_board.as_deref(), host_device.as_deref(), host_name.as_deref()),
            (Some("aa"), Some("bb"), Some("Desk"))
        );
        let text = serde_json::to_string(&PeerHost::default()).unwrap();
        assert_eq!(
            text, r#"{"device":"","display_name":""}"#,
            "nothing new on an older host's wire"
        );
        let created = serde_json::to_value(Reply::Created {
            ticket: "01J".into(),
            key: "T-7".into(),
            column: "TODO".into(),
        })
        .unwrap();
        assert_eq!(
            created,
            serde_json::json!({"result":"created","ticket":"01J","key":"T-7","column":"TODO"})
        );
    }

    /// The projection's newer facts are absent unless there is something to
    /// say, so an older browser reads the same bytes as before; and a reply
    /// without them, from an older host, still parses.
    #[test]
    fn a_page_s_acts_are_the_newest_that_fit_scrubbed_and_absent_from_an_older_host() {
        use crate::crownact::Line;
        let line = |ms: u64, head: &str| Line {
            ms,
            head: head.into(),
            title: String::new(),
            alone: head.into(),
            target_key: None,
            crown_key: None,
            wake_detail: None,
            rename: false,
            road: false,
            body: String::new(),
            cause: None,
            words: None,
        };
        let mut lines: Vec<Line> =
            (0..400).map(|n| line(n, &format!("crown moved this ticket to C{n}"))).collect();
        lines.push(Line {
            body: "yes\u{1b}[31m, go".into(),
            cause: Some("after you asked the crown".into()),
            words: Some(7),
            ..line(400, "crown answered this ticket's question")
        });
        let body = format!(
            "Before  {}\nAfter   {}",
            "b".repeat(crate::crownact::DETAIL_BYTES),
            "a".repeat(crate::crownact::DETAIL_BYTES)
        );
        lines[399] =
            Line { body: body.clone(), rename: true, ..line(399, "crown renamed this ticket") };
        let rows = ActRow::page(&lines);
        assert_eq!(rows[rows.len() - 2].body, body);
        let bytes = serde_json::to_string(&rows).unwrap().len();
        assert!(bytes <= TRANSCRIPT_ACTS_BYTES + 2, "{bytes}");
        assert!(rows.len() < lines.len() && rows.windows(2).all(|w| w[0].ms < w[1].ms));
        let last = rows.last().unwrap();
        assert_eq!((last.ms, last.prompt, last.body.as_str()), (400, true, "yes[31m, go"));
        // The words' key as the page hashes a prompt: sixteen hex digits.
        assert_eq!(last.words.as_deref(), Some("0000000000000007"));
        assert_eq!(last.cause.as_deref(), Some("after you asked the crown"));
        // The quiet fields are left out, and a page from an older host
        // (or the shelf) reads with no acts at all.
        let first = serde_json::to_value(&rows[0]).unwrap();
        assert_eq!(first.as_object().unwrap().len(), 2, "{first}");
        let old: Reply = serde_json::from_str(
            r#"{"result":"transcript","conversation":"c","rows":[],"from":0,"end":0}"#,
        )
        .unwrap();
        assert!(matches!(old, Reply::Transcript { acts: None, .. }));
    }

    /// T-1610: a page's delivered answers, the newest that fit, scrubbed
    /// with their lines kept, a long one cut, and absent from an older host.
    #[test]
    fn a_page_carries_the_newest_delivered_answers_that_fit() {
        use crate::person_hand::Delivered;
        let d = |n: u64, shown: String| Delivered { key: n, sent_ms: 1_000 + n, shown };
        let mut sent: Vec<_> = (0..100).map(|n| d(n, format!("answer {n}"))).collect();
        sent.push(d(100, format!("{}\nNote: \u{202e}heavier", "w".repeat(3000))));
        sent.push(d(101, "  \n ".into()));
        let rows = AnswerRow::page(&sent);
        let bytes = serde_json::to_string(&rows).unwrap().len();
        assert!(bytes <= TRANSCRIPT_ANSWERS_BYTES + 2, "{bytes}");
        assert!(rows.len() < sent.len() && rows.windows(2).all(|w| w[0].ms < w[1].ms));
        let last = rows.last().unwrap();
        assert_eq!((last.ms, last.words.as_str()), (1_100, "0000000000000064"));
        assert!(last.text.ends_with('…') && last.text.len() <= ANSWER_MAX_BYTES, "{}", last.text);
        let two = AnswerRow::page(&[d(1, "Silk\nNote: \u{202e}heavier".into())]);
        assert_eq!(two[0].text, "Silk\nNote: heavier");
        let old: Reply = serde_json::from_str(
            r#"{"result":"transcript","conversation":"c","rows":[],"from":0,"end":0}"#,
        )
        .unwrap();
        assert!(matches!(old, Reply::Transcript { answers: None, .. }));
    }

    #[test]
    fn a_ticket_carries_tags_pickup_and_the_agent_s_step_only_when_known() {
        let bare = Ticket {
            person_hands: Vec::new(),
            hand_board: None,
            detail_omitted: false,
            detail_stamp: None,
            holder_device: None,
            holder_since_ms: None,
            repeated_asks: None,
            work_notice: None,
            file_tools_off: false,
            crown_wake_notice: None,
            queued: None,
            queue: None,
            waiting: Vec::new(),
            id: "01J".into(),
            key: "T-1".into(),
            title: "t".into(),
            column: "TODO".into(),
            stopped: None,
            helpers: Vec::new(),
            helpers_omitted: 0,
            agent: Some(Agent {
                permission: None,
                permission_omitted: false,
                dialog: None,
                trust: None,
                startup_notice: None,
                session: "s".into(),
                provider: "claude".into(),
                state: "working".into(),
                promptable: true,
                since: None,
                doing: None,
                doing_row: None,
                said: None,
                live: None,
                tier: None,
                exit: None,
                card_answers: None,
                permission_refusal: None,
                dialog_omitted: false,
                pane_review: false,
                hand: None,
                hands: Vec::new(),
                text_left: false,
            }),
            tags: vec![],
            picked: None,
            notes: 0,
            noted: String::new(),
            crown: false,
            crowned: None,
            workspace: None,
            tier: None,
            created: None,
            shell: None,
            hand: None,
        };
        let json = serde_json::to_value(&bare).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"id":"01J","key":"T-1","title":"t","column":"TODO",
                "agent":{"session":"s","provider":"claude",
                "state":"working","promptable":true}})
        );
        let older: Ticket = serde_json::from_value(serde_json::json!({
            "queued": null, "id": "01J", "key": "T-1", "title": "t", "column": "TODO",
            "agent": {"permission": null, "dialog": null, "session": "s", "provider": "claude",
                "state": "working", "promptable": true}
        }))
        .unwrap();
        assert_eq!(serde_json::to_value(older).unwrap(), json);
        let full = Ticket {
            tags: vec![TagOption { group: 1, name: "BUG".into(), tint: 3 }],
            picked: Some(Picked { by: "desk".into(), at: 1_790_000_000_000 }),
            notes: 2,
            noted: "00ff00ff00ff00ff".into(),
            crown: true,
            crowned: Some(Crowned { action: "moved".into(), by: Some("T-9".into()), at: 1 }),
            workspace: Some(Workspace {
                kind: "worktree".into(),
                state: "ahead".into(),
                ahead: 3,
                ..Workspace::default()
            }),
            tier: Some("01K".into()),
            created: Some(1_789_000_000_000),
            shell: Some(Shell { busy: true }),
            agent: bare.agent.clone().map(|a| Agent {
                since: Some(1_790_000_000_000),
                doing: Some("Bash(cargo test)".into()),
                said: Some("Fixed.".into()),
                tier: Some("claude".into()),
                hand: Some(Hand { ms: 1_790_000_000_000, reason: "Pick a name".into() }),
                ..a
            }),
            ..bare
        };
        let back: Ticket = serde_json::from_value(serde_json::to_value(&full).unwrap()).unwrap();
        assert_eq!(back.tags, full.tags);
        assert_eq!(back.picked, full.picked);
        assert_eq!((back.notes, back.noted.as_str()), (2, "00ff00ff00ff00ff"));
        assert!(back.crown);
        assert_eq!(back.crowned, full.crowned);
        assert_eq!(back.workspace, full.workspace);
        assert_eq!(back.tier.as_deref(), Some("01K"));
        assert_eq!(back.created, Some(1_789_000_000_000));
        assert_eq!(back.shell, Some(Shell { busy: true }));
        // A shell at its prompt (T-948) is the bare object.
        let prompt = Ticket { shell: Some(Shell::default()), ..back.clone() };
        assert_eq!(serde_json::to_value(&prompt).unwrap()["shell"], serde_json::json!({}));
        let agent = back.agent.unwrap();
        assert_eq!(agent.tier.as_deref(), Some("claude"));
        assert_eq!(
            (agent.since, agent.doing.as_deref(), agent.said.as_deref()),
            (Some(1_790_000_000_000), Some("Bash(cargo test)"), Some("Fixed."))
        );
        assert_eq!(
            agent.hand.clone().map(|h| (h.ms, h.reason)),
            Some((1_790_000_000_000, "Pick a name".into()))
        );
        // No hand up, no field: an older page reads the same agent.
        let quiet = serde_json::to_value(Agent { hand: None, ..agent }).unwrap();
        assert!(quiet.get("hand").is_none(), "{quiet}");
    }

    /// A phone gets one plain row of a reply: markers, emphasis and hazards
    /// go, a long line is cut on a character, and silence stays silence.
    #[test]
    fn a_reply_reaches_a_phone_as_its_first_plain_line() {
        assert_eq!(
            reply_line("\n\n## Fixed, and three tests pass.\nmore").as_deref(),
            Some("Fixed, and three tests pass.")
        );
        assert_eq!(
            reply_line("- **Updated** `CHANGELOG.md`").as_deref(),
            Some("Updated CHANGELOG.md")
        );
        assert_eq!(reply_line("*emphasis* stays").as_deref(), Some("*emphasis* stays"));
        assert_eq!(reply_line("> quoted").as_deref(), Some("quoted"));
        assert_eq!(reply_line("a\u{202e}b\x07c").as_deref(), Some("abc"));
        assert_eq!(reply_line("  \n \n"), None);
        assert_eq!(reply_line("##"), None);
        let long = "é".repeat(150);
        let cut = reply_line(&long).unwrap();
        assert!(cut.len() <= LINE_MAX_BYTES && cut.chars().all(|c| c == 'é'));
        assert_eq!(step_line("Bash(cargo\ntest)").as_deref(), Some("Bash(cargo test)"));
    }

    /// The QR's page keeps the code off the wire: it rides the fragment.
    #[test]
    fn the_pairing_link_puts_the_code_in_the_fragment() {
        let code = "7K2M-QX4P-0B9D-RT6W-HN3C-5VJE-8FGA-1YSZ";
        for origin in ["https://remote.mesimon.dev", "https://remote.mesimon.dev/"] {
            assert_eq!(pair_link(origin, code), format!("https://remote.mesimon.dev/#pair={code}"));
        }
        assert_eq!(pair_link("http://localhost:8444", "C"), "http://localhost:8444/#pair=C");
    }

    /// A start names a ticket and, since T-510, the first turn's words;
    /// the provider and the mode are the host's, so a field that tries to
    /// pick one is refused. A page that sends no `prompt` (T-498's) still
    /// parses: the words are then the ticket's own.
    #[test]
    fn a_start_names_its_ticket_and_at_most_a_prompt() {
        let Request::Start { ticket, prompt, tier, uploads, host } =
            serde_json::from_str(r#"{"op":"start","ticket":"01J"}"#).unwrap()
        else {
            panic!("start")
        };
        assert_eq!(host, None, "absent, this host");
        assert_eq!(ticket, "01J");
        assert_eq!((prompt, tier), (None, None));
        assert!(uploads.is_empty());
        // T-643: a tier the board offers may ride it.
        let Request::Start { tier, .. } =
            serde_json::from_str(r#"{"op":"start","ticket":"01J","tier":"coder"}"#).unwrap()
        else {
            panic!("start")
        };
        assert_eq!(tier.as_deref(), Some("coder"));
        // T-1612: a start may name another computer of the seat.
        let Request::Start { host, .. } =
            serde_json::from_str(r#"{"op":"start","ticket":"01J","host":"ab"}"#).unwrap()
        else {
            panic!("start")
        };
        assert_eq!(host.as_deref(), Some("ab"));
        let Request::Start { prompt, .. } =
            serde_json::from_str(r#"{"op":"start","ticket":"01J","prompt":"fix the test"}"#)
                .unwrap()
        else {
            panic!("start")
        };
        assert_eq!(prompt.as_deref(), Some("fix the test"));
        for bad in [
            r#"{"op":"start"}"#,
            r#"{"op":"start","ticket":"01J","provider":"codex"}"#,
            r#"{"op":"start","ticket":"01J","plan":true}"#,
        ] {
            assert!(serde_json::from_str::<Request>(bad).is_err(), "{bad}");
        }
    }

    /// The card edits (T-530) name the ticket and what changes, nothing
    /// else; a move without `before` lands at the column's end, and a tag
    /// without `name` takes the group's tag off.
    #[test]
    fn a_card_edit_names_its_ticket_and_only_what_changes() {
        let Request::Move { ticket, column, before } =
            serde_json::from_str(r#"{"op":"move","ticket":"01J","column":"DONE"}"#).unwrap()
        else {
            panic!("move")
        };
        assert_eq!((ticket.as_str(), column.as_str(), before), ("01J", "DONE", None));
        let Request::Move { before, .. } =
            serde_json::from_str(r#"{"op":"move","ticket":"01J","column":"DONE","before":"01K"}"#)
                .unwrap()
        else {
            panic!("move")
        };
        assert_eq!(before.as_deref(), Some("01K"));
        let Request::Tag { group, name, .. } =
            serde_json::from_str(r#"{"op":"tag","ticket":"01J","group":2}"#).unwrap()
        else {
            panic!("tag")
        };
        assert_eq!((group, name), (2, None));
        let Request::Rename { title, .. } =
            serde_json::from_str(r#"{"op":"rename","ticket":"01J","title":"Fix it"}"#).unwrap()
        else {
            panic!("rename")
        };
        assert_eq!(title, "Fix it");
        let Request::Workspace { worktree, .. } =
            serde_json::from_str(r#"{"op":"workspace","ticket":"01J","worktree":true}"#).unwrap()
        else {
            panic!("workspace")
        };
        assert!(worktree);
        let Request::Archive { restore, .. } =
            serde_json::from_str(r#"{"op":"archive","ticket":"01J"}"#).unwrap()
        else {
            panic!("archive")
        };
        assert!(!restore);
        let Request::Archive { restore, .. } =
            serde_json::from_str(r#"{"op":"archive","ticket":"01J","restore":true}"#).unwrap()
        else {
            panic!("restore")
        };
        assert!(restore);
        let Request::Park { session, .. } =
            serde_json::from_str(r#"{"op":"park","ticket":"01J","session":"0b"}"#).unwrap()
        else {
            panic!("park")
        };
        assert_eq!(session, "0b");
        let Request::Crown { on, .. } =
            serde_json::from_str(r#"{"op":"crown","ticket":"01J","on":true}"#).unwrap()
        else {
            panic!("crown")
        };
        assert!(on);
        for bad in [
            r#"{"op":"crown","ticket":"01J"}"#,
            r#"{"op":"crown","on":true}"#,
            r#"{"op":"park","ticket":"01J"}"#,
            r#"{"op":"rename","ticket":"01J"}"#,
            r#"{"op":"move","ticket":"01J"}"#,
            r#"{"op":"move","ticket":"01J","column":"DONE","force":true}"#,
            r#"{"op":"tag","ticket":"01J","group":1,"name":"NEW","register":true}"#,
            r#"{"op":"workspace","ticket":"01J"}"#,
            r#"{"op":"workspace","ticket":"01J","worktree":"adopt"}"#,
            r#"{"op":"archive"}"#,
            r#"{"op":"archive","ticket":"01J","restore":"yes"}"#,
        ] {
            assert!(serde_json::from_str::<Request>(bad).is_err(), "{bad}");
        }
        assert_eq!(
            serde_json::to_value(Reply::Edited { ticket: "01J".into() }).unwrap(),
            serde_json::json!({"result":"edited","ticket":"01J"})
        );
    }

    /// A phone reads a ticket's workspace as the TUI's card marks it
    /// (T-642): a settled shared checkout says nothing, an open one says it
    /// is open, a worktree asked for is `planned`, and a cut one carries its
    /// branch and the card's word, what is wrong first. A stage's error
    /// text, which may name a path, never leaves.
    #[test]
    fn a_ticket_s_workspace_reads_as_the_card_marks_it() {
        use crate::board::WorkspaceStrategy::{SharedCheckout, Worktree};
        let item = |status: &str| crate::command::WorktreeItem {
            setup: None,
            duplicate_unavailable: None,
            ticket: ulid::Ulid::nil(),
            branch: "msmn/T-1-fix".into(),
            status: status.into(),
            merged: false,
            merged_in: String::new(),
            merged_oid: String::new(),
            conflict: false,
            ahead: 0,
            needs_rebase: false,
            counted: String::new(),
            detail: None,
            path: Some("/Users/me/state/worktrees/T-1-fix".into()),
            repos: Vec::new(),
        };
        assert_eq!(workspace(SharedCheckout, false, None), None);
        let open = workspace(SharedCheckout, true, None).unwrap();
        assert_eq!((open.kind.as_str(), open.open, open.state.as_str()), ("shared", true, ""));
        let planned = workspace(Worktree, true, None).unwrap();
        assert_eq!((planned.kind.as_str(), planned.state.as_str()), ("worktree", "planned"));
        assert_eq!(workspace(Worktree, false, None).unwrap().state, "planned");
        let word = |w: crate::command::WorktreeItem| workspace(Worktree, false, Some(&w)).unwrap();
        assert_eq!(word(item("queued")).state, "provisioning");
        let provisioning = word(crate::command::WorktreeItem {
            detail: Some("7/19".into()),
            ..item("provisioning")
        });
        assert_eq!(provisioning.detail.as_deref(), Some("7/19"));
        let failed = word(crate::command::WorktreeItem {
            detail: Some("add: fatal: '/Users/me/x' exists".into()),
            ..item("error")
        });
        assert_eq!((failed.state.as_str(), failed.detail), ("error", None));
        assert_eq!(word(item("evicted")).state, "evicted");
        let both = crate::command::WorktreeItem {
            conflict: true,
            merged: true,
            needs_rebase: true,
            ahead: 2,
            ..item("attached")
        };
        assert_eq!(word(both.clone()).state, "conflict");
        let both = crate::command::WorktreeItem { conflict: false, ..both };
        assert_eq!(word(both.clone()).state, "merged");
        let both = crate::command::WorktreeItem { merged: false, ..both };
        assert_eq!(word(both.clone()).state, "behind");
        let ahead = word(crate::command::WorktreeItem { needs_rebase: false, ..both });
        assert_eq!((ahead.state.as_str(), ahead.ahead), ("ahead", 2));
        let clean = word(item("attached"));
        assert_eq!((clean.state.as_str(), clean.branch.as_str()), ("clean", "msmn/T-1-fix"));
        let wire = serde_json::to_string(&clean).unwrap();
        assert!(!wire.contains("/Users/"), "{wire}");
        assert_eq!(
            serde_json::to_value(&clean).unwrap(),
            serde_json::json!({"kind":"worktree","branch":"msmn/T-1-fix","state":"clean"})
        );
    }

    /// A queued ask's facts ride beside its words (T-568): an older page
    /// reads `queued` as the words and never sees an object there, and a
    /// person's own ask with nothing ahead says nothing more.
    #[test]
    fn the_queue_s_facts_ride_beside_its_words() {
        let ticket = |queue| Ticket {
            person_hands: Vec::new(),
            hand_board: None,
            detail_omitted: false,
            detail_stamp: None,
            holder_device: None,
            holder_since_ms: None,
            repeated_asks: None,
            work_notice: None,
            file_tools_off: false,
            crown_wake_notice: None,
            queued: Some("next".into()),
            queue,
            waiting: Vec::new(),
            id: "01J".into(),
            key: "T-3".into(),
            title: "t".into(),
            column: "TODO".into(),
            agent: None,
            helpers: Vec::new(),
            helpers_omitted: 0,
            stopped: None,
            tags: vec![],
            picked: None,
            notes: 0,
            noted: String::new(),
            crown: false,
            crowned: None,
            workspace: None,
            tier: None,
            created: None,
            shell: None,
            hand: None,
        };
        let json = serde_json::to_value(ticket(Some(Queue::default()))).unwrap();
        assert_eq!((&json["queued"], &json["queue"]), (&"next".into(), &serde_json::json!({})));
        assert!(serde_json::to_value(ticket(None)).unwrap().get("queue").is_none());
        let held = Queue {
            by: Some("T-411".into()),
            sends: false,
            held: Some("agent asked".into()),
            waits: vec![],
            asking: vec!["T-3".into()],
            board: None,
            assistant: false,
            entry: None,
        };
        let json = serde_json::to_value(ticket(Some(held.clone()))).unwrap();
        assert_eq!(
            json["queue"],
            serde_json::json!({"by": "T-411", "held": "agent asked", "asking": ["T-3"]})
        );
        let back: Ticket = serde_json::from_value(json).unwrap();
        assert_eq!(back.queue, Some(held));
        // From a host before T-568: the words alone.
        let old: Ticket = serde_json::from_str(
            r#"{"queued":"next","id":"01J","key":"T-3","title":"t","column":"TODO","agent":null}"#,
        )
        .unwrap();
        assert!(old.queue.is_none());
    }

    /// A receipt says whose words a prompt replaced, and only then; an older
    /// host's receipt, without the field, still parses.
    #[test]
    fn a_receipt_names_whose_queued_words_it_replaced() {
        assert_eq!(
            serde_json::to_value(Reply::delivery("queued")).unwrap(),
            serde_json::json!({"result": "delivery", "status": "queued"})
        );
        let replaced = Reply::Delivery {
            status: "queued".into(),
            reason: None,
            replaced: Some(Replaced { by: "T-411".into() }),
        };
        assert_eq!(
            serde_json::to_value(&replaced).unwrap(),
            serde_json::json!({"result": "delivery", "status": "queued", "replaced": {"by": "T-411"}})
        );
        let Reply::Delivery { replaced, .. } =
            serde_json::from_str(r#"{"result":"delivery","status":"submitted"}"#).unwrap()
        else {
            panic!("delivery")
        };
        assert_eq!(replaced, None);
    }

    /// A refused send names where the answer goes: the phone's own card when
    /// it draws one it can answer, else the pane, in the board's words.
    #[test]
    fn a_send_at_a_dialog_is_refused_toward_the_answer() {
        assert_eq!(answer_first(true), "the agent is waiting on you ∙ answer it here first");
        assert_eq!(answer_first(false), crate::command::ANSWER_IN_PANE_FIRST);
        assert!(answer_first(false).ends_with("answer it in the pane first"));
    }

    #[test]
    fn phone_composers_queue_unless_they_explicitly_steer() {
        let request = r#"{"op":"prompt","ticket":"t","session":"s","text":"next"}"#;
        assert!(matches!(
            serde_json::from_str::<Request>(request).unwrap(),
            Request::Prompt { queued: true, .. }
        ));
        let request = r#"{"op":"prompt","ticket":"t","session":"s","text":"next","queued":false}"#;
        assert!(matches!(
            serde_json::from_str::<Request>(request).unwrap(),
            Request::Prompt { queued: false, .. }
        ));
        // T-643: a tier pick rides the words, and a prompt without one
        // serializes as an older host reads it.
        let request = r#"{"op":"prompt","ticket":"t","session":"s","text":"next","tier":"coder"}"#;
        assert!(matches!(
            serde_json::from_str::<Request>(request).unwrap(),
            Request::Prompt { tier: Some(t), .. } if t == "coder"
        ));
        let plain = Request::Prompt {
            ticket: "t".into(),
            session: "s".into(),
            text: "next".into(),
            queued: true,
            tier: None,
            uploads: Vec::new(),
        };
        let plain = serde_json::to_value(plain).unwrap();
        assert!(plain.get("tier").is_none());
        assert!(plain.get("uploads").is_none(), "an older host is sent no field it refuses");
        // Pictures with the words (T-853), on a prompt and on a start.
        let pictured = r#"{"op":"prompt","ticket":"t","session":"s","text":"see [Image #1](mesimon-attachment:01J)","uploads":["01J"]}"#;
        let Request::Prompt { uploads, .. } = serde_json::from_str(pictured).unwrap() else {
            panic!("prompt")
        };
        assert_eq!(uploads, vec!["01J".to_string()]);
        let started = r#"{"op":"start","ticket":"t","prompt":"see [Image #1](mesimon-attachment:01J)","uploads":["01J"]}"#;
        let Request::Start { uploads, .. } = serde_json::from_str(started).unwrap() else {
            panic!("start")
        };
        assert_eq!(uploads, vec!["01J".to_string()]);
    }
}

/// A small daemon-computed notification payload. No terminal or board contents.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Starting,
    Running,
    WaitingForApproval,
    WaitingForInput,
    Completed,
    Failed,
    Stale,
}
impl Phase {
    pub fn of(state: &crate::board::SessionState) -> Self {
        use crate::board::{Reason, SessionState as S, StopReason};
        match state {
            S::Spawning => Self::Starting,
            S::Running
            | S::Idle { stop_reason: StopReason::Background | StopReason::Monitoring } => {
                Self::Running
            }
            S::RequiresAction { reason: Reason::Permission | Reason::Plan | Reason::Trust } => {
                Self::WaitingForApproval
            }
            S::RequiresAction { .. } => Self::WaitingForInput,
            S::Idle { stop_reason: StopReason::EndTurn } => Self::Completed,
            S::Failed { .. } => Self::Failed,
            _ => Self::Stale,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Awareness {
    pub phase: Phase,
    pub headline: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(rename = "deepLink")]
    pub deep_link: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Dialog {
    pub request: String,
    /// What names this very dialog on this very pane (T-2106): a SHA-256 the
    /// host makes of the session, its pane, the request and the whole
    /// content. A provider's request id alone counts from the start again
    /// after a wake. Only on a phone's copy, for a page that asked
    /// (`answer_shown_v1`); a card with none is answered as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown: Option<String>,
    #[serde(flatten)]
    pub content: DialogContent,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DialogContent {
    Questions {
        questions: Vec<Question>,
    },
    Plan {
        markdown: String,
    },
    /// The folder trust dialog a harness shows before it starts (T-844),
    /// read off the pane, since no hook fires before it is answered. The
    /// one answer is `DialogAnswer::Accept`: the dialog's own keys toward
    /// its Yes row, pressed for the person. A phone draws it from
    /// `Agent::trust`, never from `Agent::dialog`, so a browser from
    /// before this kind is unchanged.
    Trust {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        folder: Option<String>,
    },
}
/// The trust dialog a phone offers to accept (T-844): its `request` for
/// `Request::Dialog`, and the folder it is about where the screen says.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trust {
    pub request: String,
    /// `Dialog::shown`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    pub question: String,
    pub header: String,
    pub options: Vec<QuestionOption>,
    #[serde(rename = "multiSelect", default)]
    pub multi_select: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionOption {
    pub label: String,
    pub description: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "snake_case", deny_unknown_fields)]
pub enum DialogAnswer {
    Choice {
        index: usize,
    },
    Text {
        text: String,
    },
    Accept,
    Reject,
    /// One answer per question, in order (T-571): a batch, or a question
    /// that takes several choices. A browser sends it only to a host that
    /// advertised `dialog_multi`; an older host would drop the peer on it.
    Answers {
        answers: Vec<QuestionAnswer>,
    },
}
/// One question's answer inside `DialogAnswer::Answers` (T-571): an option
/// of a one-choice question, the options of a several-choice one, or words
/// typed in the question's own text row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "snake_case", deny_unknown_fields)]
pub enum QuestionAnswer {
    Choice { index: usize },
    Choices { indices: Vec<usize> },
    Text { text: String },
}
