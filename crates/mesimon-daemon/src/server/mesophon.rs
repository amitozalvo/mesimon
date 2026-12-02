//! Owner control is authenticated and applied here, on the board's single writer.
use super::*;
use crate::agents::claude::hooks::interaction_print;
use crate::team::control_io::{self, Event as NetEvent};
use mesimon_core::attention::AttentionTool;
use mesimon_core::mesophon::{self as api, Answer, Info, LocalAction, PeerHost, Reply};
use mesimon_core::team::{SharedControlHost, SharedControlPeer, SharedSeatControl};
use mesimon_core::text::squeeze;
use mesimon_team::{
    control::{self, Channel, Wire},
    crypto::{BoardId, DeviceId, DevicePublic, ObjectId},
    hex,
    invite::InviteCode,
};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashSet},
    sync::mpsc::SyncSender,
};

/// A plan or question call a seat's hooks named that no closing hook has
/// been heard for (T-988): its tool, its print, what it draws if it can be
/// drawn, and the prompts heard when it was named, its fence (round 4).
#[derive(Clone)]
pub(super) struct OpenCall {
    call: String,
    tool: AttentionTool,
    print: String,
    content: Option<api::DialogContent>,
    heard: u64,
}

/// The prompts heard on `id` so far: what a dialog's fence is counted in.
pub(super) fn prompts_now(heard: &HashMap<uuid::Uuid, u64>, id: uuid::Uuid) -> u64 {
    heard.get(&id).copied().unwrap_or(0)
}

/// What an interaction's answer says of the dialog the seat is held on,
/// read against the transcript (T-988).
pub(super) enum Answered {
    /// A call of the answered call's own message, with no result, is still
    /// to be answered: the seat stays on it.
    Stands(AttentionTool),
    /// It moves nothing: the answer is for a call of another message, or a
    /// stated end (a `Stop`'s) is already settling.
    Nothing,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Grant {
    pub(super) id: BoardId,
    pub(super) device: DeviceId,
    pub(super) public: DevicePublic,
    name: String,
    /// When the browser was paired under this grant, epoch ms (T-1627): a
    /// seat sibling adopts the grant only past the browser's latest
    /// withdrawal. 0 from an older build.
    #[serde(default, skip_serializing_if = "is_zero_ms")]
    pub(super) paired_ms: u64,
    /// The grant's revocation generation (T-1631, A-H5): one past the
    /// browser's withdrawal its pairing saw. It counts only while above the
    /// browser's revocation generation, which no clock moves. 0 from an
    /// older build.
    #[serde(default, skip_serializing_if = "is_zero_ms")]
    pub(super) revocation_gen: u64,
    /// The withdrawals its pairing saw (T-1653, A-H4), withdrawing computer
    /// id hex → highest generation: a withdrawal of the browser it did not
    /// see takes it. Empty from an older build: any named one takes it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) seen: BTreeMap<String, u64>,
}
fn is_zero_ms(n: &u64) -> bool {
    *n == 0
}
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Stored {
    pub(super) schema: u32,
    pub(super) board: BoardId,
    host: DeviceId,
    pub(super) grants: Vec<Grant>,
    /// The envelopes filed most recently, newest last (T-497). The ticket's
    /// own `envelope` makes a second delivery file nothing; this answers one
    /// whose ticket has since been deleted, so a replayed envelope cannot
    /// bring it back. An older build drops it on its next save, harmlessly.
    #[serde(default)]
    filed: Vec<Filed>,
    /// The note letters answered most recently, newest last (T-532), with
    /// their answers: a replayed letter is answered again and writes nothing.
    #[serde(default)]
    noted: Vec<NoteFiled>,
    /// The person turned the relay's copy off (T-698). Written only with
    /// `schema: 2`, which an older build bars rather than drop this and
    /// leave a copy on a later upgrade.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) shelf_off: bool,
    /// What this host knows of its seat's Remote Control (T-1620), read
    /// back at start; `Control::seat` is the live copy every save writes.
    #[serde(default, skip_serializing_if = "SeatCache::is_empty")]
    pub(super) seat: SeatCache,
    /// The team board the relay last took this control board bound to
    /// (T-1669, Astra round 6 High #1): the seat goes on reading this
    /// control board as this computer's while the relay connection is
    /// lost, so a sibling's withdrawal still reaches its shelf. Let go only
    /// by an unshare, a leave, a new share or a Disable the relay took.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) confirmed_team: Option<BoardId>,
}
/// The seat's Remote Control as this host last read it (T-1620). Kept in
/// `team.json` since T-1627, so a computer with Remote Control off still
/// knows a lost sibling's browsers; `mesophon.json` keeps a copy an older
/// build reads.
pub(super) use crate::team::state::SeatControlCache as SeatCache;
/// How many withdrawn browsers the seat cache remembers, newest first.
const WITHDRAWN_KEEP: usize = 64;
/// The pause before a publish the relay refused is asked again (T-1636).
const PUBLISH_RETRY: Duration = Duration::from_secs(30);
/// What the person reads while a refused publish waits (T-1636).
const PUBLISH_REFUSED: &str = "the relay refused this board's Remote Control binding";
/// A board disabled before the relay heard it had no devices left (T-698):
/// until the relay acknowledges an empty list for it, its browsers could
/// still read their shelves there, so the host keeps connecting to say so.
/// Kept in `mesophon-retired.json` across restarts; a board enabled again
/// meanwhile takes this id back, and its first publish says the same.
#[derive(Clone, Copy, Serialize, Deserialize)]
pub(super) struct Retired {
    board: BoardId,
    host: DeviceId,
    /// The team board the retired control board was bound to (T-1669): the
    /// seat reads it as this computer's until the relay took the empty list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    team_board: Option<BoardId>,
}
#[derive(Clone, Serialize, Deserialize)]
struct NoteFiled {
    envelope: ObjectId,
    /// Kept as JSON, read back when asked: an answer a later build cannot
    /// read is unknown, never a state file that does not open.
    answer: serde_json::Value,
}
#[derive(Clone, Serialize, Deserialize)]
struct Filed {
    envelope: ObjectId,
    ticket: String,
    key: String,
    column: String,
}
/// Where a retirement the relay has not heard waits (`Retired`).
const RETIRED_FILE: &str = "mesophon-retired.json";
/// How many filed envelopes `Stored::filed` remembers.
const FILED_KEEP: usize = 256;
/// The ordinary reply cap, before the live channel's envelope and seal.
const ANSWER_MAX_BYTES: usize = 48 * 1024;
/// Why the phone neither lowers nor applies a crown's setup proposal (D4).
pub(super) const PROPOSAL_ON_THE_BOARD: &str = "Apply or reject it on the board.";
/// Leave room for the shelf item's wrapper as well as the live answer's.
const BOARD_MAX_BYTES: usize = control::SHELF_PLAIN_BYTES - 4 * 1024;
/// A crowded board saves space for cards before it reaches the hard cap.
const BOARD_WORDS_BUDGET: usize = BOARD_MAX_BYTES - 8 * 1024;
const NOTES_DESCRIPTION_BUDGET: usize = 40 * 1024;
const BOARD_QUEUED_BYTES: usize = 256;
const PERMISSION_ON_DEMAND: &str =
    "This request is too large to show here. Use the ticket’s Terminal tab to answer.";

/// A reply's serialized size, counted and never kept (T-688): the board
/// answer was serialized four or five times to be measured, per phone, up
/// to once a second. `None` is a reply that does not serialize.
fn measure(reply: &impl Serialize) -> Option<usize> {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0 += buf.len();
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    serde_json::to_writer(&mut count, reply).ok().map(|()| count.0)
}
/// How many archived tickets a phone filed ride the board (T-665): as many
/// as Sent keeps (`KEEP` in `web/mesophon/sent.js`).
const ARCHIVED_SENT: usize = 50;
struct Peer {
    grant: BoardId,
    device: DeviceId,
    channel: Channel,
    subscribed: bool,
    foreground: Option<(String, Instant)>,
    /// Last `Foreground` ticket observed from this peer: `None` before its
    /// first `Foreground` frame, `Some(None)` on the board list, `Some(Some(id))`
    /// viewing a ticket (T-1527).
    foreground_seen: Option<Option<String>>,
    floor: u64,
    ceiling: u64,
    high: u64,
}
/// A pairing's `Welcome`, held until a publish listing its browser is
/// taken (T-1653, A-M1).
struct WaitingWelcome {
    peer: String,
    state: Peer,
    welcome: Wire,
}
/// An answer on its way down a pane (T-567): a dialog's, walked one key a
/// pass and confirmed by the hook edge, or a Codex approval's (T-846),
/// walked to its `Yes` or `No` row and confirmed by the request leaving the
/// runtime's snapshot.
struct DialogDelivery {
    by: Deliverer,
    ticket: ulid::Ulid,
    request: String,
    answer: DeliveryAnswer,
    deadline: Instant,
    next: Instant,
    steps: u8,
    /// The most keys this answer may take (`walk_budget`).
    max_steps: u8,
    walk: Walk,
    /// Set once the last key is in (T-567): until then the answer waits for
    /// the hook edge, and past it the keys were sent and not confirmed.
    confirm: Option<Instant>,
    /// The `answer` frame the answer went down the session's mod in
    /// (T-576), in place of every key: confirmed by the mod's own report
    /// alone, since a dialog the mod closed fires no `PostToolUse`, and one
    /// that does fire was the person's.
    by_mod: Option<String>,
    by_codex: Option<uuid::Uuid>,
}
impl DialogDelivery {
    /// A delivery about to take its first step, within `walk_budget`'s
    /// `(max_steps, walk)`.
    fn new(
        by: Deliverer,
        ticket: ulid::Ulid,
        request: String,
        answer: DeliveryAnswer,
        (max_steps, walk): (u8, Duration),
    ) -> Self {
        DialogDelivery {
            by,
            ticket,
            request,
            answer,
            deadline: Instant::now() + walk,
            next: Instant::now(),
            steps: 0,
            max_steps,
            walk: Walk::default(),
            confirm: None,
            by_mod: None,
            by_codex: None,
        }
    }
}
/// Static accept marker for `Standing::Dialog` when approving an agy artifact
/// with follow-up words delivered once `[Approved] <name>` starts the turn.
const AGY_ACCEPT_ANSWER: api::DialogAnswer = api::DialogAnswer::Accept;

/// What a delivery answers (T-873).
enum DeliveryAnswer {
    /// A question, a plan or a trust dialog the hook stream or a Codex
    /// snapshot projected into `dialogs`.
    Dialog(api::DialogAnswer),
    /// A Codex approval waiting in `permissions`, a phone's alone.
    Approval { allow: bool },
    /// The crown's plan sent back with words (T-943): the plan dialog's
    /// `Tell Claude what to change` row, its empty field pasted into and
    /// Enter pressed, walked only while the seat holds the pane it held at
    /// the call (`pane`, the record's key then) and no tmux client is in it.
    Revise { text: String, pane: Option<String> },
    /// Board approval of an agy artifact with follow-up words delivered once
    /// `[Approved] <name>` starts the continuing turn (T-1529).
    AcceptArtifactWithText { text: String },
}
/// The request a delivery answers while it still stands, with its answer:
/// what `dialog_step_for` walks.
#[derive(Clone, Copy)]
enum Standing<'a> {
    Dialog(&'a api::Dialog, &'a api::DialogAnswer),
    Approval(&'a api::Permission, bool),
    /// A plan dialog the crown sends back, with its words (T-943).
    Revise(&'a api::Dialog, &'a str),
}
/// Whose answer a dialog delivery carries, and where its receipt goes.
enum Deliverer {
    /// A paired phone's: the receipt is its command's (T-567).
    Phone {
        grant: BoardId,
        device: DeviceId,
        command: u64,
    },
    /// The board's own `w` on a trust dialog (T-844): a person at the
    /// terminal, whose receipt is the card's state and a feed line.
    Board,
    BoardReview {
        reply: Option<Sender<ClientReply>>,
    },
    /// The crown's `answer_agent` (T-569). The shim's call waits on `reply`
    /// until the delivery settles; `answer` is the label or the text, for
    /// the feed and the card; `prior` is the turn's mark before the answer
    /// took it, given back when the keys went in and the dialog stood.
    Crown {
        crown: ulid::Ulid,
        session: uuid::Uuid,
        answer: String,
        reply: Option<Sender<ClientReply>>,
        prior: Option<Option<TurnAsk>>,
    },
}
impl Deliverer {
    fn principal(&self) -> Principal {
        match self {
            Deliverer::Phone { grant, device, .. } => {
                Principal::Paired { device: device.to_hex(), grant: grant.to_hex() }
            }
            Deliverer::Crown { session, .. } => Principal::Agent { session: *session },
            Deliverer::Board | Deliverer::BoardReview { .. } => Principal::Local,
        }
    }
}
/// How long an answer's last key waits for the hook edge (T-567).
const DIALOG_CONFIRM: Duration = Duration::from_secs(5);
/// How long a plan sent back waits for its dialog to leave after the Enter
/// (T-943): the replanning model's first tool call, the hook road's edge,
/// came 7 s after it on 2.1.310. Inside the shim's 75 s; never retried.
const PLAN_CHANGE_CONFIRM: Duration = Duration::from_secs(30);
/// The longest a batch's keys may walk (T-571): `walk_budget`'s ceiling,
/// and with `DIALOG_CONFIRM` inside the shim's wait for `answer_agent`
/// (`ANSWER_WAIT_SECS` in the `mesimon` crate's `mcp.rs`).
const DIALOG_WALK_MAX: Duration = Duration::from_secs(60);
/// The longest text an answer types into a dialog: Remote Control's cap,
/// which `dialog_plan` enforces for every answer.
const DIALOG_TEXT_MAX: usize = 1000;
/// How much of the crown's answer the card's line carries (T-569), inside
/// `SessionRecord::detail`'s 200.
const CROWN_ANSWER_LINE_BYTES: usize = 160;
/// How a hook frame ended a projected dialog (T-567).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DialogEdge {
    /// The dialog's own tool finished: it took an answer.
    Answered,
    /// The session's mod returned the board's answer in the dialog's place
    /// (T-576): its `answered` report, never a `PostToolUse` of the engine's.
    ModAnswered,
    /// The next tool started with no answer taken, the refusal road (T-447),
    /// or the mod saw the person refuse the dialog (T-576).
    Dismissed,
    /// The call failed or its turn/session ended. No answer is confirmed,
    /// but an older transcript must not bring this request back.
    Closed,
}
struct PermissionWait {
    projection: api::Permission,
    road: PermissionRoad,
    /// When it was offered; a renewal keeps it.
    offered: Instant,
    deadline: Instant,
    /// Only devices paired when the prompt was offered may answer it, from
    /// any connection: a phone that slept and came back is the same phone
    /// (T-632).
    grants: Vec<BoardId>,
}
/// How a permission's answer reaches its agent.
enum PermissionRoad {
    /// Claude's `PermissionRequest` hook: `mesimon approve` holds its stdout
    /// open on `stream`, and the decision is written there.
    Hook {
        stream: UnixStream,
        /// The mod's `mesimon approve --renew`: its run ends every round,
        /// and the next run takes the wait over (`PERMISSION_RENEW_GRACE`).
        renews: bool,
        /// When a renewing run's stream closed.
        closed: Option<Instant>,
    },
    /// A Codex approval (T-846), projected off the runtime's snapshot: the
    /// answer walks the pane's dialog to its `Yes` or `No` row and presses
    /// Enter, and `serverRequest/resolved` on the ledger confirms it.
    Codex,
    /// An agy confirmation (T-1235), bound to the `PreToolUse` call that
    /// opened it: the answer walks the pane's numbered `> 1. …` dialog to its
    /// one-time Yes or No row (never `Persist to settings.json` or an `always`
    /// rule) and presses Enter, and the title feed's return to work confirms it.
    Agy,
}

/// The latest non-question tool call an agy seat's `PreToolUse` reported
/// (T-1235), held until `tool_confirmation_pending` asks for it or the turn
/// moves on.
struct AgyCall {
    id: String,
    tool: String,
    input: serde_json::Value,
    pending: bool,
    offered: bool,
}
/// How long a renewing wait outlives its run for the next one to take it
/// over (T-632): the mod starts it at once, so this is slack for a loaded
/// machine.
const PERMISSION_RENEW_GRACE: Duration = Duration::from_secs(5);
/// How old a wait must be before the session's own next tool call says its
/// dialog is gone (T-632). The mod relays the dialog's own `PreToolUse` in
/// order behind earlier frames, so it may land after the wait began.
const PERMISSION_PASSED_AFTER: Duration = Duration::from_secs(5);
struct Invite {
    code: InviteCode,
    expires: Instant,
}
impl Invite {
    fn accepts(&self, public: &DevicePublic, proof: &str, now: Instant) -> bool {
        now < self.expires
            && hex::decode::<32>(proof).is_some_and(|p| self.code.verifies_proof(public, &p))
    }
}
/// A start a paired phone asked for (T-498), followed until its session
/// runs: `control_follow_starts` turns the command's receipt from
/// `provisioning` or `starting` into `started`, or a refusal.
struct StartWait {
    grant: BoardId,
    device: DeviceId,
    command: u64,
    /// The record the spawn made; `None` while the worktree is being cut.
    session: Option<uuid::Uuid>,
}
/// What `control_cancel_kept` took, to be put back whole (T-958).
pub(super) struct Cancelled {
    id: uuid::Uuid,
    pending: Pending,
    /// Each receipt it overwrote, with what was there before.
    receipts: Vec<(BoardId, u64, Option<Reply>)>,
    owed: Option<Owed>,
    codex_due: Option<u64>,
    pending_submit: bool,
}

#[derive(Clone)]
struct Pending {
    grant: BoardId,
    device: DeviceId,
    command: u64,
    ticket: ulid::Ulid,
    pasted: bool,
    send_now_receipt: Option<(BoardId, DeviceId, u64)>,
}

pub(super) struct Control {
    pub(super) tx: Sender<Msg>,
    pub(super) jobs: Option<SyncSender<Wire>>,
    generation: u64,
    pub(super) stored: Option<Stored>,
    /// A disabled board the relay has not yet heard is empty (T-698).
    retired: Option<Retired>,
    barred: bool,
    pub(super) keys: Option<mesimon_team::crypto::DeviceKeys>,
    identity: Option<String>,
    invite: Option<Invite>,
    peers: HashMap<String, Peer>,
    /// Browsers just paired whose `Welcome` waits for the relay to take a
    /// publish listing them (T-1653, A-M1), oldest first: welcomed before,
    /// a browser the relay does not list yet would be refused its pairing.
    welcomes_waiting: Vec<WaitingWelcome>,
    high: HashMap<BoardId, u64>,
    receipts: HashMap<BoardId, BTreeMap<u64, Reply>>,
    pending: HashMap<uuid::Uuid, Pending>,
    /// Starts on their way, by ticket (T-498).
    starts: HashMap<ulid::Ulid, StartWait>,
    permissions: HashMap<uuid::Uuid, PermissionWait>,
    /// The request each Codex seat's snapshot last carried (T-846), by
    /// its id: a change is the old request's resolution, the edge a Codex
    /// dialog's answer is confirmed by; `plan:` prefixed for a plan.
    codex_asks: HashMap<uuid::Uuid, String>,
    /// The pending tool call each agy seat's `PreToolUse` last carried
    /// (T-1235), offered as a permission card once `tool_confirmation_pending`
    /// puts the seat on a confirmation dialog.
    agy_calls: HashMap<uuid::Uuid, AgyCall>,
    phases: HashMap<ulid::Ulid, api::Phase>,
    suppress_awareness: bool,
    dialogs: HashMap<uuid::Uuid, api::Dialog>,
    dialog_deliveries: HashMap<uuid::Uuid, DialogDelivery>,
    /// When a phone's Escape last went into each pane (T-1218): the next
    /// key waits out `ESCAPE_QUIET` behind it.
    escaped: HashMap<uuid::Uuid, Instant>,
    /// The last dialog a hook edge ended on each session, and how (T-567).
    dialog_edges: HashMap<uuid::Uuid, (String, DialogEdge)>,
    /// The `RequiresAction` spell each seat's dialog was last looked for in
    /// (T-933), by its `state_changed_at`: once per spell, or for a record
    /// that names its call, again as its transcript grows (T-957 round 9).
    /// `GIVEN` for the length: the hook stream gave the spell its dialog.
    dialogs_read: HashMap<uuid::Uuid, (u64, u64)>,
    /// The dialogs the last daemon life wrote to `dialogs.json` (T-1641),
    /// each seat's a one-shot seed for `control_recover_dialogs`: taken
    /// whether it is admitted or refused.
    persisted_dialogs: HashMap<uuid::Uuid, crate::dialogs::PersistedDialog>,
    /// The `(seat, request, print)` triples `dialogs.json` was last derived
    /// from, and its bytes: an unchanged tick serializes nothing and writes
    /// nothing. The print is in it, so a call's input changed under the same
    /// `tool_use_id` is written again (T-1641 review). `None` until the first
    /// sync after a load that found seeds: the file then holds the last
    /// life's set, whatever this one draws, and is rewritten even to empty.
    dialogs_seen: Option<Vec<(uuid::Uuid, String, String)>>,
    dialogs_written: String,
    /// `dialogs.json` holds a newer build's bytes, or ones that could not be
    /// set aside: nothing is written over them this life.
    dialogs_barred: bool,
    incarnation: ObjectId,
    origin: String,
    pub(super) online: bool,
    /// This relay keeps mail for the host while it is away (T-497).
    mail: bool,
    /// This relay keeps a shelf for each paired browser (T-698).
    pub(super) shelf_relay: bool,
    /// What this host left there, and what goes next.
    pub(super) shelf: super::shelf::Shelf,
    error: Option<String>,
    retry: Instant,
    dirty: bool,
    /// Each transcript's words as a phone sees them, keyed by path (T-497).
    words: RefCell<HashMap<String, Words>>,
    /// Transcript pages being read off the writer thread (T-626).
    reading: usize,
    /// Interactive Remote Control 15-minute idle policy and off-writer holder (T-1527).
    remote_awake_policy: crate::remote_awake::Policy,
    remote_awake: Option<crate::remote_awake::Handle>,
    remote_awake_generation: u64,
    pub(super) awake: Option<api::RemoteAwake>,
    /// The seat's Remote Control (T-1620), kept in `mesophon.json`.
    pub(super) seat: SeatCache,
    /// The seat's other computers as their presence says (T-1620).
    seat_presence: Vec<PeerHost>,
    /// The control board and team board the one `Host` publish not yet
    /// answered carried (T-1636, A-H6): a single publish is in flight per
    /// connection, so a `Published` answers exactly it, and an `Error`
    /// refuses it. Set only for a publish sent while online.
    pub(super) in_flight_publish: Option<(BoardId, Option<BoardId>)>,
    /// The browsers the publish in flight listed (T-1653, A-M1): a
    /// `Published` answering it welcomes the waiting ones among them.
    in_flight_devices: Vec<DeviceId>,
    /// The grants behind them (T-1665): a pairing made after that publish
    /// left waits for the next one, whatever this one's answer says of its
    /// browser.
    in_flight_grants: Vec<BoardId>,
    /// The publish in flight said `hold` (T-1669): its answer finishes no
    /// retirement, as the relay pruned nothing for it.
    in_flight_hold: bool,
    /// A publish wanted while one was in flight: sent, with what is current
    /// then, once that one is answered (coalesced, never dropped).
    pub(super) publish_pending: bool,
    /// No publish goes before this after the relay refused one (T-1636): a
    /// binding it will not take is asked again at this pace, not per tick.
    pub(super) publish_retry: Instant,
    /// `mesophon.json` failed to save what memory serves (T-1636, A-H4):
    /// a withdrawal stripped here is not on disk yet. Saved again on the
    /// tick, and no seat-control record is taken as applied until it is.
    pub(super) grants_unsaved: bool,
    /// The (control board, team board) the relay last took bound: only that
    /// control board, bound to that team board, is told to the seat. Never
    /// carried to another control board or another relay identity.
    bound: Option<(BoardId, BoardId)>,
    /// The (control board, team board) the seat's copy is known to name as
    /// this computer's (T-1665, Carbon R2): on a seat with other computers,
    /// no browser is served before it, so a sibling's unpair always reaches
    /// the board serving it. Another team board is another seat copy
    /// (Carbon review B1): named there again before it serves.
    advertised: Option<(BoardId, BoardId)>,
    /// Whether this computer served its browsers when last checked
    /// (T-1665): a seat computer that cannot enforce the seat's rules, or
    /// this control board not yet named to the seat, holds them all.
    serving: bool,
    /// Browsers this host lists whom the relay's last `Published` left out
    /// (T-1665): a withdrawal the relay took that this computer's copy of
    /// the seat may not hold yet. Not served until a `Published` lists them.
    withheld: HashSet<DeviceId>,
    /// Browsers a grant of which the seat withdrew here (Carbon review B2):
    /// a sibling's relay revoke may hold them out of this control board
    /// until a publish leaves them out, so the next publish does, and the
    /// one after lists any grant of them this computer holds again.
    clearing_withheld: HashSet<DeviceId>,
    /// Of those, the ones the publish in flight left out: the relay holds
    /// none of them out once it takes that publish.
    in_flight_cleared: Vec<DeviceId>,
    /// (control board, browser, generation) withdrawals owed to a sibling's
    /// relay board this daemon life (T-1665, Carbon R2): each is owed once
    /// per generation, not on every merge.
    revokes_owed: HashSet<(String, String, u64)>,
    /// Mail the relay sent while this computer was held (T-1669, Astra
    /// round 6 High #4), from a `Collect` sent before: filed, against the
    /// grants as they stand then, once it serves again. Dropped unanswered
    /// with the connection, as the relay offers what it sent again.
    mail_held: Vec<control::MailItem>,
}
/// Why a browser paired on a shared board was not welcomed (T-1669): the
/// relay does not say which browsers it serves.
const RELAY_TOO_OLD: &str = "update the relay to pair a browser on a shared board";
/// Why the seat's Remote Control serves no browser (T-1665).
const SEAT_HELD: &str =
    "waiting for every computer of this seat to update mesimon and to read this one";
/// The most transcript pages read at once (T-626): a phone asks one at a
/// time, so this is several phones, and a further ask is refused.
const READING_MAX: usize = 4;

/// A transcript page read off the main thread (T-626), and the crown's acts
/// on its ticket read beside it (T-1264), said on the main thread.
pub(super) struct TranscriptRead {
    pub peer: String,
    pub grant: BoardId,
    pub command: u64,
    pub reply: Reply,
    pub ticket: ulid::Ulid,
    /// The conversation's session, whose delivered answers (T-1610) the
    /// page carries.
    pub session: uuid::Uuid,
    pub acts: Vec<mesimon_core::crownact::CrownAct>,
}
/// How long a pane takes no other phone key after a phone's Escape
/// (T-1218). An Escape followed closely by more bytes is one key to the
/// agent's input decoder: Escape then `[Z` is Shift+Tab, which cycles
/// Claude Code's permission mode, and Escape then a letter is Alt+letter.
/// Measured on Claude Code 2.1.323 in a scratch tmux server: `[Z` typed
/// 40 ms after the Escape still cycled the mode, 45 ms and later typed
/// `[Z` (its escape timeout is about 50 ms). Codex's decoder (crossterm)
/// joins only bytes it reads together, so its window is shorter. Ten
/// times the measured edge, counted from when tmux answered the Escape's
/// call. It does not guarantee anything about bytes another writer puts
/// into the pane (the person's own terminal, the daemon's other roads,
/// which `control_keys_owed` keeps apart), nor an agent whose decoder waits
/// longer than this; and an agent that reads no input for longer than the
/// window (a stalled process) receives the Escape and the next key in one
/// read, as one key.
const ESCAPE_QUIET: Duration = Duration::from_millis(500);
/// What a phone is told an agent is doing and saying (T-497, T-1476): its
/// step, its latest reply's first line, and the words heard live that the
/// file does not hold yet.
type AgentWords = (Option<String>, Option<String>, Option<String>);
/// An agent's step and latest reply line, read from its transcript, and the
/// file's length and mtime when read: a browser asks for the board every two
/// seconds, and a transcript is re-read only when it changed.
struct Words {
    len: u64,
    mtime_ms: u64,
    doing: Option<String>,
    /// The read it came from; the next one resumes there (T-755), and the
    /// reply's line is read off it at each ask, under the words the mod
    /// heard live (T-1111), which move without the file.
    read: crate::agents::PreviewRead,
}
impl Control {
    pub(super) fn new(tx: Sender<Msg>) -> Self {
        Self {
            tx,
            jobs: None,
            generation: 0,
            retired: None,
            stored: None,
            barred: false,
            keys: None,
            identity: None,
            invite: None,
            peers: HashMap::new(),
            welcomes_waiting: Vec::new(),
            high: HashMap::new(),
            receipts: HashMap::new(),
            pending: HashMap::new(),
            starts: HashMap::new(),
            permissions: HashMap::new(),
            codex_asks: HashMap::new(),
            agy_calls: HashMap::new(),
            phases: HashMap::new(),
            suppress_awareness: false,
            dialogs: HashMap::new(),
            dialog_deliveries: HashMap::new(),
            escaped: HashMap::new(),
            dialog_edges: HashMap::new(),
            dialogs_read: HashMap::new(),
            persisted_dialogs: HashMap::new(),
            dialogs_seen: Some(Vec::new()),
            dialogs_written: String::new(),
            dialogs_barred: false,
            incarnation: ObjectId::random(),
            origin: String::new(),
            online: false,
            mail: false,
            shelf_relay: false,
            shelf: Default::default(),
            error: None,
            retry: Instant::now(),
            dirty: false,
            words: RefCell::new(HashMap::new()),
            reading: 0,
            remote_awake_policy: crate::remote_awake::Policy::new(),
            remote_awake: None,
            remote_awake_generation: 0,
            awake: None,
            seat: SeatCache::default(),
            seat_presence: Vec::new(),
            in_flight_publish: None,
            in_flight_devices: Vec::new(),
            in_flight_grants: Vec::new(),
            in_flight_hold: false,
            publish_pending: false,
            publish_retry: Instant::now(),
            grants_unsaved: false,
            bound: None,
            advertised: None,
            clearing_withheld: HashSet::new(),
            in_flight_cleared: Vec::new(),
            serving: true,
            withheld: HashSet::new(),
            revokes_owed: HashSet::new(),
            mail_held: Vec::new(),
        }
    }
    pub(super) fn remote_awake_stop_async(&mut self) {
        if let Some(mut handle) = self.remote_awake_take() {
            handle.stop_async();
        }
    }
    pub(super) fn remote_awake_shutdown(&mut self) {
        if let Some(mut handle) = self.remote_awake_take() {
            handle.shutdown();
        }
    }
    /// Retire the keep-awake worker's state and hand over its handle to stop.
    fn remote_awake_take(&mut self) -> Option<crate::remote_awake::Handle> {
        self.remote_awake_generation += 1;
        self.remote_awake_policy.clear();
        self.awake = None;
        self.remote_awake.take()
    }
    pub(super) fn send(&mut self, wire: Wire) {
        if self.jobs.as_ref().is_some_and(|tx| tx.try_send(wire).is_err()) {
            self.jobs = None;
            self.online = false;
            self.peers.clear();
            self.welcomes_waiting.clear();
            self.mail_held.clear();
            self.forget_binding();
            self.error = Some("connection interrupted".into());
        }
    }
    /// What this host knows of the relay's binding, gone (T-1631): a
    /// disable, another identity or a lost connection starts it afresh.
    pub(super) fn forget_binding(&mut self) {
        self.in_flight_publish = None;
        self.in_flight_devices.clear();
        self.in_flight_grants.clear();
        self.in_flight_hold = false;
        self.in_flight_cleared.clear();
        self.publish_pending = false;
        self.bound = None;
    }
    fn answer(&mut self, peer: &str, id: u64, reply: Reply) {
        let bytes = measure(&reply);
        self.answer_measured(peer, id, reply, bytes);
    }
    /// `answer` for a reply its builder measured (T-688): the board answer
    /// is measured as it is trimmed to fit, and not again here.
    fn answer_measured(&mut self, peer: &str, id: u64, reply: Reply, bytes: Option<usize>) {
        if let (Some(p), Some(keys)) = (self.peers.get_mut(peer), self.keys.as_ref()) {
            let cap = match reply {
                Reply::Board { .. } | Reply::TicketDetail { .. } => BOARD_MAX_BYTES,
                _ => ANSWER_MAX_BYTES,
            };
            let reply = if bytes.is_none_or(|n| n > cap) {
                Reply::Rejected { message: "response exceeds the browser preview limit".into() }
            } else {
                reply
            };
            let Ok(value) = serde_json::to_value(Answer { id, reply }) else { return };
            if let Ok(record) = p.channel.seal(keys, value) {
                self.send(Wire::Packet { peer: peer.into(), record });
            }
        }
    }
    fn remember(&mut self, grant: BoardId, id: u64, reply: Reply) {
        // A receipt whose outcome is still owed is kept (T-498, T-1315): a
        // start on its way, a prompt queued for the turn's end or waiting
        // for the pane, its send-now, a dialog's answer in flight. It is the
        // oldest id, and a browser asking every two seconds passes 128 in
        // well under a minute; a dropped one answers the phone's next
        // status ask `unknown`, which puts sent words back in its field.
        let starts = self.starts.values().map(|w| (w.grant, w.command));
        let prompts = self.pending.values().flat_map(|p| {
            [Some((p.grant, p.command)), p.send_now_receipt.map(|(g, _, c)| (g, c))]
                .into_iter()
                .flatten()
        });
        let answers = self.dialog_deliveries.values().filter_map(|d| match d.by {
            Deliverer::Phone { grant, command, .. } => Some((grant, command)),
            _ => None,
        });
        let held: Vec<u64> = starts
            .chain(prompts)
            .chain(answers)
            .filter(|(g, _)| *g == grant)
            .map(|(_, c)| c)
            .collect();
        let receipts = self.receipts.entry(grant).or_default();
        receipts.insert(id, reply);
        while receipts.len() > 128 {
            let Some(oldest) = receipts.keys().copied().find(|k| !held.contains(k)) else { break };
            receipts.remove(&oldest);
        }
    }
}
impl Daemon {
    pub(super) fn control_start(&mut self) {
        let (dialogs, notices, barred) = crate::dialogs::load_or_recover(&self.paths);
        self.notices.extend(notices);
        self.control.dialogs_barred = barred;
        if !dialogs.is_empty() {
            self.journal.line(&format!("dialogs.json: {} kept dialog(s)", dialogs.len()));
            // The file holds the last life's seeds: the first sync rewrites
            // it from what this life draws, empty included (T-1641 review).
            // Its bytes are known, so an identical set costs no write.
            self.control.dialogs_seen = None;
            self.control.dialogs_written = crate::dialogs::text(&dialogs);
        }
        self.control.persisted_dialogs = dialogs.into_iter().collect();
        self.control.retired = std::fs::read(self.paths.state_dir.join(RETIRED_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        match std::fs::read(self.paths.state_dir.join("mesophon.json")) {
            Ok(bytes) => match serde_json::from_slice::<Stored>(&bytes) {
                Ok(s)
                    if (s.schema == 1 || (s.schema == 2 && s.shelf_off))
                        && s.grants.len() <= 32
                        && s.grants.iter().all(|g| g.device == g.public.id()) =>
                {
                    self.control.seat = s.seat.clone();
                    self.control.stored = Some(s);
                }
                _ => {
                    self.control.barred = true;
                    self.control.error =
                        Some("Mesophon state is unreadable or newer than this build".into());
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {
                self.control.barred = true;
                self.control.error = Some("could not read Mesophon state".into());
            }
        }
        self.control_seat_restore_after_start();
    }
    /// Record, or with `None` clear, the board the relay must hear is empty.
    fn control_retire(&mut self, retired: Option<Retired>) -> anyhow::Result<()> {
        let path = self.paths.state_dir.join(RETIRED_FILE);
        match &retired {
            Some(r) => store::write_atomic(&path, &serde_json::to_string(r)?, 0o600)?,
            None => match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            },
        }
        self.control.retired = retired;
        Ok(())
    }
    pub(super) fn control_save(&self, s: &Stored) -> anyhow::Result<()> {
        let s = Stored { seat: self.control.seat.clone(), ..s.clone() };
        store::write_atomic(
            &self.paths.state_dir.join("mesophon.json"),
            &serde_json::to_string(&s)?,
            0o600,
        )
    }
    pub(super) fn control_info(&self) -> Info {
        Info {
            enabled: self.control.stored.is_some() || self.control.barred,
            connected: self.control.online,
            origin: self.control.origin.clone(),
            code: self
                .control
                .invite
                .as_ref()
                .filter(|i| Instant::now() < i.expires)
                .map(|i| i.code.encode()),
            // A hold says so from its first moment (T-1665), not from the
            // tick that closes its browsers.
            error: self.control.error.clone().or_else(|| {
                (self.control.stored.is_some() && !self.control_serving())
                    .then(|| SEAT_HELD.to_string())
            }),
            devices: self
                .control
                .stored
                .as_ref()
                .map(|s| {
                    s.grants
                        .iter()
                        .map(|g| api::Device { grant: g.id.to_hex(), name: g.name.clone() })
                        .collect()
                })
                .unwrap_or_default(),
            shelf: self.control.stored.as_ref().map(|s| !s.shelf_off),
            awake: self.control.awake,
        }
    }
    pub(super) fn control_local(&mut self, action: LocalAction) -> Response {
        let fail = |m: &str| Response::Err { message: m.into() };
        if self.control.barred && !matches!(action, LocalAction::Disable) {
            return Response::Mesophon { info: self.control_info() };
        }
        match action {
            LocalAction::Status => return Response::Mesophon { info: self.control_info() },
            LocalAction::Enable => {
                let Some(device) = self.team.device.as_ref().filter(|d| d.credential.is_some())
                else {
                    return fail("sign in to a relay first");
                };
                let Some(keys) = device.keys() else {
                    return fail("device identity unavailable");
                };
                if self.control.stored.is_none() {
                    // A retirement the relay has not heard yet is finished by
                    // this board's first publish, which lists no device.
                    let retired = self.control.retired.filter(|r| r.host == keys.id());
                    let board = retired.map_or_else(BoardId::random, |r| r.board);
                    let s = Stored {
                        schema: 1,
                        board,
                        host: keys.id(),
                        grants: Vec::new(),
                        filed: Vec::new(),
                        noted: Vec::new(),
                        shelf_off: false,
                        seat: SeatCache::default(),
                        // The board taken back is still bound on the relay,
                        // its shelves there too (T-1669, Carbon R2): the seat
                        // goes on reading it as this computer's.
                        confirmed_team: retired.and_then(|r| r.team_board),
                    };
                    if self.control_save(&s).is_err() {
                        return fail("could not save Mesophon state");
                    }
                    self.control.stored = Some(s);
                    // The seat may have been read before Remote Control was
                    // on here (T-1620): its browsers connect at once.
                    // Its own numbers stay where they are, local (T-1665).
                    let seat = SharedSeatControl {
                        hosts: self.control.seat.hosts.clone(),
                        peers: self.control.seat.peers.clone(),
                        withdrawals: self.control.seat.withdrawals.clone(),
                        sweeps: self.control.seat.sweeps.clone(),
                        ..Default::default()
                    };
                    // A failed save takes nothing; the next object tries again.
                    let _ = self.control_apply_seat_control(&seat);
                    self.control_changed();
                }
                self.control.retry = Instant::now();
                self.control_tick();
            }
            LocalAction::Disable => {
                // Named to the seat again before it serves again (T-1665).
                self.control.advertised = None;
                self.control.withheld.clear();
                self.control.clearing_withheld.clear();
                self.control.in_flight_cleared.clear();
                // The relay forgets this board's browsers, their shelves
                // included, only once it hears the board has none (T-698):
                // until it says so, the board stays retired here.
                // Read by the seat as this computer's until then (T-1669), so
                // a sibling's withdrawal still reaches the shelves there.
                if let Some(s) = &self.control.stored {
                    let retired =
                        Retired { board: s.board, host: s.host, team_board: s.confirmed_team };
                    if self.control_retire(Some(retired)).is_err() {
                        return fail("could not disable Mesophon");
                    }
                }
                self.control.mail_held.clear();
                match std::fs::remove_file(self.paths.state_dir.join("mesophon.json")) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => return fail("could not disable Mesophon"),
                }
                self.control_revoke_all();
                // A board with no devices is one the relay keeps nothing
                // for: its browsers' shelves go with the list (T-698).
                if let Some(s) = self.control.stored.as_ref() {
                    let (board, bound) = (s.board, s.confirmed_team.is_some());
                    // Read at the relay's rules (T-1669, Carbon R1): a
                    // team-bound board retired below them would be held,
                    // its shelves and withdrawals kept, not pruned.
                    let reader = self.control_reader(bound);
                    self.control.send(Wire::Host {
                        board,
                        devices: Vec::new(),
                        invites: Vec::new(),
                        team_board: None,
                        hold: false,
                        reader,
                    });
                }
                self.control.shelf.forget();
                self.control.remote_awake_stop_async();
                self.control.stored = None;
                self.control.barred = false;
                self.control.high.clear();
                self.control.receipts.clear();
                self.control.starts.clear();
                self.control.error = None;
                self.control.origin.clear();
                self.control.invite = None;
                self.control.jobs = None;
                self.control.online = false;
                self.control.forget_binding();
                self.control.mail = false;
                self.control.shelf_relay = false;
                self.control.generation += 1;
                // The retirement's own connection, at the next tick.
                self.control.retry = Instant::now();
            }
            LocalAction::Shelf { on } => {
                if let Err(message) = self.shelf_set(on) {
                    return fail(message);
                }
            }
            LocalAction::Pair => {
                if !self.control.online {
                    return fail("connect Mesophon to a compatible relay first");
                }
                if self.control.stored.as_ref().is_none_or(|s| s.grants.len() >= 32) {
                    return fail("paired-device limit reached");
                }
                let Some(keys) = self.control.keys.as_ref() else {
                    return fail("identity unavailable");
                };
                self.control.invite = Some(Invite {
                    code: InviteCode::mint(&keys.public()),
                    expires: Instant::now() + Duration::from_secs(600),
                });
                self.control_publish();
            }
            LocalAction::Revoke { grant } => {
                let Some(mut s) = self.control.stored.clone() else {
                    return fail("Mesophon is disabled");
                };
                let Some(id) = BoardId::parse(&grant) else {
                    return fail("invalid grant");
                };
                let withdrawn = s.grants.iter().find(|g| g.id == id).cloned();
                // Every grant the browser holds here goes with it (T-1620):
                // one kept would be the seat's way back for it.
                let device = withdrawn.as_ref().map(|g| g.device);
                let gone: Vec<BoardId> = s
                    .grants
                    .iter()
                    .filter(|g| g.id == id || Some(g.device) == device)
                    .map(|g| g.id)
                    .collect();
                s.grants.retain(|g| !gone.contains(&g.id));
                // The siblings' withdrawals are owed first, durably (T-1627):
                // a save that fails after them withdraws more, never less.
                if let Some(g) = &withdrawn {
                    if !self.control_seat_withdraw(g.device) {
                        return fail("could not save revocation");
                    }
                }
                // The grants and the seat's tombstones in one save: the seat
                // copy moves only with what this host keeps.
                let previous = self.control.seat.clone();
                if let Some(g) = &withdrawn {
                    self.control_seat_tombstone(g);
                }
                if !self.control_seat_persist() {
                    self.control.seat = previous;
                    return fail("could not save revocation");
                }
                // Durable in the seat's copy only where there is one and the
                // tombstone moved it (T-1653, A-H6): a seatless board, a
                // claimant or a computer no owner of the seat has nothing in
                // `team.json` to honour, and refuses as before.
                let durable = withdrawn.is_some()
                    && self.control_seat_board().is_some()
                    && self.control.seat != previous;
                let saved = self.control_save(&s).is_ok();
                if !saved {
                    if !durable {
                        self.control.seat = previous;
                        return fail("could not save revocation");
                    }
                    // The withdrawal is the seat's now: this computer serves
                    // it no longer, tells the relay the shorter list, and
                    // saves the grant file on the tick. Nothing is
                    // acknowledged to the seat until it is.
                    self.control.grants_unsaved = true;
                    self.control.error =
                        Some("browser withdrawn; saving this computer's grant file again".into());
                }
                self.control.stored = Some(s);
                // Told to the seat only against the grant file as saved
                // (T-1665, Carbon R4): a sweep the cap made is enforced on it
                // first.
                if saved {
                    self.control_seat_settle();
                }
                for id in &gone {
                    self.control_revoke(*id);
                    self.control.high.remove(id);
                    self.control.receipts.remove(id);
                }
                self.control_publish();
                self.control_drive_remote_awake();
                self.control_changed();
            }
        }
        self.broadcast();
        Response::Mesophon { info: self.control_info() }
    }
    fn control_publish(&mut self) {
        // Only on a connection the relay answers (T-1631): a frame queued
        // before `Online` would answer a later publish's binding. `Online`
        // publishes afresh.
        if !self.control.online {
            return;
        }
        // One in flight at a time (T-1636, A-H6): a later publish waits for
        // its answer and goes then with what is current, so no answer is
        // ever matched to another publish's binding.
        if self.control.in_flight_publish.is_some() {
            self.control.publish_pending = true;
            return;
        }
        let team_board = self.control_seat_board();
        let reader = self.control_reader(
            team_board.is_some()
                || self.control.stored.as_ref().is_some_and(|s| s.confirmed_team.is_some()),
        );
        // Held (T-1665): the relay binds the board and lists no browser.
        let serving = self.control_serving();
        if let Some(s) = &self.control.stored {
            self.control.in_flight_publish = Some((s.board, team_board));
            self.control.publish_pending = false;
            // A browser the seat withdrew a grant of here is left out once
            // (Carbon review B2), and listed by the publish after.
            let clearing = &self.control.clearing_withheld;
            let listed: Vec<&Grant> = if serving {
                s.grants.iter().filter(|g| !clearing.contains(&g.device)).collect()
            } else {
                Vec::new()
            };
            let omitted = serving && listed.len() < s.grants.len();
            let devices: Vec<DeviceId> = listed.iter().map(|g| g.device).collect();
            self.control.in_flight_grants = listed.iter().map(|g| g.id).collect();
            self.control.in_flight_devices = devices.clone();
            self.control.in_flight_hold = !serving;
            // Only an active publish leaving a browser out lets the relay
            // go of it (T-1669, Astra round 6 High #2): a held one keeps
            // every withdrawal there, so it clears no mark here either.
            self.control.in_flight_cleared =
                if serving { clearing.iter().copied().collect() } else { Vec::new() };
            if omitted {
                self.control.publish_pending = true;
            }
            // No pairing while held: no browser could be welcomed.
            let invites = match &self.control.invite {
                Some(i) if serving => vec![hex::encode(&i.code.secret_hash())],
                _ => Vec::new(),
            };
            let wire =
                Wire::Host { board: s.board, team_board, devices, invites, hold: !serving, reader };
            self.control.send(wire);
        }
    }

    /// The seat-control rules a `Host` frame says this computer enforces
    /// (T-1669, Carbon R1): `SEAT_CONTROL_READER` where Teams is on, or the
    /// control board is or was bound to a team board, whose relay holds a
    /// bound board read below its rules; else 0, which the frame leaves
    /// out, so a solo board's publish is the one it was (Remote Control
    /// signs in with the same device identity, Teams or not).
    fn control_reader(&self, bound: bool) -> u32 {
        if bound || mesimon_core::team::enabled() {
            mesimon_core::team::SEAT_CONTROL_READER
        } else {
            0
        }
    }
    pub(super) fn control_changed(&mut self) {
        self.control.dirty = true;
        self.control.shelf.dirty = true;
        self.control_awareness();
    }
    pub(super) fn on_remote_awake(&mut self, generation: u64, state: api::RemoteAwake) {
        if generation != self.control.remote_awake_generation || self.control.stored.is_none() {
            return;
        }
        if self.control.awake != Some(state) {
            self.control.awake = Some(state);
            self.broadcast();
        }
    }
    fn control_note_interactive(&mut self) {
        let paired = self.control.stored.as_ref().is_some_and(|s| !s.grants.is_empty());
        self.control.remote_awake_policy.on_interactive(Instant::now(), paired);
        self.control_drive_remote_awake();
    }
    pub(super) fn control_agents_working(&self) -> bool {
        self.board.sessions.iter().any(|s| {
            mesimon_core::quiet::is_mid_turn(s)
                || (s.kind.is_agent() && s.state.has_pane() && self.foregrounds.contains_key(&s.id))
        }) || !self.owed.is_empty()
    }
    fn control_drive_remote_awake(&mut self) {
        if self.control.stored.is_none() {
            if self.control.remote_awake.is_some() || self.control.awake.is_some() {
                self.control.remote_awake_stop_async();
            }
            return;
        }
        let paired = self.control.stored.as_ref().is_some_and(|s| !s.grants.is_empty());
        let agents_working = self.control_agents_working();
        let engaged = self.control.remote_awake_policy.tick(Instant::now(), paired, agents_working);
        let handle = self.control.remote_awake.get_or_insert_with(|| {
            self.control.remote_awake_generation += 1;
            let generation = self.control.remote_awake_generation;
            let board_name = self
                .paths
                .repo_root
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let prefs_path = crate::paths::state_root().ok().map(|r| r.join("prefs.json"));
            let tx = self.control.tx.clone();
            crate::remote_awake::Handle::start(&board_name, prefs_path, move |state| {
                let _ = tx.send(Msg::RemoteAwake(generation, state));
            })
        });
        handle.update(paired, engaged);
    }
    pub(super) fn control_tick(&mut self) {
        self.control_expire_permissions();
        self.control_recover_dialogs();
        self.control_deliver_dialogs();
        self.control_sync_dialogs();
        self.control_drive_remote_awake();
        // A withdrawal stripped in memory whose grant file did not save
        // (T-1636, A-H4): saved again until it is, whatever the identity
        // (T-1653). Once it is, this computer tells the seat it enforces
        // what it took, and lets go what every computer has.
        if self.control.grants_unsaved {
            let saved = self.control.stored.clone().is_none_or(|s| self.control_save(&s).is_ok());
            if saved {
                self.control.grants_unsaved = false;
                self.control_seat_settle();
                self.control_changed();
            }
        }
        if self.control.stored.is_none() && self.control.retired.is_none() {
            return;
        }
        let pending: Vec<_> = self.control.pending.keys().copied().collect();
        for id in pending {
            self.control_delivery_allowed(id);
        }
        self.control_follow_starts();
        let identity = self
            .team
            .device
            .as_ref()
            .and_then(|d| d.credential.as_ref())
            .map(|c| hex::encode(&c.hash()));
        if identity != self.control.identity {
            self.control_revoke_all();
            self.control.jobs = None;
            self.control.online = false;
            self.control.forget_binding();
            self.control.generation += 1;
            self.control.identity = identity.clone();
            self.control.invite = None;
        }
        if identity.is_none() {
            return;
        }
        // The seat's computers and what they say move with the team's
        // records and presence (T-1665): serving follows them.
        self.control_recheck_serving();
        if self.control.invite.as_ref().is_some_and(|i| Instant::now() >= i.expires) {
            self.control.invite = None;
            self.control_publish();
        }
        // The binding this host wants and the relay has not taken (T-1636,
        // A-H6): Remote Control already online when this computer joined
        // the seat changes no credential, so nothing else would publish it.
        // Asked until a `Published` answers it, at the refusal's pace.
        if self.control.online
            && self.control.in_flight_publish.is_none()
            && Instant::now() >= self.control.publish_retry
        {
            let want = self.control.stored.as_ref().map(|s| s.board).zip(self.control_seat_board());
            // A publish that waited behind a refusal goes once its pause ends.
            if (want.is_some() && self.control.bound != want) || self.control.publish_pending {
                self.control_publish();
            }
        }
        if self.control.jobs.is_none() && Instant::now() >= self.control.retry {
            let Some(device) = self.team.device.clone() else {
                return;
            };
            let Some(keys) = device.keys() else {
                return;
            };
            // A retirement another identity made is not this one's to finish:
            // the relay takes a board's list from its host alone.
            if self.control.stored.is_none()
                && self.control.retired.is_some_and(|r| r.host != keys.id())
            {
                let _ = self.control_retire(None);
                return;
            }
            if self.control.stored.as_ref().is_some_and(|s| s.host != keys.id()) {
                self.control.error = Some(
                    "this board was enabled by a different identity; disable and pair again".into(),
                );
                return;
            }
            self.control.keys = Some(keys);
            self.control.generation += 1;
            let generation = self.control.generation;
            let tx = self.control.tx.clone();
            self.control.jobs = Some(control_io::spawn(device, move |e| {
                let (ack, done) = std::sync::mpsc::channel();
                tx.send(Msg::Control(generation, e, ack)).is_ok()
                    && done.recv_timeout(Duration::from_secs(5)).is_ok()
            }));
            self.control.retry = Instant::now() + Duration::from_secs(5);
        }
        if self.control.dirty && self.ticks.is_multiple_of(4) {
            self.control.dirty = false;
            let peers: Vec<_> = self
                .control
                .peers
                .iter()
                .filter(|(_, p)| p.subscribed)
                .map(|(id, _)| id.clone())
                .collect();
            for peer in peers {
                self.control.answer(&peer, 0, Reply::Changed);
            }
        }
        self.shelf_tick();
    }
    pub(super) fn on_control(&mut self, generation: u64, event: NetEvent) {
        if generation != self.control.generation {
            return;
        }
        // Disabled with a retirement owed (T-698): the connection exists to
        // publish the board with no devices, and ends once the relay took it.
        if self.control.stored.is_none() {
            let Some(r) = self.control.retired else { return };
            match event {
                NetEvent::Online(..) => {
                    // Read at the relay's rules (T-1669, Carbon R1), so a
                    // team-bound board's retirement prunes it there.
                    let reader = self.control_reader(r.team_board.is_some());
                    self.control.send(Wire::Host {
                        board: r.board,
                        devices: Vec::new(),
                        invites: Vec::new(),
                        team_board: None,
                        hold: false,
                        reader,
                    });
                }
                NetEvent::Frame(Wire::Published { .. }) => {
                    if self.control_retire(None).is_ok() {
                        self.control.jobs = None;
                        self.control.generation += 1;
                        // The seat reads this computer's entry with no board
                        // now (T-1669, Carbon R2): the retirement is done.
                        self.control_changed();
                    }
                }
                NetEvent::Offline => {
                    self.control.jobs = None;
                    self.control.retry = Instant::now() + Duration::from_secs(5);
                }
                NetEvent::Frame(_) => {}
            }
            return;
        }
        let announce = matches!(
            &event,
            NetEvent::Online(..)
                | NetEvent::Offline
                | NetEvent::Frame(Wire::Peer { .. } | Wire::Gone { .. } | Wire::Error { .. })
        );
        match event {
            NetEvent::Online(origin, mail, shelf) => {
                // Every browser was on the connection before (Carbon B4).
                self.control.peers.clear();
                self.control.welcomes_waiting.clear();
                self.control.origin = origin;
                self.control.online = true;
                self.control.mail = mail;
                self.control.shelf_relay = shelf;
                self.control.shelf.forget();
                self.control.error = None;
                self.control.in_flight_publish = None;
                self.control.publish_pending = false;
                self.control_publish();
                // Turned off while away (T-698): the relay may still hold
                // what was there, so every connection empties it again.
                if shelf {
                    if let Some(s) = self.control.stored.as_ref().filter(|s| s.shelf_off) {
                        let empty: Vec<Wire> = s
                            .grants
                            .iter()
                            .map(|g| Wire::Shelve {
                                device: g.device,
                                keep: Vec::new(),
                                item: None,
                            })
                            .collect();
                        for wire in empty {
                            self.control.send(wire);
                        }
                    }
                }
                // After the publish, which is what makes this the host. Not
                // while held (T-1669, Astra round 6 High #4): the browsers'
                // mail stays queued at the relay until this computer serves.
                self.control.mail_held.clear();
                self.control_collect();
            }
            NetEvent::Frame(Wire::Mail { items }) => {
                if self.control_serving() {
                    self.control_mail(items);
                } else {
                    // Sent for a `Collect` from before the hold: filed once
                    // this computer serves again, against its grants then.
                    self.control.mail_held.extend(items);
                }
            }
            NetEvent::Offline => {
                self.control.mail_held.clear();
                self.control.online = false;
                self.control.mail = false;
                self.control.shelf_relay = false;
                self.control.shelf.forget();
                self.control.jobs = None;
                self.control.peers.clear();
                self.control.welcomes_waiting.clear();
                self.control.forget_binding();
                // A refusal closes the connection after it (mesimon-relay
                // T-1635): its pause paces the reconnection too, whose
                // `Online` publishes afresh, and its words stay the reason.
                let now = Instant::now();
                if self.control.publish_retry <= now {
                    self.control.error =
                        Some("relay unavailable or does not support Mesophon".into());
                }
                self.control.retry = (now + Duration::from_secs(5)).max(self.control.publish_retry);
            }
            NetEvent::Frame(Wire::Peer { peer, device, name, public, proof, challenge }) => {
                self.control_peer(peer, device, name, public, proof, challenge)
            }
            NetEvent::Frame(Wire::Packet { peer, record }) => {
                let value =
                    self.control.peers.get_mut(&peer).and_then(|p| p.channel.open(&record).ok());
                if let Some(command) =
                    value.and_then(|v| serde_json::from_value::<api::Command>(v).ok())
                {
                    self.control_command(&peer, command);
                } else {
                    self.control.peers.remove(&peer);
                    self.control.send(Wire::Close { peer });
                }
            }
            NetEvent::Frame(Wire::Gone { peer }) => {
                self.control.peers.remove(&peer);
                self.control.welcomes_waiting.retain(|w| w.peer != peer);
            }
            // The board's list reached the relay: a retirement this board
            // took back is finished (T-698).
            NetEvent::Frame(Wire::Published { devices }) => {
                let board = self.control.stored.as_ref().map(|s| s.board);
                // A held list prunes nothing there (T-1669): the retirement
                // is finished by the first list the relay takes as one.
                let held = std::mem::take(&mut self.control.in_flight_hold);
                if !held && self.control.retired.is_some_and(|r| Some(r.board) == board) {
                    let _ = self.control_retire(None);
                }
                // The relay took the binding this publish carried (T-1631):
                // the control board may now be told to the seat.
                if let Some((control_board, team_board)) = self.control.in_flight_publish.take() {
                    let bound = team_board.map(|t| (control_board, t));
                    if self.control.bound != bound {
                        self.control.bound = bound;
                        self.control_changed();
                    }
                    if let Some(t) = team_board {
                        self.control_confirm_team(t);
                    }
                    // The relay lists these browsers now: their pairings
                    // are welcomed (T-1653, A-M1), on what it says it
                    // serves, not what was sent (T-1665, Astra M2): an older
                    // relay says nothing, and serves what it was sent.
                    let submitted = std::mem::take(&mut self.control.in_flight_devices);
                    let grants = std::mem::take(&mut self.control.in_flight_grants);
                    // Left out of a list the relay took: held out no more.
                    for d in std::mem::take(&mut self.control.in_flight_cleared) {
                        self.control.clearing_withheld.remove(&d);
                    }
                    let shared = team_board.is_some() || self.control_seat_board().is_some();
                    match devices {
                        Some(d) => {
                            let effective: Vec<DeviceId> =
                                submitted.iter().filter(|x| d.contains(x)).copied().collect();
                            self.control_take_effective(&submitted, &grants, &effective);
                        }
                        // A relay from before T-1665 says nothing of what it
                        // withholds (T-1669, Astra round 6 M1): on a shared
                        // seat, no pairing this publish carried is welcomed.
                        None if shared => self.control_refuse_unlisted(&grants),
                        None => self.control_take_effective(&submitted, &grants, &submitted),
                    }
                }
                if self.control.publish_pending {
                    self.control_publish();
                }
            }
            // The relay refused the phone's mail for this Mac's lapsed grant
            // (T-522): the same edge as a refused board write, so a Mac that
            // writes no shared board still renews by itself.
            NetEvent::Frame(Wire::Error { code }) if code == control::LAPSED => {
                self.team_on_lapse()
            }
            // The relay refused the publish in flight (T-1636, A-H6): a team
            // board other than the one the control board is bound to, or a
            // host the team board removed. Nothing of it is bound; a binding
            // to another pair is no longer known to hold either. Asked again
            // after a pause, never at once. A publish that waited behind it
            // is kept (review of T-1636): sent now when what it would carry
            // is another binding than the refused one, else after the pause.
            NetEvent::Frame(Wire::Error { .. }) => {
                if let Some((control_board, team_board)) = self.control.in_flight_publish.take() {
                    let refused = team_board.map(|t| (control_board, t));
                    if self.control.bound.is_some() && self.control.bound != refused {
                        self.control.bound = None;
                        self.control_changed();
                    }
                    self.control.publish_retry = Instant::now() + PUBLISH_RETRY;
                    self.control.error = Some(PUBLISH_REFUSED.into());
                    let now =
                        self.control.stored.as_ref().map(|s| (s.board, self.control_seat_board()));
                    if self.control.publish_pending && now != Some((control_board, team_board)) {
                        self.control_publish();
                    }
                }
            }
            NetEvent::Frame(_) => {}
        }
        self.control_expire_permissions();
        if announce {
            self.broadcast();
        }
    }
    /// What the relay serves, of a publish it took (T-1665, Astra M2):
    /// a waiting pairing it lists is welcomed. One it left out of a list it
    /// was sent in was withdrawn there by another computer of the seat, a
    /// withdrawal this one has not read yet: closed, its grant dropped and
    /// barred here, and the person pairs it again. A grant held before that
    /// the relay leaves out is closed and kept until the seat's copy
    /// decides it (Carbon R1): dropping it now would publish a shorter list
    /// and lift the relay's withholding before every computer read it.
    fn control_take_effective(
        &mut self,
        submitted: &[DeviceId],
        grants: &[BoardId],
        effective: &[DeviceId],
    ) {
        let withheld: HashSet<DeviceId> =
            submitted.iter().filter(|d| !effective.contains(d)).copied().collect();
        // A pairing this publish carried is answered by it; a later one
        // waits for the publish that carries it.
        let waiting = std::mem::take(&mut self.control.welcomes_waiting);
        let (answered, waiting): (Vec<_>, Vec<_>) =
            waiting.into_iter().partition(|w| grants.contains(&w.state.grant));
        let (ready, refused): (Vec<_>, Vec<_>) =
            answered.into_iter().partition(|w| effective.contains(&w.state.device));
        self.control.welcomes_waiting = waiting;
        let welcomed = !ready.is_empty();
        for w in ready {
            self.control.withheld.remove(&w.state.device);
            self.control.peers.insert(w.peer, w.state);
            self.control.send(w.welcome);
        }
        // A grant held before and left out: its live connections close.
        let held_before: Vec<String> = self
            .control
            .peers
            .iter()
            .filter(|(_, p)| withheld.contains(&p.device))
            .map(|(peer, _)| peer.clone())
            .collect();
        for peer in held_before {
            self.control.peers.remove(&peer);
            self.control.send(Wire::Close { peer });
        }
        for d in submitted {
            if withheld.contains(d) {
                self.control.withheld.insert(*d);
            } else {
                self.control.withheld.remove(d);
            }
        }
        if !refused.is_empty() {
            self.control_drop_withheld(refused);
        }
        if welcomed || !withheld.is_empty() {
            self.broadcast();
        }
    }

    /// The relay took this control board bound to `team` (T-1669, Astra
    /// round 6 High #1): kept in `mesophon.json`, so the seat reads it as
    /// this computer's across a lost connection and a restart. A failed save
    /// keeps it here and is saved again on the tick.
    fn control_confirm_team(&mut self, team: BoardId) {
        let Some(s) = self.control.stored.as_mut() else { return };
        if s.confirmed_team == Some(team) {
            return;
        }
        s.confirmed_team = Some(team);
        let s = s.clone();
        if self.control_save(&s).is_err() {
            self.control.grants_unsaved = true;
        }
        self.control_changed();
    }

    /// The pairings a bare `Published` answered, on a shared seat (T-1669,
    /// Astra round 6 M1, Carbon R5): the relay is older than the seat's
    /// withdrawals, so none is welcomed. Each is closed and its grant, unless
    /// a newer pairing replaced it, dropped and saved. No barrier: nothing
    /// withdrew it. The stored grants, live browsers and withheld ones stay.
    fn control_refuse_unlisted(&mut self, grants: &[BoardId]) {
        let waiting = std::mem::take(&mut self.control.welcomes_waiting);
        let (answered, waiting): (Vec<_>, Vec<_>) =
            waiting.into_iter().partition(|w| grants.contains(&w.state.grant));
        self.control.welcomes_waiting = waiting;
        if answered.is_empty() {
            return;
        }
        let mut dropped: Vec<BoardId> = Vec::new();
        for w in answered {
            self.control.send(Wire::Close { peer: w.peer });
            let Some(s) = self.control.stored.as_mut() else { continue };
            if s.grants.iter().any(|g| g.id == w.state.grant) {
                s.grants.retain(|g| g.id != w.state.grant);
                dropped.push(w.state.grant);
            }
        }
        self.control.error = Some(RELAY_TOO_OLD.into());
        if !dropped.is_empty() {
            if let Some(s) = self.control.stored.clone() {
                if self.control_save(&s).is_err() {
                    self.control.grants_unsaved = true;
                }
            }
            for id in &dropped {
                self.control_revoke(*id);
                self.control.high.remove(id);
                self.control.receipts.remove(id);
            }
            self.control_publish();
        }
        self.control_changed();
        self.broadcast();
    }

    /// Fresh pairings the relay withheld (T-1665, Carbon R1): each closed,
    /// and its grant dropped from `mesophon.json` unless a newer pairing of
    /// the same browser waits for the next publish. A local barrier at its
    /// generation, never sent, keeps a stale sibling copy from bringing the
    /// grant back before the seat's copy holds the withdrawal.
    fn control_drop_withheld(&mut self, refused: Vec<WaitingWelcome>) {
        let mut dropped: Vec<BoardId> = Vec::new();
        for w in refused {
            self.control.send(Wire::Close { peer: w.peer });
            // A newer pairing of the browser replaced this grant already,
            // and waits for its own publish.
            let Some(s) = self.control.stored.as_mut() else { continue };
            let Some(g) = s.grants.iter().find(|g| g.id == w.state.grant).cloned() else {
                continue;
            };
            s.grants.retain(|o| o.id != g.id);
            dropped.push(g.id);
            self.control.seat.revoke_gen(&g.device.to_hex(), g.revocation_gen.max(1));
        }
        self.control.error =
            Some("another computer of this seat withdrew that browser: pair it again".into());
        if dropped.is_empty() {
            return;
        }
        self.control_seat_persist();
        if let Some(s) = self.control.stored.clone() {
            if self.control_save(&s).is_err() {
                self.control.grants_unsaved = true;
            }
        }
        for id in &dropped {
            self.control_revoke(*id);
            self.control.high.remove(id);
            self.control.receipts.remove(id);
        }
        self.control_publish();
        self.control_changed();
    }

    fn control_peer(
        &mut self,
        peer: String,
        device: DeviceId,
        name: String,
        public: DevicePublic,
        proof: Option<String>,
        challenge: ObjectId,
    ) {
        let paired = proof.is_some();
        let grant = self.control_accept(device, name, public, proof);
        let Some(grant) = grant else {
            self.control.send(Wire::Close { peer });
            return;
        };
        // The publish the pairing asked for found the connection gone
        // (Carbon B4): this peer was on it. The grant stands; the browser
        // connects again on the next one, already listed.
        if !self.control.online {
            return;
        }
        let (Some(s), Some(keys)) = (&self.control.stored, &self.control.keys) else {
            return;
        };
        let next = self.control.high.get(&grant.id).copied().unwrap_or(0) + 1;
        let ceiling = next + 1_000_000;
        self.control.high.insert(grant.id, ceiling);
        let ready = serde_json::to_value(Answer {
            id: 0,
            reply: Reply::Ready {
                incarnation: self.control.incarnation.to_hex(),
                next,
                features: [
                    "permission",
                    "dialog",
                    "ticket_detail",
                    "awareness",
                    "create",
                    "start",
                    // The card edits (T-530).
                    "rename",
                    "move",
                    "tag",
                    // Where a ticket's next agent works (T-642).
                    "workspace",
                    // A ticket into the archive and back (T-737).
                    "archive",
                    // One open hand for the person lowered by id (phase 1).
                    "lower_hand_by_id",
                    // A crown's setup proposal read, never applied
                    // (T-1573 S4).
                    "proposal",
                    // An idle agent parked, the desk's `x` (T-1090).
                    "park",
                    // The crown put on a ticket or taken off, the desk's
                    // `^o` (T-1182).
                    "crown",
                    // Notes read and written from the ticket page (T-532).
                    "notes",
                    // A batch or several-choice question answered whole,
                    // `DialogAnswer::Answers` (T-571).
                    "dialog_multi",
                    // Pictures in notes, `Upload` and `WriteNote`'s
                    // `uploads` (T-629).
                    "pictures",
                    // Pictures in a filed ticket's description, `Create`'s
                    // `uploads` and an `Upload` with no ticket (T-670).
                    "filed_pictures",
                    // Pictures with the words to an agent, `Prompt`'s and
                    // `Start`'s `uploads` (T-853).
                    "ask_pictures",
                    "ask_files",
                    // The conversation read from its transcript (T-626).
                    "transcript",
                    // A tier picked for a start or a prompt (T-643).
                    "tiers",
                    // The key bar into an agent's pane (T-1208).
                    "keys",
                    // A stopped agent's conversation brought back (T-1208).
                    "resume",
                    // Tickets for an away host wait at the relay (T-497).
                    if self.control.mail { "mailbox" } else { "" },
                    // Words for an agent wait there too (T-881).
                    if self.control.mail { "mail_prompts" } else { "" },
                ]
                .into_iter()
                .filter(|f| !f.is_empty())
                .map(String::from)
                .collect(),
            },
        })
        .unwrap_or_default();
        if let Ok((channel, welcome)) = Channel::host(
            s.board,
            grant.id,
            self.control.incarnation,
            public,
            keys,
            ready,
            challenge,
        ) {
            let state = Peer {
                grant: grant.id,
                device,
                channel,
                subscribed: false,
                foreground: None,
                foreground_seen: None,
                floor: next,
                ceiling,
                high: next - 1,
            };
            let welcome = Wire::Welcome { peer: peer.clone(), welcome: Box::new(welcome) };
            // A browser just paired is welcomed once the relay took a publish
            // listing it (T-1653, A-M1), never before: the publish its
            // pairing asked for may wait behind an older one.
            if paired {
                self.control.welcomes_waiting.push(WaitingWelcome { peer, state, welcome });
            } else {
                self.control.peers.insert(peer, state);
                self.control.send(welcome);
            }
        }
    }
    fn control_accept(
        &mut self,
        device: DeviceId,
        name: String,
        public: DevicePublic,
        proof: Option<String>,
    ) -> Option<Grant> {
        if device != public.id()
            || self.control.peers.len() + self.control.welcomes_waiting.len() >= 32
        {
            return None;
        }
        // Held (T-1665): no browser pairs or connects, and a reconnection
        // the relay left out of its list waits for one that lists it.
        if !self.control_serving() || (proof.is_none() && self.control.withheld.contains(&device)) {
            return None;
        }
        let mut s = self.control.stored.clone()?;
        if let Some(proof) = proof {
            let invite = self.control.invite.as_ref()?;
            if !invite.accepts(&public, &proof, Instant::now()) || s.grants.len() >= 32 {
                return None;
            }
            // A browser another computer of the seat paired keeps its grant
            // here too (T-1620): one grant per browser across the seat.
            let id = self.control_seat_grant_of(device, &public).unwrap_or_else(BoardId::random);
            // An explicit pairing is past any withdrawal the seat knows of
            // the browser, whatever this clock reads.
            let floor = self.control.seat.withdrawn.get(&device.to_hex()).map_or(0, |w| w + 1);
            let g = Grant {
                id,
                device,
                public,
                name: mesimon_core::text::scrub_text(&name).chars().take(64).collect(),
                paired_ms: crate::team::seat_plane::now_ms().max(floor),
                // Causally past every withdrawal this host knows (T-1631),
                // and past every generation the seat knows at all (T-1636):
                // generations rise seat-wide, so a folded barrier covers
                // only pairings made before it.
                revocation_gen: self.control_next_gen(),
                // Bound to the withdrawals it saw (T-1653, A-H4): one it did
                // not see takes it, whatever the numbers say.
                seen: self.control.seat.applied.clone(),
            };
            // A browser pairing again holds one grant here (T-1620).
            let replaced: Vec<BoardId> =
                s.grants.iter().filter(|o| o.device == device).map(|o| o.id).collect();
            s.grants.retain(|o| o.device != device);
            s.grants.push(g.clone());
            if self.control_save(&s).is_err() {
                return None;
            }
            self.control.stored = Some(s);
            for id in replaced {
                self.control_revoke(id);
                self.control.high.remove(&id);
                self.control.receipts.remove(&id);
            }
            self.control.invite = None;
            self.control_publish();
            Some(g)
        } else {
            s.grants.iter().find(|g| g.device == device && g.public == public).cloned()
        }
    }
    fn control_command(&mut self, peer: &str, command: api::Command) {
        let Some(p) = self.control.peers.get(peer) else {
            return;
        };
        let (grant, device) = (p.grant, p.device);
        if !self.control_granted(grant, device) {
            self.control.answer(peer, command.id, Reply::Revoked);
            return;
        }
        if command.incarnation != self.control.incarnation.to_hex()
            || command.id == 0
            || command.id > 9_007_199_254_740_000
        {
            self.control.answer(
                peer,
                command.id,
                Reply::Rejected { message: "stale or invalid command".into() },
            );
            return;
        }
        if command.id < p.floor || command.id > p.ceiling {
            self.control.answer(
                peer,
                command.id,
                Reply::Rejected { message: "command belongs to another connection".into() },
            );
            return;
        }
        if command.id <= p.high {
            let reply = self
                .control
                .receipts
                .get(&grant)
                .and_then(|r| r.get(&command.id))
                .cloned()
                .unwrap_or(Reply::delivery("unknown"));
            self.control_session_reply(peer, grant, command.id, reply, None, true);
            return;
        }
        let interactive = crate::remote_awake::is_interactive_request(
            &command.request,
            self.control
                .peers
                .get(peer)
                .and_then(|p| p.foreground_seen.as_ref())
                .map(|o| o.as_deref()),
        );
        if let Some(p) = self.control.peers.get_mut(peer) {
            p.high = command.id;
        }
        let by = Principal::Paired { device: device.to_hex(), grant: grant.to_hex() };
        // The board answer comes measured (T-688); every other is measured
        // once on its way out.
        let before = self.session_saves.revision();
        let status = matches!(command.request, api::Request::Status { .. });
        let read = matches!(
            command.request,
            api::Request::Snapshot
                | api::Request::TicketDetail { .. }
                | api::Request::Proposal { .. }
                | api::Request::Preview { .. }
                | api::Request::Transcript { .. }
                | api::Request::Notes { .. }
                | api::Request::Note { .. }
                | api::Request::Foreground { .. }
        );

        // A hand's lower writes its ticket alone, saved before the answer:
        // no sessions save for the answer to wait on (phase 1).
        let sessionless = read || matches!(command.request, api::Request::LowerHandById { .. });

        let mut measured: Option<Option<usize>> = None;
        let reply = match command.request {
            api::Request::Foreground { ticket } => {
                if authorize(&by, &Action::Read, &Resource::Board).denied() {
                    return self.control.answer(peer, command.id, Reply::Revoked);
                }
                if ticket.as_ref().is_some_and(|id| {
                    ulid::Ulid::from_string(id).ok().and_then(|id| self.board.ticket(id)).is_none()
                }) {
                    Reply::Rejected { message: "ticket unavailable".into() }
                } else {
                    if let Some(p) = self.control.peers.get_mut(peer) {
                        p.foreground_seen = Some(ticket.clone());
                        p.foreground = ticket.map(|t| (t, Instant::now()));
                    }
                    Reply::delivery("observed")
                }
            }
            api::Request::Dialog { ticket, session, request, response } => self
                .control_dialog_answer(
                    &by, grant, device, command.id, &ticket, &session, &request, response,
                ),
            api::Request::Permission { ticket, session, request, decision } => self
                .control_permission_answer(
                    &by, peer, command.id, &ticket, &session, &request, decision,
                ),
            api::Request::Snapshot => {
                if let Some(p) = self.control.peers.get_mut(peer) {
                    p.subscribed = true;
                }
                if authorize(&by, &Action::Read, &Resource::Board).denied() {
                    Reply::Revoked
                } else {
                    let (reply, bytes) = self.control_board_for(&by);
                    measured = Some(bytes);
                    reply
                }
            }
            api::Request::TicketDetail { ticket } => {
                let (reply, bytes) = self.control_ticket_detail(&by, &ticket);
                measured = bytes.map(Some);
                reply
            }
            api::Request::Proposal { ticket, hand } => {
                let (reply, bytes) = self.control_proposal(&by, &ticket, &hand);
                measured = bytes.map(Some);
                reply
            }
            api::Request::Preview { ticket, session } => {
                self.control_preview(&by, &ticket, &session)
            }
            api::Request::Transcript { ticket, session, before, after, conversation, limit } => {
                let ask = crate::agents::transcript::Ask {
                    before,
                    after,
                    limit: limit.map(usize::from),
                    ..Default::default()
                };
                // A page is read off this thread and answered when it lands
                // (`control_transcript_read`); a refusal is answered here.
                match self.control_transcript(
                    &by,
                    (peer, grant, command.id),
                    (&ticket, &session),
                    ask,
                    conversation,
                ) {
                    Some(reply) => reply,
                    None => {
                        if interactive {
                            self.control_note_interactive();
                        }
                        return;
                    }
                }
            }
            api::Request::Prompt { ticket, session, text, queued, tier, uploads } => {
                let send = |d: &mut Self, text: String| {
                    d.control_prompt(
                        &by,
                        (grant, device, command.id),
                        (&ticket, &session),
                        text,
                        queued,
                        tier,
                    )
                };
                self.control_pictured(grant, &ticket, text, &uploads, send)
            }
            api::Request::SendNow { ticket, session } => {
                self.control_queue_action(&by, &ticket, &session, Some((grant, device, command.id)))
            }
            api::Request::TakeBack { ticket, session } => {
                self.control_queue_action(&by, &ticket, &session, None)
            }
            api::Request::Status { command } => self
                .control
                .receipts
                .get(&grant)
                .and_then(|r| r.get(&command))
                .cloned()
                .unwrap_or(Reply::delivery("unknown")),
            api::Request::Create { title, description, column, tags, uploads } => {
                let pictures = (grant, uploads);
                self.control_create_pictured(&by, title, description, column, &tags, pictures)
            }
            // A start naming another computer of the seat (T-1612) is that
            // computer's to take: never one started here in its place.
            api::Request::Start { host: Some(target), .. }
                if !self.control_is_this_host(&target) =>
            {
                Reply::Rejected { message: self.control_elsewhere(&target) }
            }
            api::Request::Start { ticket, prompt, tier, uploads, host: _ } => {
                let start = |d: &mut Self, text: String| {
                    let prompt = Some(text).filter(|t| !t.is_empty());
                    d.control_start_agent(&by, (grant, device, command.id), &ticket, prompt, tier)
                };
                let text = prompt.unwrap_or_default();
                self.control_pictured(grant, &ticket, text, &uploads, start)
            }
            api::Request::Rename { ticket, title } => self.control_rename(&by, &ticket, &title),
            api::Request::LowerHandById { ticket, hand } => {
                self.control_lower_hand(&by, &ticket, &hand)
            }
            api::Request::Move { ticket, column, before } => {
                self.control_move(&by, &ticket, &column, before.as_deref())
            }
            api::Request::Tag { ticket, group, name } => {
                self.control_tag(&by, &ticket, group, name)
            }
            api::Request::Workspace { ticket, worktree } => {
                self.control_workspace(&by, &ticket, worktree)
            }
            api::Request::Archive { ticket, restore } => {
                self.control_archive(&by, &ticket, restore)
            }
            api::Request::Park { ticket, session } => self.control_park(&by, &ticket, &session),
            api::Request::Crown { ticket, on } => self.control_crown(&by, &ticket, on),
            api::Request::Notes { ticket } => self.control_notes(&by, &ticket),
            api::Request::Note { ticket, note } => self.control_note(&by, &ticket, &note),
            api::Request::WriteNote { ticket, note, text, rev, uploads } => {
                if uploads.is_empty() {
                    self.control_write_note(&by, &ticket, note.as_deref(), text, rev)
                } else {
                    let pictures = (grant, uploads);
                    self.control_write_pictured(&by, &ticket, note.as_deref(), text, rev, pictures)
                }
            }
            api::Request::Upload { ticket, file, restart, upload, offset, data, complete } => self
                .control_upload(
                    &by,
                    grant,
                    ticket.as_deref(),
                    file,
                    restart,
                    upload.as_deref(),
                    offset,
                    &data,
                    complete,
                ),
            api::Request::TellAgent { ticket, note } => {
                self.control_tell_agent(&by, &ticket, &note)
            }
            api::Request::Keys { ticket, session, key, text } => {
                self.control_keys(&by, &ticket, &session, key, text)
            }
            api::Request::Resume { ticket, session, prompt, tier, uploads } => {
                let resume = |d: &mut Self, text: String| {
                    let prompt = Some(text).filter(|t| !t.is_empty());
                    let to = (grant, device, command.id);
                    d.control_resume(&by, to, &ticket, &session, prompt, tier)
                };
                let text = prompt.unwrap_or_default();
                self.control_pictured(grant, &ticket, text, &uploads, resume)
            }
        };
        if interactive && !matches!(reply, Reply::Revoked) {
            self.control_note_interactive();
        }
        if !sessionless {
            self.persist_sessions();
        }
        self.control.remember(grant, command.id, reply.clone());
        self.control_session_reply(
            peer,
            grant,
            command.id,
            reply,
            measured,
            status || self.session_saves.revision() != before,
        );
    }

    fn control_session_reply(
        &mut self,
        peer: &str,
        grant: BoardId,
        id: u64,
        reply: Reply,
        measured: Option<Option<usize>>,
        wait: bool,
    ) {
        let peer = peer.to_owned();
        self.after_session_save(wait, move |daemon, result| {
            let (reply, measured) = match result {
                Ok(()) => (reply, measured),
                Err(message) => {
                    let rejected = Reply::Rejected { message };
                    daemon.control.remember(grant, id, rejected.clone());
                    (rejected, None)
                }
            };
            if daemon.control.peers.get(&peer).is_some_and(|p| p.grant == grant) {
                let bytes = measured.unwrap_or_else(|| measure(&reply));
                daemon.control.answer_measured(&peer, id, reply, bytes);
            }
        });
    }
    pub(super) fn control_observe_dialog(&mut self, id: uuid::Uuid, frame: &HookFrame) {
        if frame.payload.get("agent_id").is_some() {
            return;
        }
        // The hook edge is the only receipt that a dialog took an answer
        // (T-567), and the dialog is gone once it comes.
        let edge = self
            .control
            .dialogs
            .get(&id)
            .and_then(|d| dialog_edge(frame, d).map(|edge| (d.request.clone(), edge)));
        if let Some(edge) = edge {
            self.control.dialogs.remove(&id);
            self.control.dialog_edges.insert(id, edge);
        }
        if self.control.dialogs.get(&id).is_some_and(|d| dialog_dropped(frame, d)) {
            if let Some(dialog) = self.control.dialogs.remove(&id) {
                self.control.dialog_edges.insert(id, (dialog.request, DialogEdge::Closed));
            }
        }
        // The open calls (T-988) live only while the record holds one.
        if self.dialog_open.contains_key(&id)
            && self.board.sessions.iter().any(|s| s.id == id && s.dialog_call.is_none())
        {
            self.dialog_open.remove(&id);
        }
        if !matches!(frame.event.as_str(), "PreToolUse" | "PermissionRequest") {
            return;
        }
        let Some(tool) = frame.payload["tool_name"].as_str() else { return };
        let content = dialog_content(tool, &frame.payload["tool_input"]);
        let interaction = matches!(tool, "ExitPlanMode" | "AskUserQuestion");
        // The interaction's print (round 12), drawn or not: the evidence an
        // id-less `PermissionRequest` repeats the dialog the seat's last
        // plan or question hook carried, the same tool's same input. A
        // repeat keeps that dialog's identity: its request below, its named
        // call and its prompt count here (round 11). So does the request of
        // a call still open beside it (T-988): two questions in one message
        // go `PreToolUse(A) PreToolUse(B) PermissionRequest(A)
        // PermissionRequest(B)`, and A's request is no replacement of B.
        let print = interaction.then(|| interaction_print(tool, &frame.payload["tool_input"]));
        let known_plan = tool == "ExitPlanMode"
            && frame.payload["tool_use_id"].as_str().is_some_and(|call| {
                self.board
                    .session(id)
                    .is_some_and(|s| s.on_plan_dialog() && s.dialog_call.as_deref() == Some(call))
            });
        let repeat = frame.event == "PermissionRequest"
            && frame.payload["tool_use_id"].is_null()
            && print.as_ref().is_some_and(|print| {
                self.board
                    .sessions
                    .iter()
                    .any(|s| s.id == id && s.dialog_print.as_ref() == Some(print))
                    || self
                        .dialog_open
                        .get(&id)
                        .is_some_and(|open| open.iter().any(|o| o.print == *print))
            });
        // The call the record is held on (T-957 rounds 9, 10), observed from
        // the hook whether or not its content projects: a dialog too big to
        // draw still names its call, and a replacement that gives no id
        // names none, never the call before it; only a repeat keeps it.
        if interaction {
            let call =
                frame.payload["tool_use_id"].as_str().filter(|s| s.len() <= 256).map(String::from);
            if let (Some(call), Some(print)) = (&call, &print) {
                if frame.event == "PreToolUse" {
                    let open = self.dialog_open.entry(id).or_default();
                    if !open.iter().any(|o| o.call == *call) {
                        // Bounded: a held spell names a message's few.
                        if open.len() == 16 {
                            open.remove(0);
                        }
                        let heard = prompts_now(&self.prompts_heard, id);
                        open.push(OpenCall {
                            call: call.clone(),
                            tool: AttentionTool::from_name(tool)
                                .unwrap_or(AttentionTool::AskUserQuestion),
                            print: print.clone(),
                            content: content.clone(),
                            heard,
                        });
                    }
                }
            }
            // The prompts heard when it was named (round 4): an Esc read for
            // it after another is heard ended an earlier turn.
            if let Some(call) = &call {
                self.name_dialog(id, call);
            }
            // Found on a shared read first: a `&mut` through `Tracked` marks
            // `sessions.json` whether or not anything moved.
            let at = self.board.sessions.iter().position(|s| {
                s.id == id && !repeat && (s.dialog_call != call || s.dialog_print != print)
            });
            if let Some(at) = at {
                let rec = &mut self.board.sessions[at];
                rec.dialog_call = call;
                rec.dialog_print = print;
                self.persist_sessions();
            }
        }
        let Some(content) = content else { return };
        // PermissionRequest may repeat the same PreToolUse payload. Keep its
        // identity stable while a browser is selecting that exact dialog.
        if repeat {
            return;
        }
        let request = frame.payload["tool_use_id"]
            .as_str()
            .filter(|s| s.len() <= 256)
            .map(str::to_string)
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        if self
            .control
            .dialogs
            .get(&id)
            .is_some_and(|d| d.request == request && d.content == content)
        {
            return;
        }
        self.control_project(id, request, content, !known_plan);
    }

    /// A plan's or a question's answer, read against the call the seat is
    /// held on (T-988), after `control_observe_dialog` saw the frame. Two
    /// such calls in one message are drawn one after the other, and every
    /// road's `PostToolUse` names its call, but which `PreToolUse` came last
    /// is no evidence: each hook is a process of its own, and two calls'
    /// hooks 14 ms apart arrived the other way round (2.1.310). The engine's
    /// own record is: each block of a message is a line under the message's
    /// `id`, and a call's end is its `tool_result`, a refusal's too, which
    /// fires no hook (T-447). So the transcript is read here, at the answer,
    /// seconds after the calls' lines were written (read at the calls' hooks
    /// they were not yet on disk in 2 of 5 live runs).
    /// - The held call answered, and a call of its message is open with no
    ///   prompt heard since it was named (T-968's fence): the seat is held on
    ///   that sibling, its own fence restored, and it is drawn for the board.
    /// - Another call answered while the held one is open in its message:
    ///   the held dialog stands, its fence restored.
    /// - Another call answered while the held one is of another message or
    ///   answered on the tail: nothing moves.
    /// - A stated end already settling (a `Stop` heard before the late
    ///   completion): nothing moves, and nothing is re-pointed or drawn.
    /// - No transcript, no line for the answered call, or the open calls
    ///   lost to a restart: `None`, and the answer is read as before.
    pub(super) fn dialog_answered(
        &mut self,
        id: uuid::Uuid,
        frame: &HookFrame,
    ) -> Option<Answered> {
        if !matches!(frame.event.as_str(), "PostToolUse" | "PostToolUseFailure")
            || frame.payload.get("agent_id").is_some()
        {
            return None;
        }
        let call = frame.payload["tool_use_id"].as_str()?;
        let open = self.dialog_open.get_mut(&id)?;
        let named = open.iter().any(|o| o.call == call);
        open.retain(|o| o.call != call);
        let interaction =
            matches!(frame.payload["tool_name"].as_str(), Some("AskUserQuestion" | "ExitPlanMode"));
        if !interaction || !named {
            return None;
        }
        let rec = self.board.sessions.iter().find(|s| s.id == id)?;
        let held = rec.dialog_call.clone()?;
        let path = rec.transcript_path.clone()?;
        let ticket = rec.ticket;
        let now = prompts_now(&self.prompts_heard, id);
        let open = self.dialog_open.get(&id)?;
        let unspoken: Vec<&OpenCall> = open.iter().filter(|o| o.heard >= now).collect();
        let candidates: Vec<&str> = if held == call {
            unspoken.iter().map(|o| o.call.as_str()).collect()
        } else {
            vec![held.as_str()]
        };
        let read =
            crate::agents::claude::tail::siblings(std::path::Path::new(&path), call, &candidates)?;
        let pick = |c: &str| unspoken.iter().find(|o| o.call == c).map(|o| (*o).clone());
        let stands = if held == call {
            read.open.last().and_then(|c| pick(c))
        } else if read.open.contains(&held) {
            pick(&held)
        } else if read.closed.contains(&held) {
            self.feed.board("automation", "answer_of_another_message", Some(ticket));
            return Some(Answered::Nothing);
        } else {
            None
        };
        let OpenCall { call: next, tool, print, content, heard } = stands?;
        // A stated end settling (a `Stop` heard before this late completion)
        // wins: the dialog is neither re-pointed nor drawn again (round 2).
        let ending = self.machines.get(&id).and_then(|m| m.view().pending).is_some_and(|p| {
            !matches!(p.state, SessionState::Running | SessionState::RequiresAction { .. })
        });
        if ending {
            self.feed.board("automation", "sibling_answer_after_an_end", Some(ticket));
            return Some(Answered::Nothing);
        }
        self.dialog_heard.insert(id, (next.clone(), heard));
        let at = self
            .board
            .sessions
            .iter()
            .position(|s| s.id == id && s.dialog_call.as_ref() != Some(&next));
        if let Some(at) = at {
            let rec = &mut self.board.sessions[at];
            rec.dialog_call = Some(next.clone());
            rec.dialog_print = Some(print);
            self.persist_sessions();
        }
        // Drawn for the board as its own hook would have been.
        let projected = self.control.dialogs.get(&id).is_some_and(|d| d.request == next);
        if let (false, Some(content)) = (projected, content) {
            self.control_project(id, next, content, true);
        }
        self.feed.board("automation", "sibling_dialog_stands", Some(ticket));
        Some(Answered::Stands(tool))
    }

    /// Note `call` as the dialog `id` is held on, with the prompts heard
    /// when it was named (round 4), unless it is already the one noted.
    fn name_dialog(&mut self, id: uuid::Uuid, call: &str) {
        if self.dialog_heard.get(&id).is_none_or(|(named, _)| named != call) {
            let heard = prompts_now(&self.prompts_heard, id);
            self.dialog_heard.insert(id, (call.to_string(), heard));
        }
    }

    /// `content` drawn for the board as `id`'s dialog under `request`.
    fn control_project(
        &mut self,
        id: uuid::Uuid,
        request: String,
        content: api::DialogContent,
        new_stop: bool,
    ) {
        // A new dialog on a record already stopped on that kind of dialog
        // has no state edge to wake the crown with (T-943): a plan sent
        // back is replanned and stopped on again inside the attention
        // settle, so the record never left `RequiresAction{Plan}`. This
        // runs before the frame reaches the machine, so a record anywhere
        // else gets its edge and its wake there, and no wake twice.
        let reason = match content {
            api::DialogContent::Plan { .. } => Some(Reason::Plan),
            api::DialogContent::Questions { .. } => Some(Reason::Question),
            api::DialogContent::Trust { .. } => None,
        };
        let restop = reason
            .filter(|_| new_stop)
            .and_then(|reason| {
                let stopped = SessionState::RequiresAction { reason };
                self.board.sessions.iter().find(|s| s.id == id && s.state == stopped)
            })
            .and_then(|s| {
                super::crownwake::stop_cause(self.board.crown_mode, s.kind, &s.state)
                    .map(|cause| (s.ticket, cause))
            });
        // A dialog projected with no call id of its own is noted under the
        // request it was given (round 4).
        self.name_dialog(id, &request);
        self.control.dialogs.insert(id, api::Dialog { request, content });
        self.control_changed();
        if let Some((ticket, cause)) = restop {
            self.note_crown_wake(ticket, cause, None, None);
        }
    }

    /// A plan sent back whose dialog the window's screen read saw gone
    /// leaves needs-you with it (T-955). No frame says so on the hook set or
    /// the classic mod: the plan's rejection fires no hook (T-447) and
    /// neither road sends an ordinary tool's `PreToolUse`. So the record's
    /// machine is given the refusal road's signal, `ToolStarted`, as a
    /// synthetic departure of the dialog, never as a tool start anyone saw
    /// (source `plan_sent_back`). The machine's leave settle stands, so a
    /// replan inside it keeps the plan. Only while no dialog is projected
    /// for the seat and its record still stands on a plan.
    fn sent_back_left(&mut self, id: uuid::Uuid) {
        use mesimon_core::board::Reason;
        let planned = SessionState::RequiresAction { reason: Reason::Plan };
        if self.control.dialogs.contains_key(&id)
            || !self.board.sessions.iter().any(|s| s.id == id && s.state == planned)
        {
            return;
        }
        let signal = Signal::ToolStarted { nested: false };
        let Some(change) = self.observe_signal(id, &signal, now_ms(), "plan_sent_back") else {
            return;
        };
        if self.apply_change(id, &change, None, Some("plan_sent_back")) {
            self.persist_and_notify();
        }
    }

    /// A Claude seat stopped on a plan or a question with no dialog to show
    /// for it (T-933): a restart empties `dialogs`, which only the hook
    /// stream filled, and the record's `RequiresAction` outlives it, so the
    /// crown read `needs_you` with no request and its `accept_plan` was
    /// refused. The transcript still holds the call with its `tool_use` id,
    /// the request the hook stream names, and no result after it: that is
    /// the dialog, rebuilt within the same bounds. One read per spell, and
    /// none for a spell the hook stream already gave a dialog, so a plan
    /// removed after delivery is never resurrected. Closing edges also
    /// fence their request before its result reaches the file.
    /// Rebuild persisted single-artifact `agy` plan stops once at daemon
    /// startup (`U` handover), without touching live sessions on `control_tick`
    /// while a turn or read retry is still settling.
    pub(super) fn recover_persisted_agy_plans(&mut self) {
        let ids: Vec<_> = self
            .board
            .sessions
            .iter()
            .filter(|s| s.kind == SessionKind::Agy && s.on_plan_dialog())
            .map(|s| s.id)
            .collect();
        let mut dirty = false;
        for id in ids {
            if self.control.dialogs.contains_key(&id) {
                continue;
            }
            let recovered = self.board.session(id).and_then(|rec| {
                let request = rec.agy_plan_request.clone()?;
                if self.control_dialog_edge(id, &request).is_some() {
                    return None;
                }
                let (name, markdown, note) = crate::agents::agy::artifacts::recover(
                    rec,
                    &crate::agents::agy::home().join("brain"),
                )?;
                (self.saved_plan(id).as_deref() == Some(note.as_str()))
                    .then_some((request, name, markdown))
            });
            if let Some((request, name, markdown)) = recovered {
                if let Some(rec) = self.board.sessions.iter_mut().find(|s| s.id == id) {
                    rec.agy_artifact = mesimon_core::board::AgyArtifact::Named(name);
                    if rec.detail.take().is_some() {
                        dirty = true;
                    }
                }
                self.control.dialogs.insert(
                    id,
                    api::Dialog { request, content: api::DialogContent::Plan { markdown } },
                );
                self.control_changed();
            } else if let Some(rec) = self.board.sessions.iter_mut().find(|s| s.id == id) {
                let detail = Some(crate::agents::agy::artifacts::IN_PANE.to_owned());
                dirty |= rec.agy_plan_request.take().is_some() || rec.detail != detail;
                rec.agy_artifact = mesimon_core::board::AgyArtifact::PaneOnly;
                rec.detail = detail;
            }
        }
        if dirty {
            self.persist_sessions();
        }
    }

    /// `dialogs.json` derived from the live projection (T-1641): each
    /// Claude seat's plan or question the board draws under the call the
    /// record is held on. Every road a dialog leaves `control.dialogs` by
    /// prunes the file on the next tick, with no write of its own; an
    /// unchanged set costs one comparison.
    pub(super) fn control_sync_dialogs(&mut self) {
        let board = &self.board;
        let held = |id: &uuid::Uuid, dialog: &api::Dialog| {
            board.session(*id).filter(|rec| {
                rec.kind == SessionKind::Claude
                    && matches!(
                        dialog.content,
                        api::DialogContent::Plan { .. } | api::DialogContent::Questions { .. }
                    )
                    && rec.dialog_call.as_deref() == Some(dialog.request.as_str())
                    && rec.dialog_print.is_some()
            })
        };
        let mut seen: Vec<(uuid::Uuid, String, String)> = self
            .control
            .dialogs
            .iter()
            .filter_map(|(id, dialog)| {
                let print = held(id, dialog)?.dialog_print.clone()?;
                Some((*id, dialog.request.clone(), print))
            })
            .collect();
        seen.sort();
        if self.control.dialogs_seen.as_ref() == Some(&seen) || self.control.dialogs_barred {
            return;
        }
        let dialogs: std::collections::BTreeMap<_, _> = self
            .control
            .dialogs
            .iter()
            .filter_map(|(id, dialog)| {
                let rec = held(id, dialog)?;
                Some((
                    *id,
                    crate::dialogs::PersistedDialog {
                        request: dialog.request.clone(),
                        print: rec.dialog_print.clone()?,
                        content: dialog.content.clone(),
                    },
                ))
            })
            .collect();
        let path = self.paths.dialogs_file();
        let text = crate::dialogs::text(&dialogs);
        // A failed write is said once and tried again at the next change.
        self.control.dialogs_seen = Some(seen);
        if let Err(e) = crate::store::write_if_changed(
            &path,
            text,
            crate::store::PRIVATE,
            &mut self.control.dialogs_written,
        ) {
            self.journal.line(&format!("dialogs.json: {e:#}"));
        }
    }

    pub(super) fn control_recover_dialogs(&mut self) {
        const GIVEN: u64 = u64::MAX;
        use mesimon_core::board::Reason;
        let board = &self.board;
        self.control.dialogs_read.retain(|id, _| board.sessions.iter().any(|s| s.id == *id));
        let due: Vec<_> = self
            .board
            .sessions
            .iter()
            .filter(|s| s.kind == SessionKind::Claude)
            .filter_map(|s| {
                let SessionState::RequiresAction {
                    reason: reason @ (Reason::Plan | Reason::Question),
                } = s.state
                else {
                    return None;
                };
                if s.child_dialog {
                    return None;
                }
                let spell = s.state_changed_at.unwrap_or_default();
                let read = self.control.dialogs_read.get(&s.id);
                if read == Some(&(spell, GIVEN)) {
                    return None;
                }
                // A record that names its call (T-957 round 9) is read again
                // as its transcript grows, until that call's line is there:
                // a restart can come before the line does.
                let grown = s
                    .dialog_call
                    .as_ref()
                    .and(s.transcript_path.as_deref())
                    .and_then(|p| std::fs::metadata(p).ok())
                    .map_or(0, |m| m.len());
                let key = (spell, grown);
                (read != Some(&key))
                    .then(|| (s.id, reason, key, s.transcript_path.clone(), s.dialog_call.clone()))
            })
            .collect();
        for (id, reason, key, path, named) in due {
            // The last life's projection seeds this spell once, admitted or
            // not (T-1641).
            let seed = self.control.persisted_dialogs.remove(&id);
            if self.control.dialogs.contains_key(&id) {
                self.control.dialogs_read.insert(id, (key.0, GIVEN));
                continue;
            }
            self.control.dialogs_read.insert(id, key);
            // Never another call than the one the record names. An open call
            // of another id (an older sibling still unanswered) is not this
            // dialog's line, so the seed is still judged; a newer call says
            // the conversation went on, which `dialog_superseded` reads.
            let open = path
                .as_deref()
                .and_then(|p| crate::agents::claude::tail::open_dialog(std::path::Path::new(p)))
                .filter(|open| named.as_ref().is_none_or(|named| *named == open.id));
            let Some(open) = open else {
                // No open call on the tail: Claude Code 2.1.333 writes none
                // while the dialog stands, so the seed is all there is.
                if let Some(seed) = seed {
                    self.control_admit_dialog_seed(id, reason, key.0, path.as_deref(), seed);
                }
                continue;
            };
            if self.control_dialog_edge(id, &open.id).is_some() {
                continue;
            }
            if open.tool.reason() != reason {
                continue;
            }
            let tool = open.tool.name();
            if open.id.len() > 256 {
                continue;
            }
            // A call line with nothing to draw (`input: {}`) is drawn from
            // the seed of the same call and print.
            let content = match dialog_content(tool, &open.input) {
                Some(content) => content,
                None => match seed.filter(|seed| {
                    seed.request == open.id
                        && dialog_reason(&seed.content) == Some(reason)
                        && self.board.session(id).and_then(|r| r.dialog_print.as_deref())
                            == Some(seed.print.as_str())
                }) {
                    Some(seed) => seed.content,
                    None => continue,
                },
            };
            // A record from before the print (T-957 round 13) gets the
            // rebuilt call's own, before the projection shows, so that
            // dialog's id-less repeat reads as one; one a hook set stays.
            if let Some(rec) = self.board.sessions.iter_mut().find(|s| s.id == id) {
                if rec.dialog_print.is_none() {
                    rec.dialog_print = Some(interaction_print(tool, &open.input));
                    self.persist_sessions();
                }
            }
            self.control.dialogs.insert(id, api::Dialog { request: open.id, content });
            self.control_changed();
        }
    }

    /// `seed`, the dialog `dialogs.json` kept for `id`, drawn again when the
    /// transcript shows no open call (T-1641): only while the record is
    /// still on that kind of dialog, held on the seed's call by the seed's
    /// print, with no edge heard for the call this life, and no word on the
    /// tail that the dialog ended: its own result at any date, or the
    /// conversation going on since the spell began (`since`). Anything else
    /// draws nothing; a hook or the transcript can still bring it.
    fn control_admit_dialog_seed(
        &mut self,
        id: uuid::Uuid,
        reason: mesimon_core::board::Reason,
        since: u64,
        path: Option<&str>,
        seed: crate::dialogs::PersistedDialog,
    ) {
        use crate::agents::claude::tail;
        use mesimon_core::adopt::TailTool;
        let tool = match seed.content {
            api::DialogContent::Plan { .. } => TailTool::ExitPlanMode,
            api::DialogContent::Questions { .. } => TailTool::AskUserQuestion,
            api::DialogContent::Trust { .. } => return,
        };
        let Some(rec) = self.board.session(id) else { return };
        let held = rec.dialog_call.as_deref() == Some(seed.request.as_str())
            && rec.dialog_print.as_deref() == Some(seed.print.as_str());
        let refused = if tool.reason() != reason {
            Some("another kind of stop")
        } else if !held || seed.request.is_empty() || seed.request.len() > 256 {
            Some("the record holds another call")
        } else if self.control_dialog_edge(id, &seed.request).is_some() {
            Some("its end was heard")
        } else {
            path.map(std::path::Path::new).and_then(|path| {
                if tail::closed_dialog(path, tool, since, Some(&seed.request)).is_some() {
                    Some("answered on the transcript")
                } else if tail::dialog_superseded(path, &seed.request, since) {
                    Some("the conversation went on")
                } else {
                    None
                }
            })
        };
        if let Some(why) = refused {
            self.journal.line(&format!("session {id}: kept dialog not restored: {why}"));
            return;
        }
        let ticket = rec.ticket;
        // Given: transcript growth never draws it again once it is gone.
        self.control.dialogs_read.insert(id, (since, u64::MAX));
        self.control
            .dialogs
            .insert(id, api::Dialog { request: seed.request, content: seed.content });
        self.feed.board("automation", "dialog_restored", Some(ticket));
        self.control_changed();
    }

    /// The question dialog a session stopped on, for the crown's
    /// `get_ticket` (T-566): `(request, questions)` off the projection
    /// Remote Control draws, which `control_observe_dialog` keeps from every
    /// hook frame whether or not a phone is paired. `None` where the hook
    /// stream carried no question dialog for the session.
    pub(super) fn control_questions(
        &self,
        session: uuid::Uuid,
    ) -> Option<(&str, &[api::Question])> {
        let dialog = self.control.dialogs.get(&session)?;
        match &dialog.content {
            api::DialogContent::Questions { questions } => Some((&dialog.request, questions)),
            api::DialogContent::Plan { .. } | api::DialogContent::Trust { .. } => None,
        }
    }

    /// A transcript-only refusal can settle straight onto a fork's wait,
    /// without a closing hook to retire the lead's answerable projection.
    pub(super) fn retire_lead_dialog(&mut self, id: uuid::Uuid) {
        self.dialog_open.remove(&id);
        if let Some(dialog) = self.control.dialogs.remove(&id) {
            self.control.dialog_edges.insert(id, (dialog.request, DialogEdge::Closed));
            self.control_changed();
        }
    }

    pub(super) fn park_plan_dialog(&mut self, id: uuid::Uuid) {
        self.retire_lead_dialog(id);
        self.dialog_heard.remove(&id);
        if let Some(pending) = self.control.dialog_deliveries.remove(&id) {
            self.control_settle_dialog(id, pending, "unknown", Some("state_changed".into()), "");
        }
    }

    /// The request of the dialog projected for `session`, any kind.
    pub(super) fn control_dialog_request(&self, session: uuid::Uuid) -> Option<&str> {
        self.control.dialogs.get(&session).map(|d| d.request.as_str())
    }

    /// The plan a stopped agent's dialog shows (T-582), as the hook stream
    /// carried it: its request and markdown.
    pub(super) fn control_plan(&self, session: uuid::Uuid) -> Option<(&str, &str)> {
        let dialog = self.control.dialogs.get(&session)?;
        match &dialog.content {
            api::DialogContent::Plan { markdown } => Some((&dialog.request, markdown)),
            api::DialogContent::Questions { .. } | api::DialogContent::Trust { .. } => None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn control_dialog_answer(
        &mut self,
        by: &Principal,
        grant: BoardId,
        device: DeviceId,
        command: u64,
        ticket: &str,
        session: &str,
        request: &str,
        response: api::DialogAnswer,
    ) -> Reply {
        let Some(id) = self.control_target(ticket, session) else {
            return Reply::Rejected { message: "session changed".into() };
        };
        if authorize(by, &Action::PromptExisting, &Resource::Session { id }).denied() {
            return Reply::Revoked;
        }
        // A person's answer wins a race with the crown's (T-569): a crown
        // answer still walking its keys gives way, and the person's walks
        // from wherever the cursor now is, the screen read at every step.
        if self.control.dialog_deliveries.get(&id).is_some_and(|d| {
            matches!(d.by, Deliverer::Crown { .. }) && d.confirm.is_none() && d.request == request
        }) {
            if let Some(crown) = self.control.dialog_deliveries.remove(&id) {
                let reason = if crown.steps > 0 {
                    "a_person_answered; cursor moved"
                } else {
                    "a_person_answered"
                };
                let screen = self.dialog_screen(id);
                self.control_settle_dialog(id, crown, "unknown", Some(reason.into()), &screen);
            }
        }
        if self.control.dialog_deliveries.contains_key(&id)
            || self.plan_accept.contains_key(&id)
            || self.control_input_in_flight(id)
        {
            return Reply::Rejected { message: "input is already pending".into() };
        }
        let Some(dialog) = self.control.dialogs.get(&id).filter(|d| d.request == request) else {
            return Reply::Rejected { message: "dialog changed; check the pane".into() };
        };
        let kind = self.session_kind(id);
        let codex = codex_shapes(kind, dialog);
        let agy_plan = kind == SessionKind::Agy
            && crate::agents::agy::artifacts::is_plan_request(&dialog.request);
        let accepts = if agy_plan {
            if !self
                .board
                .session(id)
                .is_some_and(|rec| crate::agents::agy::artifacts::current(rec, request))
            {
                return Reply::Rejected {
                    message: "artifact changed; read the current card".into(),
                };
            }
            agy_plan_answer(&response) && !self.plan_accept.contains_key(&id)
        } else {
            dialog_plan(dialog, &response).is_some() && (!codex || codex_takes(dialog, &response))
        };
        if !accepts {
            return Reply::Rejected {
                message: "this dialog shape is not verified; answer in the pane".into(),
            };
        }
        if !agy_plan && is_plan_accept_dialog(dialog, &response) {
            match self.plan_checkout_held(id) {
                Ok(false) => {}
                Ok(true) => {
                    return Reply::Rejected { message: "another agent holds this checkout".into() };
                }
                Err(message) => return Reply::Rejected { message: message.into() },
            }
        }
        let (max_steps, walk) = walk_budget(dialog);
        let Ok(ticket) = ulid::Ulid::from_string(ticket) else {
            return Reply::Rejected { message: "invalid ticket".into() };
        };
        self.control.dialog_deliveries.insert(
            id,
            DialogDelivery::new(
                Deliverer::Phone { grant, device, command },
                ticket,
                request.into(),
                DeliveryAnswer::Dialog(response),
                (max_steps, walk),
            ),
        );
        Reply::delivery("awaiting_delivery")
    }

    pub(super) fn artifact_screen(
        &self,
        sid: &str,
    ) -> Result<mesimon_backend_tmux::InputScreen, &'static str> {
        match self.backend.capture_input_screen_with_mode(sid) {
            Ok((_, true)) => Err(PANE_IN_MODE),
            Ok((screen, false)) => Ok(screen),
            Err(_) => Err("pane unreachable"),
        }
    }

    pub(super) fn press_artifact_key(
        &self,
        id: uuid::Uuid,
        request: &str,
        expected: crate::plan_dialog::ArtifactView,
        accept: bool,
    ) -> Result<(), &'static str> {
        use crate::plan_dialog::{artifact_view, ArtifactView};
        let rec = self.board.session(id).ok_or("session changed")?;
        let sid = rec.sid16();
        let key = match expected {
            ArtifactView::Closed => "C-r",
            ArtifactView::Selected if accept => "y",
            ArtifactView::Selected => "n",
            ArtifactView::Survey => "0",
        };
        if !crate::agents::agy::artifacts::current(rec, request) {
            return Err("artifact changed; read the current card");
        }
        if self.control_plan(id).is_none_or(|(r, markdown)| {
            r != request
                || self.saved_plan(id).as_deref()
                    != Some(crate::agents::agy::artifacts::plan_note_body(markdown).as_str())
        }) {
            return Err("ticket plan note changed; review in agy's pane");
        }
        let screen = self.artifact_screen(&sid)?;
        if artifact_view(&screen.lines.join("\n"), request) != Some(expected) {
            return Err("artifact panel changed; check the pane");
        }
        use mesimon_backend_tmux::ReviewKey;
        match self.backend.press_review_key(&sid, key) {
            Ok(ReviewKey::Sent) => Ok(()),
            Ok(ReviewKey::Attached) => Err(A_PERSON_ATTACHED),
            Ok(ReviewKey::InMode) => Err(PANE_IN_MODE),
            Err(_) => Err("could not send artifact decision"),
        }
    }

    /// A local ask takes the same walk as the phone. Its RPC reply stays
    /// with the walk so a refused send can return the original draft.
    pub(super) fn review_agy_plan(
        &mut self,
        ticket: ulid::Ulid,
        id: uuid::Uuid,
        request: &str,
        accept: bool,
        feedback: String,
    ) -> Response {
        if self
            .board
            .pane_target(ticket)
            .is_none_or(|s| s.id != id || !s.on_plan_dialog() || s.kind != SessionKind::Agy)
            || self.control_plan(id).is_none_or(|(r, _)| r != request)
        {
            return Response::Err { message: "plan changed".into() };
        }
        if !self
            .board
            .session(id)
            .is_some_and(|s| crate::agents::agy::artifacts::current(s, request))
        {
            return Response::Err { message: "plan changed; reopen the ask field".into() };
        }
        if self.control.dialog_deliveries.get(&id).is_some_and(|d| {
            matches!(d.by, Deliverer::Crown { .. }) && d.confirm.is_none() && d.request == request
        }) {
            if let Some(crown) = self.control.dialog_deliveries.remove(&id) {
                let reason = if crown.steps > 0 {
                    "a_person_answered; cursor moved"
                } else {
                    "a_person_answered"
                };
                let screen = self.dialog_screen(id);
                self.control_settle_dialog(id, crown, "unknown", Some(reason.into()), &screen);
            }
        }
        if self.dialog_delivery_pending(id)
            || self.plan_accept.contains_key(&id)
            || self.control_input_in_flight(id)
        {
            return Response::Err { message: "input is already pending".into() };
        }
        let delivery_answer = if accept {
            match mesimon_core::command::sanitize_prompt(&feedback) {
                Ok(None) => DeliveryAnswer::Dialog(api::DialogAnswer::Accept),
                Ok(Some(text)) => DeliveryAnswer::AcceptArtifactWithText { text },
                Err(message) => return Response::Err { message },
            }
        } else if feedback.is_empty() {
            DeliveryAnswer::Dialog(api::DialogAnswer::Reject)
        } else {
            let answer = api::DialogAnswer::Text { text: feedback };
            if !agy_plan_answer(&answer) {
                return Response::Err {
                    message: "plan feedback needs one line of plain words".into(),
                };
            }
            DeliveryAnswer::Dialog(answer)
        };
        self.control.dialog_deliveries.insert(
            id,
            DialogDelivery::new(
                Deliverer::BoardReview { reply: None },
                ticket,
                request.into(),
                delivery_answer,
                ONE_WALK,
            ),
        );
        self.answer_waits = Some(id);
        Response::Ok
    }

    /// A delivery whose last key is in (T-567): settled by its edge, its
    /// standing or its window, else put back to look again.
    fn control_confirm_delivery(
        &mut self,
        id: uuid::Uuid,
        mut pending: DialogDelivery,
        until: Instant,
    ) {
        if pending.walk.artifacts_opened {
            if pending.walk.decision_seen {
                if matches!(
                    pending.answer,
                    DeliveryAnswer::Dialog(api::DialogAnswer::Text { .. })
                        | DeliveryAnswer::Revise { .. }
                        | DeliveryAnswer::AcceptArtifactWithText { .. }
                ) {
                    self.send_artifact_feedback(id, pending, until);
                } else {
                    self.control_settle_dialog(id, pending, "answered", None, "");
                }
            } else if self.control_dialog_edge(id, &pending.request).is_some()
                || Instant::now() >= until
            {
                self.control_settle_dialog(
                    id,
                    pending,
                    "unknown",
                    Some("agy did not confirm the plan decision".into()),
                    "",
                );
            } else {
                pending.next = Instant::now() + Duration::from_millis(100);
                self.control.dialog_deliveries.insert(id, pending);
            }
            return;
        }
        if let DeliveryAnswer::Approval { .. } = pending.answer {
            if self.delivery_standing(id, &pending).is_none() {
                self.control_settle_dialog(id, pending, "answered", None, "");
            } else if Instant::now() >= until {
                self.control_settle_dialog(id, pending, "input_sent", None, "");
            } else {
                pending.next = Instant::now() + Duration::from_millis(250);
                self.control.dialog_deliveries.insert(id, pending);
            }
            return;
        }
        // A plan sent back (T-943) claims only that its Enter went
        // and the dialog left: any edge that ends it the refusal way
        // (the next tool call, the mod's `declined`), the projection
        // dropped, or at the window's end a screen without it. An
        // Esc or an error leaves it alike, so nothing says the words
        // were read; an accept that ended it is not this answer.
        if let DeliveryAnswer::Revise { .. } = pending.answer {
            let edge = self.control_dialog_edge(id, &pending.request);
            let standing = self.delivery_standing(id, &pending).is_some();
            // What the window's end saw, if it looked: `Some(None)`
            // is a capture that failed, no observation at all.
            let mut seen: Option<Option<String>> = None;
            let due = Instant::now() >= until;
            let settled = revise_settled(edge, standing, due, || {
                let read = self.dialog_capture(id);
                seen = Some(read.clone());
                read
            });
            match settled {
                Some((status, reason)) => {
                    let reason = reason.map(str::to_string);
                    // Only a screen read that found the composer
                    // shows the dialog gone (T-955); any other read
                    // keeps the projection, as a failed one does.
                    let left = status == "input_sent" && matches!(seen, Some(Some(_)));
                    let screen = match &seen {
                        Some(read) if left => read.as_deref(),
                        Some(_) => None,
                        None => Some(""),
                    };
                    self.control_settle_seen(id, pending, status, reason, screen);
                    if left {
                        self.sent_back_left(id);
                    }
                }
                None => {
                    pending.next = Instant::now() + Duration::from_millis(250);
                    self.control.dialog_deliveries.insert(id, pending);
                }
            }
            return;
        }
        let edge = self.control_dialog_edge(id, &pending.request);
        let reject = matches!(pending.answer, DeliveryAnswer::Dialog(api::DialogAnswer::Reject));
        // An answer the mod carries (T-576) is confirmed by the mod's
        // own report alone: the engine's `PostToolUse`, or a refusal,
        // is the person's answer winning the race in the pane.
        if pending.by_mod.is_some() {
            match edge {
                Some(DialogEdge::ModAnswered) => {
                    self.control_settle_dialog(id, pending, "answered", None, "")
                }
                Some(DialogEdge::Answered | DialogEdge::Dismissed) => {
                    let reason = Some("a_person_answered".into());
                    self.control_settle_dialog(id, pending, "unknown", reason, "")
                }
                None if Instant::now() >= until => {
                    self.control_settle_dialog(id, pending, "input_sent", None, "")
                }
                Some(DialogEdge::Closed) => {
                    self.control_settle_dialog(id, pending, "input_sent", None, "")
                }
                None => {
                    pending.next = Instant::now() + Duration::from_millis(100);
                    self.control.dialog_deliveries.insert(id, pending);
                }
            }
            return;
        }
        // A trust dialog's leave has no hook of its own on Codex, and
        // on Claude `SessionStart` may follow the composer by a beat
        // (T-844): the seat moving off the dialog is the answer taken.
        let trust_taken = self.trust_dialog(id).is_some() && !self.dialog_waiting(id);
        match edge {
            Some(DialogEdge::Answered | DialogEdge::ModAnswered) => {
                self.control_settle_dialog(id, pending, "answered", None, "")
            }
            None if trust_taken => self.control_settle_dialog(id, pending, "answered", None, ""),
            Some(DialogEdge::Dismissed) if reject => {
                self.control_settle_dialog(id, pending, "answered", None, "")
            }
            Some(DialogEdge::Dismissed) => {
                self.control_settle_dialog(id, pending, "input_sent", None, "")
            }
            None if Instant::now() >= until => {
                if self.session_kind(id) == SessionKind::Codex {
                    let screen = self.dialog_capture(id);
                    self.control_settle_seen(id, pending, "input_sent", None, screen.as_deref());
                } else {
                    let screen = self.dialog_screen(id);
                    self.control_settle_dialog(id, pending, "input_sent", None, &screen);
                }
            }
            Some(DialogEdge::Closed) => {
                self.control_settle_dialog(id, pending, "input_sent", None, "")
            }
            None => {
                pending.next = Instant::now() + Duration::from_millis(250);
                self.control.dialog_deliveries.insert(id, pending);
            }
        }
    }

    /// agy submits the rejection as a turn. Only its own prompt hook for the
    /// exact filename releases the feedback into the continuing conversation.
    fn send_artifact_feedback(
        &mut self,
        id: uuid::Uuid,
        mut pending: DialogDelivery,
        until: Instant,
    ) {
        let (text, ok_status, crown_asker) = match (&pending.answer, &pending.by) {
            (
                DeliveryAnswer::Dialog(api::DialogAnswer::Text { text })
                | DeliveryAnswer::AcceptArtifactWithText { text },
                _,
            ) => (text.clone(), "answered", None),
            (DeliveryAnswer::Revise { text, .. }, Deliverer::Crown { crown, .. }) => {
                (text.clone(), "input_sent", Some(*crown))
            }
            _ => return,
        };
        let authorized = match pending.by {
            Deliverer::Board | Deliverer::BoardReview { .. } => true,
            Deliverer::Phone { grant, device, .. } => {
                self.control_granted(grant, device)
                    && !authorize(
                        &pending.by.principal(),
                        &Action::PromptExisting,
                        &Resource::Session { id },
                    )
                    .denied()
            }
            Deliverer::Crown { crown, session, .. } => {
                let by = Principal::Agent { session };
                self.board.is_crowned(crown)
                    && self.board.crown_mode.answers()
                    && !authorize(&by, &Action::Mutate, &Resource::Ticket { id: pending.ticket })
                        .denied()
                    && self
                        .board
                        .live_agent(pending.ticket)
                        .is_some_and(|rec| rec.id == id && rec.started_by.is_some())
            }
        };
        let conversation = crate::agents::agy::artifacts::plan_lead(&pending.request);
        let same_seat = self.board.pane_target(pending.ticket).is_some_and(|s| {
            s.id == id
                && !s.observe_only()
                && s.pane_key == pending.walk.review_pane
                && s.agy_conversation_id.as_deref() == conversation
        });
        if !authorized || !same_seat {
            self.control_settle_dialog(id, pending, "unknown", Some("session changed".into()), "");
            return;
        }
        let sid = id.simple().to_string()[..16].to_string();
        if crown_asker.is_some() && self.person_at_pane(&sid) {
            self.control_settle_dialog(id, pending, "unknown", Some(A_PERSON_ATTACHED.into()), "");
            return;
        }
        let empty = !self.pane_waits_on_you(id)
            && self.backend.capture_input_screen(&sid).is_ok_and(|s| {
                crate::agents::read_box(SessionKind::Agy, &s)
                    == crate::agents::claude::composer::Composer::Empty
            });
        if empty {
            let ack = if crown_asker.is_some() {
                super::Ack { by: "agent", ..super::Ack::PROMPT }
            } else {
                super::Ack::PROMPT
            };
            let result = self.paste_at(pending.ticket, &text, ack, true);
            if result.is_ok() {
                if let Some(crown) = crown_asker {
                    if let Some(owed) = self.owed.get_mut(&id) {
                        owed.asked = Some(TurnAsk::Crown(crown));
                    }
                    self.mark_turn(pending.ticket, TurnAsk::Crown(crown));
                }
            }
            let status = if result.is_ok() { ok_status } else { "unknown" };
            self.control_settle_dialog(id, pending, status, result.err(), "");
        } else if Instant::now() >= until {
            self.control_settle_dialog(
                id,
                pending,
                "unknown",
                Some("feedback was not sent".into()),
                "",
            );
        } else {
            pending.next = Instant::now() + Duration::from_millis(200);
            self.control.dialog_deliveries.insert(id, pending);
        }
    }

    /// Walk each queued dialog answer one key per pass (T-567), and a Codex
    /// approval's to its `Yes, proceed` or `No, …` row (T-846). The last key
    /// waits for the hook edge, or for the approval to leave the snapshot:
    /// `answered` only when it comes, `input_sent` past `DIALOG_CONFIRM`, and
    /// `unknown` with its reason when no key could be chosen. Keys already in
    /// are never undone.
    fn control_deliver_dialogs(&mut self) {
        use mesimon_backend_tmux::DialogKey;
        let board = &self.board;
        self.control.dialog_edges.retain(|id, _| board.sessions.iter().any(|s| s.id == *id));
        self.control
            .agy_calls
            .retain(|id, _| board.sessions.iter().any(|s| s.id == *id && s.state.has_pane()));
        self.crown_answer_lines.retain(|id, _| board.sessions.iter().any(|s| s.id == *id));
        let ready: Vec<_> = self
            .control
            .dialog_deliveries
            .iter()
            .filter(|(_, p)| p.by_codex.is_none() && Instant::now() >= p.next)
            .map(|(id, _)| *id)
            .collect();
        for id in ready {
            let Some(mut pending) = self.control.dialog_deliveries.remove(&id) else { continue };
            // A phone's answer waits while the seat holds Remote Control
            // (T-1669, Carbon R3), up to its own deadline, then expires as
            // any answer does: no key goes in for a browser the seat may
            // have withdrawn.
            if matches!(pending.by, Deliverer::Phone { .. })
                && !self.control_serving()
                && Instant::now() < pending.deadline
            {
                pending.next = Instant::now() + Duration::from_millis(200);
                self.control.dialog_deliveries.insert(id, pending);
                continue;
            }
            if let Some(until) = pending.confirm {
                self.control_confirm_delivery(id, pending, until);
                continue;
            }
            // Why a plan sent back may not take its next key (T-943).
            let mut held = "state_changed";
            let allowed = match &pending.by {
                Deliverer::Phone { grant, device, .. } => {
                    let by = pending.by.principal();
                    let (action, waiting) = match pending.answer {
                        DeliveryAnswer::Dialog(_)
                        | DeliveryAnswer::Revise { .. }
                        | DeliveryAnswer::AcceptArtifactWithText { .. } => {
                            (Action::PromptExisting, self.dialog_waiting(id))
                        }
                        DeliveryAnswer::Approval { .. } => {
                            (Action::ApproveExisting, self.approval_waiting(id))
                        }
                    };
                    self.control_granted(*grant, *device)
                        && !authorize(&by, &action, &Resource::Session { id }).denied()
                        && self.control_target(&pending.ticket.to_string(), &id.to_string())
                            == Some(id)
                        && waiting
                }
                Deliverer::Crown { crown, session, .. } => match &pending.answer {
                    DeliveryAnswer::Revise { pane, .. } => {
                        match self.crown_revise_held(*crown, *session, pending.ticket, id, pane) {
                            Some(why) => {
                                held = why;
                                false
                            }
                            None => true,
                        }
                    }
                    _ => self.crown_answer_allowed(*crown, *session, pending.ticket, id),
                },
                Deliverer::Board | Deliverer::BoardReview { .. } => self.dialog_waiting(id),
            };
            let standing = self.delivery_standing(id, &pending);
            if allowed && Instant::now() < pending.deadline {
                let bound = self
                    .codex_input_seat(id)
                    .filter(|seat| !seat.native_answer)
                    .and_then(|seat| seat.answer.as_ref())
                    .filter(|(request, _)| request == &pending.request);
                if let Some(((_, request), answer)) =
                    bound.zip(standing.and_then(codex_bound_answer))
                {
                    let request = *request;
                    pending.by_codex = Some(request);
                    self.control.dialog_deliveries.insert(id, pending);
                    if !self.dispatch_codex(
                        id,
                        crate::agents::codex::dispatch::Action::Answer { request, answer },
                    ) {
                        self.control_codex_answer_fallback(id);
                    }
                    continue;
                }
            }
            // A session whose mod speaks `answer` takes the whole answer in
            // one frame (T-576): no screen is read, no key is sent, a batch
            // or a several-choice question is answered whole, and the mod
            // returns it in the dialog's place. A refusal stays the Escape
            // key: the mod has no refusal of its own that puts no words of
            // ours in front of the model.
            let mod_answers = standing
                .filter(|_| allowed && Instant::now() < pending.deadline)
                .filter(|_| self.mod_speaks(id, "answer"))
                .and_then(|s| match s {
                    Standing::Dialog(d, response) => Some((d, dialog_plan(d, response))),
                    Standing::Approval(..) | Standing::Revise(..) => None,
                })
                .and_then(|(d, plan)| match (&d.content, plan) {
                    (api::DialogContent::Questions { questions }, Some(Plan::Single(a))) => {
                        Some(mod_answers(questions, std::slice::from_ref(&a)))
                    }
                    (api::DialogContent::Questions { questions }, Some(Plan::Batch(a))) => {
                        Some(mod_answers(questions, &a))
                    }
                    _ => None,
                });
            if let Some(answers) = mod_answers {
                let tool_use_id = pending.request.clone();
                let frame = self.mod_enqueue(id, ModCommand::Answer { tool_use_id, answers });
                pending.by_mod = Some(frame);
                self.feed.board(
                    pending.by.principal().actor(),
                    "answer_by_mod",
                    Some(pending.ticket),
                );
                pending.steps += 1;
                pending.confirm = Some(Instant::now() + DIALOG_CONFIRM);
                pending.next = Instant::now() + Duration::from_millis(100);
                if let Deliverer::Crown { crown, prior, .. } = &mut pending.by {
                    *prior = Some(self.turn_asks.get(&pending.ticket).copied());
                    self.mark_turn(pending.ticket, TurnAsk::Crown(*crown));
                }
                self.control.dialog_deliveries.insert(id, pending);
                continue;
            }
            // A plan sent back tells a capture that failed from an empty
            // screen (T-943): it is no sign of the dialog, gone or there.
            let capture = self.dialog_capture_cursor(id);
            if allowed
                && standing.is_some()
                && capture.is_none()
                && self.board.session(id).is_some_and(|s| s.codex_has_side_chats)
            {
                if Instant::now() < pending.deadline {
                    pending.next = Instant::now() + Duration::from_millis(250);
                    self.control.dialog_deliveries.insert(id, pending);
                } else {
                    self.control_settle_seen(
                        id,
                        pending,
                        "unknown",
                        Some(codex_input::RETURN_TO_CODEX.into()),
                        None,
                    );
                }
                continue;
            }
            let unseen =
                capture.is_none() && matches!(pending.answer, DeliveryAnswer::Revise { .. });
            let (screen, cols, cursor_x) = capture.unwrap_or_default();
            let kind = self.session_kind(id);
            let sid = id.simple().to_string()[..16].to_string();
            // The crown's keys never go under a person's hands (T-958): a
            // tmux client on the pane, read fresh before each key, ends the
            // walk where it stands, as a plan sent back's does (T-943,
            // `crown_revise_held`, which has read it already).
            let crown_keys = matches!(
                (&pending.by, &pending.answer),
                (Deliverer::Crown { .. }, DeliveryAnswer::Dialog(_))
            );
            let non_agy_plan_accept =
                !crate::agents::agy::artifacts::is_plan_request(&pending.request)
                    && matches!(
                        standing,
                        Some(Standing::Dialog(dialog, response))
                            if is_plan_accept_dialog(dialog, response)
                    );
            let step = match standing {
                None if crate::agents::agy::artifacts::is_plan_request(&pending.request) => {
                    Err("artifact changed; read the current card")
                }
                None => Err("state_changed"),
                Some(_) if !allowed => Err(held),
                Some(_)
                    if Instant::now() >= pending.deadline || pending.steps >= pending.max_steps =>
                {
                    Err("deadline")
                }
                Some(_) if unseen => Err("pane_unreachable"),
                Some(_) if crown_keys && self.person_at_pane(&sid) => Err(A_PERSON_ATTACHED),
                Some(s) if non_agy_plan_accept => match self.plan_checkout_held(id) {
                    Ok(true) => Err("another agent holds this checkout"),
                    Err(why) => Err(why),
                    Ok(false) => dialog_step_for(kind, s, &screen, cols, cursor_x, &pending.walk)
                        .map_err(Miss::word),
                },
                Some(s) => dialog_step_for(kind, s, &screen, cols, cursor_x, &pending.walk)
                    .map_err(Miss::word),
            };
            // A plan sent back expects the cursor where its arrow puts it
            // (T-943): a cursor anywhere else on the next screen is a
            // person's hand, and stops the walk.
            if let (
                DeliveryAnswer::Revise { .. },
                Ok(arrow @ (DialogStep::Up | DialogStep::Down)),
            ) = (&pending.answer, &step)
            {
                pending.walk.at = crate::plan_dialog::plan_cursor(&screen).map(|at| match arrow {
                    DialogStep::Up => at.saturating_sub(1),
                    _ => at + 1,
                });
            }
            // `Ok(true)` is the last key: Enter, or Escape for a refusal. A
            // tick is remembered for one key, so the next screen must show it.
            pending.walk.toggled = None;
            let sent = step.and_then(|step| {
                if kind == SessionKind::Agy
                    && crate::agents::agy::artifacts::is_plan_request(&pending.request)
                {
                    use crate::plan_dialog::ArtifactView;
                    let (view, accept) = match step {
                        DialogStep::OpenArtifacts => (ArtifactView::Closed, false),
                        DialogStep::ReviewArtifact { accept } => (ArtifactView::Selected, accept),
                        DialogStep::SkipSurvey => (ArtifactView::Survey, false),
                        DialogStep::Wait => {
                            if pending.walk.survey_skipped {
                                pending.walk.survey_waits += 1;
                            }
                            return self.artifact_screen(&sid).map(|_| false);
                        }
                        _ => return Err("artifact panel changed"),
                    };
                    if view == ArtifactView::Survey {
                        self.press_artifact_key(id, &pending.request, view, false)?;
                        pending.walk.survey_skipped = true;
                        return Ok(false);
                    }
                    let board_accept =
                        accept && matches!(pending.by, Deliverer::BoardReview { .. });
                    if board_accept {
                        let rec = self.board.session(id).ok_or("session changed")?;
                        if !self.accept_holders(&rec.cwd).is_empty()
                            || self.checkout_unresolved(&rec.cwd)
                        {
                            return Err("another agent holds this checkout");
                        }
                    }
                    self.press_artifact_key(id, &pending.request, view, accept)?;
                    if board_accept {
                        self.plan_accept.insert(id, now_ms() + PLAN_ACCEPT_CONFIRM_MS);
                    }
                    pending.walk.artifacts_opened = true;
                    pending.walk.review_pane =
                        self.board.session(id).and_then(|s| s.pane_key.clone());
                    return Ok(view == ArtifactView::Selected);
                }
                match step {
                    DialogStep::Up => self.backend.dialog_key(&sid, DialogKey::Up).map(|_| false),
                    DialogStep::Down => {
                        self.backend.dialog_key(&sid, DialogKey::Down).map(|_| false)
                    }
                    DialogStep::Toggle { question, row } => {
                        self.backend.dialog_key(&sid, DialogKey::Space).map(|_| {
                            pending.walk.toggled = Some((question, row));
                            false
                        })
                    }
                    DialogStep::OpenArtifacts
                    | DialogStep::ReviewArtifact { .. }
                    | DialogStep::SkipSurvey => return Err("artifact changed"),
                    DialogStep::EscapeNext => {
                        self.backend.dialog_key(&sid, DialogKey::Escape).map(|_| false)
                    }
                    DialogStep::Reject => {
                        self.backend.dialog_key(&sid, DialogKey::Escape).map(|_| true)
                    }
                    DialogStep::Next => self.backend.send_enter(&sid).map(|_| false),
                    DialogStep::Submit => {
                        return self.submit_dialog_enter(
                            id,
                            &sid,
                            non_agy_plan_accept,
                            mesimon_backend_tmux::TmuxBackend::send_enter,
                        );
                    }
                    DialogStep::Paste { question, text } => {
                        self.backend.paste_input(&sid, &text).map(|_| {
                            pending.walk.pasted.push(question);
                            false
                        })
                    }
                    // No key: the screen has not drawn the last one yet.
                    DialogStep::Wait => Ok(false),
                }
                .map_err(|_| "pane_unreachable")
            });
            match sent {
                Ok(last) => {
                    pending.steps += 1;
                    let pause = if last { 250 } else { 350 };
                    pending.next = Instant::now() + Duration::from_millis(pause);
                    if last {
                        let window = match pending.answer {
                            DeliveryAnswer::Revise { .. } => PLAN_CHANGE_CONFIRM,
                            _ => DIALOG_CONFIRM,
                        };
                        pending.confirm = Some(Instant::now() + window);
                        // The crown's answer is the turn's from here (T-569):
                        // its end wakes the crown with `answered your ask`,
                        // as the turn that took a sent ask does (T-469).
                        if let Deliverer::Crown { crown, prior, .. } = &mut pending.by {
                            *prior = Some(self.turn_asks.get(&pending.ticket).copied());
                            self.mark_turn(pending.ticket, TurnAsk::Crown(*crown));
                        }
                    }
                    self.control.dialog_deliveries.insert(id, pending);
                }
                Err(reason) => {
                    // A Codex approval its screen could not be bound to ends
                    // its card at once (T-1227), as an expired one does, so
                    // the Terminal tab's keys answer the dialog; the
                    // receipt says why, as before.
                    if matches!(pending.answer, DeliveryAnswer::Approval { .. })
                        && matches!(reason, "label_not_found" | "shape_unrecognised")
                        && self.control.permissions.remove(&id).is_some()
                    {
                        self.control_changed();
                    }
                    // A plan sent back whose words went in and were not
                    // sent says so (T-1432): they sit in the field, where
                    // the same change again presses Enter on them.
                    let typed = matches!(pending.answer, DeliveryAnswer::Revise { .. })
                        && !pending.walk.pasted.is_empty();
                    let reason = walk_reason(reason, pending.steps, typed);
                    let screen = (!unseen).then_some(screen.as_str());
                    self.control_settle_seen(id, pending, "unknown", Some(reason), screen);
                }
            }
        }
    }

    /// The mod's report on a held question (T-576), its outcome the reason.
    /// `answered`: the mod returned the board's answer and the engine fired
    /// no `PostToolUse` for it, so the report is ingested as that frame, of
    /// the mod's road (the shadow pairs nothing with it): the card leaves
    /// needs-you on it and the answer's delivery is confirmed by it.
    /// `declined`: the person refused the native dialog, which no hook says
    /// (the trap T-447 measured), so it is the dialog's dismissal here.
    /// `nothing_held`: an answer came after the person's own; the delivery
    /// settles on the person's edge.
    pub(super) fn on_mod_answer(&mut self, id: uuid::Uuid, frame: HookFrame) {
        let request = frame.payload["tool_use_id"].as_str().unwrap_or("").to_string();
        match frame.reason.as_deref() {
            // Ingested as the `PostToolUse` the engine never fired, keeping
            // its reason: on the mod road every frame comes by the mod
            // (T-577), and the reason is what tells this one from the
            // engine's own (`dialog_edge`).
            Some("answered") => self.on_hook(HookFrame { event: "PostToolUse".into(), ..frame }),
            Some("declined") => {
                if self.control.dialogs.get(&id).is_some_and(|d| d.request == request) {
                    self.control.dialogs.remove(&id);
                    self.control.dialog_edges.insert(id, (request, DialogEdge::Dismissed));
                    self.control_changed();
                }
            }
            other => self.journal.line(&format!(
                "mod answer for session {id} ({request}): {}",
                other.unwrap_or("no outcome")
            )),
        }
    }

    /// The hook edge that ended `request` on `session`, if one has (T-567):
    /// the confirmation an answer's keys wait for, whoever sent them.
    pub(super) fn control_dialog_edge(
        &self,
        session: uuid::Uuid,
        request: &str,
    ) -> Option<DialogEdge> {
        self.control.dialog_edges.get(&session).filter(|(r, _)| r == request).map(|(_, e)| *e)
    }

    /// The request `pending` answers on `id`, while it stands (T-873): the
    /// dialog projected for it, or the Codex approval's wait.
    pub(super) fn control_has_codex_answer(&self, id: uuid::Uuid) -> bool {
        self.control.dialog_deliveries.get(&id).is_some_and(|p| p.by_codex.is_some())
    }

    pub(super) fn control_codex_answer_fallback(&mut self, id: uuid::Uuid) {
        if let Some(pending) = self.control.dialog_deliveries.get_mut(&id) {
            pending.by_codex = None;
            pending.next = Instant::now() + Duration::from_millis(250);
        }
    }

    pub(super) fn control_codex_answer_allowed(&self, id: uuid::Uuid, request: uuid::Uuid) -> bool {
        let Some(pending) = self.control.dialog_deliveries.get(&id) else { return false };
        if pending.by_codex != Some(request)
            || Instant::now() >= pending.deadline
            || self.delivery_standing(id, pending).and_then(codex_bound_answer).is_none()
            || !self
                .codex_input_seat(id)
                .and_then(|s| s.answer.as_ref())
                .is_some_and(|(current, offer)| current == &pending.request && *offer == request)
        {
            return false;
        }
        match pending.by {
            Deliverer::Phone { grant, device, .. } => {
                let approval = matches!(pending.answer, DeliveryAnswer::Approval { .. });
                let action =
                    if approval { Action::ApproveExisting } else { Action::PromptExisting };
                // Never while the seat holds Remote Control (T-1669).
                self.control_serving()
                    && self.control_granted(grant, device)
                    && !authorize(&pending.by.principal(), &action, &Resource::Session { id })
                        .denied()
                    && self.control_target(&pending.ticket.to_string(), &id.to_string()) == Some(id)
                    && if approval { self.approval_waiting(id) } else { self.dialog_waiting(id) }
            }
            Deliverer::Crown { crown, session, .. } => {
                self.crown_answer_allowed(crown, session, pending.ticket, id)
            }
            Deliverer::Board | Deliverer::BoardReview { .. } => self.dialog_waiting(id),
        }
    }

    pub(super) fn control_codex_answer_result(&mut self, id: uuid::Uuid, answered: bool) {
        let Some(mut pending) = self.control.dialog_deliveries.remove(&id) else { return };
        if pending.by_codex.is_none() {
            self.control.dialog_deliveries.insert(id, pending);
            return;
        }
        if answered {
            pending.steps = 1;
            if let Deliverer::Crown { crown, prior, .. } = &mut pending.by {
                *prior = Some(self.turn_asks.get(&pending.ticket).copied());
                self.mark_turn(pending.ticket, TurnAsk::Crown(*crown));
            }
        }
        let reason = (!answered).then(|| "Codex did not confirm this answer".into());
        self.control_settle_seen(
            id,
            pending,
            if answered { "answered" } else { "unknown" },
            reason,
            None,
        );
    }

    fn is_plan_accept_delivery(&self, session: uuid::Uuid, d: &DialogDelivery) -> bool {
        match &d.answer {
            DeliveryAnswer::AcceptArtifactWithText { .. } => {
                matches!(d.by, Deliverer::BoardReview { .. })
            }
            DeliveryAnswer::Dialog(api::DialogAnswer::Accept) => {
                if crate::agents::agy::artifacts::is_plan_request(&d.request) {
                    return matches!(d.by, Deliverer::BoardReview { .. });
                }
                self.control.dialogs.get(&session).is_some_and(|dlg| {
                    dlg.request == d.request
                        && matches!(dlg.content, api::DialogContent::Plan { .. })
                })
            }
            _ => false,
        }
    }

    fn plan_checkout_held(&self, id: uuid::Uuid) -> Result<bool, &'static str> {
        let rec = self.board.session(id).ok_or("session changed")?;
        let other_delivery = self.control.dialog_deliveries.iter().any(|(&other, d)| {
            other != id
                && self.board.session(other).is_some_and(|s| s.cwd == rec.cwd)
                && self.is_plan_accept_delivery(other, d)
        });
        Ok(other_delivery
            || !self.accept_holders(&rec.cwd).is_empty()
            || self.checkout_unresolved(&rec.cwd))
    }

    fn submit_dialog_enter<E>(
        &mut self,
        id: uuid::Uuid,
        sid: &str,
        plan_accept: bool,
        send: impl FnOnce(&mesimon_backend_tmux::TmuxBackend, &str) -> std::result::Result<(), E>,
    ) -> Result<bool, &'static str> {
        if plan_accept && self.plan_checkout_held(id)? {
            return Err("another agent holds this checkout");
        }
        send(&self.backend, sid).map_err(|_| "pane_unreachable")?;
        if plan_accept {
            self.plan_accept.insert(id, now_ms() + PLAN_ACCEPT_CONFIRM_MS);
        }
        Ok(true)
    }

    fn delivery_standing<'a>(
        &'a self,
        id: uuid::Uuid,
        pending: &'a DialogDelivery,
    ) -> Option<Standing<'a>> {
        match &pending.answer {
            DeliveryAnswer::Dialog(response) => self
                .control
                .dialogs
                .get(&id)
                .filter(|d| d.request == pending.request)
                .map(|d| Standing::Dialog(d, response)),
            DeliveryAnswer::Approval { allow } => self
                .control
                .permissions
                .get(&id)
                .filter(|p| p.walked() && p.projection.request == pending.request)
                .map(|p| Standing::Approval(&p.projection, *allow)),
            DeliveryAnswer::Revise { text, .. } => self
                .control
                .dialogs
                .get(&id)
                .filter(|d| d.request == pending.request)
                .filter(|d| matches!(d.content, api::DialogContent::Plan { .. }))
                .map(|d| Standing::Revise(d, text)),
            DeliveryAnswer::AcceptArtifactWithText { .. } => self
                .control
                .dialogs
                .get(&id)
                .filter(|d| d.request == pending.request)
                .map(|d| Standing::Dialog(d, &AGY_ACCEPT_ANSWER)),
        }
    }

    /// The harness behind a session's pane; a record gone reads as Claude's,
    /// whose shapes refuse any other screen.
    pub(super) fn session_kind(&self, id: uuid::Uuid) -> SessionKind {
        self.board.sessions.iter().find(|s| s.id == id).map_or(SessionKind::Claude, |s| s.kind)
    }

    /// Whether the session still waits on a question, a plan or its folder
    /// trust dialog (T-844).
    fn dialog_waiting(&self, id: uuid::Uuid) -> bool {
        use mesimon_core::board::Reason;
        self.board.sessions.iter().any(|s| {
            s.id == id
                && matches!(
                    s.state,
                    SessionState::RequiresAction {
                        reason: Reason::Question | Reason::Plan | Reason::Trust
                    }
                )
        })
    }

    /// Whether the session still waits on a permission (T-846).
    fn approval_waiting(&self, id: uuid::Uuid) -> bool {
        self.board.sessions.iter().any(|s| {
            s.id == id && s.state == SessionState::RequiresAction { reason: Reason::Permission }
        })
    }

    /// The pane's whole visible screen: a dialog is the question, up to
    /// eight options with their descriptions, and the footer (T-567).
    fn dialog_screen(&self, id: uuid::Uuid) -> String {
        self.dialog_capture(id).unwrap_or_default()
    }

    /// `dialog_screen`, with a capture that failed said as `None` (T-943):
    /// an empty string is no observation that the dialog is gone.
    fn dialog_capture(&self, id: uuid::Uuid) -> Option<String> {
        self.dialog_capture_sized(id).map(|(screen, _)| screen)
    }

    /// `dialog_capture` with the pane's width in columns (T-1227), which
    /// tells a Codex dialog's wrap from a line break of its own.
    fn dialog_capture_sized(&self, id: uuid::Uuid) -> Option<(String, u16)> {
        if self.session_kind(id) == SessionKind::Codex {
            return self.dialog_capture_cursor(id).map(|(screen, cols, _)| (screen, cols));
        }
        match self.pane_tail(id, MAX_PANE_TAIL_LINES) {
            Response::PaneTail { lines, cols } => Some((lines.join("\n"), cols)),
            _ => None,
        }
    }

    /// `dialog_capture_sized` with the cursor's column from the same capture
    /// (T-1571), for a key a Codex walk may press: a cursor right of a
    /// workspace divider is a focused sidebar's, and no key goes there.
    fn dialog_capture_cursor(&self, id: uuid::Uuid) -> Option<(String, u16, Option<usize>)> {
        let rec = self.board.session(id).filter(|rec| rec.state.has_pane())?;
        let n = usize::from(MAX_PANE_TAIL_LINES);
        let sid = rec.sid16();
        let (lines, cols, cursor) = self.backend.capture_tail_cursor(&sid, n).ok()?;
        if rec.kind == SessionKind::Codex && rec.codex_has_side_chats {
            let screen = self.backend.capture_input_screen(&sid).ok()?;
            // Use the one complete capture for recognition and for the key.
            // Padding/wrapping follows the actual split width.
            if !self.codex_local_allowed(id, &sid, &screen) {
                return None;
            }
            let width = crate::agents::codex::split_column(&screen)?.map_or(cols, |at| at as u16);
            let view = self.codex_view(id, &screen)?.into_owned();
            return bounded_dialog_capture(
                rec.kind,
                view.lines,
                width,
                view.cursor.map(|(x, _)| x),
            );
        }
        bounded_dialog_capture(rec.kind, lines, cols, cursor)
    }

    /// A dialog answer's last word (T-567): its receipt and feed line, and
    /// questions kept until their closing edge, other dialogs while the
    /// session still waits and `screen` still shows them. A Codex
    /// approval's wait is dropped once the keys went in, whatever confirmed
    /// them; one no key carried stays for the next answer (T-846).
    fn control_settle_dialog(
        &mut self,
        id: uuid::Uuid,
        pending: DialogDelivery,
        status: &str,
        reason: Option<String>,
        screen: &str,
    ) {
        self.control_settle_seen(id, pending, status, reason, Some(screen));
    }

    /// `control_settle_dialog` with what the screen showed, `None` when no
    /// capture succeeded (T-943): a plan sent back whose last read failed
    /// keeps the projection it never saw leave, while its record still waits
    /// on that dialog, so `get_ticket` still carries the request and the plan
    /// and the next accept or revision is not refused as a changed plan.
    fn control_settle_seen(
        &mut self,
        id: uuid::Uuid,
        pending: DialogDelivery,
        status: &str,
        reason: Option<String>,
        screen: Option<&str>,
    ) {
        let waiting = self.dialog_waiting(id);
        let kind = self.session_kind(id);
        let mut standing = false;
        let mut trust = false;
        if let Some(dialog) = self.control.dialogs.get(&id).filter(|d| d.request == pending.request)
        {
            let question = matches!(dialog.content, api::DialogContent::Questions { .. });
            trust = matches!(dialog.content, api::DialogContent::Trust { .. });
            // A plan sent back may leave its words in the field (T-943),
            // where the empty row's label no longer shows.
            let drawn = match (&pending.answer, screen) {
                (DeliveryAnswer::Revise { .. }, None) => true,
                (DeliveryAnswer::Revise { .. }, Some(screen)) => crate::plan_dialog::drawn(screen),
                (_, screen) => dialog_shape_for(kind, dialog, screen.unwrap_or_default()),
            };
            // A capture can fail, clip the question, or read an unfamiliar
            // footer. None is a closing edge. Keep questions for a retry;
            // their own hooks/results end them, independently of delivery.
            // A review remains open while agy reports it, including a draft or
            // a moved panel cursor that prevented this particular key.
            let reviewing = kind == SessionKind::Agy
                && self.board.session(id).is_some_and(|s| {
                    s.agy_review_count > 0
                        && s.agy_plan_request.as_deref() == Some(dialog.request.as_str())
                });
            let checkout_held = reason.as_deref() == Some("another agent holds this checkout")
                && pending.steps == 0;
            if waiting && (question || reviewing || checkout_held || drawn) {
                standing = true;
            } else if !question {
                self.control.dialogs.remove(&id);
            }
        }
        // A trust accept that sent no key says so on the card (T-844): the
        // board's `w` has no receipt of its own, and the phone's card reads
        // the same line in its awareness.
        if trust && waiting && status == "unknown" {
            if let Some(rec) = self.board.sessions.iter_mut().find(|s| s.id == id) {
                rec.detail = Some(crate::trust_dialog::NOT_ACCEPTED.into());
            }
        }
        let by = pending.by.principal();
        match pending.by {
            Deliverer::Phone { grant, command, .. } => {
                let event = match pending.answer {
                    DeliveryAnswer::Dialog(_)
                    | DeliveryAnswer::Revise { .. }
                    | DeliveryAnswer::AcceptArtifactWithText { .. } => "mesophon_dialog_answer",
                    DeliveryAnswer::Approval { .. } => {
                        if status != "unknown" {
                            self.control.permissions.remove(&id);
                        }
                        "mesophon_permission_answer"
                    }
                };
                self.control.remember(
                    grant,
                    command,
                    Reply::Delivery { status: status.into(), reason, replaced: None },
                );
                self.feed.board_outcome(by.actor(), event, Some(pending.ticket), status);
            }
            Deliverer::BoardReview { reply } => {
                let event = if matches!(
                    pending.answer,
                    DeliveryAnswer::Dialog(api::DialogAnswer::Accept)
                        | DeliveryAnswer::AcceptArtifactWithText { .. }
                ) {
                    "plan_accepted"
                } else {
                    "plan_rejected"
                };
                self.feed.board_outcome(by.actor(), event, Some(pending.ticket), status);
                if let Some(reply) = reply {
                    let response = if status == "answered" {
                        Response::Ok
                    } else {
                        let message = match reason.as_deref() {
                            Some(A_PERSON_ATTACHED) => "a person has the agent pane open",
                            Some("shape_unrecognised") => {
                                "check the artifact panel and clear any draft in the agent pane"
                            }
                            Some(why) => why,
                            None => "plan decision unconfirmed",
                        };
                        Response::Err { message: message.into() }
                    };
                    let _ = reply.send(ClientReply { response, delivered: None, told: None });
                }
            }
            Deliverer::Board => {
                self.feed.board_outcome(by.actor(), "trust_accept", Some(pending.ticket), status)
            }
            Deliverer::Crown { crown, session, answer, reply, prior, .. } => {
                let revise = matches!(pending.answer, DeliveryAnswer::Revise { .. });
                self.crown_answer_settled(
                    id,
                    pending.ticket,
                    crown,
                    &answer,
                    status,
                    standing,
                    prior,
                    revise,
                );
                let cmd = if revise { "accept_plan" } else { "answer_agent" };
                self.feed.board_answer(
                    by.actor(),
                    cmd,
                    Some(pending.ticket),
                    status,
                    &answer,
                    reason.as_deref(),
                );
                let key = self.board.ticket(pending.ticket).map(|t| t.short_key.clone());
                let seen = Some(self.receipt_seen(pending.ticket, None));
                // A plan sent back answers as the accept does (T-943): the
                // crown called `accept_plan`.
                let response = match revise {
                    true => Response::AgentPlanAccepted {
                        key: key.unwrap_or_default(),
                        outcome: status.into(),
                        reason,
                        seen,
                    },
                    false => Response::AgentAnswered {
                        key: key.unwrap_or_default(),
                        outcome: status.into(),
                        reason,
                        answer,
                        seen,
                    },
                };
                if let Some(reply) = reply {
                    // Mid-tick, before the tick's own flush (T-582): the
                    // feed line the receipt speaks for is on disk first.
                    self.send_parked(reply, session, response);
                }
            }
        }
        self.control_changed();
    }

    /// The crown's `answer_agent` (T-569), past the gates `handle_agent`
    /// runs first (the crown, the crown's own ticket, the stamp, `authorize`):
    /// the board's switch, the agent's provenance, the stop, the dialog, its
    /// shape and the answer, each refused in words, and then Remote
    /// Control's road with the crown's name on it. `answer` is the one
    /// question's `index` or `text`, or one answer per question (T-571).
    /// `Ok` is the session whose dialog the answer walks; the receipt waits
    /// for the delivery to settle (`control_park_reply`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn crown_dialog_answer(
        &mut self,
        crown: ulid::Ulid,
        session: uuid::Uuid,
        target: ulid::Ulid,
        key: &str,
        request: &str,
        answer: CrownAnswer,
    ) -> std::result::Result<uuid::Uuid, String> {
        if !self.board.crown_mode.answers() {
            return Err(format!(
                "this board leaves {key}'s question to a person (Settings → Agents → Crown mode is \
                 supervised); raise_hand on the crown's own ticket reaches the person"
            ));
        }
        let Some(rec) = self.board.live_agent(target) else {
            return Err(format!("{key} has no agent, so no question to answer"));
        };
        // T-539's line, as `crown_ask_hold` draws it: the one who started an
        // agent is the one who answers it.
        if rec.started_by.is_none() {
            return Err(format!(
                "a person started {key}'s agent, and the one who started it answers it, in the \
                 pane or from Remote Control"
            ));
        }
        let id = rec.id;
        match rec.state {
            SessionState::RequiresAction { reason: Reason::Question } => {}
            // T-582: a plan has its own road.
            SessionState::RequiresAction { reason: Reason::Plan } => {
                return Err(format!(
                    "{key}'s agent is stopped on a plan, not a question; accept_plan accepts a \
                     plan, after get_ticket shows it (needs_you)"
                ));
            }
            SessionState::RequiresAction { reason } => {
                let word = agent_reason_word(reason);
                return Err(format!(
                    "{key}'s agent is stopped on a {word}, not a question; a {word} is never the \
                     crown's to answer: a person answers it, in the pane or from Remote Control"
                ));
            }
            ref other => {
                return Err(format!(
                    "{key}'s agent is not stopped on a question (it is {}); answer_agent answers \
                     the question get_ticket shows in needs_you",
                    agent_state_word(other)
                ));
            }
        }
        // A person's answer always wins: a projection that moved on, or one
        // a hook edge already ended, refuses the crown's.
        let Some(dialog) = self.control.dialogs.get(&id).filter(|d| d.request == request) else {
            return Err("dialog changed; read get_ticket again".into());
        };
        let api::DialogContent::Questions { questions } = &dialog.content else {
            return Err(format!("{key}'s dialog is a plan; accept_plan accepts a plan"));
        };
        let answers = crown_answers(key, questions, answer)?;
        let answer = answer_words(questions, &answers);
        let response = api::DialogAnswer::Answers { answers };
        if dialog_plan(dialog, &response).is_none() {
            return Err(format!(
                "{key}'s dialog is not a shape the board answers; a person answers it"
            ));
        }
        if self.session_kind(id) == SessionKind::Codex && !codex_takes(dialog, &response) {
            return Err(format!(
                "{key}'s agent is a codex, whose dialog takes one choice of one question from \
                 the board (index); words, or several answers, are a person's, in the pane"
            ));
        }
        let (max_steps, walk) = walk_budget(dialog);
        // Queued words wait behind the answer and do not hold it (T-568).
        if self.control.dialog_deliveries.contains_key(&id) || self.control_input_in_flight(id) {
            return Err(format!("an answer for {key}'s question is already on its way"));
        }
        self.control.dialog_deliveries.insert(
            id,
            DialogDelivery::new(
                Deliverer::Crown { crown, session, answer, reply: None, prior: None },
                target,
                request.into(),
                DeliveryAnswer::Dialog(response),
                (max_steps, walk),
            ),
        );
        Ok(id)
    }

    /// The writer's reply for the `answer_agent` call that queued the answer
    /// for `id` (T-569): kept with the delivery, which answers it when it
    /// settles. Handed back when there is no such delivery, to be sent now.
    pub(super) fn control_park_reply(
        &mut self,
        id: uuid::Uuid,
        reply: Sender<ClientReply>,
    ) -> Option<Sender<ClientReply>> {
        let slot = match self.control.dialog_deliveries.get_mut(&id).map(|d| &mut d.by) {
            Some(Deliverer::Crown { reply, .. } | Deliverer::BoardReview { reply }) => Some(reply),
            _ => None,
        };
        super::crownplan::park_in(slot, reply)
    }

    /// The crown's plan sent back with words (T-943), past the accept's
    /// gates (`crown_plan_check`): a Claude or agy agent's, the words as they
    /// came or refused, and the walk queued on Remote Control's road with the
    /// crown's name on it, its seat's pane kept for every key's check. `Ok`
    /// is the session whose dialog it walks; the receipt waits for it to
    /// settle (`control_park_reply`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn crown_plan_revise(
        &mut self,
        crown: ulid::Ulid,
        session: uuid::Uuid,
        target: ulid::Ulid,
        key: &str,
        request: &str,
        text: String,
    ) -> std::result::Result<uuid::Uuid, String> {
        let id = self.crown_plan_check(target, key, request)?;
        let Some(rec) = self.board.sessions.iter().find(|s| s.id == id) else {
            return Err(format!("{key} has no agent, so no plan to send back"));
        };
        match rec.kind {
            SessionKind::Claude | SessionKind::Agy => {}
            SessionKind::Codex => {
                return Err(format!(
                    "{key}'s agent is a codex, whose plan the board does not send back with words; \
                     a person does, in the pane"
                ));
            }
            _ => {
                return Err(format!(
                    "{key}'s seat is not an agent whose plan the board sends back with words"
                ));
            }
        }
        let kind = rec.kind;
        let pane = rec.pane_key.clone();
        if let Some(why) = dialog_text_refusal("change", &text) {
            return Err(why);
        }
        if kind == SessionKind::Agy {
            if mesimon_core::road::is_command(&text) {
                return Err(
                    "change begins with / or !; agy's box runs commands, so plan feedback needs \
                     plain words"
                        .into(),
                );
            }
            if !self
                .board
                .session(id)
                .is_some_and(|s| crate::agents::agy::artifacts::current(s, request))
            {
                return Err("artifact changed; read get_ticket again".into());
            }
            if self.control_plan(id).is_none_or(|(r, markdown)| {
                r != request
                    || self.saved_plan(id).as_deref()
                        != Some(crate::agents::agy::artifacts::plan_note_body(markdown).as_str())
            }) {
                return Err("ticket plan note changed; review in agy's pane".into());
            }
        }
        if self.control_input_in_flight(id) {
            return Err(format!("words for {key}'s agent are on their way; its plan waits"));
        }
        self.control.dialog_deliveries.insert(
            id,
            DialogDelivery::new(
                Deliverer::Crown { crown, session, answer: text.clone(), reply: None, prior: None },
                target,
                request.into(),
                DeliveryAnswer::Revise { text, pane },
                ONE_WALK,
            ),
        );
        Ok(id)
    }

    /// Whether a dialog answer is on its way down `id`'s pane, anyone's.
    pub(super) fn dialog_delivery_pending(&self, id: uuid::Uuid) -> bool {
        self.control.dialog_deliveries.contains_key(&id)
    }

    /// Why the crown's plan sent back may not take its next key (T-943),
    /// `None` when it may: what allowed it at the call (`crown_plan_allowed`'s
    /// list), the same pane, and fresh, at the key, no tmux client in it. A
    /// person there may be typing, and one the server cannot list counts as
    /// there.
    fn crown_revise_held(
        &self,
        crown: ulid::Ulid,
        session: uuid::Uuid,
        ticket: ulid::Ulid,
        id: uuid::Uuid,
        pane: &Option<String>,
    ) -> Option<&'static str> {
        let rec = self.crown_may_answer(crown, session, ticket, id, Reason::Plan).filter(|rec| {
            matches!(rec.kind, SessionKind::Claude | SessionKind::Agy)
                && rec.state.has_pane()
                && &rec.pane_key == pane
        });
        let Some(rec) = rec else {
            return Some("state_changed");
        };
        if self.person_at_pane(&rec.sid16()) {
            return Some(A_PERSON_ATTACHED);
        }
        None
    }

    /// Whether the crown's answer may take its next key (T-569): what
    /// allowed it at the call still holds — the crown on its ticket, the
    /// board's switch, an agent the crown started on that ticket at a
    /// question, and the crown's `Mutate` on it. Anything else ends the walk
    /// as `state_changed`, keys already in left where they are.
    fn crown_answer_allowed(
        &self,
        crown: ulid::Ulid,
        session: uuid::Uuid,
        ticket: ulid::Ulid,
        id: uuid::Uuid,
    ) -> bool {
        self.crown_may_answer(crown, session, ticket, id, Reason::Question).is_some()
    }

    /// The seat `id` while the crown may still answer its `reason` dialog:
    /// the crown on its ticket, the board's switch, an agent the crown
    /// started on that ticket, standing at that dialog, and the crown's
    /// `Mutate` on it.
    pub(super) fn crown_may_answer(
        &self,
        crown: ulid::Ulid,
        session: uuid::Uuid,
        ticket: ulid::Ulid,
        id: uuid::Uuid,
        reason: Reason,
    ) -> Option<&SessionRecord> {
        let by = Principal::Agent { session };
        let allowed = self.board.is_crowned(crown)
            && self.board.crown_mode.answers()
            && !authorize(&by, &Action::Mutate, &Resource::Ticket { id: ticket }).denied();
        self.board.live_agent(ticket).filter(|rec| {
            allowed
                && rec.id == id
                && rec.started_by.is_some()
                && rec.state == SessionState::RequiresAction { reason }
        })
    }

    /// Everyone sees the crown's answer (T-569), once its keys went in and
    /// the dialog did not stay standing: `♛ answered` on the card, and the
    /// card's line `answered by T-411: <answer>` until the next state edge
    /// (`crown_answer_lines`). Keys that went in with the dialog still up
    /// give the turn its mark back. An answer no key carried shows nothing:
    /// its feed line is the record. A plan sent back (`revise`, T-943) reads
    /// `♛ sent plan back` and `plan sent back by T-411: <words>`.
    #[allow(clippy::too_many_arguments)]
    fn crown_answer_settled(
        &mut self,
        id: uuid::Uuid,
        ticket: ulid::Ulid,
        crown: ulid::Ulid,
        answer: &str,
        status: &str,
        standing: bool,
        prior: Option<Option<TurnAsk>>,
        revise: bool,
    ) {
        // The mod's answer lost the race to the person's own (T-576): the
        // turn is theirs, so it gets its mark back, as keys a dialog never
        // took do.
        if status == "unknown" {
            if let Some(prior) = prior {
                match prior {
                    Some(ask) => self.turn_asks.insert(ticket, ask),
                    None => self.turn_asks.remove(&ticket),
                };
            }
            return;
        }
        if status == "input_sent" && standing {
            if let Some(prior) = prior {
                match prior {
                    Some(ask) => self.turn_asks.insert(ticket, ask),
                    None => self.turn_asks.remove(&ticket),
                };
            }
            return;
        }
        let by = self.board.ticket(crown).map(|t| t.short_key.clone()).unwrap_or_default();
        let shown = mesimon_core::text::cap_bytes(answer, CROWN_ANSWER_LINE_BYTES);
        let tail = if shown.len() < answer.len() { "…" } else { "" };
        let (head, touch) = match revise {
            true => ("plan sent back by", "sent plan back"),
            false => ("answered by", "answered"),
        };
        let line = format!("{head} {by}: {shown}{tail}");
        if let Some(rec) = self.board.sessions.iter_mut().find(|s| s.id == id) {
            rec.detail = Some(line.clone());
            self.crown_answer_lines.insert(id, line);
            self.persist_sessions();
        }
        let extra = super::ActExtra { detail: answer.to_string(), ..Default::default() };
        self.crown_mark_with(crown, ticket, touch, extra);
        self.crown_said(ticket, answer);
        self.broadcast();
    }

    pub(super) fn control_prompt_edge(&mut self, prompt: bool) {
        self.control.suppress_awareness = prompt;
    }
    fn control_awareness(&mut self) {
        let Some(stored) = &self.control.stored else { return };
        let board = stored.board.to_hex();
        // Each ticket's most urgent agent, the first of its rank as
        // `min_by_key` keeps it: one pass over the records, not one per
        // ticket (T-840).
        let mut urgent: HashMap<ulid::Ulid, &SessionRecord> = HashMap::new();
        for s in self.board.sessions.iter().filter(|s| s.kind.is_agent()) {
            let held = urgent.entry(s.ticket).or_insert(s);
            if attention::rank(&s.state) < attention::rank(&held.state) {
                *held = s;
            }
        }
        let mut changes = Vec::new();
        for ticket in self.board.tickets.iter().filter(|t| !t.is_archived()) {
            let Some(&session) = urgent.get(&ticket.id) else {
                continue;
            };
            let phase = api::Phase::of(&session.state);
            let previous = self.control.phases.insert(ticket.id, phase);
            // Initial observation is a baseline, never a completion alert.
            // A prompt send does not alter the attention state: the old terminal
            // phase is already cached, so that edge cannot announce Done.
            if self.control.suppress_awareness || previous.is_none() || previous == Some(phase) {
                continue;
            }
            changes.push((
                ticket.id.to_string(),
                api::Awareness {
                    phase,
                    headline: format!(
                        "{} · {}",
                        ticket.short_key,
                        ticket.title.chars().take(120).collect::<String>()
                    ),
                    detail: session.detail.clone(),
                    deep_link: format!("#board={board}&ticket={}", ticket.id),
                },
            ));
        }
        let peers: Vec<_> = self
            .control
            .peers
            .iter()
            .filter(|(_, p)| p.subscribed)
            .map(|(id, p)| (id.clone(), p.foreground.clone()))
            .collect();
        for (ticket, awareness) in changes {
            let visible = peers.iter().any(|(_, foreground)| {
                foreground.as_ref().is_some_and(|(id, stamp)| {
                    id == &ticket && stamp.elapsed() < Duration::from_secs(15)
                })
            });
            for (peer, _) in &peers {
                let alert = !visible
                    && matches!(
                        awareness.phase,
                        api::Phase::WaitingForApproval
                            | api::Phase::WaitingForInput
                            | api::Phase::Completed
                            | api::Phase::Failed
                    );
                self.control.answer(
                    peer,
                    0,
                    Reply::Awareness {
                        ticket: ticket.clone(),
                        awareness: awareness.clone(),
                        alert,
                    },
                );
            }
        }
    }

    pub(super) fn control_permission_wait(&mut self, frame: HookFrame, stream: UnixStream) {
        let Some(id) = self.resolve_session(&frame.session) else { return };
        let by = Principal::Automation { rule: "permission_hook".into() };
        if authorize(&by, &Action::Mutate, &Resource::Session { id }).denied()
            || self.control.stored.is_none()
            || !self.control.online
        {
            return;
        }
        let Some(rec) = self.board.sessions.iter().find(|s| s.id == id) else { return };
        if rec.kind != SessionKind::Claude
            || self.control_target(&rec.ticket.to_string(), &id.to_string()) != Some(id)
            || frame.payload["session_id"].as_str()
                != Some(rec.claude_session_id.unwrap_or(rec.id).to_string().as_str())
            || frame.payload["hook_event_name"] != "PermissionRequest"
            || frame.payload.get("agent_id").is_some()
        {
            return;
        }
        let Some(tool) =
            frame.payload["tool_name"].as_str().filter(|t| !t.is_empty() && t.len() <= 256)
        else {
            return;
        };
        if matches!(tool, "AskUserQuestion" | "ExitPlanMode") {
            return;
        }
        let input = &frame.payload["tool_input"];
        if !input.is_object()
            || serde_json::to_vec(&frame.payload).map_or(true, |b| b.len() > 16 * 1024)
        {
            return;
        }
        let grants: Vec<_> = self
            .control
            .stored
            .iter()
            .flat_map(|s| &s.grants)
            .filter(|g| self.control_granted(g.id, g.device))
            .map(|g| g.id)
            .collect();
        if grants.is_empty() {
            return;
        }
        // Closing this stream gives the deciding process empty stdout. Never
        // hold the writer for a phone: all waiting is state plus a deadline.
        let _ = stream.set_nonblocking(true);
        let renews = frame.reason.as_deref() == Some("renew");
        // The mod's next round of the same dialog takes the wait over, its
        // request and deadline unchanged, so a phone mid-tap still lands.
        // Any other request is a newer dialog and replaces the old wait,
        // whose run then prints nothing.
        if let Some(old) = self.control.permissions.remove(&id) {
            if renews && takes_over(&old, tool, input) {
                let road = PermissionRoad::Hook { stream, renews, closed: None };
                let wait = PermissionWait { road, grants, ..old };
                self.control.permissions.insert(id, wait);
                return;
            }
        }
        let hold = Duration::from_secs(mesimon_core::mesophon::PERMISSION_HOLD_SECS);
        self.control.permissions.insert(
            id,
            PermissionWait {
                projection: api::Permission {
                    request: uuid::Uuid::new_v4().to_string(),
                    tool: tool.into(),
                    input: input.clone(),
                    expires_at: now_ms() + hold.as_millis() as u64,
                },
                road: PermissionRoad::Hook { stream, renews, closed: None },
                offered: Instant::now(),
                deadline: Instant::now() + hold,
                grants,
            },
        );
        self.control_changed();
    }

    /// The hook edge that ends a session's permission wait, if `frame` is
    /// one: `releases_permission`'s, or the session's own next tool call
    /// once the wait is old enough that it cannot be the dialog's own
    /// (T-632): the person refused the dialog in the pane, which fires no
    /// hook.
    pub(super) fn control_release_permission(&mut self, id: uuid::Uuid, frame: &HookFrame) {
        let passed = self.control.permissions.get(&id).is_some_and(|p| {
            frame.event == "PreToolUse"
                && frame.payload.get("agent_id").is_none()
                && p.offered.elapsed() >= PERMISSION_PASSED_AFTER
        });
        if passed || super::releases_permission(frame) {
            self.control_cancel_permission(id);
        }
    }

    pub(super) fn control_cancel_permission(&mut self, id: uuid::Uuid) {
        if self.control.permissions.remove(&id).is_some() {
            self.control_changed();
        }
    }

    fn control_expire_permissions(&mut self) {
        let now = Instant::now();
        for p in self.control.permissions.values_mut() {
            p.note_closed(now);
        }
        let stored = self.control.stored.as_ref();
        let granted = |grant: BoardId| {
            stored
                .into_iter()
                .flat_map(|s| &s.grants)
                .any(|g| g.id == grant && self.control_granted(g.id, g.device))
        };
        let expired: Vec<_> = self
            .control
            .permissions
            .iter()
            .filter(|(id, p)| {
                p.lapsed(now, granted)
                    || !self.board.sessions.iter().any(|s| {
                        s.id == **id
                            && self.control_target(&s.ticket.to_string(), &s.id.to_string())
                                == Some(**id)
                    })
            })
            .map(|(id, _)| *id)
            .collect();
        for id in expired {
            self.control_cancel_permission(id);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn control_permission_answer(
        &mut self,
        by: &Principal,
        peer: &str,
        command: u64,
        ticket: &str,
        session: &str,
        request: &str,
        decision: api::PermissionDecision,
    ) -> Reply {
        let Some(id) = self.control_target(ticket, session) else {
            return Reply::Rejected { message: "session changed".into() };
        };
        if authorize(by, &Action::ApproveExisting, &Resource::Session { id }).denied() {
            return Reply::Revoked;
        }
        self.control_expire_permissions();
        let grant = self.control.peers.get(peer).map(|p| p.grant);
        if !self.control.permissions.get(&id).is_some_and(|p| {
            p.projection.request == request
                && !matches!(p.road, PermissionRoad::Hook { closed: Some(_), .. })
                && grant.is_some_and(|g| p.grants.contains(&g))
        }) {
            return Reply::Rejected {
                message: "permission expired or was already answered; check the pane".into(),
            };
        }
        if self.control.permissions.get(&id).is_some_and(PermissionWait::walked) {
            // A Codex (T-846) or agy (T-1235) approval: the answer walks the
            // pane's dialog, as a question's does, and the receipt waits for
            // the request to clear. The wait stays until then, so no second
            // phone starts a walk of its own.
            let (Ok(ticket), Some(grant)) = (ulid::Ulid::from_string(ticket), grant) else {
                return Reply::Rejected { message: "invalid ticket".into() };
            };
            if self.control.dialog_deliveries.contains_key(&id) || self.control_input_in_flight(id)
            {
                return Reply::Rejected { message: "input is already pending".into() };
            }
            let Some(device) = self.control.peers.get(peer).map(|p| p.device) else {
                return Reply::Rejected { message: "session changed".into() };
            };
            self.control.dialog_deliveries.insert(
                id,
                DialogDelivery::new(
                    Deliverer::Phone { grant, device, command },
                    ticket,
                    request.into(),
                    DeliveryAnswer::Approval { allow: decision == api::PermissionDecision::Allow },
                    ONE_WALK,
                ),
            );
            return Reply::delivery("awaiting_delivery");
        }
        let Some(mut pending) = self.control.permissions.remove(&id) else {
            return Reply::Rejected { message: "permission is no longer pending".into() };
        };
        // No second browser can answer after this point. Successful transport
        // is not proof Claude executed the tool; report only decision delivery.
        // A Codex wait returned above, so the road here is the hook's.
        let PermissionRoad::Hook { stream, .. } = &mut pending.road else {
            return Reply::Rejected { message: "permission is no longer pending".into() };
        };
        let sent = serde_json::to_vec(&decision)
            .ok()
            .is_some_and(|bytes| stream.write_all(&bytes).is_ok());
        self.feed.board(
            by.actor(),
            "mesophon_permission_answer",
            ulid::Ulid::from_string(ticket).ok(),
        );
        self.control_changed();
        Reply::delivery(if sent { "decision_sent" } else { "unknown" })
    }

    /// The request a Codex seat's snapshot carries, projected (T-846): a
    /// question into `dialogs`, as the hook stream's `AskUserQuestion` is,
    /// an approval into `permissions` where a phone is paired to answer it,
    /// and the plan a seat stopped on into `dialogs` as a `Plan`. The
    /// request's id changing is its resolution: the projection goes and
    /// the dialog's edge reads `Answered`, which is what a walked answer's
    /// receipt waits for. A secret question, a form and a seat not stopped
    /// on its request project nothing.
    pub(super) fn control_codex_ask(
        &mut self,
        id: uuid::Uuid,
        ask: Option<&crate::agents::codex::Ask>,
        plan: Option<(&str, &str)>,
    ) {
        use crate::agents::codex::AskKind;
        let Some(rec) = self.board.sessions.iter().find(|s| s.id == id) else { return };
        let (state, ticket) = (rec.state.clone(), rec.ticket);
        let plan = plan.filter(|_| state == SessionState::RequiresAction { reason: Reason::Plan });
        let current = match (ask, plan) {
            (Some(ask), _) => Some(ask.id.clone()),
            (None, Some((key, _))) => Some(format!("plan:{key}")),
            (None, None) => None,
        };
        let was =
            self.control.codex_asks.get(&id).filter(|w| Some(*w) != current.as_ref()).cloned();
        if let Some(was) = was {
            if self.control.dialogs.get(&id).is_some_and(|d| d.request == was) {
                self.control.dialogs.remove(&id);
                self.control.dialog_edges.insert(id, (was.clone(), DialogEdge::Answered));
                self.control_changed();
            }
            if self
                .control
                .permissions
                .get(&id)
                .is_some_and(|p| p.codex() && p.projection.request == was)
            {
                self.control.permissions.remove(&id);
                self.control_changed();
            }
            self.control.codex_asks.remove(&id);
        }
        let Some(current) = current else { return };
        if self.control.codex_asks.get(&id) == Some(&current) {
            return;
        }
        match (ask.map(|a| &a.kind), plan) {
            (Some(AskKind::Question { questions }), _)
                if state == SessionState::RequiresAction { reason: Reason::Question } =>
            {
                let Some(content) = Self::codex_questions(questions) else { return };
                let dialog = api::Dialog { request: current.clone(), content };
                self.control.dialogs.insert(id, dialog);
                self.control.codex_asks.insert(id, current);
                self.control_changed();
            }
            (Some(AskKind::Approval { what, command, cwd, reason, .. }), _)
                if state == SessionState::RequiresAction { reason: Reason::Permission } =>
            {
                let mut input = serde_json::Map::new();
                for (key, value) in [("command", command), ("cwd", cwd), ("reason", reason)] {
                    if let Some(value) = value {
                        input.insert(key.into(), serde_json::Value::String(value.clone()));
                    }
                }
                let hold = Duration::from_secs(mesimon_core::mesophon::PERMISSION_HOLD_SECS);
                let projection = api::Permission {
                    request: current.clone(),
                    tool: what.clone(),
                    input: serde_json::Value::Object(input),
                    expires_at: now_ms() + hold.as_millis() as u64,
                };
                // A request the board cannot bind exactly to its screen is
                // no card (T-1227): the stop has none, and the Terminal
                // tab's keys answer the agent's own dialog. It is seen, so
                // the next snapshot does not offer it again.
                if codex_binding(&projection).is_none() {
                    self.control.codex_asks.insert(id, current);
                    return;
                }
                let by = Principal::Automation { rule: "codex_observer".into() };
                if authorize(&by, &Action::Mutate, &Resource::Session { id }).denied()
                    || self.control.stored.is_none()
                    || !self.control.online
                    || self.control_target(&ticket.to_string(), &id.to_string()) != Some(id)
                {
                    return;
                }
                let grants: Vec<_> = self
                    .control
                    .stored
                    .iter()
                    .flat_map(|s| &s.grants)
                    .filter(|g| self.control_granted(g.id, g.device))
                    .map(|g| g.id)
                    .collect();
                if grants.is_empty() {
                    return;
                }
                self.control.permissions.insert(
                    id,
                    PermissionWait {
                        projection,
                        road: PermissionRoad::Codex,
                        offered: Instant::now(),
                        deadline: Instant::now() + hold,
                        grants,
                    },
                );
                self.control.codex_asks.insert(id, current);
                self.control_changed();
            }
            (None, Some((_, markdown))) => {
                let content = api::DialogContent::Plan { markdown: markdown.into() };
                self.control.dialogs.insert(id, api::Dialog { request: current.clone(), content });
                self.control.codex_asks.insert(id, current);
                self.control_changed();
            }
            _ => {}
        }
    }

    /// A Codex question's content as the phone's dialog (T-846), within the
    /// bounds `control_observe_dialog` keeps for Claude's: one to four
    /// questions, each with one to eight options; a secret question, or one
    /// with no options (free words in Codex's notes row, unmeasured), draws
    /// no card. The `header` is Codex's, or the question's first word.
    fn codex_questions(
        questions: &[crate::agents::codex::AskQuestion],
    ) -> Option<api::DialogContent> {
        if questions.is_empty()
            || questions.len() > 4
            || questions.iter().any(|q| q.secret || q.options.is_empty() || q.options.len() > 8)
        {
            return None;
        }
        let questions = questions
            .iter()
            .map(|q| api::Question {
                question: q.question.clone(),
                header: if q.header.is_empty() {
                    q.question.split_whitespace().next().unwrap_or_default().to_string()
                } else {
                    q.header.clone()
                },
                options: q
                    .options
                    .iter()
                    .map(|o| api::QuestionOption {
                        label: o.label.clone(),
                        description: o.description.clone(),
                    })
                    .collect(),
                multi_select: false,
            })
            .collect();
        Some(api::DialogContent::Questions { questions })
    }

    /// Drop the seat's pending agy call, its permission and its dialog.
    fn reset_agy_seat(&mut self, id: uuid::Uuid) {
        self.control.agy_calls.remove(&id);
        self.control_cancel_permission(id);
        self.close_agy_dialog(id, DialogEdge::Closed);
    }

    /// Close a non-trust dialog projected on an agy seat with `edge` (T-1235).
    fn close_agy_dialog(&mut self, id: uuid::Uuid, edge: DialogEdge) {
        let non_trust = self
            .control
            .dialogs
            .get(&id)
            .is_some_and(|d| !matches!(d.content, api::DialogContent::Trust { .. }));
        if non_trust {
            if let Some(dialog) = self.control.dialogs.remove(&id) {
                self.control.dialog_edges.insert(id, (dialog.request, edge));
                self.control_changed();
            }
        }
    }

    pub(super) fn agy_note_changed(&mut self, id: uuid::Uuid) {
        if let Some(s) = self.board.sessions.iter_mut().find(|s| s.id == id) {
            s.agy_plan_request = None;
            s.agy_artifact = mesimon_core::board::AgyArtifact::PaneOnly;
            s.detail = Some(crate::agents::agy::artifacts::IN_PANE.into());
        }
        self.close_agy_dialog(id, DialogEdge::Closed);
        self.broadcast();
    }

    /// What an agy seat's hook or title report says about its pending dialog
    /// or confirmation (T-1235), run before the attention machine applies the
    /// frame's signal so a projected `ask_question` is ready for the crown's
    /// wake, as Claude's `control_observe_dialog` is. Child subagent frames
    /// (`conversationId` other than `agy_lead`) are ignored.
    pub(super) fn control_observe_agy(
        &mut self,
        id: uuid::Uuid,
        frame: &HookFrame,
        agy_lead: Option<&str>,
        observation: &mut crate::agents::HookObservation,
    ) {
        use crate::agents::agy;
        if self.session_kind(id) != SessionKind::Agy {
            return;
        }
        if frame.event == "PaneDied" {
            self.control.agy_calls.remove(&id);
            return;
        }
        if frame.event != agy::TITLE
            && agy_lead
                .is_some_and(|lead| agy::frame_conversation(frame).is_some_and(|c| c != lead))
        {
            return;
        }
        if frame.event == agy::TITLE
            && agy_lead.is_some_and(|old| {
                self.board
                    .session(id)
                    .and_then(|s| s.agy_conversation_id.as_deref())
                    .is_some_and(|new| new != old)
            })
        {
            self.reset_agy_seat(id);
        }
        if frame.event == agy::TITLE
            && frame.payload["agent_state"] == "reviewing"
            && self.board.session(id).is_some_and(|s| s.agy_review_count > 0)
        {
            let candidate = observation.agy_candidate.take();
            let candidate_req = candidate.as_ref().map(|(request, _)| request.as_str());
            let Some(rec) = self.board.sessions.iter_mut().find(|s| s.id == id) else {
                return;
            };
            let new_stop = rec.agy_plan_request.as_deref() != candidate_req;
            if new_stop {
                // Retire the old card before attempting to replace the note.
                observation.metadata_changed |= rec.agy_plan_request.take().is_some();
            }
            // A review bound again at a wake (T-1593) stands only on the
            // plan note it left: a note the person edited or deleted while
            // the seat slept is theirs, never written over, and the review
            // is the pane's.
            let recovered = std::mem::take(&mut observation.agy_candidate_recovered);
            let note_saved = observation.plan.take().is_some_and(|text| {
                self.saved_plan(id).as_ref() == Some(&text)
                    || (!recovered && self.record_plan(id, text))
            });
            let projection = candidate.filter(|_| note_saved);
            let Some(rec) = self.board.sessions.iter_mut().find(|s| s.id == id) else {
                return;
            };
            if recovered && projection.is_none() {
                rec.agy_artifact = mesimon_core::board::AgyArtifact::PaneOnly;
            }
            let request = projection.as_ref().map(|(request, _)| request.clone());
            let detail = request.is_none().then(|| agy::artifacts::IN_PANE.to_owned());
            observation.metadata_changed |= rec.agy_plan_request != request || rec.detail != detail;
            rec.agy_plan_request = request;
            rec.detail = detail.clone();
            observation.detail = detail;
            self.control_cancel_permission(id);
            if let Some((request, markdown)) = projection {
                if self.control_plan(id) != Some((request.as_str(), markdown.as_str())) {
                    if self.plan_accept.remove(&id).is_some() {
                        if let Some(q) = self.queued.iter_mut().find(|q| {
                            matches!(q.seat, QueuedSeat::Pane(s) if s == id) && q.send_on_accept
                        }) {
                            q.send_on_accept = false;
                        }
                    }
                    self.control_project(
                        id,
                        request,
                        api::DialogContent::Plan { markdown },
                        new_stop,
                    );
                }
            } else {
                self.close_agy_dialog(id, DialogEdge::Closed);
            }
        } else if self
            .control
            .dialogs
            .get(&id)
            .is_some_and(|d| crate::agents::agy::artifacts::is_plan_request(&d.request))
            && self.board.session(id).is_some_and(|s| s.agy_plan_request.is_none())
            && matches!(frame.event.as_str(), agy::POST_TOOL_USE | agy::TITLE)
        {
            self.close_agy_dialog(id, DialogEdge::Closed);
        }
        if self.board.session(id).is_some_and(|s| s.agy_review_count > 0) {
            // A title may say working before agy emits the decision prompt.
            return;
        }
        match frame.event.as_str() {
            agy::PRE_TOOL_USE => {
                self.control_cancel_permission(id);
                let Some(call) = agy::parse_tool_call(&frame.payload) else {
                    self.control.agy_calls.remove(&id);
                    return;
                };
                if self.control.dialogs.get(&id).is_some_and(|d| {
                    !matches!(d.content, api::DialogContent::Trust { .. }) && d.request != call.id
                }) {
                    self.close_agy_dialog(id, DialogEdge::Dismissed);
                }
                if call.name == "ask_question" {
                    self.control.agy_calls.remove(&id);
                    let print = Some(interaction_print("ask_question", &call.args));
                    let call_id = Some(call.id.clone());
                    self.name_dialog(id, &call.id);
                    let at = self.board.sessions.iter().position(|s| {
                        s.id == id && (s.dialog_call != call_id || s.dialog_print != print)
                    });
                    if let Some(at) = at {
                        let rec = &mut self.board.sessions[at];
                        rec.dialog_call = call_id;
                        rec.dialog_print = print;
                        self.persist_sessions();
                    }
                    let Some(content) = Self::agy_questions(&call.args) else { return };
                    if self
                        .control
                        .dialogs
                        .get(&id)
                        .is_some_and(|d| d.request == call.id && d.content == content)
                    {
                        return;
                    }
                    self.control_project(id, call.id, content, true);
                } else {
                    self.control.agy_calls.insert(
                        id,
                        AgyCall {
                            id: call.id,
                            tool: call.name,
                            input: call.args,
                            pending: false,
                            offered: false,
                        },
                    );
                }
            }
            agy::TITLE => {
                let pending = frame
                    .payload
                    .get("tool_confirmation_pending")
                    .and_then(serde_json::Value::as_bool)
                    == Some(true);
                let agent_state =
                    frame.payload.get("agent_state").and_then(serde_json::Value::as_str);
                if pending {
                    if let Some(call) = self.control.agy_calls.get_mut(&id) {
                        call.pending = true;
                    }
                } else {
                    if matches!(agent_state, Some("working" | "thinking" | "tool_use")) {
                        // Working titles also arrive between PreToolUse and its first confirmation.
                        if self.control.agy_calls.get(&id).is_some_and(|call| call.pending) {
                            self.control.agy_calls.remove(&id);
                            self.control_changed();
                        }
                        self.control_cancel_permission(id);
                    }
                    if matches!(agent_state, Some("working" | "thinking")) {
                        self.close_agy_dialog(id, DialogEdge::Answered);
                    } else if matches!(agent_state, Some("idle" | "reviewing"))
                        && !self.board.session(id).is_some_and(|s| s.agy_background_tasks > 0)
                    {
                        // A `reviewing` that reaches here is a tray that asks
                        // nothing (T-1640): a plan's review set its count and
                        // returned above. The lead is idle all the same.
                        self.reset_agy_seat(id);
                    }
                }
            }
            agy::PRE_INVOCATION => {
                self.control.agy_calls.remove(&id);
                self.control_cancel_permission(id);
                let first = frame
                    .payload
                    .get("invocationNum")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0)
                    == 0;
                if matches!(observation.signal, Some(Signal::UserPromptSubmit))
                    && agy::frame_conversation(frame) == agy_lead
                {
                    let receipt =
                        frame.payload["lastUserInput"].as_str().and_then(agy::artifacts::receipt);
                    let request = self.control_plan(id).map(|(r, _)| r.to_owned());
                    if let (Some(request), Some((approved, name))) = (request, receipt) {
                        if agy::artifacts::parts(&request)
                            .is_some_and(|(_, _, expected)| expected == name)
                        {
                            if approved {
                                self.crown_agy_approved(id, &request);
                            }
                            if let Some(pending) =
                                self.control.dialog_deliveries.get_mut(&id).filter(|p| {
                                    p.confirm.is_some()
                                        && p.request == request
                                        && p.walk.artifacts_opened
                                })
                            {
                                let accept = matches!(
                                    pending.answer,
                                    DeliveryAnswer::Dialog(api::DialogAnswer::Accept)
                                        | DeliveryAnswer::AcceptArtifactWithText { .. }
                                );
                                pending.walk.decision_seen |= approved == accept;
                            }
                        }
                    }
                }
                self.close_agy_dialog(
                    id,
                    if first { DialogEdge::Closed } else { DialogEdge::Answered },
                );
            }
            agy::STOP => {
                if frame.payload.get("fullyIdle").and_then(serde_json::Value::as_bool)
                    != Some(false)
                {
                    self.reset_agy_seat(id);
                }
            }
            agy::SESSION_START => {
                self.reset_agy_seat(id);
            }
            _ => {}
        }
    }

    /// Offer a paired phone's permission card for `id`'s pending agy tool call
    /// once `tool_confirmation_pending` has put the seat on a confirmation
    /// dialog with no leave settling (T-1235). Auto-approved tools fire
    /// `PreToolUse` without `tool_confirmation_pending` and never offer a card.
    pub(super) fn control_offer_agy_permission(&mut self, id: uuid::Uuid) {
        let Some(rec) = self.board.sessions.iter().find(|s| s.id == id) else { return };
        if rec.kind != SessionKind::Agy
            || rec.state != (SessionState::RequiresAction { reason: Reason::Permission })
            || self.machines.get(&id).is_some_and(|m| m.view().pending.is_some())
        {
            return;
        }
        let ticket = rec.ticket;
        let Some(call) = self.control.agy_calls.get(&id).filter(|c| c.pending && !c.offered) else {
            return;
        };
        let hold = Duration::from_secs(mesimon_core::mesophon::PERMISSION_HOLD_SECS);
        let projection = api::Permission {
            request: call.id.clone(),
            tool: call.tool.clone(),
            input: call.input.clone(),
            expires_at: now_ms() + hold.as_millis() as u64,
        };
        if agy_binding(&projection).is_none() {
            if let Some(call) = self.control.agy_calls.get_mut(&id) {
                call.offered = true;
            }
            self.control_changed();
            return;
        }
        let by = Principal::Automation { rule: "agy_observer".into() };
        if authorize(&by, &Action::Mutate, &Resource::Session { id }).denied()
            || self.control.stored.is_none()
            || !self.control.online
            || self.control_target(&ticket.to_string(), &id.to_string()) != Some(id)
        {
            return;
        }
        let grants: Vec<_> = self
            .control
            .stored
            .iter()
            .flat_map(|s| &s.grants)
            .filter(|g| self.control_granted(g.id, g.device))
            .map(|g| g.id)
            .collect();
        if grants.is_empty() {
            return;
        }
        if let Some(call) = self.control.agy_calls.get_mut(&id) {
            call.offered = true;
        }
        self.control.permissions.insert(
            id,
            PermissionWait {
                projection,
                road: PermissionRoad::Agy,
                offered: Instant::now(),
                deadline: Instant::now() + hold,
                grants,
            },
        );
        self.control_changed();
    }

    /// agy's `ask_question` arguments (`questions [{question, options: [str],
    /// is_multi_select}]`, T-1235) projected into Remote Control's shape,
    /// within the bounds `dialog_content` enforces for Claude's.
    fn agy_questions(args: &serde_json::Value) -> Option<api::DialogContent> {
        if serde_json::to_vec(args).map_or(true, |b| b.len() > 16 * 1024) {
            return None;
        }
        let items = args.get("questions")?.as_array()?;
        if items.is_empty() || items.len() > 4 {
            return None;
        }
        let mut questions = Vec::with_capacity(items.len());
        for item in items {
            let question = item.get("question")?.as_str().filter(|s| !s.trim().is_empty())?;
            let opts = item.get("options")?.as_array()?;
            if opts.is_empty() || opts.len() > 8 {
                return None;
            }
            let mut options = Vec::with_capacity(opts.len());
            for opt in opts {
                let label = opt.as_str().filter(|s| !s.trim().is_empty())?;
                options.push(api::QuestionOption {
                    label: label.to_string(),
                    description: String::new(),
                });
            }
            let multi_select =
                item.get("is_multi_select").and_then(serde_json::Value::as_bool).unwrap_or(false);
            let header = question.split_whitespace().next().unwrap_or_default().to_string();
            questions.push(api::Question {
                question: question.to_string(),
                header,
                options,
                multi_select,
            });
        }
        Some(api::DialogContent::Questions { questions })
    }

    /// A ticket filed live from the owner's phone, with the pictures its
    /// description links (T-670): the uploads are kept only with the ticket
    /// they were sent for, and a refusal lets them go, so a retry uploads
    /// afresh, as a refused pictured note write does.
    fn control_create_pictured(
        &mut self,
        by: &Principal,
        title: String,
        description: String,
        column: Option<String>,
        tags: &[api::TagPick],
        (grant, uploads): (BoardId, Vec<String>),
    ) -> Reply {
        self.grant_pictures(grant, &uploads, |d, owner, ids| {
            d.control_create(by, title, description, column, tags, Via::Live(owner, ids))
        })
    }

    /// The pictures a phone's command names (T-629, T-670, T-853): this
    /// grant's uploads by id, handed to `body`, and let go again when the
    /// body refuses, so a retry uploads afresh. An id that is no upload
    /// refuses before the body runs.
    fn grant_pictures(
        &mut self,
        grant: BoardId,
        uploads: &[String],
        body: impl FnOnce(&mut Self, &crate::attachments::Owner, &[ulid::Ulid]) -> Reply,
    ) -> Reply {
        let owner = crate::attachments::Owner::Grant(grant.to_hex());
        let ids: Vec<ulid::Ulid> =
            uploads.iter().filter_map(|u| ulid::Ulid::from_string(u).ok()).collect();
        let reply = if ids.len() == uploads.len() {
            body(self, &owner, &ids)
        } else {
            Reply::Rejected { message: "unknown picture".into() }
        };
        if matches!(reply, Reply::Rejected { .. } | Reply::Revoked) {
            self.uploads.discard(&owner, &ids);
        }
        reply
    }

    /// A ticket filed from the owner's phone (T-497): the composer's mint,
    /// landing quietly. A paired device starts nothing, so nothing here
    /// spawns, provisions or prompts.
    fn control_create(
        &mut self,
        by: &Principal,
        title: String,
        description: String,
        column: Option<String>,
        tags: &[api::TagPick],
        via: Via<'_>,
    ) -> Reply {
        let reject = |message: String| Reply::Rejected { message };
        let Some(column) = column.or_else(|| self.board.landing_column()) else {
            return reject("no column on the board takes new tickets".into());
        };
        if self.board.column(&column).is_none() {
            return reject(format!("no such column: {column}"));
        }
        if let Decision::Deny { reason } =
            authorize(by, &Action::FileTicket, &Resource::Column { name: column.clone() })
        {
            return reject(format!("denied: {reason}"));
        }
        if let Some(message) = self.team_viewer_refusal() {
            return reject(message);
        }
        let tags = match filed_tags(&self.board, tags) {
            Ok(tags) => tags,
            Err(message) => return reject(message),
        };
        // Refused whole past the limit, never cut; then scrubbed here, at
        // the boundary, because the browser's textarea is not one.
        if let Some(message) = mesimon_core::board::note_size_error(&description) {
            return reject(message);
        }
        let note = mesimon_core::board::sanitize_note(&description);
        let (envelope, uploads) = match via {
            Via::Mail(envelope) => (Some(envelope.to_hex()), &[][..]),
            Via::Live(_, ids) => (None, ids),
        };
        let images = match via {
            Via::Live(owner, ids) if !ids.is_empty() => {
                if note.trim().is_empty() {
                    return reject("pictures need a description".into());
                }
                match self.uploads.prepare(owner, None, ids, &note) {
                    Ok(images) => images,
                    Err(e) => return reject(format!("could not save pictures: {e:#}")),
                }
            }
            _ => Vec::new(),
        };
        let mint = Mint {
            column,
            title,
            workspace: None,
            from: None,
            tags,
            note: Some((note, images)),
            tier: None,
            envelope,
        };
        match self.mint_full(by, mint) {
            Ok(id) => {
                self.uploads.committed(uploads);
                self.feed.board(by.actor(), "mesophon_create_ticket", Some(id));
                let (key, column) = self
                    .board
                    .ticket(id)
                    .map(|t| (t.short_key.clone(), t.column.clone()))
                    .unwrap_or_default();
                Reply::Created { ticket: id.to_string(), key, column }
            }
            Err(message) => reject(message),
        }
    }

    /// An agent started from the owner's phone (T-498): the board's
    /// Shift+Enter on a ticket whose seat is empty or asleep — as the
    /// paired device. `prompt` is the first turn's words (T-510), and
    /// blank it is what the desk's blank Enter is: on an empty seat the
    /// provider its tiers give it starts on the title and description; on
    /// a sleeping one the agent wakes with nothing to say, since a wake
    /// with no words is `WakeSession`, never a paste of nothing. Refused
    /// while the seat is awake, stopping or starting; answered `starting`,
    /// or `provisioning` while a worktree is cut, and
    /// `control_follow_starts` turns the receipt `started` once it runs.
    fn control_start_agent(
        &mut self,
        by: &Principal,
        to: (BoardId, DeviceId, u64),
        ticket: &str,
        prompt: Option<String>,
        tier: Option<String>,
    ) -> Reply {
        self.control_launch(by, to, ticket, None, prompt, tier)
    }

    /// A stopped agent brought back from the phone (T-1208), the desk's
    /// Enter on the rail's corpse: `resume_session_in` on the ticket's
    /// `dead_agent`, keeping its conversation, with the words held for its
    /// first turn when there are some (`prompt_sleeping`'s road, which
    /// resumes a corpse as it wakes a parked agent). Gated as `Start` is,
    /// a resume being a start of the same seat, and answered on its receipt
    /// road so the page follows it with `status`.
    fn control_resume(
        &mut self,
        by: &Principal,
        to: (BoardId, DeviceId, u64),
        ticket: &str,
        session: &str,
        prompt: Option<String>,
        tier: Option<String>,
    ) -> Reply {
        self.control_launch(by, to, ticket, Some(session), prompt, tier)
    }

    /// The one road of a phone's `Start` and `Resume`: the same gates in the
    /// same order, the seat's alone differing. `corpse` is the session a
    /// resume names; a start has none and reads the seat (`seat_refusal`).
    fn control_launch(
        &mut self,
        by: &Principal,
        (grant, device, command): (BoardId, DeviceId, u64),
        ticket: &str,
        corpse: Option<&str>,
        prompt: Option<String>,
        tier: Option<String>,
    ) -> Reply {
        let reject = |message: &str| Reply::Rejected { message: message.into() };
        let (verb, answered, rule) = match corpse {
            Some(_) => ("resume", "resume", "mesophon_resume_agent"),
            None => ("start", "spawn", "mesophon_start_agent"),
        };
        let Some(id) = ulid::Ulid::from_string(ticket)
            .ok()
            .filter(|id| self.board.ticket(*id).is_some_and(|t| !t.is_archived()))
        else {
            return reject("ticket unavailable");
        };
        if let Decision::Deny { reason } =
            authorize(by, &Action::StartAgent, &Resource::Ticket { id })
        {
            return reject(&format!("denied: {reason}"));
        }
        let policy = self.board.ticket(id).map(|t| t.effective_execution_policy());
        if policy.is_some_and(|p| mesimon_core::authorize::authorize_execution(by, p).denied()) {
            return reject(&format!(
                "this ticket came from outside the board: {verb} its agent at your terminal"
            ));
        }
        if let Some(message) = self.team_viewer_refusal() {
            return reject(&message);
        }
        let corpse = match corpse {
            None => {
                if let Some(message) = seat_refusal(&self.board, id) {
                    return reject(message);
                }
                None
            }
            Some(session) => {
                // A killed Codex seat whose stop is not yet confirmed still
                // holds the ticket (T-1218): nothing resumes or starts until
                // it is gone.
                if self.board.live_agent(id).is_some_and(|s| s.codex_stopping) {
                    return reject("this ticket's agent is still stopping: try again in a moment");
                }
                let Some(corpse) = self.board.dead_agent(id).map(|s| s.id) else {
                    return reject("this ticket has no stopped agent to resume");
                };
                if uuid::Uuid::parse_str(session).ok() != Some(corpse) {
                    return reject("session changed; open the ticket again");
                }
                Some(corpse)
            }
        };
        if self.control_starting(id) {
            return reject("an agent is already starting on this ticket");
        }
        // A start queued at the terminal behind a busy checkout is this
        // same start, already asked for; a second would lose its words.
        if self.queued.iter().any(|q| q.ticket == id) {
            return reject("a prompt is queued for this ticket at your terminal");
        }
        // The pick lands on the ticket before the seat is read, as the desk's
        // `^r` before its Shift+Enter (T-643): an empty seat starts on it and
        // a parked one wakes on it. A sleeping Codex seat refuses a Claude
        // tier in `apply_ticket_tier`'s words.
        if let Some(pick) = tier {
            if let Err(message) = self.apply_ticket_tier(id, Some(pick)) {
                return reject(&message);
            }
            self.persist_sessions();
        }
        // The words cross the same boundary a desk prompt does: scrubbed,
        // blank-is-none and refused past the cap (`sanitize_prompt`).
        let words = match prompt.as_deref().map(mesimon_core::command::sanitize_prompt) {
            Some(Err(message)) => return reject(&message),
            Some(Ok(words)) => words,
            None => None,
        };
        // The seat that wakes: a resume's corpse, or a start's parked agent.
        let woke = corpse.or_else(|| {
            self.board
                .live_agent(id)
                .filter(|s| matches!(s.state, SessionState::Sleeping))
                .map(|s| s.id)
        });
        let answer = match (woke, words) {
            (Some(_), Some(text)) => self.prompt_sleeping(id, text, false, super::Ack::PROMPT),
            (Some(sid), None) => self.resume_session_in(sid, false, false),
            (None, words) => {
                let kind = self.tier_book().start_provider(id).session_kind();
                self.spawn_session(id, kind, true, words, None, false)
            }
        };
        self.person_woke(woke, &answer);
        let (status, session) = match answer {
            Response::Spawned { id, .. } => ("starting", Some(id)),
            Response::Provisioning => ("provisioning", None),
            Response::Err { message } => return reject(&message),
            other => return reject(&format!("unexpected {answered} answer: {other:?}")),
        };
        self.feed.board(by.actor(), rule, Some(id));
        self.control.starts.insert(id, StartWait { grant, device, command, session });
        Reply::delivery(status)
    }

    /// Follow each phone's start to its end (T-498): a receipt turns
    /// `started` once the session left `Spawning` and took its first prompt,
    /// and a refusal if it died first or its worktree could not be cut.
    /// The browser reads it with `status`, as it reads a prompt's.
    fn control_follow_starts(&mut self) {
        let tickets: Vec<_> = self.control.starts.keys().copied().collect();
        for ticket in tickets {
            let Some(wait) = self.control.starts.get(&ticket) else { continue };
            let (grant, device, command) = (wait.grant, wait.device, wait.command);
            if !self.control_granted(grant, device) {
                self.control.starts.remove(&ticket);
                continue;
            }
            let session = wait.session.or_else(|| self.board.live_agent(ticket).map(|s| s.id));
            // A start waiting for its ticket's permanent key (T-1619) is
            // provisioning too.
            let provisioning =
                self.pending_spawns.iter().any(|s| s.ticket == ticket && s.kind.is_agent())
                    || self.team_key_spawn_pending(ticket, true);
            let cut_failed = self.worktrees.get(&ticket).and_then(|b| match &b.status {
                BindingStatus::Error { message, .. } => Some(message.clone()),
                _ => None,
            });
            let delivery = |status: &str| Reply::delivery(status);
            let (reply, done) = match start_progress(&self.board, session, provisioning, cut_failed)
            {
                Progress::Provisioning => (delivery("provisioning"), false),
                Progress::Starting => (delivery("starting"), false),
                Progress::Started => (delivery("started"), true),
                Progress::Failed(message) => (Reply::Rejected { message }, true),
            };
            self.control.remember(grant, command, reply);
            if done {
                self.control.starts.remove(&ticket);
            } else if let Some(wait) = self.control.starts.get_mut(&ticket) {
                wait.session = session;
            }
        }
    }

    /// A batch from the relay's mailbox (T-497): every envelope answered,
    /// then the next batch asked for, until the relay sends an empty one.
    /// A ticket on the board and not archived, by the id a browser sent.
    fn control_ticket(&self, ticket: &str) -> Option<ulid::Ulid> {
        ulid::Ulid::from_string(ticket)
            .ok()
            .filter(|id| self.board.ticket(*id).is_some_and(|t| !t.is_archived()))
    }

    /// The opening every card edit from a phone shares: the ticket on the
    /// board and not archived, the action authorized, and no viewer's seat.
    /// `Err` is the rejection's words.
    fn control_gate(
        &self,
        by: &Principal,
        ticket: &str,
        action: &Action,
    ) -> std::result::Result<ulid::Ulid, String> {
        let Some(id) = self.control_ticket(ticket) else {
            return Err("ticket unavailable".into());
        };
        if let Decision::Deny { reason } = authorize(by, action, &Resource::Ticket { id }) {
            return Err(format!("denied: {reason}"));
        }
        if let Some(message) = self.team_viewer_refusal() {
            return Err(message);
        }
        Ok(id)
    }

    /// A phone's note write as answered: fed, and the note's new revision.
    fn control_note_written(
        &mut self,
        by: &Principal,
        id: ulid::Ulid,
        ticket: &str,
        written: Response,
    ) -> Reply {
        let reject = |message: &str| Reply::Rejected { message: message.into() };
        match written {
            Response::NoteWritten { note } => {
                self.feed.board(by.actor(), "mesophon_write_note", Some(id));
                let rev = note
                    .and_then(|n| self.board.ticket(id).and_then(|t| t.note(n)))
                    .map_or(0, |m| m.rev);
                Reply::NoteWritten { ticket: ticket.into(), note: note.map(|n| n.to_string()), rev }
            }
            Response::Err { message } => reject(&message),
            other => reject(&format!("unexpected note answer: {other:?}")),
        }
    }

    /// The owner's phone lowers one open hand for the person by id (phase
    /// 1): the writer's own road, as the person, on a visible ticket.
    pub(super) fn control_lower_hand(&mut self, by: &Principal, ticket: &str, hand: &str) -> Reply {
        let reject = |message: &str| Reply::Rejected { message: message.into() };
        if hand.trim().is_empty() {
            return reject("hand id is required");
        }
        let id = match self.control_gate(by, ticket, &Action::LowerHand) {
            Ok(id) => id,
            Err(message) => return reject(&message),
        };
        let Some(open) = self.board.ticket(id).and_then(|t| t.person_hands().open(hand).cloned())
        else {
            return reject("hand is not open on this ticket");
        };
        // A crown's setup proposal is the board's to apply or reject (D4):
        // lowered here it would close with its body unanswered.
        if mesimon_core::person_hand::is_change(&open) {
            return reject(PROPOSAL_ON_THE_BOARD);
        }
        match self.edit_person_hand(by, id, super::person_hands::Edit::Lower { id: hand }) {
            Response::Ok => Reply::Edited { ticket: id.to_string() },
            Response::Err { message } => reject(&message),
            other => reject(&format!("unexpected answer: {other:?}")),
        }
    }

    /// A new title from the owner's phone (T-530): the desk's rename,
    /// scrubbed and capped the same way, and refused blank. The same title
    /// again writes nothing.
    fn control_rename(&mut self, by: &Principal, ticket: &str, title: &str) -> Reply {
        let reject = |message: &str| Reply::Rejected { message: message.into() };
        let id = match self.control_gate(by, ticket, &Action::RenameTicket) {
            Ok(id) => id,
            Err(message) => return reject(&message),
        };
        let Some(t) = self.board.ticket(id) else { return reject("ticket unavailable") };
        match phone_title(t, title) {
            Err(message) => return reject(message),
            Ok(None) => {}
            Ok(Some(title)) => {
                if let Response::Err { message } = self.with_ticket(id, |t| t.title = title) {
                    return reject(&message);
                }
                self.feed.board(by.actor(), "mesophon_rename_ticket", Some(id));
            }
        }
        Reply::Edited { ticket: id.to_string() }
    }

    /// A move from the owner's phone (T-530): `place_ticket`, as a person,
    /// so every gate a move at the desk meets applies, and a move inside
    /// the ticket's own column is a reorder.
    fn control_move(
        &mut self,
        by: &Principal,
        ticket: &str,
        column: &str,
        before: Option<&str>,
    ) -> Reply {
        let reject = |message: &str| Reply::Rejected { message: message.into() };
        let Some(id) = self.control_ticket(ticket) else {
            return reject("ticket unavailable");
        };
        let before = match before.map(ulid::Ulid::from_string) {
            None => None,
            Some(Ok(b)) => Some(b),
            Some(Err(_)) => return reject("ticket unavailable"),
        };
        if let Some(message) = self.team_viewer_refusal() {
            return reject(&message);
        }
        match self.place_ticket(
            id,
            column,
            Position::Before(before),
            by,
            None,
            "mesophon_move_ticket",
        ) {
            Ok(_) => Reply::Edited { ticket: id.to_string() },
            Err(message) => reject(&message),
        }
    }

    /// A tag from the owner's phone (T-530): one the board already has, on
    /// its group, replacing the group's other one; with no name, the
    /// group's tag comes off. A phone never adds to the vocabulary, as when
    /// it files a ticket. Wearing what is worn writes nothing.
    fn control_tag(
        &mut self,
        by: &Principal,
        ticket: &str,
        group: u8,
        name: Option<String>,
    ) -> Reply {
        let reject = |message: &str| Reply::Rejected { message: message.into() };
        let id = match self.control_gate(by, ticket, &Action::TagTicket) {
            Ok(id) => id,
            Err(message) => return reject(&message),
        };
        let Some(t) = self.board.ticket(id) else { return reject("ticket unavailable") };
        match phone_tag(&self.board, t, group, name.as_deref()) {
            Err(message) => return reject(&message),
            Ok(false) => {}
            Ok(true) => {
                if let Response::Err { message } = self.with_ticket(id, |t| t.set_tag(group, name))
                {
                    return reject(&message);
                }
                self.feed.board(by.actor(), "mesophon_tag_ticket", Some(id));
            }
        }
        Reply::Edited { ticket: id.to_string() }
    }

    /// Where a ticket's next agent works, from the owner's phone (T-642):
    /// the desk's Shift+Tab, `set_workspace` and its lock, so a ticket with
    /// an agent in its directory or a worktree already cut refuses in the
    /// desk's words. Choosing what is chosen writes nothing.
    fn control_workspace(&mut self, by: &Principal, ticket: &str, worktree: bool) -> Reply {
        let reject = |message: &str| Reply::Rejected { message: message.into() };
        let id = match self.control_gate(by, ticket, &Action::ChooseWorkspace) {
            Ok(id) => id,
            Err(message) => return reject(&message),
        };
        if self.team_content_only() {
            return reject("this board has no repository on this machine");
        }
        // Barred bindings refuse before the no-op reads, as the desk's
        // `SetWorkspace` does (T-683): `set_workspace` says so itself.
        if self.worktrees_barred {
            return reject(&self.barred_message("worktrees"));
        }
        let Some(t) = self.board.ticket(id) else { return reject("ticket unavailable") };
        if (t.workspace_strategy() == WorkspaceStrategy::Worktree) == worktree {
            return Reply::Edited { ticket: id.to_string() };
        }
        // The desk's own pick (`App::set_ticket_workspace`): a worktree, or
        // back to the board's default.
        let workspace = worktree.then_some(WorkspaceStrategy::Worktree);
        if let Response::Err { message } = self.set_workspace(id, workspace) {
            return reject(&message);
        }
        self.feed.board(by.actor(), "mesophon_set_workspace", Some(id));
        Reply::Edited { ticket: id.to_string() }
    }

    /// A ticket into the archive from the owner's phone (T-737), the desk's
    /// `a a`: `archive_ticket` as the person, so a ticket with a session
    /// awake, or an unticked box where its column asks for them all,
    /// refuses in the desk's words, and a landed worktree is reclaimed as
    /// at the desk. With `restore`, the desk's restore: back to the column
    /// it left. Asking for what already is writes nothing.
    fn control_archive(&mut self, by: &Principal, ticket: &str, restore: bool) -> Reply {
        let reject = |message: &str| Reply::Rejected { message: message.into() };
        let gone = || reject("ticket unavailable");
        let Ok(id) = ulid::Ulid::from_string(ticket) else { return gone() };
        let Some(archived) = self.board.ticket(id).map(|t| t.is_archived()) else {
            return gone();
        };
        if let Decision::Deny { reason } =
            authorize(by, &Action::ArchiveTicket, &Resource::Ticket { id })
        {
            return reject(&format!("denied: {reason}"));
        }
        if let Some(message) = self.team_viewer_refusal() {
            return reject(&message);
        }
        if archived != restore {
            return Reply::Edited { ticket: id.to_string() };
        }
        let (answer, rule) = if restore {
            (self.unarchive_ticket(id), "mesophon_unarchive_ticket")
        } else {
            (self.archive_ticket(id, by), "mesophon_archive_ticket")
        };
        if let Response::Err { message } = answer {
            return reject(&message);
        }
        self.feed.board(by.actor(), rule, Some(id));
        Reply::Edited { ticket: id.to_string() }
    }

    /// The ticket's agent parked from the owner's phone (T-1090), the desk's
    /// `x` on it: `sleep_one` as a deliberate park, so a working agent, or
    /// one waiting on a question, refuses in the desk's words, and a queued
    /// ask is dropped as at the desk. The session must be the one the
    /// phone's card shows; a parked one wakes through `Start`.
    fn control_park(&mut self, by: &Principal, ticket: &str, session: &str) -> Reply {
        let reject = |message: &str| Reply::Rejected { message: message.into() };
        let Some(id) = self.control_target(ticket, session) else {
            return reject("session changed; open the ticket again");
        };
        if let Decision::Deny { reason } =
            authorize(by, &Action::ParkAgent, &Resource::Session { id })
        {
            return reject(&format!("denied: {reason}"));
        }
        if let Some(message) = self.team_viewer_refusal() {
            return reject(&message);
        }
        if let Err(message) = self.sleep_one(id, false, Park::Deliberate) {
            return reject(&message);
        }
        self.feed.board(by.actor(), "mesophon_park_agent", ulid::Ulid::from_string(ticket).ok());
        self.persist_and_notify();
        Reply::Edited { ticket: ticket.into() }
    }

    /// The phone's key bar (T-1208): one named key, or one line typed, into
    /// the pane of the agent session the card names. `control_target` holds
    /// it to an agent with a live pane on that ticket, so a shell, a
    /// terminal or a session elsewhere is refused; and no key goes in under
    /// a delivery the daemon is still typing.
    fn control_keys(
        &mut self,
        by: &Principal,
        ticket: &str,
        session: &str,
        key: Option<api::PaneKey>,
        text: Option<String>,
    ) -> Reply {
        let reject = |message: &str| Reply::Rejected { message: message.into() };
        let Some(id) = self.control_target(ticket, session) else {
            return reject("the agent's pane is not open; open the ticket again");
        };
        if let Decision::Deny { reason } =
            authorize(by, &Action::PressKeys, &Resource::Session { id })
        {
            return reject(&format!("denied: {reason}"));
        }
        if let Some(message) = self.team_viewer_refusal() {
            return reject(&message);
        }
        // Words the daemon itself is still putting into this pane, on any
        // road (T-1218): a key between them and their Enter edits or sends
        // them half-typed.
        if let Some(message) = self.control_keys_owed(id) {
            return reject(message);
        }
        // A dialog the phone answers on a card right now is answered there
        // (T-1208): a key would pick an option the card never offers, "don't
        // ask again" among them. Every other dialog takes the keys (T-1218,
        // the person's decision): one with no card, a card expired or lost,
        // a session the daemon reads as `Unknown`. Away from the Mac the
        // keys are how a stuck agent gets going again, and they answer the
        // agent's own dialog, every option it offers included.
        if self.control_answers_here(id) {
            return reject("the agent waits on you: answer it on its card");
        }
        // After an Escape, nothing else for a while (T-1218, `ESCAPE_QUIET`):
        // the bytes that follow would read as one key with it.
        if self.control.escaped.get(&id).is_some_and(|at| at.elapsed() < ESCAPE_QUIET) {
            return reject("an Escape just went in: send the next key in a moment");
        }
        let sid = id.simple().to_string()[..16].to_string();
        let sent = match (key, text) {
            (Some(key), None) => {
                // Marked before tmux is asked, and again once it answered,
                // failed or not: the window runs from when the Escape could
                // last have reached the pane, however long tmux took (a
                // press that failed may still have reached it).
                let escape = key == api::PaneKey::Escape;
                if escape {
                    self.control.escaped.retain(|_, at| at.elapsed() < ESCAPE_QUIET);
                    self.control.escaped.insert(id, Instant::now());
                }
                let sent = self.backend.press_key(&sid, key.tmux());
                if escape {
                    self.control.escaped.insert(id, Instant::now());
                }
                sent
            }
            (None, Some(text)) => {
                let text = mesimon_core::text::scrub_text(&text);
                if text.is_empty() {
                    return reject("nothing to type");
                }
                if text.len() > api::KEYS_TEXT_MAX_BYTES {
                    return reject("too long for one line");
                }
                self.backend.send_text(&sid, &text)
            }
            _ => return reject("send one key or one line"),
        };
        if sent.is_err() {
            return reject("the pane did not take it");
        }
        self.feed.board(by.actor(), "mesophon_keys", ulid::Ulid::from_string(ticket).ok());
        Reply::Edited { ticket: ticket.into() }
    }

    /// The crown from the owner's phone (T-1182), the desk's `^o`:
    /// `crown_ticket` as at the desk, so a ticket whose agent the crown
    /// started, or a board whose columns are barred, refuses in the desk's
    /// words. Taking it off a ticket that does not wear it writes nothing,
    /// so a stale page never takes the crown from another ticket.
    fn control_crown(&mut self, by: &Principal, ticket: &str, on: bool) -> Reply {
        let reject = |message: &str| Reply::Rejected { message: message.into() };
        let id = match self.control_gate(by, ticket, &Action::CrownTicket) {
            Ok(id) => id,
            Err(message) => return reject(&message),
        };
        // A joined board has no sessions here for a crown to run (T-1613).
        if self.team_content_only() {
            return reject("this board has no repository on this machine");
        }
        if (self.board.crown == Some(id)) == on {
            return Reply::Edited { ticket: id.to_string() };
        }
        let (answer, rule) = if on {
            (self.crown_ticket(id), "mesophon_crown_ticket")
        } else {
            (self.uncrown(), "mesophon_uncrown")
        };
        if let Response::Err { message } = answer {
            return reject(&message);
        }
        self.feed.board(by.actor(), rule, Some(id));
        Reply::Edited { ticket: id.to_string() }
    }

    /// A ticket's workspace as the phone's board reads it (T-642): the TUI
    /// card's mark and whether Shift+Tab would take a change, none on a
    /// board with no repository here.
    fn control_workspace_of(&self, t: &Ticket) -> Option<api::Workspace> {
        if self.team_content_only() {
            return None;
        }
        let binding = self.worktrees.get(&t.id);
        let open = binding.is_none()
            && !self.board.sessions.iter().any(|s| s.ticket == t.id && s.state.has_pane());
        let item = binding.map(|b| self.worktree_item(&t.id, b));
        api::workspace(t.workspace_strategy(), open, item.as_ref())
    }

    fn control_mail(&mut self, items: Vec<control::MailItem>) {
        let Some(board) = self.control.stored.as_ref().map(|s| s.board) else { return };
        let more = !items.is_empty();
        let mut accepted = false;
        for item in items {
            let (answer, applied) = self.control_file_mail(board, item);
            accepted |= applied;
            self.control.send(answer);
        }
        if accepted {
            self.control_note_interactive();
        }
        if more {
            self.control_collect();
        }
    }

    /// Ask the relay for the board's next mail (T-497): only on a relay that
    /// keeps it, and only while this computer serves (T-1669, Astra round 6
    /// High #4), so mail never reaches a held computer's grants.
    fn control_collect(&mut self) {
        if !self.control.online || !self.control.mail || !self.control_serving() {
            return;
        }
        if let Some(board) = self.control.stored.as_ref().map(|s| s.board) {
            self.control.send(Wire::Collect { board });
        }
    }

    /// One envelope: opened with the grant it claims, filed at most once, and
    /// answered by a receipt only that grant's browser can open. A sender
    /// with no grant, or a letter that does not open, is dropped unanswered.
    /// Returns `(wire, accepted)` where `accepted` is true only when a freshly
    /// authenticated, non-replayed, non-rejected letter was applied.
    fn control_file_mail(&mut self, board: BoardId, item: control::MailItem) -> (Wire, bool) {
        let control::MailItem { device, envelope } = item;
        let id = envelope.id;
        let discard = Wire::Discard { device, id };
        let Some(grant) = self
            .control
            .stored
            .as_ref()
            .and_then(|s| s.grants.iter().find(|g| g.device == device))
            .cloned()
        else {
            return (discard, false);
        };
        if !self.control_granted(grant.id, device) {
            return (discard, false);
        }
        let Some(body) = self.control.keys.as_ref().and_then(|keys| {
            control::open_mail(board, grant.id, &envelope, keys, &grant.public).ok()
        }) else {
            return (discard, false);
        };
        let (reply, applied) = self.control_filed(&grant, id, body);
        let receipt = serde_json::to_value(&reply).ok().and_then(|body| {
            let keys = self.control.keys.as_ref()?;
            control::seal_receipt(board, grant.id, id, keys, &grant.public, body).ok()
        });
        match receipt {
            Some(receipt) => (Wire::Collected { device, receipt: Box::new(receipt) }, applied),
            None => (discard, false),
        }
    }

    /// File one opened envelope, or give the answer it already had. Written
    /// while its browser was away, it lands where it can: a column the board
    /// has since lost becomes the default one, and a tag it lost is dropped.
    fn control_filed(
        &mut self,
        grant: &Grant,
        id: ObjectId,
        body: serde_json::Value,
    ) -> (Reply, bool) {
        let letter = api::read_letter(body);
        if let Some(api::Letter::Note(note)) = letter {
            return self.control_filed_note(grant, id, note);
        }
        if let Some(api::Letter::Prompt(prompt)) = letter {
            return self.control_filed_prompt(grant, id, prompt);
        }
        let hex = id.to_hex();
        if let Some(t) = self.board.tickets.iter().find(|t| t.envelope.as_deref() == Some(&hex)) {
            return (
                Reply::Created {
                    ticket: t.id.to_string(),
                    key: t.short_key.clone(),
                    column: t.column.clone(),
                },
                false,
            );
        }
        if let Some(f) =
            self.control.stored.as_ref().and_then(|s| s.filed.iter().find(|f| f.envelope == id))
        {
            return (
                Reply::Created {
                    ticket: f.ticket.clone(),
                    key: f.key.clone(),
                    column: f.column.clone(),
                },
                false,
            );
        }
        let Some(api::Letter::Ticket(ticket)) = letter else {
            return (Reply::Rejected { message: "the ticket did not read".into() }, false);
        };
        let column = ticket.column.filter(|c| self.board.column(c).is_some());
        let tags: Vec<_> = ticket
            .tags
            .into_iter()
            .filter(|t| self.board.tag_def(t.group, &t.name).is_some())
            .collect();
        let by = Principal::Paired { device: grant.device.to_hex(), grant: grant.id.to_hex() };
        let reply = self.control_create(
            &by,
            ticket.title,
            ticket.description,
            column,
            &tags,
            Via::Mail(id),
        );
        let applied = matches!(reply, Reply::Created { .. });
        if let Reply::Created { ticket, key, column } = &reply {
            if let Some(mut s) = self.control.stored.clone() {
                s.filed.push(Filed {
                    envelope: id,
                    ticket: ticket.clone(),
                    key: key.clone(),
                    column: column.clone(),
                });
                let excess = s.filed.len().saturating_sub(FILED_KEEP);
                s.filed.drain(..excess);
                // The ticket itself already holds the envelope: a failed
                // save here costs only the replay guard, never a duplicate.
                let _ = self.control_save(&s);
                self.control.stored = Some(s);
            }
        }
        (reply, applied)
    }

    // ---- notes (T-532) ----------------------------------------------------

    /// A note edit written while the terminal was away, applied once. A
    /// replayed letter gets the answer it had; an edit whose words the note
    /// already holds was this letter, written before a crash cut its answer.
    fn control_filed_note(
        &mut self,
        grant: &Grant,
        id: ObjectId,
        note: api::MailNote,
    ) -> (Reply, bool) {
        if let Some(answer) = self.control_answered(id) {
            return (answer, false);
        }
        let by = Principal::Paired { device: grant.device.to_hex(), grant: grant.id.to_hex() };
        let already = self.control_note_body(&note.ticket, note.note.as_deref()).and_then(
            |(ticket, meta, text)| {
                (text == mesimon_core::board::sanitize_note(&note.text)).then(|| {
                    Reply::NoteWritten {
                        ticket: ticket.to_string(),
                        note: Some(meta.id.to_string()),
                        rev: meta.rev,
                    }
                })
            },
        );
        let (answer, applied) = match already {
            Some(answer) => (answer, false),
            None => {
                let answer = self.control_write_note(
                    &by,
                    &note.ticket,
                    note.note.as_deref(),
                    note.text,
                    note.rev,
                );
                let ok = !matches!(answer, Reply::Revoked | Reply::Rejected { .. });
                (answer, ok)
            }
        };
        // A failed save costs the replay guard only: an edit is answered
        // again by its words, a delete by the note being gone.
        self.control_keep_answer(id, &answer);
        (answer, applied)
    }

    /// The answer a note's or a prompt's letter already had, if any.
    fn control_answered(&self, id: ObjectId) -> Option<Reply> {
        let f = self.control.stored.as_ref()?.noted.iter().find(|f| f.envelope == id)?;
        Some(serde_json::from_value(f.answer.clone()).unwrap_or(Reply::delivery("unknown")))
    }

    /// Keep a letter's answer in the ring a replay is answered from.
    fn control_keep_answer(&mut self, id: ObjectId, answer: &Reply) {
        let Some(mut s) = self.control.stored.clone() else { return };
        let kept = serde_json::to_value(answer).unwrap_or_default();
        s.noted.push(NoteFiled { envelope: id, answer: kept });
        let excess = s.noted.len().saturating_sub(FILED_KEEP);
        s.noted.drain(..excess);
        let _ = self.control_save(&s);
        self.control.stored = Some(s);
    }

    // ---- prompts by mail (T-881) ------------------------------------------

    /// Words a phone wrote for a ticket's agent while the terminal was away:
    /// queued once, as the phone's Queue queues them, on the agent the
    /// ticket has now. A replayed letter gets the answer it had. The answer
    /// is kept before the queue is drained, so the words reach the pane
    /// only once the ring says so; a crash before that replays the letter,
    /// and a pane ask lives in memory alone, so nothing went twice.
    fn control_filed_prompt(
        &mut self,
        grant: &Grant,
        id: ObjectId,
        prompt: api::MailPrompt,
    ) -> (Reply, bool) {
        if let Some(answer) = self.control_answered(id) {
            return (answer, false);
        }
        let by = Principal::Paired { device: grant.device.to_hex(), grant: grant.id.to_hex() };
        let target = (prompt.ticket.as_str(), prompt.session.as_deref());
        let answer = self.control_mail_prompt(&by, target, prompt.text);
        self.control_keep_answer(id, &answer);
        let applied = !matches!(answer, Reply::Revoked | Reply::Rejected { .. });
        if let Reply::Delivery { .. } = answer {
            self.drain_queue();
            self.broadcast();
        }
        (answer, applied)
    }

    /// Words already going into the pane `id`: a launch's parked words, a
    /// steer, or a submit owed. A phone's prompt is not put beside them.
    fn prompt_going_in(&self, id: uuid::Uuid) -> bool {
        self.parked(id)
            || self.steering(id)
            || self.board.sessions.iter().any(|s| s.id == id && s.pending_submit)
    }

    /// Whose queued ask a new prompt for `ticket` replaces, for its receipt
    /// (T-568): the asking crown's key, `held`, or `you`.
    fn queued_replaced(&self, ticket: ulid::Ulid) -> Option<api::Replaced> {
        self.queued.iter().find(|q| q.ticket == ticket).map(|q| api::Replaced {
            by: q
                .by
                .and_then(|c| self.board.ticket(c))
                .map(|c| c.short_key.clone())
                .or_else(|| q.held.map(|_| "held".into()))
                .unwrap_or_else(|| "you".into()),
        })
    }

    /// The gates and the park for one mailed prompt, the words not yet sent.
    fn control_mail_prompt(
        &mut self,
        by: &Principal,
        (ticket, session): (&str, Option<&str>),
        text: String,
    ) -> Reply {
        let reject = |message: &str| Reply::Rejected { message: message.into() };
        let Some(ticket) = self.control_ticket(ticket) else {
            return reject("ticket unavailable");
        };
        let id = match mail_prompt_seat(&self.board, ticket, session) {
            Ok(id) => id,
            Err(message) => return reject(message),
        };
        if authorize(by, &Action::PromptExisting, &Resource::Session { id }).denied() {
            return Reply::Revoked;
        }
        if let Some(message) = self.team_viewer_refusal() {
            return reject(&message);
        }
        let text = match mesimon_core::command::sanitize_prompt(&text) {
            Ok(Some(text)) => text,
            Ok(None) => return reject("nothing to send"),
            Err(message) => return reject(&message),
        };
        // As the live Queue: words already going into the pane are not
        // replaced by a letter.
        if self.prompt_going_in(id) {
            return reject("a prompt is already going in to this agent");
        }
        let replaced = self.queued_replaced(ticket);
        self.forget_queued(ticket, "queued_ask_replaced", "mesophon", "person");
        if let Err(message) =
            self.park_ask(ticket, QueuedSeat::Pane(id), text, super::Asker::Person, false, false)
        {
            return reject(&message);
        }
        self.feed.board(by.actor(), "mesophon_prompt_mail", Some(ticket));
        Reply::Delivery { status: "queued".into(), reason: None, replaced }
    }

    /// One note's metadata and body as they stand, or `None`.
    fn control_note_body(
        &self,
        ticket: &str,
        note: Option<&str>,
    ) -> Option<(ulid::Ulid, mesimon_core::board::NoteMeta, String)> {
        let id = self.control_ticket(ticket)?;
        let note = ulid::Ulid::from_string(note?).ok()?;
        match self.read_note(id, note) {
            Response::Note { text, meta } => {
                Some((id, meta, mesimon_core::board::sanitize_note(&text)))
            }
            _ => None,
        }
    }

    /// Who wrote a note last, in the page's words: `you` at the desk, `agent`,
    /// a paired browser by the name it paired with, a teammate by theirs.
    pub(super) fn control_author(&self, meta: &mesimon_core::board::NoteMeta) -> String {
        let by = if meta.edited_by.is_empty() { &meta.created_by } else { &meta.edited_by };
        if by.starts_with("agent:") {
            mesimon_core::keymap::AGENT_WORD.into()
        } else if let Some(device) = by.strip_prefix("device:") {
            self.control
                .stored
                .as_ref()
                .and_then(|s| s.grants.iter().find(|g| g.device.to_hex() == device))
                .map_or_else(|| "phone".into(), |g| g.name.clone())
        } else if let Some(name) = by.strip_prefix("member:") {
            name.into()
        } else if by.starts_with("automation:") {
            "mesimon".into()
        } else {
            "you".into()
        }
    }

    pub(super) fn control_notes(&self, by: &Principal, ticket: &str) -> Reply {
        let Some(id) = self.control_ticket(ticket) else {
            return Reply::Rejected { message: "ticket unavailable".into() };
        };
        if authorize(by, &Action::Read, &Resource::Ticket { id }).denied() {
            return Reply::Revoked;
        }
        let Some(t) = self.board.ticket(id) else {
            return Reply::Rejected { message: "ticket unavailable".into() };
        };
        let mut crown_docs = Vec::new();
        if matches!(by, Principal::Paired { .. } | Principal::Local) && self.board.is_crowned(id) {
            for meta in self.crown_docs.metas() {
                crown_docs.push(api::NoteRow {
                    id: meta.scope.control_id().into(),
                    name: format!("♛ {}", meta.scope.rail_label()),
                    by: "you".into(),
                    at: meta.modified_ms.unwrap_or(0),
                    rev: meta.rev,
                    opens: None,
                });
            }
        }
        let notes: Vec<api::NoteRow> =
            t.notes.iter().map(|n| api::NoteRow::of(n, self.control_author(n))).collect();
        let description = t.description().and_then(|meta| match self.read_note(id, meta.id) {
            Response::Note { text, .. } => Some(mesimon_core::board::sanitize_note(&text)),
            _ => None,
        });
        let reply = Reply::Notes { ticket: ticket.into(), notes, description, crown_docs };
        // A ticket with very many notes goes without the description's
        // body, which the page then asks for alone, as any other note.
        if measure(&reply).is_some_and(|n| n > NOTES_DESCRIPTION_BUDGET) {
            if let Reply::Notes { ticket, notes, crown_docs, .. } = reply {
                return Reply::Notes { ticket, notes, description: None, crown_docs };
            }
        }
        reply
    }

    pub(super) fn control_note(&self, by: &Principal, ticket: &str, note: &str) -> Reply {
        let Some(id) = self.control_ticket(ticket) else {
            return Reply::Rejected { message: "ticket unavailable".into() };
        };
        if authorize(by, &Action::Read, &Resource::Ticket { id }).denied() {
            return Reply::Revoked;
        }
        if let Some(scope) = mesimon_core::command::CrownScope::from_control_id(note) {
            if !matches!(by, Principal::Paired { .. } | Principal::Local)
                || !self.board.is_crowned(id)
            {
                return Reply::Rejected { message: "the note is gone".into() };
            }
            return match self.crown_docs.body(scope) {
                Some((meta, text)) => Reply::Note {
                    ticket: ticket.into(),
                    note: api::NoteRow {
                        id: scope.control_id().into(),
                        name: format!("♛ {}", scope.rail_label()),
                        by: "you".into(),
                        at: meta.modified_ms.unwrap_or(0),
                        rev: meta.rev,
                        opens: None,
                    },
                    text: text.to_owned(),
                },
                None => Reply::Rejected { message: "the note is gone".into() },
            };
        }
        match self.control_note_body(ticket, Some(note)) {
            Some((_, meta, text)) => Reply::Note {
                ticket: ticket.into(),
                note: api::NoteRow::of(&meta, self.control_author(&meta)),
                text,
            },
            None => Reply::Rejected { message: "the note is gone".into() },
        }
    }

    /// The desk's note editor from a phone (T-532), with one rule more: an
    /// edit names the revision it was opened at, and a note that moved on
    /// since is answered with itself and left alone. The description stays:
    /// emptying it would make the next note the description.
    fn control_write_note(
        &mut self,
        by: &Principal,
        ticket: &str,
        note: Option<&str>,
        text: String,
        rev: Option<u64>,
    ) -> Reply {
        let reject = |message: &str| Reply::Rejected { message: message.into() };
        if note.and_then(mesimon_core::command::CrownScope::from_control_id).is_some() {
            return reject("CROWN.md is read-only in Remote Control");
        }
        let id = match self.control_gate(by, ticket, &Action::Annotate) {
            Ok(id) => id,
            Err(message) => return reject(&message),
        };
        let Some(t) = self.board.ticket(id) else { return reject("ticket unavailable") };
        let note = match note_gate(t, note, text.trim().is_empty(), rev) {
            Ok(note) => note,
            Err(gate) => return gate.reply(ticket, |meta| self.control_author(meta)),
        };
        let written = self.write_note(id, note, text, None, by);
        self.control_note_written(by, id, ticket, written)
    }

    /// One piece of a picture from a phone (T-629), staged under its grant
    /// the way the desk's is staged under its connection, so a reconnect
    /// mid-upload carries on. Asked as the note write it is for, or with no
    /// ticket as the filing whose description it is for (T-670); either way
    /// the gate that keeps it is the write that links it.
    #[allow(clippy::too_many_arguments)]
    fn control_upload(
        &mut self,
        by: &Principal,
        grant: BoardId,
        ticket: Option<&str>,
        file: Option<String>,
        restart: Option<ulid::Ulid>,
        upload: Option<&str>,
        offset: usize,
        data: &str,
        complete: bool,
    ) -> Reply {
        let reject = |message: &str| Reply::Rejected { message: message.into() };
        let decision = match ticket {
            Some(ticket) => {
                let Some(id) = self.control_ticket(ticket) else {
                    return reject("ticket unavailable");
                };
                authorize(by, &Action::Annotate, &Resource::Ticket { id })
            }
            None => {
                let Some(name) = self.board.landing_column() else {
                    return reject("no column on the board takes new tickets");
                };
                authorize(by, &Action::FileTicket, &Resource::Column { name })
            }
        };
        if let Decision::Deny { reason } = decision {
            return reject(&format!("denied: {reason}"));
        }
        if let Some(message) = self.team_viewer_refusal() {
            return reject(&message);
        }
        if data.len() > api::PICTURE_CHUNK_BYTES.div_ceil(3) * 4 {
            return reject("picture piece too large");
        }
        let upload = match upload.map(ulid::Ulid::from_string).transpose() {
            Ok(upload) => upload,
            Err(_) => return reject("unknown picture"),
        };
        let owner = crate::attachments::Owner::Grant(grant.to_hex());
        let file = match file {
            Some(name) => {
                let Some(id) = ticket.and_then(|key| self.control_ticket(key)) else {
                    return reject("a file needs a ticket");
                };
                if self.agent_tools_for(id) == mesimon_core::board::AgentTools::Off {
                    return reject("board tools are off for this ticket");
                }
                Some(mesimon_core::attachment::FileUpload { ticket: id, name })
            }
            None => None,
        };
        if let Some(previous) = restart {
            let Some(f) = &file else {
                return reject("only files can restart");
            };
            if offset != 0 || upload.is_some() {
                return reject("restart needs a first piece");
            }
            if let Err(e) = self.uploads.restart_file(&owner, previous, f) {
                return reject(&e.to_string());
            }
        }
        match self.uploads.chunk(&owner, file, upload, offset, data, complete) {
            Ok(upload) => Reply::Uploaded { upload: upload.to_string() },
            Err(e) => reject(&format!("{e:#}")),
        }
    }

    /// Words to an agent with pictures this phone uploaded (T-853): the
    /// pictures are kept with the ticket before `send` puts the words in
    /// front of it, and a refusal lets them go, uploads included, so a
    /// retry uploads afresh. With none, `send` alone.
    fn control_pictured(
        &mut self,
        grant: BoardId,
        ticket: &str,
        text: String,
        uploads: &[String],
        send: impl FnOnce(&mut Self, String) -> Reply,
    ) -> Reply {
        if uploads.is_empty() {
            return send(self, text);
        }
        self.grant_pictures(grant, uploads, |d, owner, ids| {
            let Ok(id) = ulid::Ulid::from_string(ticket) else {
                return Reply::Rejected { message: "invalid ticket".into() };
            };
            let refused = |r: &Reply| matches!(r, Reply::Rejected { .. } | Reply::Revoked);
            match d.with_pictures(owner, id, text, ids, send, refused) {
                Ok(reply) => reply,
                Err(message) => Reply::Rejected { message },
            }
        })
    }

    /// A note write that links pictures this phone uploaded (T-629): the
    /// same gates as `control_write_note`, then the desk's own save, which
    /// keeps the pictures only once the note that links them is written.
    /// A refusal lets the uploads go, and a retry uploads afresh; a stale
    /// answer keeps them for Save mine, inside the ten-minute idle rule.
    fn control_write_pictured(
        &mut self,
        by: &Principal,
        ticket: &str,
        note: Option<&str>,
        text: String,
        rev: Option<u64>,
        (grant, uploads): (BoardId, Vec<String>),
    ) -> Reply {
        self.grant_pictures(grant, &uploads, |d, owner, ids| {
            d.control_write_pictured_inner(by, ticket, note, text, rev, owner, ids)
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn control_write_pictured_inner(
        &mut self,
        by: &Principal,
        ticket: &str,
        note: Option<&str>,
        text: String,
        rev: Option<u64>,
        owner: &crate::attachments::Owner,
        ids: &[ulid::Ulid],
    ) -> Reply {
        let reject = |message: &str| Reply::Rejected { message: message.into() };
        if note.and_then(mesimon_core::command::CrownScope::from_control_id).is_some() {
            return reject("CROWN.md is read-only in Remote Control");
        }
        let id = match self.control_gate(by, ticket, &Action::Annotate) {
            Ok(id) => id,
            Err(message) => return reject(&message),
        };
        if text.trim().is_empty() {
            return reject("a note with pictures needs words");
        }
        if let Some(message) = mesimon_core::board::note_size_error(&text) {
            return reject(&message);
        }
        let Some(t) = self.board.ticket(id) else { return reject("ticket unavailable") };
        let note = match note_gate(t, note, false, rev) {
            Ok(note) => note,
            Err(gate) => return gate.reply(ticket, |meta| self.control_author(meta)),
        };
        let text = mesimon_core::board::sanitize_note(&text);
        let written = self.save_note_with_attachments(owner, id, note, text, ids.to_vec(), by);
        self.control_note_written(by, id, ticket, written)
    }

    /// The desk's second `^s` (T-532): mesimon's own sentence, naming the
    /// note, pasted to the ticket's awake agent. A prompt into a session the
    /// phone may already send, so it is authorized as one.
    fn control_tell_agent(&mut self, by: &Principal, ticket: &str, note: &str) -> Reply {
        let reject = |message: &str| Reply::Rejected { message: message.into() };
        let Some(id) = self.control_ticket(ticket) else {
            return reject("ticket unavailable");
        };
        let Some(note) = ulid::Ulid::from_string(note)
            .ok()
            .filter(|n| self.board.ticket(id).is_some_and(|t| t.note(*n).is_some()))
        else {
            return reject("the note is gone");
        };
        let Some(session) = self.prompt_target(id) else {
            return reject("no agent is awake on this ticket");
        };
        if authorize(by, &Action::PromptExisting, &Resource::Session { id: session }).denied() {
            return Reply::Revoked;
        }
        match self.note_to_agent(id, note) {
            Response::Ok => {
                self.feed.board(by.actor(), "mesophon_tell_agent", Some(id));
                Reply::delivery("submitted")
            }
            Response::Err { message } => reject(&message),
            other => reject(&format!("unexpected answer: {other:?}")),
        }
    }

    pub(super) fn control_board(&self) -> (Reply, Option<usize>) {
        self.board_snapshot_for(true, true, SeatView::None)
    }

    pub(super) fn control_board_for(&self, by: &Principal) -> (Reply, Option<usize>) {
        let paired_or_local = matches!(by, Principal::Paired { .. } | Principal::Local);
        let seat = match by {
            Principal::Paired { device, .. } => SeatView::Browser(DeviceId::parse(device)),
            _ => SeatView::None,
        };
        self.board_snapshot_for(true, paired_or_local, seat)
    }

    /// The board the shelf holds for paired browsers: the seat's facts on
    /// it, each grant's own pins filled in as it is sealed (T-1620).
    pub(super) fn shelf_board_snapshot(&self) -> (Reply, Option<usize>) {
        self.board_snapshot_for(false, true, SeatView::Shelf)
    }

    fn board_snapshot_for(
        &self,
        live: bool,
        include_crown_docs: bool,
        seat: SeatView,
    ) -> (Reply, Option<usize>) {
        let columns = self.board.sorted_columns();
        let mut allowed_tags: Vec<_> = self
            .board
            .tags
            .iter()
            .map(|t| api::TagOption { group: t.group, name: t.name.clone(), tint: t.step() })
            .collect();
        allowed_tags.sort_by_key(|t| t.group);
        let book = self.tier_book();
        let tiers = projected_tiers(&book);
        let order = self.queue_order();
        let compact_workspaces: HashSet<_> = columns
            .iter()
            .filter(|c| c.settings.refuses_new || c.settings.requires_merge || c.settings.reclaim)
            .map(|c| c.name.as_str())
            .collect();
        let mut reply = Reply::Board {
            tiers,
            title: self.team_joined_title().unwrap_or_else(|| {
                self.paths
                    .repo_root
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            }),
            columns: columns.iter().map(|c| c.name.clone()).collect(),
            default_column: self.board.landing_column(),
            column_descriptions: columns
                .iter()
                .filter_map(|c| Some((c.name.clone(), c.settings.description.clone()?)))
                .collect(),
            closed_columns: columns
                .iter()
                .filter(|c| c.settings.refuses_new)
                .map(|c| c.name.clone())
                .collect(),
            allowed_tags,
            // Board order, as the TUI draws it: a reorder moves a column's
            // `order`, not its place in the list.
            tickets: columns
                .iter()
                .flat_map(|c| self.board.column_tickets(&c.name))
                .map(|t| {
                    let mut row = self.control_ticket_row(t, &book, &order);
                    if !live {
                        for agent in card_agents(&mut row) {
                            agent.dialog = None;
                            agent.permission = None;
                            agent.promptable = false;
                        }
                    }
                    row
                })
                .collect(),
            // A phone's own tickets, once archived (T-665): no agent, no
            // queue, since an archived ticket has neither on the board.
            archived: sent_archived(&self.board).map(|t| self.control_card(t, &book)).collect(),
            omitted: 0,
            theme: self.worn_theme.clone(),
            has_crown_docs: include_crown_docs.then(|| self.crown_docs.has_docs()),
            read_only: self.team_viewer_refusal().is_some(),
            content_only: self.team_content_only(),
            peer_hosts: Vec::new(),
            team_board: None,
            host_device: None,
            host_name: None,
            revoked_hosts: Vec::new(),
        };
        self.control_seat_project(&mut reply, seat);
        // A transcript no live agent reads any more leaves the cache.
        let live: HashSet<&str> =
            self.board.sessions.iter().filter_map(|s| self.control_preview_path(s)).collect();
        self.control.words.borrow_mut().retain(|path, _| live.contains(path.as_str()));
        let bytes = self.fit_board(&mut reply, &compact_workspaces);
        (reply, bytes)
    }

    /// Shed previews and detail before any card. Count JSON bytes, measuring
    /// again only after a trim (T-688). Leave Questions intact or fetch them
    /// separately so the person can read every option and its description.
    fn fit_board(&self, reply: &mut Reply, compact_workspaces: &HashSet<&str>) -> Option<usize> {
        let mut bytes = measure(reply)?;
        let Reply::Board { tickets, .. } = reply else { return Some(bytes) };
        if bytes > BOARD_WORDS_BUDGET {
            let mut trimmed = false;
            for agent in tickets.iter_mut().flat_map(card_agents) {
                if agent.doing.is_some() || agent.said.is_some() || agent.live.is_some() {
                    (agent.doing, agent.said, agent.live) = (None, None, None);
                    trimmed = true;
                }
            }
            if trimmed {
                bytes = measure(reply)?;
            }
        }
        if bytes > BOARD_WORDS_BUDGET {
            let Reply::Board { archived, .. } = reply else { unreachable!() };
            if !archived.is_empty() {
                archived.clear();
                bytes = measure(reply)?;
            }
        }
        if bytes > BOARD_MAX_BYTES {
            bytes = trim_cards(reply, bytes, compact_hands)?;
        }
        if bytes > BOARD_MAX_BYTES {
            bytes = trim_cards(reply, bytes, |t| {
                compact_workspaces.contains(t.column.as_str()) && compact_workspace(t)
            })?;
        }
        if bytes > BOARD_MAX_BYTES {
            bytes = trim_cards(reply, bytes, compact_queue)?;
        }
        if bytes > BOARD_MAX_BYTES {
            bytes = trim_cards(reply, bytes, |t| {
                let plan = t.agent.as_ref().and_then(|a| self.short_board_plan(a));
                let stopped_plan = t.stopped.as_ref().and_then(|a| self.short_board_plan(a));
                if plan.is_none() && stopped_plan.is_none() {
                    return false;
                }
                mark_detail_omitted(t);
                if let (Some(a), Some(dialog)) = (&mut t.agent, plan) {
                    a.dialog = Some(dialog);
                }
                if let (Some(a), Some(dialog)) = (&mut t.stopped, stopped_plan) {
                    a.dialog = Some(dialog);
                }
                true
            })?;
        }
        let Reply::Board { tickets, omitted, .. } = reply else { unreachable!() };
        for t in tickets.iter_mut().rev() {
            if bytes <= BOARD_MAX_BYTES {
                break;
            }
            trim_permissions(t, &mut bytes)?;
        }
        for t in tickets.iter_mut().rev() {
            if bytes <= BOARD_MAX_BYTES {
                break;
            }
            if !card_agents(t).any(|a| a.dialog.is_some()) {
                continue;
            }
            let before = measure(t)?;
            mark_detail_omitted(t);
            for a in card_agents(t) {
                if a.dialog.take().is_some() {
                    a.dialog_omitted = true;
                    a.card_answers = Some(false);
                }
            }
            bytes = bytes - before + measure(t)?;
        }
        if bytes <= BOARD_MAX_BYTES {
            return Some(bytes);
        }
        // Leave room for the omitted count. Board order determines which
        // cards go first, regardless of whether they have an agent.
        while bytes + OMITTED_ROOM > BOARD_MAX_BYTES {
            let Some(card) = tickets.pop() else { break };
            bytes -= measure(&card)? + usize::from(!tickets.is_empty());
            *omitted += 1;
        }
        measure(reply)
    }

    fn short_board_plan(&self, agent: &api::Agent) -> Option<api::Dialog> {
        let dialog = agent.dialog.as_ref()?;
        if !matches!(dialog.content, api::DialogContent::Plan { .. })
            || measure(dialog)? <= PHONE_PLAN_CROWDED_BYTES
        {
            return None;
        }
        let id = uuid::Uuid::parse_str(&agent.session).ok()?;
        let whole = self.control.dialogs.get(&id)?;
        Some(phone_dialog_within(whole, PHONE_PLAN_CROWDED_BYTES))
    }

    /// A crown's setup proposal for the owner's phone (T-1573 S4): the
    /// board's words for each change, read only. Diffs are cut from their
    /// tails, longest first, until the answer fits; the rows never are.
    pub(super) fn control_proposal(
        &mut self,
        by: &Principal,
        ticket: &str,
        hand: &str,
    ) -> (Reply, Option<usize>) {
        let rejected = |message: &str| (Reply::Rejected { message: message.into() }, None);
        let Some(id) = self.control_ticket(ticket).filter(|id| self.board.ticket(*id).is_some())
        else {
            return rejected("ticket unavailable");
        };
        if authorize(by, &Action::Read, &Resource::Ticket { id }).denied() {
            return (Reply::Revoked, None);
        }
        let (revision, sheet) = match self.proposal_sheet(id, hand) {
            Ok(found) => found,
            Err(message) => return rejected(&message),
        };
        let mut reply = Reply::Proposal {
            ticket: id.to_string(),
            hand: hand.to_string(),
            revision,
            sheet: Box::new(sheet),
        };
        let mut bytes = measure(&reply);
        while bytes.is_none_or(|n| n > ANSWER_MAX_BYTES) {
            let Reply::Proposal { sheet, .. } = &mut reply else { unreachable!() };
            let Some(longest) = sheet.groups.iter_mut().max_by_key(|g| g.diff.len()) else { break };
            if longest.diff.is_empty() {
                break;
            }
            longest.diff.truncate(longest.diff.len() / 2);
            sheet.diff_truncated = true;
            bytes = measure(&reply);
        }
        (reply, bytes)
    }

    fn control_ticket_detail(&self, by: &Principal, ticket: &str) -> (Reply, Option<usize>) {
        let rejected = |message: &str| (Reply::Rejected { message: message.into() }, None);
        let Some(t) = self.control_ticket(ticket).and_then(|id| self.board.ticket(id)) else {
            return rejected("ticket unavailable");
        };
        if authorize(by, &Action::Read, &Resource::Ticket { id: t.id }).denied() {
            return (Reply::Revoked, None);
        }
        let mut row = self.control_ticket_row(t, &self.tier_book(), &self.queue_order());
        if matches!(by, Principal::Paired { .. }) {
            self.control_project_holder(&mut row);
        }
        // Of what the browser receives (T-1669, Carbon R4), as the board's.
        row.detail_stamp = ticket_detail_stamp(&row);
        for agent in card_agents(&mut row) {
            if agent
                .permission
                .as_ref()
                .is_some_and(|p| measure(p).is_some_and(|bytes| bytes > BOARD_MAX_BYTES))
            {
                omit_permission(agent);
            }
        }
        let mut reply = Reply::TicketDetail { ticket: Box::new(row) };
        let mut bytes = measure(&reply);
        if bytes.is_some_and(|n| n > BOARD_MAX_BYTES) {
            // Prioritize the full interaction over history and queued words.
            let Reply::TicketDetail { ticket } = &mut reply else { unreachable!() };
            if compact_hands(ticket) | compact_queue(ticket) {
                bytes = measure(&reply);
            }
        }
        if let Some(mut size) = bytes {
            if size > BOARD_MAX_BYTES {
                let Reply::TicketDetail { ticket } = &mut reply else { unreachable!() };
                bytes = trim_permissions(ticket, &mut size).map(|()| size);
            }
        }
        (reply, bytes)
    }

    fn control_ticket_row(
        &self,
        t: &Ticket,
        book: &mesimon_core::tier::Book<'_>,
        order: &[usize],
    ) -> api::Ticket {
        let mut row = self.control_card(t, book);
        let queued = self.queued.iter().find(|q| q.ticket == t.id);
        row.queued = queued.map(|q| q.text.clone());
        row.queue = queued.map(|q| self.control_queue(q, order));
        let agent = |s| self.control_agent(t, s, self.control_words(s));
        row.agent = self.board.live_agent(t.id).map(agent);
        // An older page sees an empty seat while a newer one offers Resume.
        row.stopped = self.board.dead_agent(t.id).map(agent);
        row.shell = projected_shell(&self.board, &self.terminals, &self.foregrounds, t.id);
        row
    }

    /// A ticket as a phone's card reads it, without its agent or its queued
    /// words, which only a ticket on the board has.
    fn control_card(&self, t: &Ticket, book: &mesimon_core::tier::Book<'_>) -> api::Ticket {
        let crowned = self.board.is_crowned(t.id);
        let crown_docs = if crowned { self.crown_docs.metas() } else { Vec::new() };
        api::Ticket {
            detail_omitted: false,
            detail_stamp: None,
            holder_device: None,
            holder_since_ms: None,
            file_tools_off: self.agent_tools_for(t.id) == mesimon_core::board::AgentTools::Off,
            id: t.id.to_string(),
            queued: None,
            queue: None,
            key: t.short_key.clone(),
            title: t.title.clone(),
            column: t.column.clone(),
            tags: projected_tags(&self.board, t),
            picked: projected_pickup(t),
            notes: u32::try_from(crown_docs.len() + t.notes.len()).unwrap_or(u32::MAX),
            noted: api::notes_stamp_with_crown(&crown_docs, &t.notes),
            crown: crowned,
            tier: Some(book.of_ticket(t.id).id),
            created: mesimon_core::board::stamp_secs(&t.created_at).map(|s| s * 1000),
            crowned: projected_crown_touch(
                &self.board,
                self.crown_touches.get(&t.id),
                mesimon_core::clock::now_ms(),
            ),
            workspace: self.control_workspace_of(t),
            agent: None,
            stopped: None,
            shell: None,
            hand: t.hand_reason().map(|reason| api::CardHand {
                reason: mesimon_core::text::scrub_text(reason),
                more: u32::try_from(t.hand_more()).unwrap_or(u32::MAX),
            }),
        }
    }

    /// One agent as a phone sees it: its state word and since when, its
    /// step and latest reply line, and a dialog or permission waiting on it.
    fn control_agent(
        &self,
        t: &Ticket,
        s: &SessionRecord,
        (doing, said, live): AgentWords,
    ) -> api::Agent {
        let hands = phone_hands(t, s);
        api::Agent {
            tier: Some(Self::launched_tier(s)),
            since: s.state_changed_at,
            doing,
            said,
            live,
            dialog: self.control_dialog_of(s).map(phone_dialog),
            dialog_omitted: false,
            pane_review: s.agy_pane_review(),
            trust: self.control_trust_of(s),
            startup_notice: s
                .on_agy_sign_in()
                .then(|| format!("{} ∙ open its pane", mesimon_core::board::AGY_SIGN_IN)),
            permission: self.control_permission_of(s.id).map(phone_permission),
            permission_omitted: false,
            permission_refusal: self
                .control
                .agy_calls
                .get(&s.id)
                .filter(|call| call.pending && call.tool == "run_command")
                .and_then(|call| agy_command(&call.input).err())
                .map(str::to_owned),
            session: s.id.to_string(),
            provider: match s.kind {
                SessionKind::Codex => "codex",
                SessionKind::Agy => "agy",
                SessionKind::Claude | SessionKind::Bash => "claude",
            }
            .into(),
            // A killed Codex seat not yet confirmed gone holds the ticket
            // (T-1218): neither a resume nor a start is offered on it.
            state: match s.state {
                _ if s.codex_stopping => "stopping",
                SessionState::Spawning => "starting",
                SessionState::Running => "working",
                SessionState::RequiresAction { .. } => "needs attention",
                SessionState::Idle { .. } => "idle",
                SessionState::Sleeping => "sleeping",
                SessionState::Exited { .. } => "exited",
                SessionState::Failed { .. } => "failed",
                SessionState::Throttled => "rate limited",
                SessionState::Unknown { .. } => "unknown",
            }
            .into(),
            promptable: self.control_target(&t.id.to_string(), &s.id.to_string()).is_some(),
            exit: agent_exit(s).filter(|_| !s.codex_stopping),
            card_answers: self.control_dialog_of(s).map(|d| dialog_card_answers(s.kind, d)),
            hand: phone_hand_of(t, s, &hands),
            hands,
        }
    }

    /// The dialog a phone draws for this agent: the hook stream's projection,
    /// while the agent is stopped on a question or a plan.
    fn control_dialog_of(&self, s: &SessionRecord) -> Option<&api::Dialog> {
        use mesimon_core::board::Reason;
        self.control.dialogs.get(&s.id).filter(|_| {
            matches!(
                s.state,
                SessionState::RequiresAction { reason: Reason::Question | Reason::Plan }
            )
        })
    }

    /// The folder trust dialog a phone offers to accept (T-844), while the
    /// agent still stands on it: its own field on the agent, never a
    /// `dialog` kind a browser from before would not know.
    fn control_trust_of(&self, s: &SessionRecord) -> Option<api::Trust> {
        use mesimon_core::board::Reason;
        if s.state != (SessionState::RequiresAction { reason: Reason::Trust }) {
            return None;
        }
        phone_trust(self.control.dialogs.get(&s.id)?)
    }

    /// The trust dialog projected on `id`'s seat (T-844), if one stands.
    fn trust_dialog(&self, id: uuid::Uuid) -> Option<&api::Dialog> {
        self.control
            .dialogs
            .get(&id)
            .filter(|d| matches!(d.content, api::DialogContent::Trust { .. }))
    }

    /// A folder trust dialog read off `id`'s pane (T-844), projected for the
    /// phone's card and the board's `w` while it stands, once per dialog:
    /// a request minted here, since no hook names one. `true` when new.
    pub(super) fn control_offer_trust(&mut self, id: uuid::Uuid, folder: Option<String>) -> bool {
        if self.trust_dialog(id).is_some() {
            return false;
        }
        let request = format!("trust-{}", uuid::Uuid::new_v4().simple());
        self.control
            .dialogs
            .insert(id, api::Dialog { request, content: api::DialogContent::Trust { folder } });
        self.control_changed();
        true
    }

    /// The trust dialog left `id`'s pane with no hook to say so (T-844):
    /// the projection goes. A delivery still walking it settles on its own
    /// (`state_changed`, or `answered` once the seat moved on).
    pub(super) fn control_drop_trust(&mut self, id: uuid::Uuid) -> bool {
        let trust = self.trust_dialog(id).is_some();
        if trust {
            self.control.dialogs.remove(&id);
            self.control_changed();
        }
        trust
    }

    /// Whether an accept is still walking `id`'s dialog (T-844): its
    /// projection stays until the delivery settles on it.
    pub(super) fn control_trust_walking(&self, id: uuid::Uuid) -> bool {
        self.control.dialog_deliveries.contains_key(&id)
    }

    /// The board's `w` (T-844): the trust dialog `ticket`'s agent stands on,
    /// accepted by the walk a phone's card asks for, with a feed line of its
    /// own and the card's state for a receipt. Refuses in words, and the
    /// dialog stays up for the person.
    pub(super) fn accept_trust(&mut self, ticket: ulid::Ulid) -> Response {
        use mesimon_core::board::Reason;
        let Some(rec) = self.board.pane_target(ticket) else {
            return Response::Err { message: "no live agent session on this ticket".into() };
        };
        if rec.state != (SessionState::RequiresAction { reason: Reason::Trust }) {
            return Response::Err { message: "no trust dialog waiting".into() };
        }
        let id = rec.id;
        let Some(dialog) = self.trust_dialog(id) else {
            return Response::Err { message: crate::trust_dialog::NOT_RECOGNISED.into() };
        };
        if self.control.dialog_deliveries.contains_key(&id) {
            return Response::Err { message: "already trusting the workspace".into() };
        }
        let request = dialog.request.clone();
        let (max_steps, walk) = walk_budget(dialog);
        self.control.dialog_deliveries.insert(
            id,
            DialogDelivery::new(
                Deliverer::Board,
                ticket,
                request,
                DeliveryAnswer::Dialog(api::DialogAnswer::Accept),
                (max_steps, walk),
            ),
        );
        self.feed.board("local", "trust_accept", Some(ticket));
        Response::Ok
    }

    /// The permission a phone draws for this session, until it expires.
    fn control_permission_of(&self, id: uuid::Uuid) -> Option<&api::Permission> {
        self.control
            .permissions
            .get(&id)
            .filter(|p| Instant::now() < p.deadline)
            .map(|p| &p.projection)
    }

    /// Does the phone draw a card it can answer for this session's stop
    /// (T-568): a permission, a plan, or one question with one choice?
    /// Then a send it refuses points at that card, not the pane.
    fn control_answers_here(&self, id: uuid::Uuid) -> bool {
        let Some(s) = self.board.sessions.iter().find(|s| s.id == id) else { return false };
        let answers = self.control_permission_of(id).is_some()
            || self.control_trust_of(s).is_some()
            || self.control_dialog_of(s).is_some_and(|d| dialog_card_answers(s.kind, d));
        if !answers {
            return false;
        }
        // Budgeting can leave this dialog (or its whole ticket) out. Keys
        // follow the same fitted reply the phone reads, not the full map.
        // control_agent computes card_answers directly, so this cannot
        // recurse through control_board.
        let (Reply::Board { tickets, .. }, _) = self.control_board() else { return false };
        let session = id.to_string();
        tickets.iter().filter_map(|t| t.agent.as_ref()).any(|a| {
            a.session == session
                && (a.permission.is_some()
                    || a.trust.is_some()
                    || (a.dialog.is_some() && a.card_answers == Some(true)))
        })
    }

    /// A phone's words on their way into this pane (T-568): a steer parked
    /// for its paste, or a delivery pasted and owed its Enter. A phone's ask
    /// still in the queue is not in flight: it waits for the turn to end,
    /// and a dialog's answer is what ends it.
    fn control_input_in_flight(&self, id: uuid::Uuid) -> bool {
        self.control.pending.contains_key(&id)
            && !self.queued.iter().any(|q| matches!(q.seat, QueuedSeat::Pane(s) if s == id))
    }

    /// Why a phone's key may not go into `id`'s pane yet (T-1218): input
    /// the daemon owes it on any road, whoever started it. A dialog's
    /// answer being walked, the phone's own words, anything `owed` holds
    /// (words parked for their paste, a mod fill not yet reported, an Enter
    /// still to press, a Codex steer, a paste waiting for its ack), a
    /// Codex submit not yet seen taken, and a start or resume whose first
    /// words are still on their way.
    fn control_keys_owed(&self, id: uuid::Uuid) -> Option<&'static str> {
        if self.control.dialog_deliveries.contains_key(&id) {
            return Some("an answer is still going in to the agent's dialog");
        }
        if self.control_input_in_flight(id) {
            return Some("your words are still going in to the agent");
        }
        let rec = self.board.sessions.iter().find(|s| s.id == id)?;
        if self.owed.contains_key(&id) || rec.pending_submit {
            return Some("words are still going in to the agent: send keys once they are in");
        }
        let ticket = rec.ticket;
        if self.control_starting(ticket) {
            return Some("the agent is still starting: send keys once it has its first words");
        }
        None
    }

    /// A start or resume of `ticket`'s agent is on its way: a phone's
    /// receipt still followed, a spawn waiting for its worktree, or a
    /// resume not yet run.
    fn control_starting(&self, ticket: ulid::Ulid) -> bool {
        self.control.starts.contains_key(&ticket)
            || self.pending_spawns.iter().any(|s| s.ticket == ticket && s.kind.is_agent())
            || self.pending_resumes.iter().any(|r| r.ticket == ticket)
    }

    /// A queued ask as a phone reads it (T-568): the board's own row
    /// (`pending_items`) in the phone's fields.
    fn control_queue(&self, q: &QueuedAsk, order: &[usize]) -> api::Queue {
        api::Queue {
            by: q.by.and_then(|c| self.board.ticket(c)).map(|c| c.short_key.clone()),
            sends: q.sends,
            held: q.held.map(str::to_string),
            waits: self.ask_waits_on(q.ticket, order),
            asking: self.ask_asking(q.ticket, order),
        }
    }

    /// Codex's normalized preview takes precedence over its native rollout.
    fn control_preview_path<'a>(&'a self, s: &'a SessionRecord) -> Option<&'a str> {
        s.agent_preview_path
            .as_deref()
            .or_else(|| self.codex_history_tail(s))
            .or(s.transcript_path.as_deref())
    }

    /// A live agent's step (while it works) and its latest reply's first
    /// line, from the transcript the TUI's card reads (T-497), and the words
    /// the mod heard that the file does not hold yet (T-1476). Re-read only
    /// when the file's length or mtime moved.
    fn control_words(&self, s: &SessionRecord) -> AgentWords {
        let Some(path) = self.control_preview_path(s) else { return (None, None, None) };
        let Ok(meta) = std::fs::metadata(path) else { return (None, None, None) };
        let mtime_ms = meta.modified().ok().and_then(mesimon_core::clock::epoch_ms).unwrap_or(0);
        let mut words = self.control.words.borrow_mut();
        let fresh = words.get(path).is_some_and(|w| w.len == meta.len() && w.mtime_ms == mtime_ms);
        if !fresh {
            let prior = words.get(path).map(|w| &w.read);
            let read = crate::agents::read_preview_after(s.kind, std::path::Path::new(path), prior)
                .unwrap_or_default();
            let preview = &read.preview;
            let doing = match preview.activity.as_ref() {
                Some(crate::agents::AgentActivity::Tool(step)) => api::step_line(step),
                Some(crate::agents::AgentActivity::Thinking) => Some("thinking".into()),
                None => None,
            };
            words.insert(path.to_string(), Words { len: meta.len(), mtime_ms, doing, read });
        }
        let w = &words[path];
        // A step is only news while the turn runs; a finished turn's
        // transcript still ends in the last tool it ran.
        let working = matches!(s.state, SessionState::Running);
        let said = w.read.preview.clone().with_said(s.said.as_ref()).text;
        // The live words are news while they lie over the file's (one rule,
        // `with_said`): the conversation shows them until the file's row does.
        let live = s
            .said
            .as_ref()
            .filter(|_| said != w.read.preview.text)
            .and_then(|heard| api::live_words(&heard.text));
        (w.doing.clone().filter(|_| working), said.as_deref().and_then(api::reply_line), live)
    }
    fn control_target(&self, ticket: &str, session: &str) -> Option<uuid::Uuid> {
        let ticket = ulid::Ulid::from_string(ticket).ok()?;
        let id = uuid::Uuid::parse_str(session).ok()?;
        let rec = self.board.pane_target(ticket)?;
        (rec.id == id && rec.kind.is_agent() && rec.state.has_pane() && !rec.observe_only())
            .then_some(id)
    }
    fn control_preview(&self, by: &Principal, ticket: &str, session: &str) -> Reply {
        let Some(id) = self.control_target(ticket, session) else {
            return Reply::Rejected { message: "session is no longer available".into() };
        };
        if authorize(by, &Action::Read, &Resource::Session { id }).denied() {
            return Reply::Revoked;
        }
        match self.pane_tail(id, 50) {
            Response::PaneTail { lines, cols } => {
                Reply::Preview { lines, cols: (cols > 0).then_some(cols) }
            }
            _ => Reply::Rejected { message: "preview unavailable".into() },
        }
    }
    /// A page of a session's transcript (T-626): any agent record of the
    /// ticket's, asleep or gone too, since the file outlives the pane. Read
    /// on its own thread; `None` when the read is on its way.
    fn control_transcript(
        &mut self,
        by: &Principal,
        asker: (&str, BoardId, u64),
        target: (&str, &str),
        ask: crate::agents::transcript::Ask,
        conversation: Option<String>,
    ) -> Option<Reply> {
        let (ticket, session) = target;
        let rec = ulid::Ulid::from_string(ticket)
            .ok()
            .zip(uuid::Uuid::parse_str(session).ok())
            .and_then(|(ticket, id)| {
                self.board
                    .sessions
                    .iter()
                    .find(|s| s.id == id && s.ticket == ticket && s.kind.is_agent())
            });
        let Some(rec) = rec else {
            return Some(Reply::Rejected { message: "session is no longer available".into() });
        };
        if authorize(by, &Action::Read, &Resource::Session { id: rec.id }).denied() {
            return Some(Reply::Revoked);
        }
        if self.control.reading >= READING_MAX {
            return Some(Reply::Rejected { message: "transcript busy; try again".into() });
        }
        self.control.reading += 1;
        let path = crate::cost::transcript_of(rec).map(|(p, _)| p);
        let (peer, grant, command) = (asker.0.to_string(), asker.1, asker.2);
        let (kind, session, tx) = (rec.kind, rec.id, self.control.tx.clone());
        let (ticket, acts_file) = (rec.ticket, self.paths.crown_acts_file());
        std::thread::spawn(move || {
            let reply = match path {
                Some(path) => {
                    crate::agents::read_transcript_reply(kind, &path, ask, conversation.as_deref())
                        .unwrap_or_else(|| Reply::Rejected {
                            message: "transcript unavailable".into(),
                        })
                }
                // Nothing written yet: an empty page, and the next ask reads on.
                None => Reply::Transcript {
                    conversation: String::new(),
                    rows: Vec::new(),
                    from: 0,
                    end: 0,
                    next_before: None,
                    acts: None,
                    answers: None,
                },
            };
            // The crown's acts on this ticket, or by it (T-1264): the page
            // says them beside the rows, as the ticket page does (T-1162).
            let acts = crate::crownacts::read(&acts_file)
                .into_iter()
                .filter(|a| a.ticket == ticket || a.crown == ticket)
                .collect();
            let read =
                Box::new(TranscriptRead { peer, grant, command, reply, ticket, session, acts });
            let _ = tx.send(Msg::TranscriptRead(read));
        });
        None
    }
    /// A transcript page landed (T-626): answered to the peer that asked,
    /// while its grant still stands. Not kept as a receipt: a read is asked
    /// again, and a page is the largest answer there is.
    pub(super) fn control_transcript_read(&mut self, read: TranscriptRead) {
        let TranscriptRead { peer, grant, command, mut reply, ticket, session, acts } = read;
        let peer = peer.as_str();
        self.control.reading = self.control.reading.saturating_sub(1);
        let Some(p) = self.control.peers.get(peer).filter(|p| p.grant == grant) else { return };
        // Sentences need the board (a ticket's key and title, a tier's
        // name), so they are said here, as the ticket page says them.
        if let Reply::Transcript { acts: said, answers, .. } = &mut reply {
            let lines =
                mesimon_core::crownact::lines_of(&self.board, &self.tier_book(), &acts, ticket);
            *said = Some(api::ActRow::page(&lines));
            // The person's answers it was sent (T-1610), read off the board
            // as the ticket page reads them (T-1607), as they stand now.
            let delivered = self.board.ticket(ticket).map_or_else(Vec::new, |t| {
                mesimon_core::person_hand::delivered_to(&t.open_hands, &t.closed_hands, session)
            });
            *answers = Some(api::AnswerRow::page(&delivered));
        }
        let reply = if self.control_granted(grant, p.device) { reply } else { Reply::Revoked };
        self.control.answer(peer, command, reply);
    }
    #[allow(clippy::too_many_arguments)]
    fn control_prompt(
        &mut self,
        by: &Principal,
        (grant, device, command): (BoardId, DeviceId, u64),
        target: (&str, &str),
        text: String,
        queued: bool,
        tier: Option<String>,
    ) -> Reply {
        let (ticket, session) = target;
        let Some(id) = self.control_target(ticket, session) else {
            return Reply::Rejected {
                message: "session changed; select a live agent again".into(),
            };
        };
        if authorize(by, &Action::PromptExisting, &Resource::Session { id }).denied() {
            return Reply::Revoked;
        }
        let text = match mesimon_core::command::sanitize_prompt(&text) {
            Ok(Some(text)) => text,
            Ok(None) => return Reply::Rejected { message: "nothing to send".into() },
            Err(message) => return Reply::Rejected { message },
        };
        let Ok(ticket) = ulid::Ulid::from_string(ticket) else {
            return Reply::Rejected { message: "invalid ticket".into() };
        };
        if self.prompt_going_in(id) {
            return Reply::Rejected {
                message: "a prompt is already waiting for this session".into(),
            };
        }
        // The composer's tier pick (T-643) lands first, as the desk ask
        // field's `^r` does: a pick the pane did not launch on is owed as a
        // switch, which is a relaunch at idle, so the words queue and ride
        // it (`deliver` relaunches an owed idle pane instead of pasting).
        if let Some(pick) = tier {
            if let Err(message) = self.apply_ticket_tier(ticket, Some(pick)) {
                return Reply::Rejected { message };
            }
            self.persist_sessions();
            self.broadcast();
        }
        let queued = queued || self.tier_owed(id);
        // A steer goes in now, and at a dialog a paste is the dialog's
        // answer (T-568): refused in the board's words, before anything
        // queued is touched. A queued prompt waits for the turn, as the
        // board's own does, and is held while a question stands (T-565).
        if !queued
            && self.pane_waits_on_you(id)
            && !self.board.session(id).is_some_and(|s| s.agy_pane_review())
        {
            return Reply::Rejected {
                message: api::answer_first(self.control_answers_here(id)).into(),
            };
        }
        // The ticket has one queued ask, and this prompt takes its place:
        // whose it was is said on the receipt (T-568), never dropped
        // silently. The crown's own `get_ticket` says so too.
        let replaced = self.queued_replaced(ticket);
        let pending =
            Pending { grant, device, command, ticket, pasted: false, send_now_receipt: None };
        let reply = if queued {
            self.forget_queued(ticket, "queued_ask_replaced", "mesophon", "person");
            self.control.pending.insert(id, pending);
            self.control_queue_prompt(grant, command, (ticket, id), text)
        } else {
            // A steer refused before any key leaves the ask it would have
            // replaced as it was (T-958), and says so with no `replaced`.
            self.ahead_of_queue(ticket, "queued_ask_replaced", "mesophon", |d| {
                d.control.pending.insert(id, pending);
                d.control_steer((grant, device, command), (ticket, id), &text)
            })
        };
        match reply {
            Reply::Delivery { status, reason, .. } => Reply::Delivery { status, reason, replaced },
            other => other,
        }
    }

    /// A phone's Queue: the words park as the board's queued ask, and go when
    /// the turn ends, or now when the agent is already idle.
    fn control_queue_prompt(
        &mut self,
        grant: BoardId,
        command: u64,
        target: (ulid::Ulid, uuid::Uuid),
        text: String,
    ) -> Reply {
        let (ticket, id) = target;
        if let Err(message) =
            self.park_ask(ticket, QueuedSeat::Pane(id), text, super::Asker::Person, false, false)
        {
            self.control_cancel(id);
            return Reply::Rejected { message };
        }
        self.drain_queue();
        self.broadcast();
        if self.queued.iter().any(|q| q.ticket == ticket) {
            Reply::delivery("queued")
        } else if self.parked(id) {
            Reply::delivery("awaiting_delivery")
        } else {
            self.control
                .receipts
                .get(&grant)
                .and_then(|r| r.get(&command))
                .cloned()
                .unwrap_or(Reply::delivery("unknown"))
        }
    }

    /// A phone's Steer: the words go into the pane now, mid-turn.
    fn control_steer(
        &mut self,
        by: (BoardId, DeviceId, u64),
        target: (ulid::Ulid, uuid::Uuid),
        text: &str,
    ) -> Reply {
        let ((grant, device, command), (ticket, id)) = (by, target);
        match self.paste_to_ticket(ticket, text, Ack::PROMPT) {
            Ok(()) => {
                // A Codex steer (T-845) is owed its runtime's count, as
                // parked words are their paste: the phone waits for either.
                let waiting = self.parked(id) || self.steering(id);
                if waiting {
                    // This composer supplies exactly the user's words, without
                    // any outstanding initial ticket prefill.
                    if let Some(rec) = self.board.sessions.iter_mut().find(|r| r.id == id) {
                        rec.pending_prefill = false;
                    }
                    self.control.pending.insert(
                        id,
                        Pending {
                            grant,
                            device,
                            command,
                            ticket,
                            pasted: false,
                            send_now_receipt: None,
                        },
                    );
                }
                if !waiting {
                    self.control_submitted(id);
                }
                self.feed.board(
                    &format!("device:{}", device.to_hex()),
                    "mesophon_prompt",
                    Some(ticket),
                );
                Reply::delivery(if waiting { "awaiting_delivery" } else { "submitted" })
            }
            // Refused before any key for a person at the pane (T-958): the
            // board knows nothing was sent, and the phone hears why in the
            // refusal word it already reads. Only the pending request this
            // attempt installed goes: an older prompt's owed entry, a due
            // paste and `pending_submit` were none of its making, and
            // `ahead_of_queue` puts back any older phone pending it took.
            Err(message) if self.refused_for_person == Some(id) => {
                self.control.pending.remove(&id);
                Reply::Rejected { message }
            }
            Err(_) => {
                self.control_cancel(id);
                Reply::delivery("unknown")
            }
        }
    }
    fn control_queue_action(
        &mut self,
        by: &Principal,
        ticket: &str,
        session: &str,
        send_now: Option<(BoardId, DeviceId, u64)>,
    ) -> Reply {
        let Some(id) = self.control_target(ticket, session) else {
            return Reply::Rejected {
                message: "session changed; select a live agent again".into(),
            };
        };
        if authorize(by, &Action::PromptExisting, &Resource::Session { id }).denied() {
            return Reply::Revoked;
        }
        let Some(q) = self.queued.iter().find(|q| matches!(q.seat, QueuedSeat::Pane(s) if s == id))
        else {
            return Reply::Rejected { message: "nothing queued on this session".into() };
        };
        let ticket = q.ticket;
        if let Some((grant, device, command)) = send_now {
            // `send_queued_ask` refuses it too; this says where to answer.
            if self.pane_waits_on_you(id)
                && !self.board.session(id).is_some_and(|s| s.agy_pane_review())
            {
                return Reply::Rejected {
                    message: api::answer_first(self.control_answers_here(id)).into(),
                };
            }
            if let Some(p) = self.control.pending.get_mut(&id) {
                p.send_now_receipt = Some((grant, device, command));
            } else {
                // A phone can send a locally queued prompt. Its deferred
                // native delivery must retain the phone's authorization too.
                self.control.pending.insert(
                    id,
                    Pending {
                        grant,
                        device,
                        command,
                        ticket,
                        pasted: false,
                        send_now_receipt: None,
                    },
                );
            }
            match self.send_queued_ask(ticket) {
                Response::Err { message } => Reply::Rejected { message },
                _ => {
                    let waiting = self.parked(id) || self.steering(id);
                    Reply::delivery(if waiting { "awaiting_delivery" } else { "submitted" })
                }
            }
        } else {
            let text = q.text.clone();
            self.drop_queued_ask(ticket);
            Reply::TakenBack { text }
        }
    }

    fn control_granted(&self, grant: BoardId, device: DeviceId) -> bool {
        self.control
            .stored
            .as_ref()
            .is_some_and(|s| s.grants.iter().any(|g| g.id == grant && g.device == device))
            && self.control.identity.is_some()
            && self
                .team
                .device
                .as_ref()
                .and_then(|d| d.credential.as_ref())
                .map(|c| hex::encode(&c.hash()))
                == self.control.identity
    }
    pub(super) fn control_delivery_principal(&self, id: uuid::Uuid) -> Option<Principal> {
        self.control
            .pending
            .get(&id)
            .map(|p| Principal::Paired { device: p.device.to_hex(), grant: p.grant.to_hex() })
    }
    /// A phone's words for `id` wait (T-1669, Astra round 6 High #4, Carbon
    /// R3): this computer's seat holds its Remote Control, so nothing a
    /// browser sent goes in until it serves again, after the seat's
    /// withdrawals. Kept, not cancelled: each dispatch road leaves its entry.
    pub(super) fn control_delivery_held(&self, id: uuid::Uuid) -> bool {
        self.control.pending.contains_key(&id) && !self.control_serving()
    }
    pub(super) fn control_delivery_allowed(&mut self, id: uuid::Uuid) -> bool {
        if let Some(p) = self.control.pending.get(&id).cloned() {
            // A Codex seat parked for its tier switch (T-643) has no pane
            // until its runtime stops and the wake follows: the words wait
            // as its `Wake` entry, and so does the phone's receipt.
            let switching = self.board.sessions.iter().any(|s| s.id == id && s.tier_wake);
            if !self.control_granted(p.grant, p.device)
                || p.send_now_receipt
                    .is_some_and(|(grant, device, _)| !self.control_granted(grant, device))
                || (!switching
                    && self.control_target(&p.ticket.to_string(), &id.to_string()) != Some(id))
            {
                self.control_cancel(id);
                return false;
            }
        }
        true
    }
    pub(super) fn control_pasted(&mut self, id: uuid::Uuid) {
        if let Some(p) = self.control.pending.get_mut(&id) {
            p.pasted = true;
        }
    }
    pub(super) fn control_submitted(&mut self, id: uuid::Uuid) {
        if let Some(p) = self.control.pending.remove(&id) {
            if let Some((grant, _, command)) = p.send_now_receipt {
                self.control.remember(grant, command, Reply::delivery("submitted"));
            }
            self.control.remember(p.grant, p.command, Reply::delivery("submitted"));
        }
    }
    /// The words a phone's delivery waited on never went in (T-987): a
    /// person's own prompt went first from the box they waited on.
    pub(super) fn control_unsent(&mut self, id: uuid::Uuid) {
        if let Some(p) = self.control.pending.remove(&id) {
            if let Some((grant, _, command)) = p.send_now_receipt {
                self.control.remember(grant, command, Reply::delivery("rejected"));
            }
            self.control.remember(p.grant, p.command, Reply::delivery("rejected"));
        }
    }
    pub(super) fn control_cancel(&mut self, id: uuid::Uuid) {
        self.control_cancel_kept(id);
    }

    /// `control_cancel`, keeping what it took (T-958): the phone's pending
    /// delivery, the receipts it overwrote as they were, and the pane's owed
    /// entry and due paste, so `control_restore` can put them back when the
    /// send that replaced a queued ask was refused before any key.
    pub(super) fn control_cancel_kept(&mut self, id: uuid::Uuid) -> Option<Cancelled> {
        let p = self.control.pending.remove(&id)?;
        self.queued.retain(|q| !matches!(q.seat, QueuedSeat::Pane(s) if s == id));
        let codex_due = self.codex_input_due.remove(&id);
        let pending_submit =
            self.board.sessions.iter().find(|s| s.id == id).is_some_and(|s| s.pending_submit);
        let owed = self.drop_owed(id);
        let word = if p.pasted { "unknown" } else { "rejected" };
        let mut receipts = Vec::new();
        let slots = p.send_now_receipt.map(|(grant, _, command)| (grant, command));
        for (grant, command) in slots.into_iter().chain([(p.grant, p.command)]) {
            let before = self.control.receipts.get(&grant).and_then(|r| r.get(&command)).cloned();
            receipts.push((grant, command, before));
            self.control.remember(grant, command, Reply::delivery(word));
        }
        Some(Cancelled { id, pending: p, receipts, owed, codex_due, pending_submit })
    }

    /// Put back what `control_cancel_kept` took (T-958), as it was.
    pub(super) fn control_restore(&mut self, c: Cancelled) {
        for (grant, command, before) in c.receipts.into_iter().rev() {
            let receipts = self.control.receipts.entry(grant).or_default();
            match before {
                Some(reply) => receipts.insert(command, reply),
                None => receipts.remove(&command),
            };
        }
        if let Some(due) = c.codex_due {
            self.codex_input_due.insert(c.id, due);
        }
        if let Some(owed) = c.owed {
            self.owed.entry(c.id).or_insert(owed);
        }
        if let Some(rec) = self.board.sessions.iter_mut().find(|s| s.id == c.id) {
            rec.pending_submit |= c.pending_submit;
        }
        self.control.pending.insert(c.id, c.pending);
    }
    fn control_revoke(&mut self, grant: BoardId) {
        // The agent started stays: it is the owner's, like one started at
        // the desk. Only the receipt goes.
        self.control.starts.retain(|_, w| w.grant != grant);
        let peers: Vec<_> = self
            .control
            .peers
            .iter()
            .filter(|(_, p)| p.grant == grant)
            .map(|(id, _)| id.clone())
            .collect();
        for peer in peers {
            self.control.answer(&peer, 0, Reply::Revoked);
            self.control.peers.remove(&peer);
            self.control.send(Wire::Close { peer });
        }
        // A pairing still waiting for its welcome goes too (T-1653).
        let waiting: Vec<String> = self
            .control
            .welcomes_waiting
            .iter()
            .filter(|w| w.state.grant == grant)
            .map(|w| w.peer.clone())
            .collect();
        self.control.welcomes_waiting.retain(|w| w.state.grant != grant);
        for peer in waiting {
            self.control.send(Wire::Close { peer });
        }
        let pending: Vec<_> = self
            .control
            .pending
            .iter()
            .filter(|(_, p)| {
                p.grant == grant || p.send_now_receipt.is_some_and(|(g, _, _)| g == grant)
            })
            .map(|(id, _)| *id)
            .collect();
        for id in pending {
            self.control_cancel(id);
        }
        self.uploads.discard_all(&crate::attachments::Owner::Grant(grant.to_hex()));
    }
    fn control_revoke_all(&mut self) {
        self.control.permissions.clear();
        let grants: Vec<_> = self
            .control
            .stored
            .as_ref()
            .map(|s| s.grants.iter().map(|g| g.id).collect())
            .unwrap_or_default();
        for grant in grants {
            self.control_revoke(grant);
        }
    }
}

/// Who a board answer's seat facts are for (T-1620).
#[derive(Clone, Copy)]
enum SeatView {
    /// Nobody: the desk, a teammate's daemon, a test.
    None,
    /// The shelf, read by every paired browser: each one's grants are
    /// filled in as its copy is sealed.
    Shelf,
    /// One paired browser, by device.
    Browser(Option<DeviceId>),
}

/// The seat's Remote Control (T-1620): the other computers of the person's
/// own seat reach the browsers this one paired, and a browser withdrawn
/// here is withdrawn there, asleep or not.
impl Daemon {
    /// The team board this board is, where it is the person's own seat's:
    /// this computer an owner of it. A teammate's board never is.
    ///
    /// Only once this computer is a verified owner of it and its link, if it
    /// claimed one, is complete (T-1631, A-M1): a claimant before the six
    /// characters certified it and its repository matched the board's
    /// projects no seat to a paired browser, binds no control board and
    /// withdraws nothing.
    /// Whether every other computer of this seat says, in its own entry of
    /// `hosts`, that it enforces the seat's rules (T-1665, Astra H1). One
    /// that says less (an older build) or nothing (never heard from) can
    /// serve a browser the seat withdrew: while there is one, no computer
    /// of the seat serves.
    fn control_seat_compatible_with(&self, hosts: &[SharedControlHost]) -> bool {
        self.seat_siblings().iter().all(|id| {
            hosts
                .iter()
                .any(|h| h.host == *id && h.reader >= mesimon_core::team::SEAT_CONTROL_READER)
        })
    }

    /// Whether this host serves its browsers now (T-1665): always off a
    /// seat of several computers; on one, only while every computer
    /// enforces the seat's rules and the seat's copy names this control
    /// board (Carbon R2), so a sibling's unpair reaches it.
    pub(super) fn control_serving(&self) -> bool {
        if self.control_seat_board().is_none() || self.seat_siblings().is_empty() {
            return true;
        }
        let want = self.control_advertise_key();
        self.control_seat_compatible_with(&self.control.seat.hosts)
            && want.is_some()
            && self.control.advertised == want
    }

    /// What the seat must name before this computer serves: its control
    /// board on this team board.
    fn control_advertise_key(&self) -> Option<(BoardId, BoardId)> {
        self.control.stored.as_ref().map(|s| s.board).zip(self.control_seat_board())
    }

    /// The team board changed under the Remote Control (Carbon review B1):
    /// an unshare, a leave or a new share. What the old seat said of its
    /// computers and the grants they held is not this seat's: its hosts and
    /// live grants go, and its naming of this control board. Every
    /// withdrawal, sweep, tombstone and acknowledgment stays.
    pub(super) fn control_seat_forget_board(&mut self) {
        self.control.advertised = None;
        self.control.mail_held.clear();
        let had = !self.control.seat.hosts.is_empty()
            || self.control.seat.peers.iter().any(|p| !p.revoked);
        self.control.seat.hosts.clear();
        self.control.seat.peers.retain(|p| p.revoked);
        // The old seat's binding is not this one's (T-1669, Carbon R2): its
        // board is named to no seat again until the relay binds it anew.
        let confirmed = self.control.stored.as_ref().is_some_and(|s| s.confirmed_team.is_some());
        if let Some(s) = self.control.stored.as_mut() {
            s.confirmed_team = None;
        }
        if let Some(r) = self.control.retired.filter(|r| r.team_board.is_some()) {
            let r = Retired { team_board: None, ..r };
            if self.control_retire(Some(r)).is_err() {
                self.control.error = Some("could not save Remote Control".into());
            }
        }
        if had || confirmed {
            if let Some(s) = self.control.stored.clone() {
                if self.control_save(&s).is_err() {
                    self.control.error = Some("could not save Remote Control".into());
                }
            }
            self.control_seat_persist();
        }
        self.control_recheck_serving();
    }

    /// Serving moved (T-1665): held, every browser is closed and the relay
    /// hears an empty list; served again, the list goes back.
    pub(super) fn control_recheck_serving(&mut self) {
        let serving = self.control_serving();
        if serving == self.control.serving {
            return;
        }
        self.control.serving = serving;
        if serving {
            if self.control.error.as_deref() == Some(SEAT_HELD) {
                self.control.error = None;
            }
        } else {
            let peers: Vec<String> = self.control.peers.keys().cloned().collect();
            for peer in peers {
                self.control.send(Wire::Close { peer });
            }
            for w in std::mem::take(&mut self.control.welcomes_waiting) {
                self.control.send(Wire::Close { peer: w.peer });
            }
            self.control.peers.clear();
            self.control.error = Some(SEAT_HELD.into());
        }
        self.control_publish();
        if serving {
            // Served again, after the seat's withdrawals were applied here
            // (T-1669, Astra round 6 High #4): after the list, the mail that
            // waited, each against the grants as they stand now, then the
            // relay's queue (`control_mail` asks for it after mail).
            let parked = std::mem::take(&mut self.control.mail_held);
            if parked.is_empty() {
                self.control_collect();
            } else {
                self.control_mail(parked);
            }
        }
        self.control_changed();
        self.broadcast();
    }

    /// The seat has this computer's own part of the Remote Control as it
    /// stands, naming its control board (T-1665, Carbon R2): its browsers
    /// may be served. Kept while the control board is the same.
    pub(super) fn control_note_advertised(&mut self) {
        let Some(want) = self.control_advertise_key() else { return };
        if self.control.advertised == Some(want) {
            return;
        }
        let board = want.0;
        let Some(me) = self.control_host_public().map(|p| p.id().to_hex()) else { return };
        let snapshot = self.control_seat_snapshot();
        let names =
            snapshot.hosts.iter().any(|h| h.host == me && h.control_board == board.to_hex());
        if names && self.seat_control_told(&snapshot) {
            self.control.advertised = Some(want);
            self.control_recheck_serving();
        }
    }

    fn control_seat_board(&self) -> Option<BoardId> {
        let me = self.team.device.as_ref()?.keys()?.id();
        self.team_state()
            .filter(|s| {
                s.is_owner()
                    && s.is_seat_owner(&me)
                    && s.link_sas.is_none()
                    && s.awaiting_repo.as_ref().is_none_or(|a| a.matched)
            })
            .and_then(|s| s.team_board_id())
    }

    /// This host's keys, as its Remote Control welcomes a browser with them.
    fn control_host_public(&self) -> Option<DevicePublic> {
        let keys = self.control.keys.as_ref().map(|k| k.public());
        keys.or_else(|| self.team.device.as_ref()?.keys().map(|k| k.public()))
            .filter(|p| self.control.stored.as_ref().is_none_or(|s| s.host == p.id()))
    }

    /// Another computer of this computer's own seat, with the keys its
    /// owner chain certifies: the only keys a sibling's entry may carry.
    fn control_sibling(&self, host: &str) -> Option<DevicePublic> {
        let state = self.team_state()?;
        let id = DeviceId::parse(host)?;
        if Some(id) == self.control_host_public().map(|p| p.id()) {
            return None;
        }
        state
            .is_attested_same_seat(&id)
            .then(|| state.verified_owners.get(&id.to_hex()).copied())?
    }

    /// This host's side of the seat's Remote Control, with what it knows
    /// of the others': what the seat-control object is written from.
    pub(crate) fn control_seat_snapshot(&self) -> SharedSeatControl {
        // What a pairing here saw, of the seat's current computers alone
        // (Carbon B3).
        let computers = self.control_seat_computers();
        let mut hosts = Vec::new();
        let mut peers: Vec<SharedControlPeer> =
            self.control.seat.peers.iter().filter(|p| p.revoked).cloned().collect();
        let public = self.control_host_public();
        let reader = mesimon_core::team::SEAT_CONTROL_READER;
        if let (Some(s), Some(public)) = (&self.control.stored, public.as_ref()) {
            // The control board is the seat's to know only once the relay
            // took it bound to the team board (T-1631, A-H6): a sibling's
            // withdrawal from it is refused until then. Its browsers are
            // listed only while served (T-1665); the grants it holds always
            // are, so the seat keeps them (Carbon R6).
            let bound =
                self.control_seat_board().is_some_and(|t| self.control.bound == Some((s.board, t)));
            // Named while the relay keeps it bound to this seat's board, a
            // lost connection or a restart included (T-1669, Astra round 6
            // High #1): a sibling's withdrawal must still reach its shelves.
            let named =
                bound || self.control_seat_board().is_some_and(|t| s.confirmed_team == Some(t));
            let mut browsers: Vec<String> = if bound && self.control_serving() {
                s.grants.iter().map(|g| g.device.to_hex()).collect()
            } else {
                Vec::new()
            };
            browsers.sort();
            browsers.dedup();
            let mut grants: Vec<String> = s.grants.iter().map(|g| g.id.to_hex()).collect();
            grants.sort();
            grants.dedup();
            if self.control_seat_board().is_some() {
                hosts.push(SharedControlHost {
                    host: s.host.to_hex(),
                    control_board: if named { s.board.to_hex() } else { String::new() },
                    browsers,
                    host_sign: Some(hex::encode(&public.sign)),
                    host_kex: Some(hex::encode(&public.kex)),
                    // What this computer enforces durably (T-1653, A-H5),
                    // never what memory alone holds.
                    applied: Some(self.control.seat.acked.clone()),
                    reader,
                    grants,
                });
            }
            for g in &s.grants {
                let grant = g.id.to_hex();
                if !peers.iter().any(|p| p.grant == grant) {
                    peers.push(SharedControlPeer {
                        device: g.device.to_hex(),
                        name: g.name.clone(),
                        sign: hex::encode(&g.public.sign),
                        kex: hex::encode(&g.public.kex),
                        grant,
                        revoked: false,
                        at_ms: g.paired_ms,
                        revocation_gen: g.revocation_gen,
                        seen: computers
                            .as_ref()
                            .map(|c| {
                                g.seen
                                    .iter()
                                    .filter(|(k, _)| c.contains(*k))
                                    .map(|(k, v)| (k.clone(), *v))
                                    .collect()
                            })
                            .unwrap_or_else(|| g.seen.clone()),
                        by: String::new(),
                    });
                }
            }
        } else if let (Some(public), Some(team)) = (public.as_ref(), self.control_seat_board()) {
            // Remote Control off here (T-1665): a computer holding no grant
            // still says what it enforces, so the seat lets go what it has
            // and serves with it. A board disabled before the relay took its
            // empty list is still named (T-1669): its shelves are there.
            let retiring = self
                .control
                .retired
                .filter(|r| r.host == public.id() && r.team_board == Some(team))
                .map(|r| r.board.to_hex());
            hosts.push(SharedControlHost {
                host: public.id().to_hex(),
                control_board: retiring.unwrap_or_default(),
                browsers: Vec::new(),
                host_sign: Some(hex::encode(&public.sign)),
                host_kex: Some(hex::encode(&public.kex)),
                applied: Some(self.control.seat.acked.clone()),
                reader,
                grants: Vec::new(),
            });
        }
        let me = public.map(|p| p.id().to_hex());
        let sibling = |h: &&SharedControlHost| {
            Some(&h.host) != me.as_ref() && self.control_sibling(&h.host).is_some()
        };
        hosts.extend(self.control.seat.hosts.iter().filter(sibling).cloned());
        // Only a grant some computer holds travels (T-1665, Astra M3).
        let held: HashSet<&str> =
            hosts.iter().flat_map(|h| h.grants.iter().map(String::as_str)).collect();
        for p in &self.control.seat.peers {
            if !peers.iter().any(|q| q.grant == p.grant)
                && (p.revoked || held.contains(p.grant.as_str()))
            {
                peers.push(p.clone());
            }
        }
        SharedSeatControl {
            hosts,
            peers,
            // No number crosses the wire (T-1665, Astra H1): a reader that
            // decides by one is held, not answered.
            revoked_gens: BTreeMap::new(),
            revoked_buckets: BTreeMap::new(),
            withdrawals: self.control.seat.withdrawals.clone(),
            sweeps: self.control.seat.sweeps.clone(),
        }
    }

    /// Take the seat's Remote Control as a verified seat-control object
    /// says it (its author one of this computer's own seat): each sibling's
    /// board, with its chain-certified keys; each browser a sibling paired,
    /// registered here under its grant so it connects with no second code;
    /// each one withdrawn, withdrawn here too. A browser this host paired
    /// itself keeps its own grant.
    ///
    /// False when what it took could not be saved (T-1631, A-H4): nothing
    /// of it is kept, and the record is the seat sync's to take again.
    #[must_use]
    pub(crate) fn control_apply_seat_control(&mut self, incoming: &SharedSeatControl) -> bool {
        if self.control_seat_board().is_none() {
            return true;
        }
        let me = self.control_host_public().map(|p| p.id());
        // Only the seat's current computers are named (Carbon B3).
        let computers = self.control_seat_computers();
        let ours = |by: &BTreeMap<String, u64>| -> BTreeMap<String, u64> {
            let keep = |k: &String| computers.as_ref().is_none_or(|c| c.contains(k));
            by.iter().filter(|(k, _)| keep(k)).map(|(k, g)| (k.clone(), *g)).collect()
        };
        let mut hosts: Vec<SharedControlHost> = Vec::new();
        for h in &incoming.hosts {
            let Some(public) = self.control_sibling(&h.host) else { continue };
            let said = |k: &Option<String>, want: &[u8; 32]| {
                k.as_deref().is_none_or(|k| hex::decode::<32>(k).is_some_and(|k| k == *want))
            };
            // A computer with no control board bound (Remote Control off,
            // or not yet taken by the relay) still says what it enforces
            // (T-1665): an entry with no board, read for that alone.
            let reader_only =
                h.control_board.is_empty() && h.reader >= mesimon_core::team::SEAT_CONTROL_READER;
            if (!reader_only && BoardId::parse(&h.control_board).is_none())
                || !said(&h.host_sign, &public.sign)
                || !said(&h.host_kex, &public.kex)
                || hosts.iter().any(|o| o.host == h.host)
            {
                continue;
            }
            let ids = |v: &[String], parse: fn(&str) -> Option<String>| -> Vec<String> {
                let mut out: Vec<String> = v.iter().filter_map(|b| parse(b)).collect();
                out.sort();
                out.dedup();
                out.truncate(32);
                out
            };
            let browsers = if reader_only {
                Vec::new()
            } else {
                ids(&h.browsers, |b| DeviceId::parse(b).map(|b| b.to_hex()))
            };
            hosts.push(SharedControlHost {
                host: h.host.clone(),
                control_board: if reader_only { String::new() } else { h.control_board.clone() },
                browsers,
                host_sign: Some(hex::encode(&public.sign)),
                host_kex: Some(hex::encode(&public.kex)),
                applied: h.applied.as_ref().map(ours),
                reader: h.reader,
                grants: ids(&h.grants, |g| BoardId::parse(g).map(|g| g.to_hex())),
            });
        }
        // A sibling the incoming copy leaves out is kept as last read (T-1621
        // review): a third computer that wrote before it read the seat must
        // not drop a closed-lid sibling's board and pins.
        for h in &self.control.seat.hosts {
            if Some(&h.host) != me.map(|m| m.to_hex()).as_ref()
                && !hosts.iter().any(|o| o.host == h.host)
                && self.control_sibling(&h.host).is_some()
            {
                hosts.push(h.clone());
            }
        }
        // Withdrawn first, the incoming before the remembered. Each
        // withdrawal raises its browser's revocation generation (T-1631),
        // which outlives the capped list of tombstones and no clock moves;
        // the incoming copy's generations are taken whole, never lowered.
        // Every field kept but the hosts and peers this copy rebuilds: a
        // field left out here is lost on every pull (`done`, Carbon B2).
        let mut cache =
            SeatCache { hosts: Vec::new(), peers: Vec::new(), ..self.control.seat.clone() };
        // Every withdrawal by its maker first (T-1653, A-H4): the incoming
        // copy's, then each tombstone naming who withdrew it. Merging only
        // adds: an entry leaves this copy by this computer's own compaction.
        for (device, by_host) in &incoming.withdrawals {
            let Some(device) = DeviceId::parse(device) else { continue };
            for (by, gen) in by_host {
                if let Some(by) = DeviceId::parse(by) {
                    cache.withdraw_by(&device.to_hex(), &by.to_hex(), *gen);
                }
            }
        }
        let tombs = incoming.peers.iter().chain(self.control.seat.peers.iter());
        for p in tombs.filter(|p| p.revoked && p.revocation_gen > 0) {
            if let (Some(device), Some(by)) = (DeviceId::parse(&p.device), DeviceId::parse(&p.by)) {
                cache.withdraw_by(&device.to_hex(), &by.to_hex(), p.revocation_gen);
            }
        }
        // Each maker's sweep (T-1665): taken, so a pairing here saw it.
        for (by, gen) in &incoming.sweeps {
            if let Some(by) = DeviceId::parse(by) {
                cache.take_sweep(&by.to_hex(), *gen);
            }
        }
        // No number is read from a copy (T-1665, Astra H1): a copy that
        // decides by one was refused before it got here.
        // A withdrawal from a build before the generations carries none
        // (T-1636, A-H5): it becomes a barrier for its whole browser, one
        // past every generation known here or in the incoming copy, so no
        // other grant of that browser counts until it is paired again. Its
        // tombstone keeps that generation, so taking it again moves nothing.
        let legacy_barrier = incoming
            .peers
            .iter()
            .map(|p| p.revocation_gen)
            .chain([self.control_next_gen().saturating_sub(1), cache.max_gen()])
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let mut peers: Vec<SharedControlPeer> = Vec::new();
        let mut withdraw: Vec<BoardId> = Vec::new();
        let olds = self.control.seat.peers.iter().filter(|p| p.revoked);
        for p in incoming.peers.iter().filter(|p| p.revoked).chain(olds) {
            let (Some(device), Some(grant)) =
                (DeviceId::parse(&p.device), BoardId::parse(&p.grant))
            else {
                continue;
            };
            let hexed = device.to_hex();
            cache.withdraw(&hexed, p.at_ms);
            // Taken before: its kept tombstone's generation, or (its
            // tombstone rolled off) a barrier already standing for a
            // withdrawal no later than the watermark held for the browser.
            let seen = || {
                let kept = self.control.seat.peers.iter().find(|q| {
                    q.revoked && q.grant == p.grant && q.device == hexed && q.revocation_gen > 0
                });
                kept.map(|q| q.revocation_gen).or_else(|| {
                    let barrier = self.control.seat.revoked_gen(&hexed);
                    let watermark = self.control.seat.withdrawn.get(&hexed);
                    (barrier > 0 && watermark.is_some_and(|w| p.at_ms <= *w)).then_some(barrier)
                })
            };
            let gen = if p.revocation_gen > 0 {
                p.revocation_gen
            } else {
                seen().unwrap_or(legacy_barrier)
            };
            // Named by its maker, it was taken above (T-1653). An older
            // build echoes the same tombstone with no maker (Carbon B1): the
            // one kept here or in the copy, or else the named withdrawal of
            // that browser at that generation, names it, so it stays named
            // and its maker's acknowledgment lets it go. One nothing names
            // decides by its number, unless a named withdrawal already
            // reaches that far.
            // A maker no longer of the seat decides by its number too
            // (Carbon B3).
            // A maker no longer of the seat: its withdrawal was taken above
            // and is re-issued by this computer (T-1665, Astra H2), and the
            // tombstone keeps naming its grant alone.
            let by = DeviceId::parse(&p.by)
                .filter(|_| p.revocation_gen > 0)
                .or_else(|| {
                    let named =
                        self.control.seat.peers.iter().chain(incoming.peers.iter()).find(|q| {
                            q.revoked
                                && q.grant == p.grant
                                && q.device == hexed
                                && q.revocation_gen == gen
                        });
                    let named = named.and_then(|q| DeviceId::parse(&q.by));
                    named.or_else(|| {
                        let at = cache.withdrawals.get(&hexed)?.iter().find(|(_, g)| **g == gen);
                        at.filter(|_| p.revocation_gen > 0).and_then(|(b, _)| DeviceId::parse(b))
                    })
                })
                .map(|b| b.to_hex())
                .filter(|b| computers.as_ref().is_none_or(|c| c.contains(b)));
            // Only a tombstone from before the generations seeds a local
            // number (Carbon R3): a departed maker's nameless one does not.
            if by.is_none() && p.revocation_gen == 0 && cache.named_gen(&hexed) < gen {
                cache.revoke_gen(&hexed, gen);
            }
            if peers.iter().any(|q| q.grant == p.grant) || peers.len() >= WITHDRAWN_KEEP {
                continue;
            }
            peers.push(SharedControlPeer {
                device: hexed,
                grant: grant.to_hex(),
                revoked: true,
                at_ms: p.at_ms,
                revocation_gen: gen,
                by: by.unwrap_or_default(),
                ..Default::default()
            });
        }
        // What every computer enforces is let go, and the bounds applied,
        // only now that the copy is merged (Carbon B2); a departed maker's
        // withdrawals re-issued (T-1665).
        self.control_seat_bound(&mut cache, &hosts);
        // The tombstones as this copy keeps them judge the grants with it.
        cache.peers = peers.clone();
        // A grant here goes with a tombstone naming it, and with any
        // withdrawal of its browser its pairing did not see (one the
        // withdrawing computer never saw), by generation alone.
        if let Some(s) = self.control.stored.as_ref() {
            for g in &s.grants {
                let named =
                    peers.iter().any(|p| p.grant == g.id.to_hex() && p.device == g.device.to_hex());
                if named || !cache.admits(&g.device.to_hex(), g.revocation_gen, &g.seen) {
                    withdraw.push(g.id);
                }
            }
        }
        let listed: HashSet<&str> =
            hosts.iter().flat_map(|h| h.browsers.iter().map(String::as_str)).collect();
        // Only a grant some computer of the seat holds is kept (T-1665,
        // Astra M3): this one's, or one a sibling's entry names.
        let mut held: HashSet<String> =
            hosts.iter().flat_map(|h| h.grants.iter().cloned()).collect();
        held.extend(
            self.control.stored.iter().flat_map(|s| s.grants.iter().map(|g| g.id.to_hex())),
        );
        // Nothing is adopted while the seat holds its Remote Control.
        let serving = self.control_seat_compatible_with(&hosts);
        let mut adopt: Vec<Grant> = Vec::new();
        let kept = self.control.seat.peers.iter().filter(|p| !p.revoked);
        for p in incoming.peers.iter().filter(|p| !p.revoked).chain(kept) {
            let (Some(device), Some(grant)) =
                (DeviceId::parse(&p.device), BoardId::parse(&p.grant))
            else {
                continue;
            };
            let (Some(sign), Some(kex)) = (hex::decode::<32>(&p.sign), hex::decode::<32>(&p.kex))
            else {
                continue;
            };
            let public = DevicePublic { sign, kex };
            if public.id() != device
                || Some(device) == me
                || !held.contains(&grant.to_hex())
                || peers.iter().any(|q| q.grant == grant.to_hex())
                || !cache.admits(&device.to_hex(), p.revocation_gen, &p.seen)
            {
                continue;
            }
            let name: String = mesimon_core::text::scrub_text(&p.name).chars().take(64).collect();
            peers.push(SharedControlPeer {
                device: device.to_hex(),
                name: name.clone(),
                sign: hex::encode(&sign),
                kex: hex::encode(&kex),
                grant: grant.to_hex(),
                revoked: false,
                at_ms: p.at_ms,
                revocation_gen: p.revocation_gen,
                seen: ours(&p.seen),
                by: String::new(),
            });
            // Adopted only where a host of the seat lists the browser.
            if !serving || !listed.contains(device.to_hex().as_str()) {
                continue;
            }
            adopt.push(Grant {
                id: grant,
                device,
                public,
                name,
                paired_ms: p.at_ms,
                revocation_gen: p.revocation_gen,
                seen: ours(&p.seen),
            });
        }
        let seat = SeatCache { hosts, peers, ..cache };
        let withdrawn_devices: Vec<DeviceId> = self
            .control
            .stored
            .iter()
            .flat_map(|s| s.grants.iter())
            .filter(|g| withdraw.contains(&g.id))
            .map(|g| g.device)
            .collect();
        let mut stored = self.control.stored.clone();
        let mut added = false;
        if let Some(s) = stored.as_mut() {
            s.grants.retain(|g| !withdraw.contains(&g.id));
            for g in adopt {
                if s.grants.len() < 32
                    && !s.grants.iter().any(|o| o.id == g.id || o.device == g.device)
                {
                    s.grants.push(g);
                    added = true;
                }
            }
        }
        // Nothing new, and both stores already hold what memory does
        // (T-1636, A-H4): a save that failed before left a withdrawal in
        // memory alone, and a record taken again must save it, not skip it.
        let agreed = !self.control.grants_unsaved
            && self.team_state().is_none_or(|t| t.seat_control == self.control.seat);
        if seat == self.control.seat && withdraw.is_empty() && !added && agreed {
            // What the siblings acknowledged may still let something go.
            self.control_seat_settle();
            return true;
        }
        let previous = std::mem::replace(&mut self.control.seat, seat);
        // The seat's copy is saved whether Remote Control is on here or not
        // (T-1627): a lost sibling's browsers are known across a restart.
        // `team.json` first: a crash before `mesophon.json` leaves the
        // withdrawal that the start reconciles against the grants.
        if !self.control_seat_persist() {
            self.control.seat = previous;
            return false;
        }
        if let Some(s) = stored {
            if self.control_save(&s).is_err() {
                self.control_seat_follow();
                // The withdrawals are durable in `team.json`: what this host
                // serves goes with them now, and the record is taken again.
                // Until `mesophon.json` holds them too, nothing counts as
                // applied (T-1636, A-H4).
                self.control.grants_unsaved = true;
                if !withdraw.is_empty() {
                    if let Some(live) = self.control.stored.as_mut() {
                        live.grants.retain(|g| !withdraw.contains(&g.id));
                    }
                    self.control_note_seat_withdrawn(&withdrawn_devices);
                    for id in &withdraw {
                        self.control_revoke(*id);
                        self.control.high.remove(id);
                        self.control.receipts.remove(id);
                    }
                    // The relay hears the shorter list now (review of
                    // T-1636): the record taken again finds nothing left to
                    // withdraw, so this is the one publish of it.
                    self.control_publish();
                    self.control_drive_remote_awake();
                    self.broadcast();
                }
                return false;
            }
            self.control.grants_unsaved = false;
            self.control.stored = Some(s);
        }
        // Both stores hold it: told to the seat as enforced, and what every
        // computer has let go (T-1653, A-H5), saved in the same round.
        self.control_note_seat_withdrawn(&withdrawn_devices);
        self.control_seat_settle();
        for id in &withdraw {
            self.control_revoke(*id);
            self.control.high.remove(id);
            self.control.receipts.remove(id);
        }
        if added || !withdraw.is_empty() {
            self.control_publish();
            self.control_drive_remote_awake();
            self.broadcast();
        }
        self.control_changed();
        true
    }

    /// The seat's other computers as their presence reads (T-1620): what
    /// a paired browser's board lists, with their pins where this host
    /// knows them.
    pub(crate) fn control_set_peer_presence(&mut self, peers: Vec<PeerHost>) {
        if peers != self.control.seat_presence {
            self.control.seat_presence = peers;
            self.control_changed();
        }
    }

    /// A browser this host withdrew, in the seat's copy: a tombstone for
    /// every live grant the seat holds for it, not only this one (a
    /// sibling's own pairing of it would bring it back here), and its
    /// watermark (T-1627). In memory: the caller's save makes it the seat's.
    fn control_seat_tombstone(&mut self, g: &Grant) {
        if self.control_seat_board().is_none() {
            return;
        }
        let device = g.device.to_hex();
        let now = crate::team::seat_plane::now_ms().max(g.paired_ms);
        // One past every generation this host knows for the browser
        // (T-1631, A-H5): its revocation, every grant of it, here or the
        // seat's, so none of them counts again.
        let known = self
            .control
            .seat
            .peers
            .iter()
            .filter(|p| p.device == device)
            .map(|p| p.revocation_gen)
            .chain(self.control.stored.iter().flat_map(|s| {
                s.grants.iter().filter(|o| o.device == g.device).map(|o| o.revocation_gen)
            }))
            .chain([self.control.seat.revoked_gen(&device), g.revocation_gen])
            .max()
            .unwrap_or(0);
        let gen = known.max(self.control_next_gen().saturating_sub(1)).saturating_add(1);
        let mut grants = vec![g.id.to_hex()];
        for p in &self.control.seat.peers {
            if !p.revoked && p.device == device && !grants.contains(&p.grant) {
                grants.push(p.grant.clone());
            }
        }
        self.control.seat.peers.retain(|p| !grants.contains(&p.grant));
        let me = self.control_host_public().map(|p| p.id().to_hex()).unwrap_or_default();
        for grant in grants.into_iter().rev() {
            let tomb = SharedControlPeer {
                device: device.clone(),
                grant,
                revoked: true,
                at_ms: now,
                revocation_gen: gen,
                by: me.clone(),
                ..Default::default()
            };
            self.control.seat.peers.insert(0, tomb);
        }
        let mut kept = 0;
        self.control.seat.peers.retain(|p| {
            kept += usize::from(p.revoked);
            !p.revoked || kept <= WITHDRAWN_KEEP
        });
        self.control.seat.withdraw(&device, now);
        // Named by this computer (T-1653, A-H4): a pairing anywhere that
        // did not see it loses to it.
        if me.is_empty() {
            self.control.seat.revoke_gen(&device, gen);
        } else {
            self.control.seat.withdraw_by(&device, &me, gen);
        }
        self.control.seat.enforce_caps();
    }

    /// Both stores hold what memory does (T-1653, A-H5): this computer now
    /// tells the seat it enforces every withdrawal it took, and lets go each
    /// named one every computer of the seat says it enforces, an older build
    /// or a computer never heard from holding them all. Saved in
    /// `team.json` at once, so the copy kept is the one told. Nothing is
    /// told while a grant file save is owed, or while the grant file could
    /// not be read at all (Carbon B4): what it holds is unknown.
    ///
    /// What the bounds made stronger first (a departed maker's re-issue, a
    /// sweep, T-1665) is enforced on the grant file and saved before it is
    /// told (Carbon R4): never acknowledged while a grant it withdraws is
    /// still kept here.
    pub(super) fn control_seat_settle(&mut self) {
        if self.control.barred || self.control_seat_board().is_none() {
            return;
        }
        // The bounds, before anything is told.
        let before = self.control.seat.clone();
        let mut seat = before.clone();
        let hosts = seat.hosts.clone();
        self.control_seat_bound(&mut seat, &hosts);
        self.control.seat = seat;
        if self.control.seat != before && !self.control_seat_persist() {
            self.control.seat = before;
            self.control_seat_follow();
            return;
        }
        if !self.control_seat_enforce_grants() || self.control.grants_unsaved {
            self.control_seat_follow();
            return;
        }
        let before = self.control.seat.clone();
        let mut seat = before.clone();
        seat.acked = seat.applied.clone();
        let hosts = seat.hosts.clone();
        self.control_seat_bound(&mut seat, &hosts);
        self.control.seat = seat;
        if self.control.seat != before && !self.control_seat_persist() {
            self.control.seat = before;
        }
        self.control_seat_follow();
    }

    /// The seat's computers moved (T-1665, Carbon R3): a computer gone has
    /// its withdrawals re-issued, a grant they now withdraw leaves the grant
    /// file, and serving is checked again, at once.
    pub(super) fn control_seat_reevaluate(&mut self) {
        self.control_seat_enforce_grants();
        self.control_seat_settle();
        self.control_recheck_serving();
    }

    /// After the seat's copy moved (T-1665): every sibling's relay board is
    /// owed the withdrawals it may serve past, and serving is checked again.
    fn control_seat_follow(&mut self) {
        self.control_seat_owe_revokes();
        self.control_recheck_serving();
    }

    /// The seat's current computers, this one included, by device id hex
    /// (Carbon B3): the only makers a withdrawal is kept by. None without a
    /// shared seat, where nothing is folded.
    fn control_seat_computers(&self) -> Option<std::collections::BTreeSet<String>> {
        self.control_seat_board()?;
        let me = self.control_host_public()?.id().to_hex();
        Some(std::iter::once(me).chain(self.seat_siblings()).collect())
    }

    /// Let go of what every computer of the seat enforces (T-1653, A-H5),
    /// unless a grant file save is owed or the file is unreadable; keep only
    /// the seat's computers, a departed one's withdrawals re-issued by this
    /// one (Carbon B3, T-1665); then the cap (A-M2), once nothing on its way
    /// out counts toward it (Carbon B2). `hosts` is the seat's as `cache`
    /// will hold it.
    fn control_seat_bound(&self, cache: &mut SeatCache, hosts: &[SharedControlHost]) {
        if !self.control.grants_unsaved && !self.control.barred {
            let mut readers: Vec<Option<&BTreeMap<String, u64>>> = vec![Some(&cache.acked)];
            for id in self.seat_siblings() {
                readers.push(hosts.iter().find(|h| h.host == id).and_then(|h| h.applied.as_ref()));
            }
            let readers: Vec<Option<BTreeMap<String, u64>>> =
                readers.into_iter().map(|r| r.cloned()).collect();
            let refs: Vec<Option<&BTreeMap<String, u64>>> =
                readers.iter().map(Option::as_ref).collect();
            cache.compact(&refs);
        }
        if let Some(computers) = self.control_seat_computers() {
            let me = self.control_host_public().map(|p| p.id().to_hex()).unwrap_or_default();
            let next = self.control_next_gen().max(cache.max_gen().saturating_add(1));
            cache.keep_computers(&computers, &me, next);
        }
        cache.enforce_caps();
    }

    /// One past every revocation generation this host knows (T-1636, A-H5):
    /// the seat copy's, any withdrawal's or bucket's, and every grant's here.
    fn control_next_gen(&self) -> u64 {
        let grants = self.control.stored.iter().flat_map(|s| s.grants.iter());
        grants
            .map(|g| g.revocation_gen)
            .chain([self.control.seat.max_gen()])
            .max()
            .unwrap_or(0)
            .saturating_add(1)
    }

    /// The seat's Remote Control copy as this host holds it in memory.
    pub(super) fn control_seat_cache(&self) -> &SeatCache {
        &self.control.seat
    }

    /// Save the seat's copy into `team.json` (T-1627): false if it could not
    /// be. Nothing to save without a shared board.
    pub(super) fn control_seat_persist(&mut self) -> bool {
        let seat = self.control.seat.clone();
        let Some(state) = self.team_state_mut() else { return true };
        if state.seat_control == seat {
            return true;
        }
        let before = std::mem::replace(&mut state.seat_control, seat);
        if self.team_save() {
            return true;
        }
        if let Some(state) = self.team_state_mut() {
            state.seat_control = before;
        }
        false
    }

    /// At start: `team.json`'s copy of the seat is the one this host keeps
    /// (T-1627); a `mesophon.json` from before it seeds `team.json` once.
    fn control_seat_restore_after_start(&mut self) {
        if let Some(saved) = self.team_state().map(|s| s.seat_control.clone()) {
            if saved.is_empty() {
                // A fresh seat copy (a board shared anew): what an old seat
                // said of its computers is not carried into it (Carbon
                // review B1); its withdrawals are.
                self.control.advertised = None;
                self.control.seat.hosts.clear();
                self.control.seat.peers.retain(|p| p.revoked);
                if !self.control.seat.is_empty() {
                    self.control_seat_persist();
                }
            } else {
                self.control.seat = saved;
            }
        }
        self.control_reconcile_withdrawals();
    }

    /// At start, before any browser connects or any grant is published
    /// (T-1631, A-H4): every grant the seat's durable copy withdrew is
    /// stripped from `mesophon.json`'s and saved, then the seat is told. A
    /// crash between the two saves of an unpair, or a save that failed,
    /// leaves no grant this host serves. A copy from before the generations
    /// is seeded first.
    fn control_reconcile_withdrawals(&mut self) {
        let before = self.control.seat.clone();
        self.control.seat.seed_gens();
        if self.control.seat != before {
            self.control_seat_persist();
        }
        self.control_seat_enforce_grants();
        self.control_seat_settle();
    }

    /// Every grant the seat's copy withdraws (a tombstone naming it, or a
    /// withdrawal or sweep its pairing did not see, I1 of T-1665) leaves
    /// the grant file, saved before the seat is told this computer enforces
    /// it (Carbon R4). False when the save failed: stripped here all the
    /// same, never served, saved again on the tick.
    fn control_seat_enforce_grants(&mut self) -> bool {
        let Some(mut s) = self.control.stored.clone() else { return true };
        let seat = &self.control.seat;
        let gone: Vec<BoardId> = s
            .grants
            .iter()
            .filter(|g| {
                let device = g.device.to_hex();
                let named = seat
                    .peers
                    .iter()
                    .any(|p| p.revoked && p.grant == g.id.to_hex() && p.device == device);
                named || !seat.admits(&device, g.revocation_gen, &g.seen)
            })
            .map(|g| g.id)
            .collect();
        if gone.is_empty() {
            return true;
        }
        let devices: Vec<DeviceId> =
            s.grants.iter().filter(|g| gone.contains(&g.id)).map(|g| g.device).collect();
        s.grants.retain(|g| !gone.contains(&g.id));
        self.control_note_seat_withdrawn(&devices);
        let saved = self.control_save(&s).is_ok();
        if !saved {
            self.control.error = Some("could not save a withdrawn browser's removal".into());
            // Saved again on the tick, and no seat-control record counts as
            // taken until it is (review of T-1636, A-H4).
            self.control.grants_unsaved = true;
        }
        // Stripped here whether or not the save took: never served.
        self.control.stored = Some(s);
        for id in &gone {
            self.control_revoke(*id);
            self.control.high.remove(id);
            self.control.receipts.remove(id);
        }
        self.feed.board_detail(
            "mesimon",
            "control_withdrawn_at_start",
            "withdrawn",
            &format!("{} browser grant(s) the seat withdrew", gone.len()),
        );
        self.control_publish();
        self.control_changed();
        saved
    }

    /// A grant of each browser the seat withdrew here (Carbon review B2): a
    /// sibling's relay revoke may hold the browser out of this control
    /// board, and only a publish leaving it out lets go of that. The next
    /// publish leaves it out, the one after lists any grant of it this
    /// computer then holds (a pairing again, adopted in the same pass).
    fn control_note_seat_withdrawn(&mut self, devices: &[DeviceId]) {
        for d in devices {
            self.control.withheld.remove(d);
            self.control.clearing_withheld.insert(*d);
        }
    }

    /// Each sibling's relay board is owed every withdrawal it may serve past
    /// (T-1665, Carbon R2): one its entry does not acknowledge yet, and any
    /// browser it lists whose grant there the seat does not admit. So a
    /// sibling that began serving a browser after it was withdrawn here,
    /// before this computer read its board, is still cut at the relay. Each
    /// is owed once per generation this daemon life.
    fn control_seat_owe_revokes(&mut self) {
        if self.control_seat_board().is_none() {
            return;
        }
        let seat = &self.control.seat;
        let mark = |device: &str| -> u64 {
            seat.named_gen(device).max(seat.sweeps.values().copied().max().unwrap_or(0))
        };
        let mut owed: Vec<(BoardId, DeviceId, u64)> = Vec::new();
        for h in seat.hosts.iter().filter(|h| self.control_sibling(&h.host).is_some()) {
            let Some(board) = BoardId::parse(&h.control_board) else { continue };
            let acked = |by: &String, g: &u64| {
                h.applied.as_ref().and_then(|a| a.get(by)).is_some_and(|a| a >= g)
            };
            for (device, makers) in &seat.withdrawals {
                if makers.iter().all(|(by, g)| acked(by, g)) {
                    continue;
                }
                if let Some(d) = DeviceId::parse(device) {
                    owed.push((board, d, mark(device)));
                }
            }
            for device in &h.browsers {
                let admitted = seat.peers.iter().any(|p| {
                    !p.revoked
                        && p.device == *device
                        && h.grants.contains(&p.grant)
                        && seat.admits(device, p.revocation_gen, &p.seen)
                });
                if admitted {
                    continue;
                }
                if let Some(d) = DeviceId::parse(device) {
                    owed.push((board, d, mark(device)));
                }
            }
        }
        // Only what is owed now is remembered (T-1669, Astra round 6 Low #1):
        // a withdrawal its sibling acknowledged, or one the seat's copy let
        // go, leaves, so the memory is bounded by the seat's copy.
        let current: HashSet<(String, String, u64)> =
            owed.iter().map(|(b, d, g)| (b.to_hex(), d.to_hex(), *g)).collect();
        self.control.revokes_owed.retain(|k| current.contains(k));
        let fresh: Vec<(BoardId, DeviceId, u64)> = owed
            .into_iter()
            .filter(|(b, d, g)| self.control.revokes_owed.insert((b.to_hex(), d.to_hex(), *g)))
            .collect();
        let pairs: Vec<(BoardId, DeviceId)> = fresh.iter().map(|(b, d, _)| (*b, *d)).collect();
        if !pairs.is_empty() && !self.team_owe_control_revokes(&pairs) {
            // Not saved: owed again on the next look.
            for (b, d, g) in &fresh {
                self.control.revokes_owed.remove(&(b.to_hex(), d.to_hex(), *g));
            }
        }
    }

    /// A withdrawn browser, told to each sibling's relay now, since a
    /// sleeping one would otherwise keep serving it its shelf until it
    /// woke. Owed durably until the relay acknowledges each (T-1627).
    fn control_seat_withdraw(&mut self, device: DeviceId) -> bool {
        if self.control_seat_board().is_none() {
            return true;
        }
        let boards: Vec<BoardId> = self
            .control
            .seat
            .hosts
            .iter()
            .filter(|h| self.control_sibling(&h.host).is_some())
            .filter_map(|h| BoardId::parse(&h.control_board))
            .collect();
        let owed: Vec<(BoardId, DeviceId)> = boards.into_iter().map(|b| (b, device)).collect();
        let saved = self.team_owe_control_revokes(&owed);
        self.control_changed();
        saved
    }

    /// A seat computer about to be revoked (a lost Mac, T-1627): every
    /// browser paired to its Remote Control board is withdrawn from that
    /// board on the relay, owed durably until acknowledged, so whoever holds
    /// the Mac reaches none of them through it. False if it could not be
    /// saved.
    pub(super) fn control_withdraw_host(&mut self, host: DeviceId) -> bool {
        let hexed = host.to_hex();
        let owed: Vec<(BoardId, DeviceId)> = self
            .control
            .seat
            .hosts
            .iter()
            .filter(|h| h.host == hexed)
            .filter_map(|h| BoardId::parse(&h.control_board).map(|b| (b, &h.browsers)))
            .flat_map(|(b, browsers)| {
                browsers.iter().filter_map(move |x| DeviceId::parse(x).map(|d| (b, d)))
            })
            .collect();
        owed.is_empty() || self.team_owe_control_revokes(&owed)
    }

    /// The grant the seat already holds for a browser pairing here: the
    /// one a sibling paired it under, unless withdrawn.
    fn control_seat_grant_of(&self, device: DeviceId, public: &DevicePublic) -> Option<BoardId> {
        self.control_seat_board()?;
        let (device, sign, kex) =
            (device.to_hex(), hex::encode(&public.sign), hex::encode(&public.kex));
        let peers = &self.control.seat.peers;
        peers
            .iter()
            .filter(|p| !p.revoked && p.device == device && p.sign == sign && p.kex == kex)
            .filter(|p| !peers.iter().any(|q| q.revoked && q.grant == p.grant))
            .find_map(|p| BoardId::parse(&p.grant))
            .filter(|g| {
                self.control.stored.as_ref().is_none_or(|s| s.grants.iter().all(|o| o.id != *g))
            })
    }

    /// The grant `host` holds for `browser`, where it lists that browser:
    /// the seat's one grant for it, else (two pairings made before the
    /// seat) the one that is not this host's. Unsure, none.
    fn control_sibling_grant(&self, host: &SharedControlHost, browser: DeviceId) -> Option<String> {
        let hexed = browser.to_hex();
        if !host.browsers.contains(&hexed) {
            return None;
        }
        // The one its entry says it holds (T-1665): a grant of that browser
        // this computer holds counts too, as the seat's copy may not carry
        // this computer's own grants back to it.
        let mine = self.control.stored.iter().flat_map(|s| s.grants.iter());
        let mine = mine.filter(|g| g.device == browser).map(|g| g.id.to_hex());
        let seat = self.control.seat.peers.iter().filter(|p| !p.revoked && p.device == hexed);
        let mut held: Vec<String> =
            seat.map(|p| p.grant.clone()).chain(mine).filter(|g| host.grants.contains(g)).collect();
        held.sort();
        held.dedup();
        match held.as_slice() {
            [one] => Some(one.clone()),
            _ => None,
        }
    }

    /// The seat's facts on a paired browser's board (T-1620): which team
    /// board this is, this host, and the other computers with the pins it
    /// connects to them by. Only on the person's own seat's board.
    fn control_seat_project(&self, reply: &mut Reply, seat: SeatView) {
        let browser = match seat {
            SeatView::None => return,
            SeatView::Shelf => None,
            SeatView::Browser(None) => return,
            SeatView::Browser(Some(device)) => Some(device),
        };
        let Reply::Board {
            peer_hosts,
            team_board,
            host_device,
            host_name,
            revoked_hosts,
            tickets,
            ..
        } = reply
        else {
            return;
        };
        let (Some(board), Some(me)) = (self.control_seat_board(), self.control_host_public())
        else {
            return;
        };
        *team_board = Some(board.to_hex());
        // The seat computers revoked from it (T-1627): a browser marks its
        // pairings to them revoked at once.
        *revoked_hosts = self
            .team_state()
            .map(|s| s.revoked_devices().iter().map(|d| d.to_hex()).collect())
            .unwrap_or_default();
        // Where each ticket is held, as this host resolves it (T-1627).
        for t in tickets.iter_mut() {
            self.control_project_holder(t);
        }
        *host_device = Some(me.id().to_hex());
        *host_name = self
            .team
            .device
            .as_ref()
            .map(|d| mesimon_core::text::scrub_text(&d.display_name))
            .filter(|n| !n.is_empty());
        let mut hosts: Vec<PeerHost> = self
            .control
            .seat_presence
            .iter()
            .filter(|p| self.control_sibling(&p.device).is_some())
            .cloned()
            .collect();
        for h in &self.control.seat.hosts {
            if !hosts.iter().any(|p| p.device == h.host) && self.control_sibling(&h.host).is_some()
            {
                hosts.push(PeerHost { device: h.host.clone(), ..PeerHost::default() });
            }
        }
        for p in &mut hosts {
            if p.display_name.trim().is_empty() {
                p.display_name = self.control_member_name(&p.device).unwrap_or_default();
            }
            p.display_name = mesimon_core::text::scrub_text(&p.display_name);
            let Some(h) = self.control.seat.hosts.iter().find(|h| h.host == p.device) else {
                continue;
            };
            // A computer with no control board bound is not reached (T-1665).
            if BoardId::parse(&h.control_board).is_none() {
                continue;
            }
            p.control_board = Some(h.control_board.clone());
            p.host_sign = h.host_sign.clone();
            p.host_kex = h.host_kex.clone();
            p.grant = browser.and_then(|b| self.control_sibling_grant(h, b));
        }
        *peer_hosts = hosts;
    }

    /// The seat computer that holds a ticket, on a card of the person's own
    /// seat's board (T-1627): what a paired browser routes by.
    pub(super) fn control_project_holder(&self, t: &mut mesimon_core::mesophon::Ticket) {
        if self.control_seat_board().is_none() {
            return;
        }
        let Some(id) = t.id.parse::<ulid::Ulid>().ok() else { return };
        let Some((device, since)) = self.seat_holder(id) else { return };
        // Held by another computer (T-1669, Astra round 6 High #8): what
        // this one still has of the ticket, a session left from before a
        // takeover, its pane, its words or its worktree, is not the
        // holder's, and a browser routing by `holder_device` must not act
        // on it as if it were.
        let me = self.team.device.as_ref().and_then(|d| d.keys()).map(|k| k.id().to_hex());
        if me.as_ref() != Some(&device) {
            t.agent = None;
            t.stopped = None;
            t.workspace = None;
            t.shell = None;
            t.queued = None;
            t.queue = None;
        }
        t.holder_device = Some(device);
        t.holder_since_ms = Some(since);
    }

    /// One grant's copy of the shelf's board: its own pins to the seat's
    /// other computers (T-1620).
    pub(super) fn control_shelf_pins(&self, board: &Reply, device: DeviceId) -> Option<Reply> {
        let Reply::Board { peer_hosts, .. } = board else { return None };
        if peer_hosts.is_empty() {
            return None;
        }
        let mut board = board.clone();
        if let Reply::Board { peer_hosts, .. } = &mut board {
            for p in peer_hosts {
                let host = self.control.seat.hosts.iter().find(|h| h.host == p.device);
                p.grant = host.and_then(|h| self.control_sibling_grant(h, device));
            }
        }
        Some(board)
    }

    /// What the shelf's board copies depend on beyond the board itself.
    pub(super) fn control_seat_key(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        serde_json::to_vec(&self.control.seat).unwrap_or_default().hash(&mut h);
        h.finish()
    }

    /// Whether a start's `host` names this computer.
    fn control_is_this_host(&self, target: &str) -> bool {
        let me = self.control.stored.as_ref().map(|s| s.host);
        DeviceId::parse(target).is_some_and(|t| Some(t) == me)
    }

    /// A computer's name as the board's verified members list it, for a
    /// sibling whose presence has not said yet.
    fn control_member_name(&self, device: &str) -> Option<String> {
        let state = self.team_state()?;
        state.verified_members.get(device).map(|m| m.display_name.clone())
    }

    /// The refusal of a start meant for another computer, naming it.
    fn control_elsewhere(&self, target: &str) -> String {
        let id = DeviceId::parse(target).map(|id| id.to_hex());
        let presence = id
            .as_ref()
            .and_then(|id| self.control.seat_presence.iter().find(|p| p.device == *id))
            .map(|p| p.display_name.clone())
            .filter(|n| !n.trim().is_empty());
        let name = presence
            .or_else(|| self.control_member_name(id.as_deref()?))
            .map(|n| mesimon_core::text::scrub_text(&n))
            .filter(|n| !n.trim().is_empty());
        match name {
            Some(name) => format!("this computer starts agents only on itself: start it on {name}"),
            None => "this computer starts agents only on itself, not on the computer named".into(),
        }
    }
}

/// Whether a renewing run's request is the same dialog as the wait it
/// finds: its tool and its input, as the phone was shown them.
fn takes_over(wait: &PermissionWait, tool: &str, input: &serde_json::Value) -> bool {
    matches!(wait.road, PermissionRoad::Hook { .. })
        && wait.projection.tool == tool
        && wait.projection.input == *input
}

impl PermissionWait {
    /// A renewing run's stream closing starts its grace (T-632).
    fn note_closed(&mut self, now: Instant) {
        if let PermissionRoad::Hook { stream, renews: true, closed: closed @ None } = &mut self.road
        {
            if permission_peer_closed(stream) {
                *closed = Some(now);
            }
        }
    }

    /// Past its day, its run gone (a renewing one's past the grace), or no
    /// device it was offered to still paired. A Codex or agy wait has no run:
    /// it ends with its request or its day.
    fn lapsed(&self, now: Instant, granted: impl Fn(BoardId) -> bool) -> bool {
        let run_gone = match &self.road {
            PermissionRoad::Hook { stream, closed, .. } => closed.map_or_else(
                || permission_peer_closed(stream),
                |at| now >= at + PERMISSION_RENEW_GRACE,
            ),
            PermissionRoad::Codex | PermissionRoad::Agy => false,
        };
        now >= self.deadline || run_gone || !self.grants.iter().any(|g| granted(*g))
    }

    /// A Codex approval's wait, judged open while its request stands.
    fn codex(&self) -> bool {
        matches!(self.road, PermissionRoad::Codex)
    }

    /// A walked approval's wait (Codex or agy): answered by keys in the pane.
    fn walked(&self) -> bool {
        matches!(self.road, PermissionRoad::Codex | PermissionRoad::Agy)
    }
}

pub(super) fn permission_peer_closed(stream: &UnixStream) -> bool {
    use std::os::fd::AsRawFd;
    let mut byte = 0u8;
    let received = unsafe {
        libc::recv(
            stream.as_raw_fd(),
            (&mut byte as *mut u8).cast(),
            1,
            libc::MSG_PEEK | libc::MSG_DONTWAIT,
        )
    };
    // No more input belongs to this one-shot request. EOF is cancellation;
    // unexpected trailing bytes or a socket error also invalidate it.
    received >= 0
        || !matches!(
            std::io::Error::last_os_error().kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
        )
}

/// Why a phone may not start an agent on this ticket (T-498): one agent per
/// ticket, read as `spawn_session` reads it, in words for someone away from
/// the terminal. A parked one is no refusal since T-510: the start wakes it,
/// as the desk's Shift+Enter does.
/// Why an agent stopped, for a phone (T-1208): the record's own reason in
/// its serde word, and when it entered that state. `None` while it runs.
fn agent_exit(s: &SessionRecord) -> Option<api::AgentExit> {
    let reason = match s.state {
        SessionState::Exited { reason } => serde_json::to_value(reason),
        SessionState::Failed { reason } => serde_json::to_value(reason),
        _ => return None,
    };
    let reason = reason.ok()?.as_str()?.to_string();
    Some(api::AgentExit { reason, at: s.state_changed_at })
}

/// The ticket's raised hand for a phone (T-1304), on the agent that raised
/// it, as the ticket page reads it (`transcript::hand_of`): another agent's
/// hand is not this conversation's.
#[cfg(test)]
fn phone_hand(t: &Ticket, s: &SessionRecord) -> Option<api::Hand> {
    phone_hand_of(t, s, &phone_hands(t, s))
}

/// `hands` being `phone_hands(t, s)`.
fn phone_hand_of(t: &Ticket, s: &SessionRecord, hands: &[api::HandRow]) -> Option<api::Hand> {
    if let Some(raised) = t.raised.as_ref() {
        if let Some(ms) = raised.ms_for(s.id) {
            return Some(api::Hand { ms, reason: mesimon_core::text::scrub_text(&raised.reason) });
        }
    }
    // An older page reads one hand: this agent's oldest open one.
    hands
        .iter()
        .find(|h| h.closed_by.is_none())
        .map(|h| api::Hand { ms: h.ms, reason: h.reason.clone() })
}

/// This agent's own hands for the person (phase 1), raise order: the open
/// ones, and the closures the ticket keeps, each saying who closed it.
pub(super) fn phone_hands(t: &Ticket, s: &SessionRecord) -> Vec<api::HandRow> {
    let by = mesimon_core::person_hand::author(s.id);
    let row = |h: &mesimon_core::person_hand::OpenHand| api::HandRow {
        id: h.id.clone(),
        ms: h.at_ms,
        reason: mesimon_core::text::scrub_text(&h.reason),
        closed_by: None,
        closed_ms: None,
        // A crown's setup proposal (T-1573 S4): shown, never lowered here.
        setup: mesimon_core::person_hand::is_change(h),
        revision: h.revision,
    };
    let open = t
        .open_hands
        .iter()
        .filter(|h| h.by == by && h.needs_person() && h.status != "asker_unavailable")
        .map(row);
    let closed = t.closed_hands.iter().filter(|c| c.hand.by == by).map(|c| api::HandRow {
        closed_by: Some(if c.closed_by == by { "agent" } else { "person" }.into()),
        closed_ms: Some(c.closed_ms),
        ..row(&c.hand)
    });
    let mut rows: Vec<_> = open.chain(closed).collect();
    // Raise order (`person_hand::raise_order`), so a closed row keeps its
    // place among the open ones.
    rows.sort_by(|a, b| {
        let order = mesimon_core::person_hand::raise_order;
        order(a.ms, &a.id).cmp(&order(b.ms, &b.id))
    });
    rows
}

/// A permission as a phone draws it (T-1218): every string in the tool's
/// name and input, keys included, through the scrub text leaving the
/// process takes, so a bidi or invisible character cannot reorder what
/// the person approves. A value keeps its line breaks (`scrub_lines`): a
/// multi-line command is approved as the lines it runs. What the scrub
/// changed says so (`SCRUBBED`), since the bytes that run are not the ones
/// drawn; and no two fields merge: a field already clean keeps its name,
/// and one whose name the scrub changed is drawn under that name marked,
/// numbered if need be, so a `\u{200b}command` can never take `command`'s
/// place on the card. The request id is the daemon's own and is left
/// alone, so the answer still names the request the agent is waiting on.
fn phone_permission(p: &api::Permission) -> api::Permission {
    use mesimon_core::text::{scrub_lines, scrub_text};
    fn scrub(v: &serde_json::Value) -> serde_json::Value {
        match v {
            serde_json::Value::String(s) => serde_json::Value::String(marked(s, scrub_lines(s))),
            serde_json::Value::Array(a) => a.iter().map(scrub).collect(),
            serde_json::Value::Object(o) => {
                let names = drawn_apart(o.keys().map(String::as_str));
                names.into_iter().zip(o.values()).map(|(k, v)| (k, scrub(v))).collect()
            }
            other => other.clone(),
        }
    }
    api::Permission {
        request: p.request.clone(),
        tool: marked(&p.tool, scrub_text(&p.tool)),
        input: scrub(&p.input),
        expires_at: p.expires_at,
    }
}

/// What a phone's copy says where the scrub took something out (T-1218).
const SCRUBBED: &str = "[hidden characters removed]";

/// `clean`, the scrub of `raw`, marked `SCRUBBED` where the scrub changed it.
fn marked(raw: &str, clean: String) -> String {
    if clean == raw {
        clean
    } else {
        format!("{clean} {SCRUBBED}")
    }
}

/// `s` as the page draws it (T-1227): a run of blanks one, none at either
/// end, as an HTML text's white space collapses.
fn as_drawn(s: &str) -> String {
    s.split([' ', '\t', '\n', '\r', '\u{c}'])
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Names for `raws` that no two draw alike on the page (T-1227), in their
/// order: each its `scrub_text`, marked where the scrub changed it. A name
/// already drawn as it is spelled and unchanged by the scrub keeps it; any
/// other is numbered (`… 2`, `… 3`) where another already draws the same,
/// compared as the page draws them (`as_drawn`), so `Stag\u{200b}ing` and
/// `Staging  [hidden characters removed]` can never pass for one.
fn drawn_apart<'a>(raws: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    use mesimon_core::text::scrub_text;
    let names: Vec<(String, bool)> = raws
        .into_iter()
        .map(|raw| {
            let name = marked(raw, scrub_text(raw));
            let settled = name == raw && as_drawn(raw) == raw;
            (name, settled)
        })
        .collect();
    let mut claimed = std::collections::HashSet::new();
    let mut out = vec![String::new(); names.len()];
    let settled_first = names.iter().enumerate().filter(|(_, (_, s))| *s);
    let rest = names.iter().enumerate().filter(|(_, (_, s))| !*s);
    for (i, (base, _)) in settled_first.chain(rest) {
        let name = std::iter::once(base.clone())
            .chain((2..).map(|n| format!("{base} {n}")))
            .find(|name| !claimed.contains(&as_drawn(name)))
            .unwrap_or_else(|| base.clone());
        claimed.insert(as_drawn(&name));
        out[i] = name;
    }
    out
}

/// A dialog as a phone draws it (T-1227), as `phone_permission` draws a
/// permission: a question's words, header, options and descriptions, a
/// plan's markdown and a trust dialog's folder through the same scrub, so a
/// bidi or invisible character cannot make an option or a plan read as
/// something it is not; marked `SCRUBBED` where the scrub changed them.
/// The options of a question stay as many as they were, in their order, no
/// two labels drawn alike (`drawn_apart`). The stored
/// dialog is untouched: the native match reads the agent's own strings, and
/// the answer names the request and the option's index, as before.
fn phone_dialog_scrubbed(dialog: &api::Dialog) -> api::Dialog {
    use mesimon_core::text::{scrub_lines, scrub_text};
    let lines = |s: &str| marked(s, scrub_lines(s));
    let content = match &dialog.content {
        api::DialogContent::Questions { questions } => api::DialogContent::Questions {
            questions: questions
                .iter()
                .map(|q| {
                    let labels = drawn_apart(q.options.iter().map(|o| o.label.as_str()));
                    let options = labels
                        .into_iter()
                        .zip(&q.options)
                        .map(|(label, o)| api::QuestionOption {
                            label,
                            description: lines(&o.description),
                        })
                        .collect();
                    api::Question {
                        question: lines(&q.question),
                        header: marked(&q.header, scrub_text(&q.header)),
                        options,
                        multi_select: q.multi_select,
                    }
                })
                .collect(),
        },
        api::DialogContent::Plan { markdown } => {
            api::DialogContent::Plan { markdown: scrub_lines(markdown) }
        }
        api::DialogContent::Trust { folder } => api::DialogContent::Trust {
            folder: folder.as_deref().map(|f| marked(f, scrub_text(f))),
        },
    };
    api::Dialog { request: dialog.request.clone(), content }
}

/// A trust dialog as a phone's card offers it (T-844): its request, and its
/// folder read off the pane through `phone_dialog_scrubbed` (T-1227), so a
/// path drawn with a bidi or invisible character is marked, not trusted as
/// shown. `None` for any other dialog.
fn phone_trust(dialog: &api::Dialog) -> Option<api::Trust> {
    match phone_dialog_scrubbed(dialog).content {
        api::DialogContent::Trust { folder } => {
            Some(api::Trust { request: dialog.request.clone(), folder })
        }
        _ => None,
    }
}

fn seat_refusal(board: &Board, ticket: ulid::Ulid) -> Option<&'static str> {
    let held = board.live_agent(ticket)?;
    if held.codex_stopping {
        Some("this ticket's agent is still stopping: try again in a moment")
    } else if matches!(held.state, SessionState::Sleeping) {
        None
    } else {
        Some("this ticket already has an agent")
    }
}

/// The agent a mailed prompt queues on (T-881): the ticket's pane agent when
/// the letter is opened, and only when it is the session the page wrote to,
/// as the live prompt's `control_target` binds it: words for one
/// conversation never land in another. A wake keeps the session's id. A
/// parked or absent agent is refused: a wake or a start from a letter would
/// launch hours later with nobody watching.
fn mail_prompt_seat(
    board: &Board,
    ticket: ulid::Ulid,
    session: Option<&str>,
) -> Result<uuid::Uuid, &'static str> {
    match board.pane_target(ticket) {
        Some(rec) if session.and_then(|s| uuid::Uuid::parse_str(s).ok()) != Some(rec.id) => {
            Err("the ticket has another agent now: read the words again before sending")
        }
        Some(rec) if !rec.observe_only() => Ok(rec.id),
        Some(_) => Err("this ticket's agent is not one mesimon started"),
        None if board.live_agent(ticket).is_some() => {
            Err("the agent was asleep: wake it with these words")
        }
        None => Err("no agent on this ticket to take them"),
    }
}

/// Where a phone's start is (T-498).
#[derive(Debug, PartialEq, Eq)]
enum Progress {
    /// The ticket's worktree is being cut; the spawn waits for it.
    Provisioning,
    /// The session is up or coming up, and its first prompt is owed.
    Starting,
    /// It left `Spawning` and took its first prompt: it runs.
    Started,
    Failed(String),
}

/// What became of a start, read from the record its spawn made (`session`)
/// or, with none yet, from the provision it waits on. `pending_submit` is
/// the owed first prompt on both providers: it clears on the prompt's ack,
/// and also when the Enter is given up, which leaves the agent up with its
/// title in the box — started, as a plain start at the desk leaves it.
fn start_progress(
    board: &Board,
    session: Option<uuid::Uuid>,
    provisioning: bool,
    cut_failed: Option<String>,
) -> Progress {
    let Some(id) = session else {
        return match (provisioning, cut_failed) {
            (true, _) => Progress::Provisioning,
            (false, Some(why)) => {
                Progress::Failed(format!("the worktree could not be made: {why}"))
            }
            (false, None) => Progress::Failed("the agent did not start".into()),
        };
    };
    let Some(rec) = board.sessions.iter().find(|s| s.id == id) else {
        return Progress::Failed("the agent did not start".into());
    };
    match &rec.state {
        SessionState::Spawning => Progress::Starting,
        SessionState::Failed { .. } | SessionState::Exited { .. } => {
            Progress::Failed("the agent exited before it started".into())
        }
        _ if rec.pending_submit => Progress::Starting,
        _ => Progress::Started,
    }
}

/// The tags a filed ticket wears, each spelled exactly as the registry has
/// it: the phone offers only the vocabulary its snapshot carried, so a name
/// the board lacks means that view is stale, and a phone never adds a tag.
/// One tag per group is `mint_full`'s rule and is judged there.
/// A ticket's tags as a phone draws them, each with the TUI's tint.
/// Why a phone's note write stops before it is written (T-532).
#[derive(Debug, PartialEq)]
enum NoteGate<'a> {
    /// Deleting a note that is already gone: done, nothing to write.
    Gone,
    /// The note named does not exist.
    Missing,
    /// The note moved on since the browser opened it.
    Stale(&'a mesimon_core::board::NoteMeta),
    /// Emptying the description would make the next note the description.
    Description,
}
impl NoteGate<'_> {
    fn reply(
        &self,
        ticket: &str,
        author: impl Fn(&mesimon_core::board::NoteMeta) -> String,
    ) -> Reply {
        let reject = |message: &str| Reply::Rejected { message: message.into() };
        match self {
            NoteGate::Gone => Reply::NoteWritten { ticket: ticket.into(), note: None, rev: 0 },
            NoteGate::Missing => reject("the note is gone"),
            NoteGate::Stale(meta) => Reply::NoteStale {
                ticket: ticket.into(),
                note: api::NoteRow::of(meta, author(meta)),
            },
            NoteGate::Description => reject("the description cannot be emptied from here"),
        }
    }
}

/// The note a phone's write lands on, `None` for a fresh one, or why it
/// stops. `rev` is the revision the browser opened; none skips the check.
/// How a phone's ticket reached the host: sealed in the mailbox, named by
/// its envelope so a replay lands once (T-497), or live, with the pictures
/// its description links (T-670).
#[derive(Clone, Copy)]
enum Via<'a> {
    Mail(ObjectId),
    Live(&'a crate::attachments::Owner, &'a [ulid::Ulid]),
}

fn note_gate<'a>(
    t: &'a Ticket,
    note: Option<&str>,
    blank: bool,
    rev: Option<u64>,
) -> Result<Option<ulid::Ulid>, NoteGate<'a>> {
    let Some(note) = note else { return Ok(None) };
    let Some(meta) = ulid::Ulid::from_string(note).ok().and_then(|n| t.note(n)) else {
        return Err(if blank { NoteGate::Gone } else { NoteGate::Missing });
    };
    if rev.is_some_and(|r| r != meta.rev) {
        return Err(NoteGate::Stale(meta));
    }
    if blank && t.description().is_some_and(|d| d.id == meta.id) {
        return Err(NoteGate::Description);
    }
    Ok(Some(meta.id))
}

/// The tiers a phone may pick (T-643): the desk's `^r` ring for an empty
/// seat, in its order. A seat that holds an agent keeps its provider, so the
/// page offers it the tiers whose `provider` is the agent's.
fn projected_tiers(book: &mesimon_core::tier::Book) -> Vec<api::TierOption> {
    book.cycle(None)
        .into_iter()
        .map(|t| api::TierOption {
            provider: mesimon_core::tier::builtin_id(t.provider).into(),
            summary: t.summary(),
            id: t.id,
            name: t.name,
        })
        .collect()
}

fn projected_tags(board: &Board, t: &Ticket) -> Vec<api::TagOption> {
    t.tags
        .iter()
        .map(|g| api::TagOption { group: g.group, name: g.name.clone(), tint: board.step_of(g) })
        .collect()
}

/// The ticket's open shell for a phone (T-948), as the TUI's card reads it
/// (`glyphs::card_glyph`): its unadopted `!` terminal, or a `Bash` record
/// with a pane; busy while a command runs in either (`glyphs::is_working`).
fn projected_shell(
    board: &Board,
    terminals: &BTreeMap<Option<ulid::Ulid>, Option<String>>,
    foregrounds: &HashMap<uuid::Uuid, String>,
    ticket: ulid::Ulid,
) -> Option<api::Shell> {
    // `Some(busy)` once a terminal or a shell is found.
    let mut busy = terminals.get(&Some(ticket)).map(Option::is_some);
    let shells = board
        .sessions
        .iter()
        .filter(|s| s.ticket == ticket && s.kind == SessionKind::Bash && s.state.has_pane());
    for s in shells {
        let running = s.state == SessionState::Running && foregrounds.contains_key(&s.id);
        busy = Some(busy.unwrap_or(false) || running);
    }
    busy.map(|busy| api::Shell { busy })
}

/// The crown's latest edit of a ticket for a phone (T-623), while it is
/// kept: the card's word, whose agent did it by key, and when.
fn projected_crown_touch(
    board: &Board,
    touch: Option<&CrownTouch>,
    now: u64,
) -> Option<api::Crowned> {
    let t = touch.filter(|t| now.saturating_sub(t.at_ms) < CROWN_TOUCH_KEPT_MS)?;
    let by = t.from.and_then(|from| board.ticket(from)).map(|f| f.short_key.clone());
    Some(api::Crowned { action: t.action.clone(), by, at: t.at_ms })
}

/// A phone's ticket once it was picked up (T-497), on the browser's clock
/// unit; nothing for a ticket no phone filed.
/// The archived tickets a phone's Sent reads (T-665): filed by a paired
/// browser, newest archive first, at most `ARCHIVED_SENT`.
fn sent_archived(board: &Board) -> impl Iterator<Item = &Ticket> {
    board.archived_tickets().into_iter().filter(|t| t.from_phone()).take(ARCHIVED_SENT)
}

fn projected_pickup(t: &Ticket) -> Option<api::Picked> {
    let p = t.picked.as_ref().filter(|_| t.from_phone())?;
    let at = mesimon_core::board::stamp_secs(&p.at)? * 1000;
    Some(api::Picked { by: p.by.clone(), at })
}

/// The title a phone's rename writes (T-530), scrubbed and capped as the
/// desk's, and refused blank; `None` when the ticket already has it.
fn phone_title(t: &Ticket, raw: &str) -> Result<Option<String>, &'static str> {
    let title = mesimon_core::board::sanitize_title(raw.trim());
    if title.trim().is_empty() {
        return Err("a ticket needs a title");
    }
    Ok((t.title != title).then_some(title))
}

/// Whether a phone's tag changes the ticket (T-530). A name must be one
/// the board has on that group, spelled as the board spells it: a phone
/// never adds a word. `None` takes the group's tag off.
fn phone_tag(
    board: &mesimon_core::board::Board,
    t: &Ticket,
    group: u8,
    name: Option<&str>,
) -> Result<bool, String> {
    if let Some(name) = name {
        if board.tag_def(group, name).is_none() {
            return Err(format!("tag {name} is no longer on this board"));
        }
    }
    Ok(t.tag_in(group).map(|r| r.name.as_str()) != name)
}

fn filed_tags(
    board: &mesimon_core::board::Board,
    picks: &[api::TagPick],
) -> Result<Vec<TagRef>, String> {
    let mut refs: Vec<TagRef> = Vec::new();
    for pick in picks {
        if board.tag_def(pick.group, &pick.name).is_none() {
            return Err(format!("tag {} is no longer on this board", pick.name));
        }
        if !refs.iter().any(|r| r.group == pick.group && r.name == pick.name) {
            refs.push(TagRef { group: pick.group, name: pick.name.clone() });
        }
    }
    Ok(refs)
}

/// What the crown's `answer_agent` carries (T-569, T-571): the one
/// question's `index` or `text`, or one answer per question.
pub(super) enum CrownAnswer {
    Index(usize),
    Text(String),
    Answers(Vec<api::QuestionAnswer>),
}

/// The crown's answer as one answer per question, each checked against its
/// question and refused in words: the count, a one-choice question given
/// `indices` or a several-choice one given `index`, an option out of range,
/// and words that are not one plain line.
fn crown_answers(
    key: &str,
    questions: &[api::Question],
    answer: CrownAnswer,
) -> std::result::Result<Vec<api::QuestionAnswer>, String> {
    use api::QuestionAnswer as Q;
    let n = questions.len();
    let answers = match answer {
        CrownAnswer::Answers(answers) if answers.len() != n => {
            return Err(format!(
                "answers carries {} answers and {key}'s dialog asks {}: one answer per \
                 question, in order",
                answers.len(),
                mesimon_core::text::plural(n, "question")
            ));
        }
        CrownAnswer::Answers(answers) => answers,
        _ if n > 1 => {
            return Err(format!(
                "{key}'s dialog asks {n} questions at once; answers carries one answer per \
                 question, in order"
            ));
        }
        CrownAnswer::Index(index) => vec![Q::Choice { index }],
        CrownAnswer::Text(text) => vec![Q::Text { text }],
    };
    for (i, (question, answer)) in questions.iter().zip(&answers).enumerate() {
        let which = if n == 1 { "the question".to_string() } else { format!("question {}", i + 1) };
        let options = question.options.len();
        let range = |index: usize| {
            format!(
                "index {index} is out of range: {which} has {options} options, 0 to {}",
                options.saturating_sub(1)
            )
        };
        match answer {
            Q::Choice { .. } if question.multi_select => {
                return Err(format!(
                    "{which} takes several choices: indices (from 0) or text, in answers"
                ));
            }
            Q::Choice { index } if *index >= options => return Err(range(*index)),
            Q::Choices { .. } if !question.multi_select => {
                return Err(format!("{which} takes one choice: index, not indices"));
            }
            Q::Choices { indices } if indices.is_empty() => {
                return Err(format!(
                    "indices is empty: {which} takes at least one option, or text"
                ));
            }
            Q::Choices { indices } => {
                if let Some(index) = indices.iter().find(|i| **i >= options) {
                    return Err(range(*index));
                }
                if indices.iter().collect::<HashSet<_>>().len() != indices.len() {
                    return Err(format!("indices names an option twice for {which}"));
                }
            }
            Q::Text { text } => {
                if let Some(why) = dialog_text_refusal("text", text) {
                    return Err(why);
                }
            }
            Q::Choice { .. } => {}
        }
    }
    Ok(answers)
}

/// An answer as the mod returns it in the dialog's place (T-576), the
/// native dialog's own shape: each question's text to its label, its labels
/// joined by `, ` (measured on 2.1.287: `"Cheese, Ham"`), or its words.
fn mod_answers(
    questions: &[api::Question],
    answers: &[api::QuestionAnswer],
) -> std::collections::BTreeMap<String, String> {
    questions.iter().zip(answers).map(|(q, a)| (q.question.clone(), said(q, a))).collect()
}

/// An answer as the feed and the card say it: each question's label, its
/// labels joined by `, `, or its words, and the questions joined by `; `.
fn answer_words(questions: &[api::Question], answers: &[api::QuestionAnswer]) -> String {
    questions.iter().zip(answers).map(|(q, a)| said(q, a)).collect::<Vec<_>>().join("; ")
}

/// One question's answer in words: its label, its labels joined by `, `, or
/// the words typed.
fn said(q: &api::Question, a: &api::QuestionAnswer) -> String {
    let label = |i: usize| q.options.get(i).map_or("", |o| o.label.as_str());
    match a {
        api::QuestionAnswer::Choice { index } => label(*index).to_string(),
        api::QuestionAnswer::Choices { indices } => {
            indices.iter().map(|i| label(*i)).collect::<Vec<_>>().join(", ")
        }
        api::QuestionAnswer::Text { text } => text.clone(),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum DialogStep {
    Up,
    Down,
    /// Space on a several-choice row (T-571): it ticks the row or unticks it.
    Toggle {
        question: usize,
        row: usize,
    },
    /// Enter that moves the dialog on without ending it (T-571): a choice
    /// inside a batch, or a several-choice question's `Next` or `Submit` row.
    Next,
    /// The last key: Enter on the one question's answer, or on the review's
    /// `Submit answers`.
    Submit,
    /// Escape that skips one question of an agy batch or backs out of its
    /// write-in field without ending the dialog (T-1235).
    EscapeNext,
    OpenArtifacts,
    ReviewArtifact {
        accept: bool,
    },
    /// `0` on agy's feedback survey drawn over the review (T-1593), once.
    SkipSurvey,
    Reject,
    Paste {
        question: usize,
        text: String,
    },
    /// No key this pass (T-943): the field still reads empty after the
    /// paste, which the screen has not drawn yet.
    Wait,
}

/// What an answer's earlier keys did that the screen alone does not say
/// (T-571): the questions whose text row it pasted into, and the row its
/// last key ticked, so a tick the screen did not take is never sent twice.
#[derive(Clone, Debug, Default)]
struct Walk {
    review_pane: Option<String>,
    decision_seen: bool,
    artifacts_opened: bool,
    /// agy's feedback survey had its `0` (T-1593), and the passes since
    /// that still read it: a slow repaint has two before the walk stops.
    survey_skipped: bool,
    survey_waits: u8,
    pasted: Vec<usize>,
    toggled: Option<(usize, usize)>,
    /// The row a plan sent back's last arrow put the cursor on (T-943).
    at: Option<usize>,
}

/// The keys and the time a walk to one row and its Enter may take (T-567):
/// one question's one choice, a plan, a trust dialog, a Codex approval.
const ONE_WALK: (u8, Duration) = (12, Duration::from_secs(8));

/// How many keys an answer may take and how long its walk may run. The one
/// question with one choice, and a plan, keep `ONE_WALK`. A
/// batch or a several-choice question (T-571) has room for each tab's rows
/// crossed twice, a tick on every option, its text, its Enter and the
/// review's two keys, at the walk's 350 ms a key with margin, up to
/// `DIALOG_WALK_MAX`.
fn walk_budget(dialog: &api::Dialog) -> (u8, Duration) {
    let api::DialogContent::Questions { questions } = &dialog.content else {
        return ONE_WALK;
    };
    if !dialog_batched(questions) {
        return ONE_WALK;
    }
    let keys: usize = questions.iter().map(|q| 3 * q.options.len() + 8).sum::<usize>() + 4;
    let keys = u8::try_from(keys).unwrap_or(u8::MAX);
    let walk =
        Duration::from_millis(450 * u64::from(keys)).clamp(Duration::from_secs(8), DIALOG_WALK_MAX);
    (keys, walk)
}

/// The question shapes the board's answer road takes (T-566 says it to the
/// crown as `answerable`), each measured on Claude Code 2.1.287: one
/// question with one choice (T-567), a question that takes several, and a
/// batch of up to four (T-571). The screen tells a batch's questions apart
/// by their words, so no two may read alike.
pub(super) fn dialog_answerable(questions: &[api::Question]) -> bool {
    let words: HashSet<String> = questions.iter().map(|q| squeeze(&q.question)).collect();
    (1..=4).contains(&questions.len()) && words.len() == questions.len() && !words.contains("")
}

/// Whether the dialog walks tab by tab to a review (T-571): several
/// questions, or one that takes several choices. One question with one
/// choice is answered by its own Enter (T-567).
fn dialog_batched(questions: &[api::Question]) -> bool {
    questions.len() > 1 || questions.iter().any(|q| q.multi_select)
}

/// Why no key could be chosen (T-567), in the receipt's words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Miss {
    /// No row of the dialog reads as the answer.
    LabelNotFound,
    /// A row starts the answer, or the answer starts a row, and neither
    /// reads as the other: wrapped or cut in a way the joining cannot mend.
    LabelWrapped,
    /// Not the measured dialog: the question, the footer or exactly one
    /// selected row is missing, or the dialog is one only the pane answers.
    ShapeUnrecognised,
    /// A row the walk ticked did not change its mark (T-571).
    TickNotTaken,
    /// The batch's review lists an answer other than the one sent (T-571),
    /// so `Submit answers` is not pressed.
    AnswerDiffers,
    /// The cursor is not where the last arrow put it (T-943): a person's.
    CursorMoved,
    /// The plan dialog's feedback field holds words that are not the
    /// crown's (T-943): a person's, never added to or submitted.
    FieldTouched,
    /// agy's feedback survey still stands after its `0` (T-1593).
    AgySurvey,
}
impl Miss {
    fn word(self) -> &'static str {
        match self {
            Miss::LabelNotFound => "label_not_found",
            Miss::LabelWrapped => "label_wrapped",
            Miss::ShapeUnrecognised => "shape_unrecognised",
            Miss::TickNotTaken => "tick_not_taken",
            Miss::AnswerDiffers => "answer_differs",
            Miss::CursorMoved => "cursor_moved",
            Miss::FieldTouched => "field_touched",
            Miss::AgySurvey => AGY_SURVEY_OPEN,
        }
    }
}

/// What an answer asks of a dialog, checked against its projection.
#[derive(Debug, PartialEq, Eq)]
enum Plan {
    /// One question, one choice (T-567): its row, and Enter submits.
    Single(api::QuestionAnswer),
    /// A batch or a several-choice question (T-571): each tab's answer, then
    /// the review's `Submit answers`.
    Batch(Vec<api::QuestionAnswer>),
    Accept,
    Reject,
}

/// Why a dialog's text row may not take `text`, in the words the crown
/// reads, its argument named `name` (`text`, or `change` for a plan sent
/// back, T-943); `None` when it may. Refused, never rewritten: a newline
/// would submit the dialog early, a cut changes what was meant.
pub(super) fn dialog_text_refusal(name: &str, text: &str) -> Option<String> {
    if text.contains(['\n', '\r']) {
        return Some(format!("{name} is one line; a newline would submit the dialog early"));
    }
    if text.len() > DIALOG_TEXT_MAX {
        return Some(format!(
            "{name} is {} bytes; a dialog takes at most {DIALOG_TEXT_MAX}",
            text.len()
        ));
    }
    (!dialog_text_ok(text)).then(|| {
        format!("{name} is blank or carries characters a dialog cannot take; plain words only")
    })
}

/// Words a dialog's text row may take: one line, Remote Control's cap, and
/// nothing `sanitize_prompt` would change.
fn dialog_text_ok(text: &str) -> bool {
    !text.contains(['\n', '\r'])
        && text.len() <= DIALOG_TEXT_MAX
        && matches!(mesimon_core::command::sanitize_prompt(text), Ok(Some(t)) if t == text)
}

/// Whether `answer` is one `question` takes: one option of a one-choice
/// question, distinct options of a several-choice one, or a line of words.
fn answer_fits(question: &api::Question, answer: &api::QuestionAnswer) -> bool {
    let n = question.options.len();
    match answer {
        api::QuestionAnswer::Choice { index } => !question.multi_select && *index < n,
        api::QuestionAnswer::Choices { indices } => {
            let distinct: HashSet<&usize> = indices.iter().collect();
            question.multi_select
                && !indices.is_empty()
                && distinct.len() == indices.len()
                && indices.iter().all(|i| *i < n)
        }
        api::QuestionAnswer::Text { text } => dialog_text_ok(text),
    }
}

/// The plan an answer makes on `dialog`, or `None` when the dialog is not a
/// measured shape or the answer is not one it takes. The single answer an
/// older browser sends fits only the one-question, one-choice dialog.
fn is_plan_accept_dialog(dialog: &api::Dialog, response: &api::DialogAnswer) -> bool {
    matches!(dialog.content, api::DialogContent::Plan { .. })
        && matches!(response, api::DialogAnswer::Accept)
}

fn dialog_plan(dialog: &api::Dialog, response: &api::DialogAnswer) -> Option<Plan> {
    use api::{DialogAnswer as A, QuestionAnswer as Q};
    let api::DialogContent::Questions { questions } = &dialog.content else {
        return match (response, &dialog.content) {
            (A::Accept, _) => Some(Plan::Accept),
            // A trust dialog's `No, exit` ends the agent (T-844): the pane's
            // alone, never a phone's button.
            (A::Reject, api::DialogContent::Trust { .. }) => None,
            (A::Reject, _) => Some(Plan::Reject),
            _ => None,
        };
    };
    if !dialog_answerable(questions) {
        return None;
    }
    let answers = match response {
        A::Reject => return Some(Plan::Reject),
        A::Accept => return None,
        _ if dialog_batched(questions) && !matches!(response, A::Answers { .. }) => return None,
        A::Choice { index } => vec![Q::Choice { index: *index }],
        A::Text { text } => vec![Q::Text { text: text.clone() }],
        A::Answers { answers } => answers.clone(),
    };
    let fits = answers.len() == questions.len()
        && questions.iter().zip(&answers).all(|(q, a)| answer_fits(q, a));
    match fits {
        false => None,
        true if dialog_batched(questions) => Some(Plan::Batch(answers)),
        true => answers.into_iter().next().map(Plan::Single),
    }
}

/// A line without the `│` Claude Code draws down the left of a question
/// that wraps (measured on 2.1.287, T-571: one question or a batch alike).
fn unbarred(line: &str) -> &str {
    let line = line.trim();
    line.strip_prefix('│').map_or(line, str::trim)
}

/// Whether `screen` shows the measured native dialog: the question and its
/// footer, the batch's tab bar over one of its questions or its review, or
/// the plan menu.
fn dialog_shape(dialog: &api::Dialog, screen: &str) -> bool {
    match &dialog.content {
        api::DialogContent::Questions { questions } if dialog_batched(questions) => {
            batch_view(questions, screen).is_some()
        }
        api::DialogContent::Questions { questions } => {
            let screen: String = screen.lines().map(|l| squeeze(unbarred(l))).collect();
            let question = questions.first().map(|q| squeeze(&q.question)).unwrap_or_default();
            !question.is_empty()
                && screen.contains(&question)
                && screen.contains("Entertoselect")
                && screen.contains("Esctocancel")
        }
        api::DialogContent::Plan { .. } => {
            crate::plan_dialog::claude_at_default(&input_screen(screen).lines)
                != Err(crate::plan_dialog::NOT_RECOGNISED)
                && dialog_rows(screen).is_some_and(|rows| cursor(&rows).is_ok())
        }
        api::DialogContent::Trust { .. } => crate::trust_dialog::read_text(screen).is_some(),
    }
}

/// One row of a dialog, with the lines under it joined on.
struct Row {
    /// `None` for a several-choice question's `Next` or `Submit` row, which
    /// Claude Code draws unnumbered under the text row (T-571).
    number: Option<usize>,
    selected: bool,
    /// A several-choice row's mark: `[✔]` ticked, `[ ]` not (T-571).
    ticked: Option<bool>,
    text: String,
}

/// A plan change's words in the field, unsent (T-1432), and the call that
/// sends them: the walk presses Enter on a field that reads them whole.
const CHANGE_LEFT_TYPED: &str = "change typed, not sent: the same change sends it";

/// Why a walk stopped, with the keys already sent on record: a receipt
/// after `steps` keys says the cursor is no longer where the dialog opened,
/// and one whose plan change was pasted (`typed`, T-1432) says the words
/// are in the field, unsent.
/// The receipt's word for agy's feedback survey that stands after its skip
/// (T-1593), on the dialog walk and on the crown's accept alike.
pub(super) const AGY_SURVEY_OPEN: &str = "agy_survey_open";

fn walk_reason(reason: &str, steps: u8, typed: bool) -> String {
    if typed {
        format!("{reason}; {CHANGE_LEFT_TYPED}")
    } else if steps > 0 {
        format!("{reason}; cursor moved")
    } else {
        reason.to_string()
    }
}

/// A numbered row's parts: whether the cursor `❯` is on it, its number and
/// the rest of the line.
fn numbered(line: &str) -> Option<(bool, usize, &str)> {
    let (selected, number, label) = crate::plan_dialog::menu_row(line);
    Some((selected, number?, label))
}

/// The dialog's options (T-567): the numbered rows from its last `1.` down
/// to the footer, numbered one by one. A line under a row that is neither
/// numbered, the footer nor a rule is the rest of that row: a wrapped label,
/// or the description drawn under it. A several-choice row carries its
/// mark, and the `Next`/`Submit` row under the ticks is a row of its own
/// (T-571). `None` when the numbering skips.
fn dialog_rows(screen: &str) -> Option<Vec<Row>> {
    dialog_rows_to(screen, "Enter to select")
}

/// `dialog_rows`, with the words that close the list: Claude Code's
/// `Enter to select`, Codex's `enter to submit answer` or `Press enter to
/// confirm` (T-846).
fn dialog_rows_to(screen: &str, footer: &str) -> Option<Vec<Row>> {
    let lines: Vec<&str> = screen.lines().collect();
    let footer = lines.iter().rposition(|l| l.contains(footer)).unwrap_or(lines.len());
    let mut rows: Vec<Row> = Vec::new();
    let mut open = false;
    for line in &lines[..footer] {
        let line = line.trim();
        if let Some((selected, number, label)) = numbered(line) {
            let (ticked, label) = match (label.strip_prefix("[✔]"), label.strip_prefix("[ ]")) {
                (Some(rest), _) => (Some(true), rest.trim()),
                (_, Some(rest)) => (Some(false), rest.trim()),
                _ => (None, label),
            };
            rows.push(Row { number: Some(number), selected, ticked, text: label.to_string() });
            open = true;
            continue;
        }
        let (selected, _, rest) = crate::plan_dialog::menu_row(line);
        let ticks = rows.last().is_some_and(|r| r.ticked.is_some());
        if ticks && matches!(rest, "Next" | "Submit") {
            rows.push(Row { number: None, selected, ticked: None, text: rest.to_string() });
            open = false;
        } else if line.chars().all(|c| ('\u{2500}'..='\u{257f}').contains(&c)) {
            open = false;
        } else if let (true, Some(row)) = (open, rows.last_mut()) {
            row.text.push(' ');
            row.text.push_str(line);
        }
    }
    let first = rows.iter().rposition(|r| r.number == Some(1))?;
    let rows = rows.split_off(first);
    let numbers: Vec<usize> = rows.iter().filter_map(|r| r.number).collect();
    numbers.iter().enumerate().all(|(i, n)| *n == i + 1).then_some(rows)
}

/// Why no row reads as `want`: wrapped when a row starts with `want`, or
/// `want` starts with the row up to where the pane cut it (`…`).
fn label_miss(rows: &[Row], want: &str) -> Miss {
    let want = squeeze(want);
    let wrapped = rows.iter().any(|r| {
        let row = squeeze(&r.text);
        let head = row.split('…').next().unwrap_or_default();
        !head.is_empty() && (row.starts_with(&want) || want.starts_with(head))
    });
    if wrapped {
        Miss::LabelWrapped
    } else {
        Miss::LabelNotFound
    }
}

/// Where the cursor is: the one selected row, or none of the measured shape.
fn cursor(rows: &[Row]) -> Result<usize, Miss> {
    let mut selected = rows.iter().enumerate().filter(|(_, r)| r.selected);
    match (selected.next(), selected.next()) {
        (Some((at, _)), None) => Ok(at),
        _ => Err(Miss::ShapeUnrecognised),
    }
}

/// The one row reading as an option: its label, or its label then the
/// description Claude Code draws under it, wrapping aside.
fn option_row(rows: &[Row], label: &str, description: &str) -> Result<usize, Miss> {
    let (bare, described) = (squeeze(label), squeeze(&format!("{label}{description}")));
    let mut found = rows.iter().enumerate().filter(|(_, r)| {
        let row = squeeze(&r.text);
        row == bare || (!description.is_empty() && row == described)
    });
    match (found.next(), found.next()) {
        (Some((at, _)), None) => Ok(at),
        _ => Err(label_miss(rows, label)),
    }
}

/// The key that takes the cursor from row `from` toward row `to`, or `here`
/// once it is there.
fn toward(from: usize, to: usize, here: DialogStep) -> DialogStep {
    match from.cmp(&to) {
        std::cmp::Ordering::Less => DialogStep::Down,
        std::cmp::Ordering::Greater => DialogStep::Up,
        std::cmp::Ordering::Equal => here,
    }
}

/// What a batch or several-choice dialog shows (T-571).
enum View {
    /// One question's tab: which question, and its rows.
    Question { index: usize, rows: Vec<Row> },
    /// The review: each question and its answer as drawn, squeezed, and the
    /// `Submit answers` and `Cancel` rows.
    Review { answers: Vec<(String, String)>, rows: Vec<Row> },
}

/// Read the tab a batch or several-choice dialog shows, as measured on
/// Claude Code 2.1.287 (T-571). Under the tab bar `←  ☐ Color  ☒ Toppings
/// ✔ Submit  →` is either a question — its words, which must be exactly one
/// projected question's, then its rows down to the footer — or the review:
/// `Review your answers`, a `● question` and `→ answer` pair per question,
/// `Ready to submit your answers?` and its two rows. Anything else is no
/// view.
fn batch_view(questions: &[api::Question], screen: &str) -> Option<View> {
    let lines: Vec<&str> = screen.lines().collect();
    let bar = lines.iter().rposition(|l| {
        let l = l.trim();
        l.starts_with('←') && l.ends_with('→') && l.contains("✔ Submit")
    })?;
    let body = &lines[bar + 1..];
    let first = body.iter().position(|l| !l.trim().is_empty())?;
    if squeeze(body[first]) == "Reviewyouranswers" {
        let ready = body.iter().position(|l| squeeze(l) == "Readytosubmityouranswers?")?;
        let mut answers: Vec<(String, String)> = Vec::new();
        let mut answering = false;
        for line in &body[first + 1..ready] {
            let line = unbarred(line);
            if let Some(question) = line.strip_prefix('●') {
                answers.push((squeeze(question), String::new()));
                answering = false;
            } else if let Some(answer) = line.strip_prefix('→') {
                let item = answers.last_mut().filter(|_| !answering)?;
                item.1 = squeeze(answer);
                answering = true;
            } else if let Some(item) = answers.last_mut() {
                let part = if answering { &mut item.1 } else { &mut item.0 };
                part.push_str(&squeeze(line));
            }
        }
        let rows = dialog_rows(&body[ready + 1..].join("\n"))?;
        return Some(View::Review { answers, rows });
    }
    let at =
        first + body[first..].iter().position(|l| numbered(l).is_some_and(|(_, n, _)| n == 1))?;
    let words: String = body[first..at].iter().map(|l| squeeze(unbarred(l))).collect();
    let mut asked = questions.iter().enumerate().filter(|(_, q)| squeeze(&q.question) == words);
    let (Some((index, _)), None) = (asked.next(), asked.next()) else { return None };
    let tail = body[at..].join("\n");
    let footer = squeeze(&tail);
    if !footer.contains("Entertoselect") || !footer.contains("Esctocancel") {
        return None;
    }
    Some(View::Question { index, rows: dialog_rows(&tail)? })
}

/// Whether the review's `drawn` answer (squeezed) reads as `answer`. The
/// review lists several choices in the order they were ticked, joined by
/// `, `, so their order is not compared.
fn reads_answer(question: &api::Question, answer: &api::QuestionAnswer, drawn: &str) -> bool {
    fn any_order(drawn: &str, labels: &[String]) -> bool {
        labels.iter().enumerate().any(|(i, label)| {
            let Some(rest) = drawn.strip_prefix(label.as_str()) else { return false };
            let mut others = labels.to_vec();
            others.remove(i);
            match others.is_empty() {
                true => rest.is_empty(),
                false => rest.strip_prefix(',').is_some_and(|rest| any_order(rest, &others)),
            }
        })
    }
    let label = |i: &usize| question.options.get(*i).map(|o| squeeze(&o.label));
    match answer {
        api::QuestionAnswer::Choice { index } => label(index).is_some_and(|l| l == drawn),
        api::QuestionAnswer::Text { text } => squeeze(text) == drawn,
        api::QuestionAnswer::Choices { indices } => {
            let labels: Option<Vec<String>> = indices.iter().map(label).collect();
            labels.is_some_and(|labels| !labels.is_empty() && any_order(drawn, &labels))
        }
    }
}

/// Whether `dialog` on a `kind` seat takes Codex's own shapes (T-846): every
/// Codex dialog but the folder trust, whose walk (`trust_step`, from
/// `trust_dialog::read_text`) reads Claude Code's and Codex's alike (T-871).
fn codex_shapes(kind: SessionKind, dialog: &api::Dialog) -> bool {
    kind == SessionKind::Codex && !matches!(dialog.content, api::DialogContent::Trust { .. })
}

/// Whether `dialog` on a `kind` seat takes agy's own shapes (T-1235): every
/// agy dialog but the folder trust, which `trust_dialog::read_text` walks.
fn agy_shapes(kind: SessionKind, dialog: &api::Dialog) -> bool {
    kind == SessionKind::Agy && !matches!(dialog.content, api::DialogContent::Trust { .. })
}

/// `dialog_step` for the harness whose pane shows the dialog (T-846, T-1235):
/// Claude Code's measured shapes, Codex's, or agy's, and a Codex or agy
/// approval's rows.
fn dialog_step_for(
    kind: SessionKind,
    standing: Standing<'_>,
    screen: &str,
    cols: u16,
    cursor_x: Option<usize>,
    walk: &Walk,
) -> Result<DialogStep, Miss> {
    match standing {
        Standing::Approval(projection, allow) => match kind {
            SessionKind::Agy => agy_approval_step(screen, cols, allow, projection),
            _ => codex_approval_step_at(screen, cols, cursor_x, allow, projection),
        },
        Standing::Revise(dialog, text) if agy_shapes(kind, dialog) => agy_dialog_step(
            dialog,
            &api::DialogAnswer::Text { text: text.to_string() },
            screen,
            walk,
        ),
        // Only Claude's plan dialog and agy's artifact review have measured revise paths.
        Standing::Revise(..) if kind != SessionKind::Claude => Err(Miss::ShapeUnrecognised),
        Standing::Revise(dialog, text) => revise_step(dialog, text, screen, walk),
        Standing::Dialog(dialog, response) if codex_shapes(kind, dialog) => {
            codex_dialog_step_at(dialog, response, screen, cols, cursor_x)
        }
        Standing::Dialog(dialog, response) if agy_shapes(kind, dialog) => {
            agy_dialog_step(dialog, response, screen, walk)
        }
        Standing::Dialog(dialog, response) => dialog_step(dialog, response, screen, walk),
    }
}

/// `dialog_shape` for the harness whose pane shows the dialog (T-846, T-1235).
fn dialog_shape_for(kind: SessionKind, dialog: &api::Dialog, screen: &str) -> bool {
    if codex_shapes(kind, dialog) {
        codex_dialog_shape(dialog, screen)
    } else if agy_shapes(kind, dialog) {
        agy_dialog_shape(dialog, screen)
    } else {
        dialog_shape(dialog, screen)
    }
}

/// The answers a Codex dialog takes from the board (T-846), as measured on
/// Codex 0.163.0: one question's one choice (its row and Enter), a refusal
/// (Esc, which Codex reads as an interrupt) and a plan's accept (Enter on
/// `Yes, implement this plan`, T-420). Words typed into the question's
/// notes, several questions, several choices and a plan sent back are
/// unmeasured and stay the pane's.
fn codex_bound_answer(standing: Standing<'_>) -> Option<crate::agents::codex::dispatch::Answer> {
    use crate::agents::codex::dispatch::Answer;
    match standing {
        Standing::Dialog(dialog, response) => {
            let api::DialogContent::Questions { questions } = &dialog.content else { return None };
            let Plan::Single(api::QuestionAnswer::Choice { index }) =
                dialog_plan(dialog, response)?
            else {
                return None;
            };
            let [question] = questions.as_slice() else { return None };
            let label = question.options.get(index)?.label.clone();
            Some(Answer::Choice { label })
        }
        Standing::Approval(p, true) if p.tool == "command" => Some(Answer::AllowCommand),
        _ => None,
    }
}

fn codex_takes(dialog: &api::Dialog, response: &api::DialogAnswer) -> bool {
    match (&dialog.content, dialog_plan(dialog, response)) {
        (api::DialogContent::Questions { questions }, Some(Plan::Single(answer))) => {
            questions.len() == 1 && matches!(answer, api::QuestionAnswer::Choice { .. })
        }
        (api::DialogContent::Questions { .. }, Some(Plan::Reject)) => true,
        (api::DialogContent::Plan { .. }, Some(Plan::Accept)) => true,
        _ => false,
    }
}

/// Whether the phone's card answers this dialog (T-1218): what the board
/// tells the page beside it, and what `control_answers_here` holds keys
/// back for, so the two never disagree.
fn dialog_card_answers(kind: SessionKind, dialog: &api::Dialog) -> bool {
    match &dialog.content {
        api::DialogContent::Plan { .. } | api::DialogContent::Trust { .. } => true,
        api::DialogContent::Questions { questions } => dialog_answerable_for(kind, questions),
    }
}

/// The question shapes the board answers on a Codex seat (T-846): one
/// question with options, as `codex_takes` admits.
pub(super) fn dialog_answerable_for(kind: SessionKind, questions: &[api::Question]) -> bool {
    match kind {
        SessionKind::Codex => {
            questions.len() == 1
                && !questions[0].multi_select
                && !questions[0].options.is_empty()
                && dialog_answerable(questions)
        }
        _ => dialog_answerable(questions),
    }
}

/// Codex's question dialog, as measured on 0.163.0 (T-846): the question's
/// words, numbered rows (`label   description`, the cursor `›` on one), a
/// `None of the above` row Codex adds, and the footer `tab to add notes |
/// enter to submit answer | esc to interrupt`. The plan dialog is
/// `codex::plan_dialog`'s.
fn codex_dialog_shape(dialog: &api::Dialog, screen: &str) -> bool {
    match &dialog.content {
        api::DialogContent::Questions { questions } => {
            let squeezed: String = screen.lines().map(squeeze).collect();
            let question = questions.first().map(|q| squeeze(&q.question)).unwrap_or_default();
            questions.len() == 1
                && !question.is_empty()
                && squeezed.contains(&question)
                && squeezed.contains("entertosubmitanswer")
        }
        api::DialogContent::Plan { .. } => crate::agents::codex::plan_dialog(&input_screen(screen)),
        // The folder trust dialog never reaches Codex's shapes: `codex_shapes`
        // leaves it to the trust walk both harnesses share (T-871).
        api::DialogContent::Trust { .. } => false,
    }
}

/// A dialog walk's capture, each row bounded to `MAX_PANE_TAIL_COLS` (T-1571).
/// A Codex row past the bound is refused whole rather than clipped: clipping
/// could cut away the workspace divider and the sidebar the cursor stands in,
/// and the frame would read as the seat's (T-1493). `None` is no capture, so
/// no key goes.
fn bounded_dialog_capture(
    kind: SessionKind,
    lines: Vec<String>,
    cols: u16,
    cursor: Option<usize>,
) -> Option<(String, u16, Option<usize>)> {
    if kind == SessionKind::Codex && lines.iter().any(|l| l.chars().count() > MAX_PANE_TAIL_COLS) {
        return None;
    }
    let lines: Vec<String> =
        lines.into_iter().map(|l| l.chars().take(MAX_PANE_TAIL_COLS).collect()).collect();
    Some((lines.join("\n"), cols, cursor))
}

/// A captured Codex screen's seat side (T-1571): its rows cropped left of a
/// settled workspace divider, or `None` where a split cannot be placed. Every
/// key the board presses into a Codex dialog reads only this.
fn codex_main_text(screen: &str, cols: u16, cursor_x: Option<usize>) -> Option<(String, u16)> {
    use crate::agents::codex::{main_view, split_column};
    let mut screen = input_screen(screen);
    screen.cursor = cursor_x.map(|x| (x, 0));
    let width = match split_column(&screen)? {
        Some(split) => u16::try_from(split).unwrap_or(cols),
        None => cols,
    };
    let view = main_view(&screen)?;
    Some((view.lines.join("\n"), width))
}

/// A captured screen as the backend's `InputScreen`, without a cursor: the
/// plan-dialog check wants the lines alone.
fn input_screen(screen: &str) -> mesimon_backend_tmux::InputScreen {
    mesimon_backend_tmux::InputScreen {
        lines: screen.lines().map(str::to_string).collect(),
        cursor: None,
    }
}

/// One key of an answer into Codex's dialog (T-846): the cursor toward the
/// chosen option's row, then Enter (`enter to submit answer`); Esc for a
/// refusal; for a plan, Enter where the dialog stands at its `Yes` row
/// (`plan_dialog::codex_at_default`). Anything `codex_takes` does not admit
/// is no measured shape. Read on the seat's side of the pane (T-1571), with
/// the cursor's column from the same capture: a focused sidebar gets no key.
fn codex_dialog_step_at(
    dialog: &api::Dialog,
    response: &api::DialogAnswer,
    screen: &str,
    cols: u16,
    cursor_x: Option<usize>,
) -> Result<DialogStep, Miss> {
    let (main, _) = codex_main_text(screen, cols, cursor_x).ok_or(Miss::ShapeUnrecognised)?;
    let screen = main.as_str();
    let plan = dialog_plan(dialog, response).ok_or(Miss::ShapeUnrecognised)?;
    if !codex_takes(dialog, response) || !codex_dialog_shape(dialog, screen) {
        return Err(Miss::ShapeUnrecognised);
    }
    match (&dialog.content, plan) {
        (api::DialogContent::Plan { .. }, Plan::Accept) => {
            crate::plan_dialog::codex_at_default(&input_screen(screen))
                .map(|_| DialogStep::Submit)
                .map_err(|_| Miss::ShapeUnrecognised)
        }
        (api::DialogContent::Questions { .. }, Plan::Reject) => {
            let rows =
                dialog_rows_to(screen, "enter to submit answer").ok_or(Miss::ShapeUnrecognised)?;
            cursor(&rows)?;
            Ok(DialogStep::Reject)
        }
        (
            api::DialogContent::Questions { questions },
            Plan::Single(api::QuestionAnswer::Choice { index }),
        ) => {
            let option = questions[0].options.get(index).ok_or(Miss::ShapeUnrecognised)?;
            let rows =
                dialog_rows_to(screen, "enter to submit answer").ok_or(Miss::ShapeUnrecognised)?;
            let current = cursor(&rows)?;
            let target = option_row(&rows, &option.label, &option.description)?;
            Ok(toward(current, target, DialogStep::Submit))
        }
        _ => Err(Miss::ShapeUnrecognised),
    }
}

/// One key of an approval's answer into Codex's dialog (T-846), as measured
/// on 0.163.0: numbered rows under the request, the first `Yes, proceed
/// (y)`, the last `No, and tell Codex what to do differently (esc)`, the
/// cursor `›` on one, and the footer `Press enter to confirm or esc to
/// cancel`. An allow walks to the first `Yes` row, a deny to the `No` row,
/// and Enter confirms. The key is bound to the request the phone answered,
/// not its rows alone (T-1227): the request must be one the board can bind
/// (`codex_binding`) and the screen must draw it exactly under the command
/// dialog's heading (`codex_draws`), so a dialog that replaced it between
/// the tap and the key gets nothing. The request's standing is re-read each key from
/// the projection the snapshot keeps.
#[cfg(test)]
fn codex_approval_step(
    screen: &str,
    cols: u16,
    allow: bool,
    projection: &api::Permission,
) -> Result<DialogStep, Miss> {
    codex_approval_step_at(screen, cols, None, allow, projection)
}

/// `codex_approval_step` on the seat's side of the pane (T-1571): its rows
/// cropped left of a settled divider and wrapped at that side's width, and no
/// key while the cursor stands in the sidebar.
fn codex_approval_step_at(
    screen: &str,
    cols: u16,
    cursor_x: Option<usize>,
    allow: bool,
    projection: &api::Permission,
) -> Result<DialogStep, Miss> {
    let (main, cols) = codex_main_text(screen, cols, cursor_x).ok_or(Miss::ShapeUnrecognised)?;
    let screen = main.as_str();
    if !screen.lines().any(|l| l.contains("Press enter to confirm")) {
        return Err(Miss::ShapeUnrecognised);
    }
    if !codex_binding(projection).is_some_and(|b| codex_draws(screen, cols, &b)) {
        return Err(Miss::LabelNotFound);
    }
    let rows = dialog_rows_to(screen, "Press enter to confirm").ok_or(Miss::ShapeUnrecognised)?;
    let current = cursor(&rows)?;
    let yes = rows.iter().position(|r| r.text.starts_with("Yes"));
    let no = rows.iter().rposition(|r| r.text.starts_with("No"));
    let (Some(yes), Some(no)) = (yes, no) else { return Err(Miss::ShapeUnrecognised) };
    if rows.iter().filter(|r| r.text.starts_with("No")).count() != 1 {
        return Err(Miss::ShapeUnrecognised);
    }
    Ok(toward(current, if allow { yes } else { no }, DialogStep::Submit))
}

/// What a Codex approval's dialog must draw for the board to press a key on
/// it (T-1227): the command's words as the dialog shows them, and its
/// reason where it has one.
#[derive(Debug, PartialEq, Eq)]
struct CodexBinding {
    command: String,
    reason: Option<String>,
}

/// The binding of a Codex approval the board can answer, or `None`: then
/// the phone gets no card for it (`control_codex_ask`) and the Terminal
/// tab's keys answer the agent's own dialog. Only a command's approval
/// (`what: command`) draws a command; an edit's, a permission's or a
/// tool's do not. The command is unwrapped as the dialog unwraps it: the
/// script of a `bash|zsh|sh -lc|-c '…'`, read by `shell_words`, else the
/// command as the item spells it (an argv is joined so `shell_words` reads
/// it back, `observation::command_text`). The command and the reason must
/// each be one plain line (`plain_line`), and neither cut by the snapshot's
/// bound (a trailing `…`): no blank is taken as another, so `a  b` and
/// `a b`, or a line break and a blank, are never one command.
fn codex_binding(projection: &api::Permission) -> Option<CodexBinding> {
    if projection.tool != "command" {
        return None;
    }
    let raw = projection.input["command"].as_str().filter(|c| !c.ends_with('…'))?;
    let words = shell_words(raw)?;
    let shell = |w: &str| matches!(w.rsplit('/').next(), Some("bash" | "zsh" | "sh"));
    let command = match words.as_slice() {
        [sh, flag, script] if shell(sh) && matches!(flag.as_str(), "-lc" | "-c") => script.clone(),
        _ => raw.to_string(),
    };
    let reason = match projection.input.get("reason") {
        None | Some(serde_json::Value::Null) => None,
        Some(r) => Some(r.as_str().filter(|r| !r.ends_with('…'))?.to_string()),
    };
    (plain_line(&command) && reason.as_deref().is_none_or(plain_line))
        .then_some(CodexBinding { command, reason })
}

/// Text a screen can show exactly (T-1227): printable ASCII alone (0x20 to
/// 0x7E, round 3: one character is one column, and no blank but the plain
/// space), never two blanks in a row nor one at either end.
fn plain_line(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with(' ')
        && !s.ends_with(' ')
        && !s.contains("  ")
        && s.bytes().all(printable_ascii)
}

/// A byte of printable ASCII, the space included (T-1227 round 3).
fn printable_ascii(b: u8) -> bool {
    (0x20..=0x7e).contains(&b)
}

/// A POSIX shell's words of `line`: blanks split, `'…'` is literal, `"…"`
/// takes a backslash before `"`, `\\`, `$` or a backtick, and a backslash
/// outside quotes takes the next character. `None` on an open quote.
fn shell_words(line: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => words.extend(word.take()),
            '\'' => {
                let w = word.get_or_insert_with(String::new);
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => w.push(c),
                    }
                }
            }
            '"' => {
                let w = word.get_or_insert_with(String::new);
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => match chars.next()? {
                            c @ ('"' | '\\' | '$' | '`') => w.push(c),
                            '\n' => {}
                            c => {
                                w.push('\\');
                                w.push(c);
                            }
                        },
                        c => w.push(c),
                    }
                }
            }
            '\\' => word.get_or_insert_with(String::new).push(chars.next()?),
            c => word.get_or_insert_with(String::new).push(c),
        }
    }
    words.extend(word);
    Some(words)
}

/// The columns Codex's approval dialog leaves unused at a line's right
/// end, at most, as measured on 0.163.0 at 80 columns (T-846's capture: a
/// row wrapped after 75). A line break counts as Codex's wrap only where
/// the next word would not have fitted within `cols` less this.
const CODEX_WRAP_MARGIN: u16 = 5;

/// The heading of Codex's command approval, as measured on 0.163.0 (T-846).
const CODEX_COMMAND_HEADING: &str = "Would you like to run the following command?";

/// Whether Codex's approval dialog on `screen`, `cols` wide, draws
/// `binding` exactly (T-1227), found by fixed markers, not by blank lines:
/// the pane's capture drops every blank line (`capture_tail_sized`), so
/// blank lines are skipped here and a screen reads the same with or
/// without them. Above the rows (the last `1.` over the footer, as
/// `dialog_rows_to` reads them) exactly one line begins `$ `: it and every
/// line under it down to the rows are the command. Above it, the nearest
/// `CODEX_COMMAND_HEADING`; between the two, an `Environment: ` line if
/// drawn, then nothing for a request with no reason, or for one with a
/// reason the lines that spell it after `Reason: `. Each spells its text
/// whole (`codex_spells`).
fn codex_draws(screen: &str, cols: u16, binding: &CodexBinding) -> bool {
    let lines: Vec<&str> = screen.lines().filter(|l| !l.trim().is_empty()).collect();
    let Some(footer) = lines.iter().rposition(|l| l.contains("Press enter to confirm")) else {
        return false;
    };
    let Some(rows) =
        lines[..footer].iter().rposition(|l| numbered(l.trim()).is_some_and(|(_, n, _)| n == 1))
    else {
        return false;
    };
    let dollar = |l: &&str| l.trim_start().starts_with("$ ");
    let (Some(start), 1) =
        (lines[..rows].iter().position(dollar), lines[..rows].iter().filter(|l| dollar(l)).count())
    else {
        return false;
    };
    if !codex_spells(&lines[start..rows], "$ ", &binding.command, cols) {
        return false;
    }
    let Some(heading) = lines[..start].iter().rposition(|l| l.trim() == CODEX_COMMAND_HEADING)
    else {
        return false;
    };
    let mut between = &lines[heading + 1..start];
    if between.first().is_some_and(|l| l.trim_start().starts_with("Environment: ")) {
        between = &between[1..];
    }
    match (&binding.reason, between) {
        (None, []) => true,
        (Some(text), drawn) if !drawn.is_empty() => codex_spells(drawn, "Reason: ", text, cols),
        _ => false,
    }
}

/// Whether `lines`, a paragraph of Codex's dialog `cols` wide, spell `text`
/// exactly: the first line its indent, `lead` and then the text's start;
/// each next line the same indent and the text's next part, joined by the
/// one blank Codex's wrap took or by none (a wrap may break a word). A
/// line break counts only where it is a wrap: the line before it could
/// not have held the next line's first word (`CODEX_WRAP_MARGIN`); with
/// the width unknown (`cols` 0) no break counts. Every line is printable
/// ASCII once the ASCII spaces padding its end are trimmed (round 3):
/// anything else is refused, never trimmed or skipped, so a byte counts a
/// column and a trailing no-break space is no padding.
fn codex_spells(lines: &[&str], lead: &str, text: &str, cols: u16) -> bool {
    let lines: Vec<&str> = lines.iter().map(|l| l.trim_end_matches(' ')).collect();
    let Some(first) = lines.first() else { return false };
    if (cols == 0 && lines.len() > 1) || !lines.iter().all(|l| l.bytes().all(printable_ascii)) {
        return false;
    }
    let indent = first.len() - first.trim_start_matches(' ').len();
    let width = usize::from(cols.saturating_sub(CODEX_WRAP_MARGIN));
    let Some(head) = first[indent..].strip_prefix(lead) else { return false };
    let mut parts = vec![head];
    for pair in lines.windows(2) {
        let Some(body) = pair[1].strip_prefix(&first[..indent]).filter(|b| !b.starts_with(' '))
        else {
            return false;
        };
        let word = body.split(' ').next().unwrap_or_default().len();
        if pair[0].len() + 1 + word <= width {
            return false;
        }
        parts.push(body);
    }
    fn spells(rest: &str, parts: &[&str]) -> bool {
        let Some((part, more)) = parts.split_first() else { return rest.is_empty() };
        [rest.strip_prefix(' '), Some(rest)]
            .into_iter()
            .flatten()
            .filter_map(|r| r.strip_prefix(part))
            .any(|r| spells(r, more))
    }
    text.strip_prefix(parts[0]).is_some_and(|rest| spells(rest, &parts[1..]))
}

/// The columns agy's inline preview leaves unused at a line's right end when
/// wrapping (`WrapAll` at `width - 4`, measured on 1.5.13, T-1235).
const AGY_WRAP_MARGIN: u16 = 6;

/// `codex_spells` with agy's wrap margin.
fn agy_spells(lines: &[&str], lead: &str, text: &str, cols: u16) -> bool {
    let lines: Vec<&str> = lines.iter().map(|l| l.trim_end_matches(' ')).collect();
    let Some(first) = lines.first() else { return false };
    if (cols == 0 && lines.len() > 1) || !lines.iter().all(|l| l.bytes().all(printable_ascii)) {
        return false;
    }
    let indent = first.len() - first.trim_start_matches(' ').len();
    let width = usize::from(cols.saturating_sub(AGY_WRAP_MARGIN));
    let Some(head) = first[indent..].strip_prefix(lead) else { return false };
    let mut parts = vec![head];
    for pair in lines.windows(2) {
        let Some(body) = pair[1].strip_prefix(&first[..indent]).filter(|b| !b.starts_with(' '))
        else {
            return false;
        };
        let word = body.split(' ').next().unwrap_or_default().len();
        if pair[0].len() + 1 + word <= width {
            return false;
        }
        parts.push(body);
    }
    fn spells(rest: &str, parts: &[&str]) -> bool {
        let Some((part, more)) = parts.split_first() else { return rest.is_empty() };
        [rest.strip_prefix(' '), Some(rest)]
            .into_iter()
            .flatten()
            .filter_map(|r| r.strip_prefix(part))
            .any(|r| spells(r, more))
    }
    text.strip_prefix(parts[0]).is_some_and(|rest| spells(rest, &parts[1..]))
}

/// One numbered row of an agy dialog (`> 1. …` selected, `  2. …` not,
/// measured on 1.5.8 and 1.5.13, T-1235). Kept separate from `numbered` so
/// markdown quotes (`> 1. …`) never read as Claude Code menu rows.
fn agy_numbered(line: &str) -> Option<(bool, usize, &str)> {
    let (selected, rest) = if let Some(rest) = line.trim_start().strip_prefix("> ") {
        (true, rest.trim_start())
    } else if line.starts_with("  ") && !line.trim_start().starts_with('>') {
        (false, line.trim_start())
    } else {
        return None;
    };
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 || digits > 2 {
        return None;
    }
    let number: usize = rest[..digits].parse().ok()?;
    let label = rest[digits..].strip_prefix('.')?.trim_start();
    (number > 0).then_some((selected, number, label.trim_end()))
}

fn is_box_rule(line: &str) -> bool {
    let t = line.trim();
    !t.is_empty() && t.chars().all(|c| ('\u{2500}'..='\u{257f}').contains(&c))
}

/// Read agy's numbered rows from its last `1.` down to `end` (exclusive).
/// Multi-select options carry `[x]` / `[ ]` marks; wrapped continuation lines
/// join onto their row; any stray `>` line (such as `tab Amend`'s editor)
/// rejects the menu.
fn agy_rows_slice(lines: &[&str]) -> Option<Vec<Row>> {
    let mut rows: Vec<Row> = Vec::new();
    let mut open = false;
    for raw in lines {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some((selected, number, label)) = agy_numbered(raw) {
            let (ticked, label) = match (label.strip_prefix("[x]"), label.strip_prefix("[ ]")) {
                (Some(rest), _) => (Some(true), rest.trim()),
                (_, Some(rest)) => (Some(false), rest.trim()),
                _ => (None, label),
            };
            rows.push(Row { number: Some(number), selected, ticked, text: label.to_string() });
            open = true;
            continue;
        }
        if is_box_rule(trimmed) {
            open = false;
        } else if open && trimmed.starts_with('>') {
            return None;
        } else if let (true, Some(row)) = (open, rows.last_mut()) {
            row.text.push(' ');
            row.text.push_str(trimmed);
        }
    }
    let first = rows.iter().rposition(|r| r.number == Some(1))?;
    let rows = rows.split_off(first);
    let numbers: Vec<usize> = rows.iter().filter_map(|r| r.number).collect();
    numbers.iter().enumerate().all(|(i, n)| *n == i + 1).then_some(rows)
}

/// What an agy confirmation dialog must draw before the board presses a key
/// on it (T-1235).
#[derive(Debug, PartialEq, Eq)]
enum AgyBinding {
    Command { command: String },
    FileCreateOrWrite { path: String },
    FileEdit { path: String },
    FileRead { path: String },
    Mcp { server: String, tool: String },
}

/// The ordinary command a card can bind, or why this call belongs in Terminal.
fn agy_command(input: &serde_json::Value) -> Result<&str, &'static str> {
    const UNVERIFIED: &str = "The card can't verify the whole command. Review it in Terminal.";
    match input.get("BypassSandbox") {
        Some(serde_json::Value::Bool(true)) => {
            return Err("This command asks to run outside agy's sandbox. Review it in Terminal.");
        }
        None | Some(serde_json::Value::Null | serde_json::Value::Bool(false)) => {}
        _ => return Err(UNVERIFIED),
    }
    input["CommandLine"].as_str().filter(|s| plain_line(s)).ok_or(UNVERIFIED)
}

fn agy_binding(projection: &api::Permission) -> Option<AgyBinding> {
    let plain = |k: &str| {
        projection
            .input
            .get(k)
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.ends_with('…') && plain_line(s))
            .map(str::to_string)
    };
    let path = |keys: &[&str]| keys.iter().find_map(|k| plain(k));
    match projection.tool.as_str() {
        "run_command" => {
            Some(AgyBinding::Command { command: agy_command(&projection.input).ok()?.into() })
        }
        "write_to_file" | "write_file" => {
            Some(AgyBinding::FileCreateOrWrite { path: path(&["TargetFile", "Path"])? })
        }
        "replace_file_content" | "multi_replace_file_content" | "edit_file" | "sed_file" => {
            Some(AgyBinding::FileEdit {
                path: path(&["TargetFile", "target_file", "Path", "File"])?,
            })
        }
        "view_file" | "read_file" => {
            Some(AgyBinding::FileRead { path: path(&["AbsolutePath", "Path"])? })
        }
        "call_mcp_tool" => {
            Some(AgyBinding::Mcp { server: plain("ServerName")?, tool: plain("ToolName")? })
        }
        _ => None,
    }
}

/// Whether `line` is `<path>  +<n>` / `<path>  +<n> -<m>`, as agy's file
/// creation and edit previews draw their header (measured on 1.5.13, T-1235).
fn agy_file_stats_header(line: &str, path: &str) -> bool {
    let Some(rest) = line.trim().strip_prefix(path) else { return false };
    let Some(stats) = rest.strip_prefix("  ") else { return false };
    let parts: Vec<&str> = stats.split_whitespace().collect();
    (1..=2).contains(&parts.len())
        && parts.iter().all(|p| {
            p.strip_prefix(['+', '-'])
                .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
        })
}

/// Verify `screen` draws `binding` whole above its confirmation prompt and
/// return the exact `(allow_label, deny_label)` one-time choices for that
/// dialog (T-1235). Never returns an `always` or `Persist to settings.json`
/// label.
fn agy_draws(
    screen: &str,
    cols: u16,
    binding: &AgyBinding,
) -> Option<(&'static str, &'static str)> {
    if screen.contains("Expanded Tool Permission Editor") || screen.contains("scroll Full Command")
    {
        return None;
    }
    let raw_lines: Vec<&str> = screen.lines().filter(|l| !l.trim().is_empty()).collect();
    let footer = raw_lines.iter().rposition(|l| l.contains("Navigate"))?;
    let rows_at = raw_lines[..footer]
        .iter()
        .rposition(|l| agy_numbered(l).is_some_and(|(_, n, _)| n == 1))?;
    let mut above = &raw_lines[..rows_at];
    let rule = above.iter().rposition(|l| is_box_rule(l));
    if let Some(r) = rule {
        above = &above[r + 1..];
    }
    if above
        .last()
        .is_some_and(|l| l.contains("Confirm the command is safe to run outside of the sandbox"))
    {
        return None;
    }
    let (&prompt_line, mut preview) = above.split_last()?;
    let prompt = prompt_line.trim();
    if preview.last().is_some_and(|l| l.trim() == "shift+tab to auto-approve file edits") {
        preview = &preview[..preview.len() - 1];
    }
    if preview.last().is_some_and(|l| l.trim_start().starts_with("Reason: ")) {
        preview = &preview[..preview.len() - 1];
    }
    fn after_req<'a>(lines: &'a [&'a str]) -> &'a [&'a str] {
        match lines.first().map(|l| l.trim()) {
            Some("Requesting permission for:") => &lines[1..],
            _ => lines,
        }
    }
    match binding {
        AgyBinding::Command { command } => {
            if prompt != "Run this command?"
                || preview
                    .iter()
                    .any(|l| l.trim() == "Full command:" || l.contains(['⋮', '…', '⋯']))
            {
                return None;
            }
            let req = preview.iter().rposition(|l| l.trim() == "Requesting permission for:")?;
            if preview.iter().filter(|l| l.trim() == "Requesting permission for:").count() != 1 {
                return None;
            }
            let cmd = &preview[req + 1..];
            agy_spells(cmd, "", command, cols).then_some(("Yes, run command", "No, cancel"))
        }
        AgyBinding::FileCreateOrWrite { path } => {
            let body = after_req(preview);
            let head = body.first()?.trim();
            match prompt {
                "Allow creation of this file?"
                    if head == format!("New file: {path}") || agy_file_stats_header(head, path) =>
                {
                    Some(("Yes, allow creation", "No, deny creation"))
                }
                "Accept this file edit?"
                    if head == format!("Edit: {path}") || agy_file_stats_header(head, path) =>
                {
                    Some(("Yes, accept this change", "No, reject this change"))
                }
                "Allow access to this file?" if agy_spells(body, "Write: ", path, cols) => {
                    Some(("Yes, allow access", "No, deny access"))
                }
                _ => None,
            }
        }
        AgyBinding::FileEdit { path } => {
            let body = after_req(preview);
            let head = body.first()?.trim();
            match prompt {
                "Accept this file edit?"
                    if head == format!("Edit: {path}") || agy_file_stats_header(head, path) =>
                {
                    Some(("Yes, accept this change", "No, reject this change"))
                }
                "Allow access to this file?"
                    if agy_spells(body, "Write: ", path, cols)
                        || agy_spells(body, "Edit: ", path, cols) =>
                {
                    Some(("Yes, allow access", "No, deny access"))
                }
                "Do you want to proceed?"
                    if agy_spells(body, "", path, cols)
                        || agy_spells(body, "Edit: ", path, cols)
                        || agy_spells(body, "Write: ", path, cols) =>
                {
                    Some(("Yes, proceed", "No, cancel"))
                }
                _ => None,
            }
        }
        AgyBinding::FileRead { path } => {
            if prompt != "Allow access to this file?" {
                return None;
            }
            let body = after_req(preview);
            agy_spells(body, "Read: ", path, cols)
                .then_some(("Yes, allow access", "No, deny access"))
        }
        AgyBinding::Mcp { server, tool } => {
            if prompt != "Allow calling this tool?" {
                return None;
            }
            let body = after_req(preview);
            let target = format!("{tool} (server: {server})");
            agy_spells(body, "", &target, cols)
                .then_some(("Yes, allow tool call", "No, deny tool call"))
        }
    }
}

/// One key of an approval's answer into agy's confirmation dialog (T-1235),
/// bound to the `PreToolUse` call `projection` carries and walking only to the
/// one-time allow or deny row — never `Persist to settings.json`, `always`, or
/// `Auto mode`.
fn agy_approval_step(
    screen: &str,
    cols: u16,
    allow: bool,
    projection: &api::Permission,
) -> Result<DialogStep, Miss> {
    let lines: Vec<&str> = screen.lines().collect();
    let Some(footer) = lines.iter().rposition(|l| l.contains("Navigate")) else {
        return Err(Miss::ShapeUnrecognised);
    };
    let Some(binding) = agy_binding(projection) else {
        return Err(Miss::LabelNotFound);
    };
    let Some((yes_label, no_label)) = agy_draws(screen, cols, &binding) else {
        return Err(Miss::LabelNotFound);
    };
    let rows = agy_rows_slice(&lines[..footer]).ok_or(Miss::ShapeUnrecognised)?;
    let current = cursor(&rows)?;
    let find_exact = |want: &str| -> Option<usize> {
        let mut hits = rows.iter().enumerate().filter(|(_, r)| r.text.trim() == want);
        match (hits.next(), hits.next()) {
            (Some((at, r)), None)
                if !r.text.contains("Persist")
                    && !r.text.contains("always")
                    && !r.text.contains("Auto mode") =>
            {
                Some(at)
            }
            _ => None,
        }
    };
    let (Some(yes), Some(no)) = (find_exact(yes_label), find_exact(no_label)) else {
        return Err(Miss::ShapeUnrecognised);
    };
    Ok(toward(current, if allow { yes } else { no }, DialogStep::Submit))
}

struct AgyQuestionView {
    index: usize,
    rows: Vec<Row>,
    write_in: Option<String>,
}

/// Read agy's `ask_question` screen (measured on 1.5.13, T-1235): `Question
/// K/N: <question>` (or `<question>` on a single question), numbered options
/// (`[x]` / `[ ]` on multi-select) ending in `Write-in...`, and either the
/// `↑/↓ Navigate · … · esc Skip` footer or the open `Your answer:` field over
/// `enter Submit · esc Back`.
fn agy_question_view(questions: &[api::Question], screen: &str) -> Option<AgyQuestionView> {
    let lines: Vec<&str> = screen.lines().collect();
    let (menu_end, write_in) = if let Some(footer) =
        lines.iter().rposition(|l| l.contains("esc Back") && l.contains("enter "))
    {
        if lines[..footer].iter().any(|l| l.contains("Navigate")) {
            return None;
        }
        let your = lines[..footer].iter().rposition(|l| l.trim() == "Your answer:")?;
        let typed: String = lines[your + 1..footer].iter().map(|l| squeeze(l)).collect();
        (your, Some(typed))
    } else {
        let footer =
            lines.iter().rposition(|l| l.contains("Navigate") && l.contains("esc Skip"))?;
        if lines[..footer].iter().any(|l| l.trim() == "Your answer:") {
            return None;
        }
        (footer, None)
    };
    let rows = agy_rows_slice(&lines[..menu_end])?;
    if rows.len() < 2
        || squeeze(&rows.last()?.text) != "Write-in..."
        || rows.last()?.ticked.is_some()
    {
        return None;
    }
    let first_row =
        lines[..menu_end].iter().rposition(|l| agy_numbered(l).is_some_and(|(_, n, _)| n == 1))?;
    let start = lines[..first_row].iter().rposition(|l| is_box_rule(l)).map_or(0, |r| r + 1);
    let asked_words: String = lines[start..first_row].iter().map(|l| squeeze(l)).collect();
    let total = questions.len();
    let mut matched = questions.iter().enumerate().filter(|(i, q)| {
        let q_words = squeeze(&q.question);
        let numbered_head = format!("Question{}/{total}:{q_words}", i + 1);
        asked_words == numbered_head || (total == 1 && asked_words == q_words)
    });
    let (Some((index, _)), None) = (matched.next(), matched.next()) else { return None };
    if write_in.is_some() && cursor(&rows).ok() != Some(rows.len() - 1) {
        return None;
    }
    Some(AgyQuestionView { index, rows, write_in })
}

fn agy_plan_answer(response: &api::DialogAnswer) -> bool {
    match response {
        api::DialogAnswer::Accept | api::DialogAnswer::Reject => true,
        api::DialogAnswer::Text { text } => {
            dialog_text_ok(text) && !mesimon_core::road::is_command(text)
        }
        _ => false,
    }
}

fn agy_dialog_shape(dialog: &api::Dialog, screen: &str) -> bool {
    match &dialog.content {
        api::DialogContent::Questions { questions } => {
            agy_question_view(questions, screen).is_some()
        }
        api::DialogContent::Plan { .. } => {
            crate::plan_dialog::artifact_view(screen, &dialog.request).is_some()
        }
        api::DialogContent::Trust { .. } => false,
    }
}

/// One key of an answer into agy's `ask_question` dialog (T-1235): single
/// choice, multi-select (`[x]` / `[ ]` toggled by Space, Enter on an option
/// row), write-in (`Write-in...` -> Enter -> `Your answer:` -> paste -> Enter),
/// batches of 1..=4 questions (`Question K/N`), and Escape to skip/decline.
fn agy_dialog_step(
    dialog: &api::Dialog,
    response: &api::DialogAnswer,
    screen: &str,
    walk: &Walk,
) -> Result<DialogStep, Miss> {
    if crate::agents::agy::artifacts::is_plan_request(&dialog.request) {
        use crate::plan_dialog::{artifact_view, ArtifactView};
        if !agy_plan_answer(response) {
            return Err(Miss::ShapeUnrecognised);
        }
        let accept = matches!(response, api::DialogAnswer::Accept);
        return match artifact_view(screen, &dialog.request) {
            Some(ArtifactView::Closed) if walk.artifacts_opened => Ok(DialogStep::Wait),
            Some(ArtifactView::Closed) => Ok(DialogStep::OpenArtifacts),
            Some(ArtifactView::Selected) => Ok(DialogStep::ReviewArtifact { accept }),
            Some(ArtifactView::Survey) if !walk.survey_skipped => Ok(DialogStep::SkipSurvey),
            Some(ArtifactView::Survey) if walk.survey_waits < 2 => Ok(DialogStep::Wait),
            Some(ArtifactView::Survey) => Err(Miss::AgySurvey),
            None => Err(Miss::ShapeUnrecognised),
        };
    }
    let plan = dialog_plan(dialog, response).ok_or(Miss::ShapeUnrecognised)?;
    let api::DialogContent::Questions { questions } = &dialog.content else {
        return Err(Miss::ShapeUnrecognised);
    };
    let view = agy_question_view(questions, screen).ok_or(Miss::ShapeUnrecognised)?;
    let current = cursor(&view.rows)?;
    if plan == Plan::Reject {
        return if view.write_in.is_some() || view.index + 1 < questions.len() {
            Ok(DialogStep::EscapeNext)
        } else {
            Ok(DialogStep::Reject)
        };
    }
    let answer = match &plan {
        Plan::Single(a) if view.index == 0 && questions.len() == 1 => a,
        Plan::Batch(answers) => answers.get(view.index).ok_or(Miss::ShapeUnrecognised)?,
        _ => return Err(Miss::ShapeUnrecognised),
    };
    let question = &questions[view.index];
    let n = question.options.len();
    if view.rows.len() != n + 1 {
        return Err(Miss::ShapeUnrecognised);
    }
    let text_row = n;
    let finish =
        if view.index + 1 == questions.len() { DialogStep::Submit } else { DialogStep::Next };
    if let Some(typed) = &view.write_in {
        let api::QuestionAnswer::Text { text } = answer else {
            return Err(Miss::FieldTouched);
        };
        if !walk.pasted.contains(&view.index) {
            return if typed.is_empty() {
                Ok(DialogStep::Paste { question: view.index, text: text.clone() })
            } else {
                Err(Miss::FieldTouched)
            };
        }
        return if *typed == squeeze(text) {
            Ok(finish)
        } else if typed.is_empty() {
            Ok(DialogStep::Wait)
        } else {
            Err(Miss::FieldTouched)
        };
    }
    if !question.multi_select && view.rows[..n].iter().any(|r| r.ticked.is_some()) {
        return Err(Miss::ShapeUnrecognised);
    }
    if question.multi_select {
        for (i, option) in question.options.iter().enumerate() {
            option_row(&view.rows[i..=i], &option.label, &option.description)
                .map_err(|_| label_miss(&view.rows[..n], &option.label))?;
            if view.rows[i].ticked.is_none() {
                return Err(Miss::ShapeUnrecognised);
            }
        }
    }
    match answer {
        api::QuestionAnswer::Choice { index: pick } => {
            let option = question.options.get(*pick).ok_or(Miss::ShapeUnrecognised)?;
            let target = option_row(&view.rows[..n], &option.label, &option.description)?;
            Ok(toward(current, target, finish))
        }
        api::QuestionAnswer::Choices { indices } => {
            for i in 0..n {
                let ticked = view.rows[i].ticked.ok_or(Miss::ShapeUnrecognised)?;
                let want = indices.contains(&i);
                if ticked != want {
                    return match (current == i, walk.toggled == Some((view.index, i))) {
                        (false, _) => Ok(toward(current, i, DialogStep::Up)),
                        (true, true) => Err(Miss::TickNotTaken),
                        (true, false) => Ok(DialogStep::Toggle { question: view.index, row: i }),
                    };
                }
            }
            let anchor = *indices.first().ok_or(Miss::ShapeUnrecognised)?;
            if current >= n {
                Ok(toward(current, anchor, finish))
            } else {
                Ok(finish)
            }
        }
        api::QuestionAnswer::Text { .. } => {
            if walk.pasted.contains(&view.index) {
                return Err(Miss::ShapeUnrecognised);
            }
            if question.multi_select {
                for i in 0..n {
                    if view.rows[i].ticked == Some(true) {
                        return match (current == i, walk.toggled == Some((view.index, i))) {
                            (false, _) => Ok(toward(current, i, DialogStep::Up)),
                            (true, true) => Err(Miss::TickNotTaken),
                            (true, false) => {
                                Ok(DialogStep::Toggle { question: view.index, row: i })
                            }
                        };
                    }
                }
            }
            Ok(toward(current, text_row, DialogStep::Next))
        }
    }
}

/// Recognize only measured native menus, reading the whole dialog (T-567).
/// A row reads as an option when, wrapping aside, it is the option's label,
/// or its label and then its description. Missing, ambiguous or several
/// selections, unmeasured shapes and MCP forms yield no key. A batch or a
/// several-choice question walks its tabs (T-571). This never infers
/// success: only the hook edge does.
fn dialog_step(
    dialog: &api::Dialog,
    response: &api::DialogAnswer,
    screen: &str,
    walk: &Walk,
) -> Result<DialogStep, Miss> {
    let plan = dialog_plan(dialog, response).ok_or(Miss::ShapeUnrecognised)?;
    if let api::DialogContent::Trust { .. } = &dialog.content {
        return trust_step(&plan, screen);
    }
    if let api::DialogContent::Plan { .. } = &dialog.content {
        if !dialog_shape(dialog, screen) {
            return Err(Miss::ShapeUnrecognised);
        }
        return match plan {
            Plan::Accept => crate::plan_dialog::claude_at_default(&input_screen(screen).lines)
                .map(|()| DialogStep::Submit)
                .map_err(|_| Miss::ShapeUnrecognised),
            Plan::Reject => Ok(DialogStep::Reject),
            _ => Err(Miss::ShapeUnrecognised),
        };
    }
    if let api::DialogContent::Questions { questions } = &dialog.content {
        if dialog_batched(questions) {
            return batch_step(questions, &plan, screen, walk);
        }
    }
    let (label, description) = match (&dialog.content, &plan) {
        (api::DialogContent::Questions { questions }, Plan::Single(answer)) => match answer {
            api::QuestionAnswer::Choice { index } => {
                let option = &questions[0].options[*index];
                (option.label.clone(), option.description.clone())
            }
            api::QuestionAnswer::Text { .. } => ("Type something.".into(), String::new()),
            api::QuestionAnswer::Choices { .. } => return Err(Miss::ShapeUnrecognised),
        },
        (api::DialogContent::Questions { .. }, Plan::Reject) => (String::new(), String::new()),
        _ => return Err(Miss::ShapeUnrecognised),
    };
    if !dialog_shape(dialog, screen) {
        return Err(Miss::ShapeUnrecognised);
    }
    let rows = dialog_rows(screen).ok_or(Miss::ShapeUnrecognised)?;
    let current = cursor(&rows)?;
    if plan == Plan::Reject {
        return Ok(DialogStep::Reject);
    }
    if let Plan::Single(api::QuestionAnswer::Text { text }) = &plan {
        if walk.pasted.contains(&0) {
            // Never Enter on a row that does not read the pasted text: on the
            // empty field it would decline the question instead.
            return if squeeze(&rows[current].text) == squeeze(text) {
                Ok(DialogStep::Submit)
            } else {
                Err(label_miss(&rows[current..=current], text))
            };
        }
        let target = option_row(&rows, &label, "")?;
        return Ok(toward(current, target, DialogStep::Paste { question: 0, text: text.clone() }));
    }
    let target = option_row(&rows, &label, &description)?;
    Ok(toward(current, target, DialogStep::Submit))
}

/// What a plan sent back settles as once its Enter went (T-943), or `None`
/// while it waits: an edge the refusal way, or the projection dropped, is
/// the dialog gone (`input_sent`); an accept that ended it is not this
/// answer (`unknown`, `plan_accepted`). At the window's end with the
/// projection still standing, only a screen read that succeeded can say the
/// dialog is gone, and only by showing what it left for: Claude's composer
/// (T-955). One that shows the plan is `dialog_stands`, any other screen
/// (blank, clipped, unfamiliar) is `shape_unrecognised`, and a capture that
/// failed is `pane_unreachable`. `capture` is read at most once, then.
fn revise_settled(
    edge: Option<DialogEdge>,
    standing: bool,
    due: bool,
    capture: impl FnOnce() -> Option<String>,
) -> Option<(&'static str, Option<&'static str>)> {
    match edge {
        Some(DialogEdge::Answered | DialogEdge::ModAnswered) => {
            Some(("unknown", Some("plan_accepted")))
        }
        Some(DialogEdge::Dismissed | DialogEdge::Closed) => Some(("input_sent", None)),
        None if !standing => Some(("input_sent", None)),
        None if !due => None,
        None => match capture() {
            None => Some(("unknown", Some("pane_unreachable"))),
            Some(screen) if crate::plan_dialog::drawn(&screen) => {
                Some(("unknown", Some("dialog_stands")))
            }
            Some(screen) if composer_drawn(&screen) => Some(("input_sent", None)),
            Some(_) => Some(("unknown", Some("shape_unrecognised"))),
        },
    }
}

/// Whether `screen` shows Claude's composer (T-955), read as a launch's
/// words read it (`agents::claude::composer`): the screen a plan's dialog
/// leaves for, and one a dialog never reads as.
fn composer_drawn(screen: &str) -> bool {
    use crate::agents::claude::composer::{self, Composer};
    let lines = screen.lines().map(str::to_string).collect();
    composer::read(&mesimon_backend_tmux::InputScreen { lines, cursor: None }) != Composer::Absent
}

/// One key of a plan sent back with words (T-943), read off the screen
/// before every key, the same for both roads (the mod road draws the native
/// dialog too). Before the paste: the cursor where the last arrow put it,
/// the one row whose field is the untouched `Tell Claude what to change`,
/// arrows toward it, and the paste only with the cursor on it. After: the
/// cursor still there and the field reading the words whole (squeezed, the
/// row's hints aside), then Enter; a field still empty is the paste not yet
/// drawn. Anything else sends nothing: words that are not the crown's are a
/// person's, never added to, and no other row is ever pressed.
fn revise_step(
    dialog: &api::Dialog,
    text: &str,
    screen: &str,
    walk: &Walk,
) -> Result<DialogStep, Miss> {
    if !matches!(dialog.content, api::DialogContent::Plan { .. })
        || !crate::plan_dialog::drawn(screen)
    {
        return Err(Miss::ShapeUnrecognised);
    }
    let rows = crate::plan_dialog::plan_menu(screen).ok_or(Miss::ShapeUnrecognised)?;
    let current = crate::plan_dialog::menu_cursor(&rows).ok_or(Miss::ShapeUnrecognised)?;
    let fields: Vec<&String> = rows.iter().map(|r| &r.field).collect();
    let label = squeeze(crate::plan_dialog::FEEDBACK_ROW);
    let words = squeeze(text);
    let Some(&row) = walk.pasted.first() else {
        if walk.at.is_some_and(|at| at != current) {
            return Err(Miss::CursorMoved);
        }
        // The field empty, or already reading these words whole (T-1432): an
        // earlier call's paste that its walk could not confirm, which this
        // call sends instead of typing them a second time. Any other words
        // in it are someone's, never added to or submitted.
        let mut open = fields.iter().enumerate().filter(|(_, f)| ***f == label || ***f == words);
        return match (open.next(), open.next()) {
            // The feedback row closes the menu; a numbered line after it is
            // a draft's, which the walk cannot tell from a row.
            (Some((target, _)), None) if target + 1 != fields.len() => Err(Miss::FieldTouched),
            (Some((target, field)), None) if target == current && **field != label => {
                Ok(DialogStep::Submit)
            }
            (Some((target, _)), None) if target == current => {
                Ok(DialogStep::Paste { question: target, text: text.to_string() })
            }
            (Some((target, _)), None) => Ok(toward(current, target, DialogStep::Wait)),
            // The plan dialog is drawn and no row reads the empty field:
            // someone has typed into it.
            _ => Err(Miss::FieldTouched),
        };
    };
    if current != row {
        return Err(Miss::CursorMoved);
    }
    if row + 1 != fields.len() {
        return Err(Miss::FieldTouched);
    }
    match fields.get(row) {
        Some(field) if **field == words => Ok(DialogStep::Submit),
        Some(field) if **field == label => Ok(DialogStep::Wait),
        _ => Err(Miss::FieldTouched),
    }
}

/// One key of a trust dialog's accept (T-844): the dialog's own Yes row,
/// reached by its arrows and pressed by Enter, from `trust_dialog`'s read
/// of the screen before every key. A cursor on neither row, or a screen
/// that is not the measured dialog, sends nothing. No refusal road: the
/// dialog's `No, exit` ends the agent and stays the pane's.
fn trust_step(plan: &Plan, screen: &str) -> Result<DialogStep, Miss> {
    use crate::trust_dialog::{self, Step};
    if *plan != Plan::Accept {
        return Err(Miss::ShapeUnrecognised);
    }
    let dialog = trust_dialog::read_text(screen).ok_or(Miss::ShapeUnrecognised)?;
    match dialog.toward_yes().ok_or(Miss::ShapeUnrecognised)? {
        Step::Up => Ok(DialogStep::Up),
        Step::Down => Ok(DialogStep::Down),
        Step::Enter => Ok(DialogStep::Submit),
    }
}

/// One key of a batch or several-choice answer (T-571), off the tab the
/// screen shows. A one-choice tab is the single road with Enter moving on.
/// A several-choice tab ticks its options top to bottom until each reads as
/// the answer, Space once per row (a mark that did not change stops the
/// walk), types the words into its text row when the answer is words, and
/// presses its `Next`/`Submit` row. The review is pressed only when every
/// answer it lists reads as the one sent. A text row a person filled is
/// never cleared: that is no measured shape.
fn batch_step(
    questions: &[api::Question],
    plan: &Plan,
    screen: &str,
    walk: &Walk,
) -> Result<DialogStep, Miss> {
    let view = batch_view(questions, screen).ok_or(Miss::ShapeUnrecognised)?;
    let answers = match plan {
        Plan::Batch(answers) => answers,
        Plan::Reject => {
            let (View::Question { rows, .. } | View::Review { rows, .. }) = &view;
            return cursor(rows).map(|_| DialogStep::Reject);
        }
        _ => return Err(Miss::ShapeUnrecognised),
    };
    let (index, rows) = match view {
        View::Review { answers: drawn, rows } => {
            if drawn.len() != questions.len()
                || questions
                    .iter()
                    .zip(&drawn)
                    .any(|(q, (words, _))| squeeze(&q.question) != *words)
            {
                return Err(Miss::ShapeUnrecognised);
            }
            if questions
                .iter()
                .zip(answers)
                .zip(&drawn)
                .any(|((q, a), (_, drawn))| !reads_answer(q, a, drawn))
            {
                return Err(Miss::AnswerDiffers);
            }
            let current = cursor(&rows)?;
            let submit = rows
                .iter()
                .position(|r| r.number == Some(1) && squeeze(&r.text) == "Submitanswers")
                .ok_or(Miss::ShapeUnrecognised)?;
            return Ok(toward(current, submit, DialogStep::Submit));
        }
        View::Question { index, rows } => (index, rows),
    };
    let (question, answer) = (&questions[index], &answers[index]);
    let current = cursor(&rows)?;
    let n = question.options.len();
    let at = |number: usize| rows.iter().position(|r| r.number == Some(number));
    let text_row = at(n + 1).ok_or(Miss::ShapeUnrecognised)?;
    if !question.multi_select {
        if rows.iter().any(|r| r.ticked.is_some() || r.number.is_none()) {
            return Err(Miss::ShapeUnrecognised);
        }
        return match answer {
            api::QuestionAnswer::Choice { index: i } => {
                let option = &question.options[*i];
                let target = option_row(&rows, &option.label, &option.description)?;
                Ok(toward(current, target, DialogStep::Next))
            }
            api::QuestionAnswer::Text { text } if walk.pasted.contains(&index) => {
                if current == text_row && squeeze(&rows[current].text) == squeeze(text) {
                    Ok(DialogStep::Next)
                } else {
                    Err(label_miss(&rows[text_row..=text_row], text))
                }
            }
            api::QuestionAnswer::Text { text } => {
                if squeeze(&rows[text_row].text) != "Typesomething." {
                    return Err(Miss::LabelNotFound);
                }
                Ok(toward(
                    current,
                    text_row,
                    DialogStep::Paste { question: index, text: text.clone() },
                ))
            }
            api::QuestionAnswer::Choices { .. } => Err(Miss::ShapeUnrecognised),
        };
    }
    let button = rows.iter().position(|r| r.number.is_none()).ok_or(Miss::ShapeUnrecognised)?;
    if rows[text_row].ticked.is_none() {
        return Err(Miss::ShapeUnrecognised);
    }
    // Every option row is read before any key: its label, and a mark.
    let mut marks = Vec::with_capacity(question.options.len());
    for (i, option) in question.options.iter().enumerate() {
        let row = at(i + 1).ok_or(Miss::ShapeUnrecognised)?;
        option_row(&rows[row..=row], &option.label, &option.description)
            .map_err(|_| label_miss(&rows, &option.label))?;
        let ticked = rows[row].ticked.ok_or(Miss::ShapeUnrecognised)?;
        let want =
            matches!(answer, api::QuestionAnswer::Choices { indices } if indices.contains(&i));
        marks.push((row, ticked == want));
    }
    if let Some(&(row, _)) = marks.iter().find(|(_, right)| !right) {
        return match (current == row, walk.toggled == Some((index, row))) {
            (false, _) => Ok(toward(current, row, DialogStep::Up)),
            (true, true) => Err(Miss::TickNotTaken),
            (true, false) => Ok(DialogStep::Toggle { question: index, row }),
        };
    }
    let typed = &rows[text_row];
    match answer {
        api::QuestionAnswer::Text { text } => {
            let reads = squeeze(&typed.text) == squeeze(text);
            if reads && typed.ticked == Some(true) {
                // The words are in and ticked.
            } else if walk.pasted.contains(&index) {
                return Err(label_miss(&rows[text_row..=text_row], text));
            } else if squeeze(&typed.text) == "Typesomething" && typed.ticked == Some(false) {
                let paste = DialogStep::Paste { question: index, text: text.clone() };
                return Ok(toward(current, text_row, paste));
            } else {
                return Err(Miss::LabelNotFound);
            }
        }
        _ if typed.ticked == Some(true) => return Err(Miss::ShapeUnrecognised),
        _ => {}
    }
    Ok(toward(current, button, DialogStep::Next))
}

/// The dialog a plan or question call's input draws, within the bounds
/// measured for it: only the two dialogs (a Write's input is the file),
/// questions at most 16 KiB, one to four of one to eight options each, a
/// plan with words. The hook stream's road and the transcript's (T-933)
/// both. A plan is kept whole, however long (T-936: a 26 KiB design plan
/// was refused here, so the crown could neither read nor accept it): each
/// reader cuts it to what it carries, marked (`plan_head`).
/// The stop a drawn dialog is (T-1641): a plan, a question, or neither.
fn dialog_reason(content: &api::DialogContent) -> Option<mesimon_core::board::Reason> {
    use mesimon_core::board::Reason;
    match content {
        api::DialogContent::Plan { .. } => Some(Reason::Plan),
        api::DialogContent::Questions { .. } => Some(Reason::Question),
        api::DialogContent::Trust { .. } => None,
    }
}

fn dialog_content(tool: &str, input: &serde_json::Value) -> Option<api::DialogContent> {
    match tool {
        "AskUserQuestion" => {
            if serde_json::to_vec(input).map_or(true, |b| b.len() > 16 * 1024) {
                return None;
            }
            let questions =
                serde_json::from_value::<Vec<api::Question>>(input["questions"].clone()).ok()?;
            if questions.is_empty()
                || questions.len() > 4
                || questions.iter().any(|q| q.options.is_empty() || q.options.len() > 8)
            {
                return None;
            }
            Some(api::DialogContent::Questions { questions })
        }
        "ExitPlanMode" => {
            let markdown = input["plan"].as_str().filter(|p| !p.trim().is_empty())?;
            Some(api::DialogContent::Plan { markdown: markdown.into() })
        }
        _ => None,
    }
}

/// The most a plan's dialog takes of a phone's board answer, as the JSON it
/// is sent as (T-936): its escaping, its cut mark, its request and its own
/// fields included. A head counted in raw bytes can escape to six times that.
const PHONE_DIALOG_MAX_BYTES: usize = 16 * 1024;

/// A plan's markdown as a reader that carries at most `max` bytes of it
/// shows it (T-936): whole, or its head and a line that says it was cut.
pub(super) fn plan_head(markdown: &str, max: usize) -> String {
    let head = mesimon_core::text::cap_bytes(markdown, max);
    if head.len() == markdown.len() {
        return markdown.to_string();
    }
    format!(
        "{head}\n\n… the plan is cut here: its first {} KiB of {} KiB",
        head.len().div_ceil(1024),
        markdown.len().div_ceil(1024)
    )
}

/// A plan's dialog on a board too big for one answer at
/// `PHONE_DIALOG_MAX_BYTES` (T-1008): a head a phone can still read the
/// plan's start by, beside the request its answer binds to.
const PHONE_PLAN_CROWDED_BYTES: usize = 2 * 1024;

/// The bytes `omitted` takes on a board answer at its longest, kept free
/// while `fit_board` counts, before the field is written.
const OMITTED_ROOM: usize = r#","omitted":4294967295"#.len();

fn card_agents(ticket: &mut api::Ticket) -> impl Iterator<Item = &mut api::Agent> {
    ticket.agent.iter_mut().chain(&mut ticket.stopped)
}

fn trim_cards(
    reply: &mut Reply,
    bytes: usize,
    mut trim: impl FnMut(&mut api::Ticket) -> bool,
) -> Option<usize> {
    let mut trimmed = false;
    if let Reply::Board { tickets, .. } = reply {
        for t in tickets {
            trimmed |= trim(t);
        }
    }
    if trimmed {
        measure(reply)
    } else {
        Some(bytes)
    }
}

/// Hash the details that can be loaded separately, without live words or
/// metadata that stays on the card. The detail reply carries the same stamp.
fn ticket_detail_stamp(ticket: &api::Ticket) -> Option<String> {
    struct Hash(u64);
    impl std::io::Write for Hash {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0 = mesimon_core::text::fnv1a_step(self.0, buf.iter().copied());
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let agents: Vec<_> = ticket
        .agent
        .iter()
        .chain(&ticket.stopped)
        .map(|a| {
            (
                &a.session,
                &a.state,
                a.since,
                &a.dialog,
                a.card_answers,
                &a.permission,
                &a.permission_refusal,
                &a.hands,
            )
        })
        .collect();
    let mut hash = Hash(mesimon_core::text::FNV1A_INIT);
    serde_json::to_writer(&mut hash, &(&ticket.column, &ticket.workspace, &ticket.queued, agents))
        .ok()?;
    Some(format!("{:016x}", hash.0))
}

fn mark_detail_omitted(ticket: &mut api::Ticket) {
    if ticket.detail_stamp.is_none() {
        ticket.detail_stamp = ticket_detail_stamp(ticket);
    }
    ticket.detail_omitted = true;
}

fn compact_hands(ticket: &mut api::Ticket) -> bool {
    let mut changed = false;
    if card_agents(ticket).any(|a| a.hands.iter().any(|h| h.closed_by.is_some())) {
        mark_detail_omitted(ticket);
        changed = true;
    }
    for agent in card_agents(ticket) {
        agent.hands.retain(|h| h.closed_by.is_none());
        // Keep a legacy-only hand and the card's own oldest-hand summary.
        if agent.hand.as_ref().is_some_and(|legacy| {
            agent.hands.iter().any(|h| h.ms == legacy.ms && h.reason == legacy.reason)
        }) {
            agent.hand = None;
            changed = true;
        }
    }
    changed
}

fn compact_workspace(ticket: &mut api::Ticket) -> bool {
    let Some(workspace) = &ticket.workspace else { return false };
    if !workspace.branch.is_empty() || workspace.detail.is_some() || workspace.ahead != 0 {
        mark_detail_omitted(ticket);
        let workspace = ticket.workspace.as_mut().expect("workspace checked before stamping");
        workspace.branch.clear();
        workspace.detail = None;
        workspace.ahead = 0;
        return true;
    }
    false
}

fn compact_queue(ticket: &mut api::Ticket) -> bool {
    if ticket.queued.as_ref().is_some_and(|text| text.len() > BOARD_QUEUED_BYTES) {
        // An older page uses these words to recover an uncertain send.
        // An incomplete copy would become a different prompt on retry.
        mark_detail_omitted(ticket);
        ticket.queued = None;
        return true;
    }
    false
}

fn omit_permission(agent: &mut api::Agent) {
    agent.permission = None;
    agent.permission_omitted = true;
    if agent.dialog.is_none() {
        agent.permission_refusal.get_or_insert_with(|| PERMISSION_ON_DEMAND.into());
    }
}

/// Approval requires the whole input. Drop it only when the replacement
/// markers cost less than the original on the wire.
fn trim_permissions(ticket: &mut api::Ticket, bytes: &mut usize) -> Option<()> {
    for stopped in [false, true] {
        if *bytes <= BOARD_MAX_BYTES {
            break;
        }
        let seat = if stopped { &ticket.stopped } else { &ticket.agent };
        if seat.as_ref().is_none_or(|a| a.permission.is_none()) {
            continue;
        }
        let before = measure(ticket)?;
        let mut compacted = ticket.clone();
        mark_detail_omitted(&mut compacted);
        let seat = if stopped { &mut compacted.stopped } else { &mut compacted.agent };
        omit_permission(seat.as_mut().expect("cloned seat with a permission"));
        let after = measure(&compacted)?;
        if after < before {
            *ticket = compacted;
            *bytes -= before - after;
        }
    }
    Some(())
}

/// A dialog as a phone's board carries it: scrubbed (`phone_dialog_scrubbed`),
/// a plan's head, as long as the dialog's JSON stays within
/// `PHONE_DIALOG_MAX_BYTES`, marked cut, and its request the one an answer
/// binds to.
fn phone_dialog(dialog: &api::Dialog) -> api::Dialog {
    phone_dialog_within(dialog, PHONE_DIALOG_MAX_BYTES)
}

/// `phone_dialog` within `max` bytes of JSON. A plan the scrub changed ends
/// in `SCRUBBED` on a line of its own, under the cut, so a head says it too.
fn phone_dialog_within(dialog: &api::Dialog, max: usize) -> api::Dialog {
    let scrubbed = phone_dialog_scrubbed(dialog);
    let api::DialogContent::Plan { markdown: raw } = &dialog.content else { return scrubbed };
    let api::DialogContent::Plan { markdown } = &scrubbed.content else { return scrubbed };
    let mark = if markdown == raw { String::new() } else { format!("\n\n{SCRUBBED}") };
    let sized = |head: usize| {
        let content =
            api::DialogContent::Plan { markdown: format!("{}{mark}", plan_head(markdown, head)) };
        let cut = api::Dialog { request: dialog.request.clone(), content };
        let bytes = serde_json::to_vec(&cut).map_or(usize::MAX, |b| b.len());
        (cut, bytes)
    };
    let (whole, bytes) = sized(markdown.len());
    if bytes <= max {
        return whole;
    }
    // The longest head that fits, found by halving: its JSON grows with it.
    let (mut fits, mut over) = (0, markdown.len().min(max));
    while fits + 1 < over {
        let mid = (fits + over) / 2;
        if sized(mid).1 <= max {
            fits = mid;
        } else {
            over = mid;
        }
    }
    sized(fits).0
}

/// Whether this hook frame ends `dialog` (T-567), and how: its own tool's
/// `PostToolUse` says it took an answer; another tool's `PreToolUse` says it
/// is gone with none taken, the refusal road (T-447). Nothing else does.
fn dialog_edge(frame: &HookFrame, dialog: &api::Dialog) -> Option<DialogEdge> {
    // A trust dialog has no tool (T-844): the agent starting is its answer
    // taken, and nothing else the hooks say is about it.
    if let api::DialogContent::Trust { .. } = dialog.content {
        return (frame.event == "SessionStart").then_some(DialogEdge::Answered);
    }
    let own = dialog_own_call(frame, dialog);
    match frame.event.as_str() {
        // The mod's `answered` report rides in as a `PostToolUse` of its own
        // road with its reason kept (`on_mod_answer`), the only one a dialog
        // the mod closed has. A relayed `PostToolUse` of the engine's has no
        // reason: the person's answer, on the mod road too (T-577).
        "PostToolUse"
            if own
                && frame.road == mesimon_core::road::Road::Mod
                && frame.reason.as_deref() == Some("answered") =>
        {
            Some(DialogEdge::ModAnswered)
        }
        "PostToolUse" if own => Some(DialogEdge::Answered),
        "PreToolUse" if !own => Some(DialogEdge::Dismissed),
        _ => None,
    }
}

/// Whether this frame ends `dialog` with no answer to confirm: the turn or
/// the session ending, or its own call failing or denied. Another tool's
/// end never does (T-595): a model sends a question beside other tools in
/// one parallel batch, and they finish while the dialog stands.
fn dialog_dropped(frame: &HookFrame, dialog: &api::Dialog) -> bool {
    match frame.event.as_str() {
        "SessionStart"
            if frame.reason.as_deref().or_else(|| frame.payload["source"].as_str())
                == Some("compact") =>
        {
            false
        }
        "UserPromptSubmit" | "SessionStart" | "SessionEnd" | "PaneDied" | "Stop"
        | "StopFailure" => true,
        "PostToolUseFailure" | "PermissionDenied" => dialog_own_call(frame, dialog),
        _ => false,
    }
}

/// Whether a tool frame is the dialog's own call (T-595): its tool, and its
/// `tool_use_id` where the frame carries one.
fn dialog_own_call(frame: &HookFrame, dialog: &api::Dialog) -> bool {
    let tool = match dialog.content {
        api::DialogContent::Questions { .. } => "AskUserQuestion",
        api::DialogContent::Plan { .. } => "ExitPlanMode",
        api::DialogContent::Trust { .. } => return false,
    };
    frame.payload["tool_name"].as_str() == Some(tool)
        && frame.payload["tool_use_id"].as_str().is_none_or(|c| c == dialog.request)
}

#[cfg(test)]
mod tests {
    use super::*;
    /// A dialog's questions, none for a plan.
    fn questions_of(dialog: &api::Dialog) -> &[api::Question] {
        match &dialog.content {
            api::DialogContent::Questions { questions } => questions,
            api::DialogContent::Plan { .. } | api::DialogContent::Trust { .. } => &[],
        }
    }
    /// A walk that has pasted into the first question's text row.
    fn pasted() -> Walk {
        Walk { pasted: vec![0], ..Walk::default() }
    }

    /// T-1593: agy's feedback survey over the one review is skipped once,
    /// waited out over a slow repaint, then the walk opens the review; a
    /// survey that stands stops the walk in its own word.
    #[test]
    fn agy_plan_walk_skips_the_feedback_survey_once() {
        let dialog = api::Dialog {
            request: "agy-plan/conversation/nonce:stamp/proposal.md".into(),
            content: api::DialogContent::Plan { markdown: "# Plan".into() },
        };
        let survey = "1 artifact · /artifact to review\n How's the CLI experience so far? Help us improve:\n [1] Good  [2] Fine  [3] Bad  [0] Skip\n/…/repo | Gemini 4 Carbon | ░░░░\n";
        let closed = "1 artifact · /artifact to review\n──────────\n>\n──────────\n/…/repo | Gemini 4 Carbon | ░░░░\n";
        let panel = "1 artifact · /artifact to review\n──────────\n>\n──────────\nAction required (1 left)\n› □ new proposal.md   open  approve reject\n\nKeyboard: ↑/↓ Navigate  y/n Approve/reject  shift+a Approve all  p Preview  esc Done\n";
        let change = api::DialogAnswer::Text { text: "Split it".into() };
        for answer in [api::DialogAnswer::Accept, change] {
            let accept = matches!(answer, api::DialogAnswer::Accept);
            let step = |screen: &str, walk: &Walk| agy_dialog_step(&dialog, &answer, screen, walk);
            assert_eq!(step(survey, &Walk::default()), Ok(DialogStep::SkipSurvey));
            let skipped = Walk { survey_skipped: true, ..Walk::default() };
            assert_eq!(step(survey, &skipped), Ok(DialogStep::Wait));
            let waited = Walk { survey_waits: 1, ..skipped.clone() };
            assert_eq!(step(survey, &waited), Ok(DialogStep::Wait));
            let stuck = Walk { survey_waits: 2, ..skipped.clone() };
            assert_eq!(step(survey, &stuck), Err(Miss::AgySurvey));
            assert_eq!(Miss::AgySurvey.word(), "agy_survey_open");
            assert_eq!(step(closed, &skipped), Ok(DialogStep::OpenArtifacts));
            let opened = Walk { artifacts_opened: true, ..skipped.clone() };
            assert_eq!(step(closed, &opened), Ok(DialogStep::Wait));
            assert_eq!(step(panel, &opened), Ok(DialogStep::ReviewArtifact { accept }));
        }
        // The review still stands under the survey.
        assert!(agy_dialog_shape(&dialog, survey));
    }
    fn question() -> api::Dialog {
        api::Dialog {
            request: "tool-1".into(),
            content: api::DialogContent::Questions {
                questions: vec![api::Question {
                    question: "Which color?".into(),
                    header: "Color".into(),
                    multi_select: false,
                    options: vec![
                        api::QuestionOption { label: "Blue".into(), description: "".into() },
                        api::QuestionOption { label: "Green".into(), description: "".into() },
                    ],
                }],
            },
        }
    }

    fn held_question(d: &mut Daemon) -> (uuid::Uuid, ulid::Ulid, api::Dialog) {
        d.queued.clear();
        let q = question();
        let rec = &mut d.board.sessions[0];
        rec.state = SessionState::RequiresAction { reason: Reason::Question };
        rec.state_changed_at = Some(1000);
        rec.dialog_call = Some(q.request.clone());
        let (id, ticket) = (rec.id, rec.ticket);
        d.machines.insert(id, Machine::new(rec.state.clone(), 1000));
        d.control.dialogs.insert(id, q.clone());
        d.control_recover_dialogs();
        (id, ticket, q)
    }

    /// T-1641: Claude Code 2.1.333 writes no unanswered plan call, so a
    /// restart or a handover draws the plan from `dialogs.json`: only for
    /// the call and print the record is held on, its kind of stop, and a
    /// tail that does not say the dialog ended; once a spell, and never
    /// again after it is gone. The file follows the live projection.
    #[test]
    fn t1641_a_kept_plan_is_drawn_again_only_while_nothing_says_it_ended() {
        use crate::dialogs::PersistedDialog;
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _rx) = super::super::queued_person_push_tests::daemon(dir.path());
        d.queued.clear();
        let id = d.board.sessions[0].id;
        let transcript = dir.path().join("t.jsonl");
        let at = |s: u32| format!("2026-12-01T17:33:{s:02}.000Z");
        let since =
            mesimon_core::adopt::record_ms(&serde_json::json!({"timestamp": at(30)})).unwrap();
        let older = serde_json::json!({"uuid": "o", "type": "assistant", "timestamp": at(20),
            "message": {"content": [{"type": "text", "text": "Here is the plan."}]}});
        let flow = serde_json::json!({"type": "data-flow-records", "records": [
            {"tool_name": "ExitPlanMode", "tool_use_id": "toolu_plan", "no_message": true}]});
        let write = |records: &[&serde_json::Value]| {
            let body: String = records.iter().map(|r| format!("{r}\n")).collect();
            std::fs::write(&transcript, body).unwrap();
        };
        let seed = || PersistedDialog {
            request: "toolu_plan".into(),
            print: "ExitPlanMode:00".into(),
            content: api::DialogContent::Plan { markdown: "1. Read\n2. Write".into() },
        };
        // A fresh daemon life: the record on the plan, nothing drawn, the
        // seed loaded.
        let reset = |d: &mut Daemon, seed: PersistedDialog| {
            let rec = &mut d.board.sessions[0];
            rec.kind = SessionKind::Claude;
            rec.state = SessionState::RequiresAction { reason: Reason::Plan };
            rec.state_changed_at = Some(since);
            rec.dialog_call = Some("toolu_plan".into());
            rec.dialog_print = Some("ExitPlanMode:00".into());
            rec.transcript_path = Some(transcript.display().to_string());
            d.control.dialogs.clear();
            d.control.dialogs_read.clear();
            d.control.dialog_edges.clear();
            d.control.persisted_dialogs.clear();
            d.control.persisted_dialogs.insert(id, seed);
        };
        let drawn = |d: &Daemon| d.control.dialogs.get(&id).map(|g| g.request.clone());

        // The 2.1.333 shape: no call line, latches after the plan's words.
        write(&[&older, &flow]);
        reset(&mut d, seed());
        d.control_recover_dialogs();
        assert_eq!(drawn(&d).as_deref(), Some("toolu_plan"), "restored");
        assert_eq!(d.control_plan(id).map(|(r, _)| r.to_string()).as_deref(), Some("toolu_plan"));
        assert!(d.control.persisted_dialogs.is_empty(), "a seed is taken once");
        // The file follows: written while drawn, pruned once it is gone.
        d.control_sync_dialogs();
        let dialogs_file = d.paths.dialogs_file();
        let file = || std::fs::read_to_string(&dialogs_file).unwrap_or_default();
        assert!(file().contains("toolu_plan") && file().contains("2. Write"), "{}", file());
        d.control.dialogs.remove(&id);
        d.control_sync_dialogs();
        assert!(!file().contains("toolu_plan"), "a removal road prunes it: {}", file());
        // Gone this life: transcript growth never draws it again.
        write(&[&older, &flow, &flow]);
        d.control_recover_dialogs();
        assert_eq!(drawn(&d), None, "given once");

        // Each refusal draws nothing.
        let result = serde_json::json!({"uuid": "rp", "type": "user", "timestamp": at(40),
            "message": {"content": [{"type": "tool_result", "tool_use_id": "toolu_plan",
            "is_error": true, "content": "keep planning"}]}});
        let prompt = serde_json::json!({"uuid": "p", "type": "user", "timestamp": at(50),
            "message": {"content": "go on"}});
        type Bend = fn(&mut Daemon);
        let cases: [(&str, Bend, Option<&serde_json::Value>); 6] = [
            ("another call", |d| d.board.sessions[0].dialog_call = Some("toolu_x".into()), None),
            (
                "another print",
                |d| d.board.sessions[0].dialog_print = Some("ExitPlanMode:ff".into()),
                None,
            ),
            ("no print", |d| d.board.sessions[0].dialog_print = None, None),
            (
                "a question now",
                |d| {
                    d.board.sessions[0].state =
                        SessionState::RequiresAction { reason: Reason::Question }
                },
                None,
            ),
            ("answered while down", |_| {}, Some(&result)),
            ("a prompt since", |_| {}, Some(&prompt)),
        ];
        for (why, bend, tail) in cases {
            match tail {
                Some(last) => write(&[&older, last, &flow]),
                None => write(&[&older, &flow]),
            }
            reset(&mut d, seed());
            bend(&mut d);
            d.control_recover_dialogs();
            assert_eq!(drawn(&d), None, "{why}");
            assert!(d.control.persisted_dialogs.is_empty(), "{why}: refused is taken too");
        }
        // An edge heard this life for the call.
        write(&[&older, &flow]);
        reset(&mut d, seed());
        d.control.dialog_edges.insert(id, ("toolu_plan".into(), DialogEdge::Answered));
        d.control_recover_dialogs();
        assert_eq!(drawn(&d), None, "an edge heard");

        // A call line with nothing to draw takes the seed's plan.
        let empty = serde_json::json!({"uuid": "c", "type": "assistant", "timestamp": at(30),
            "message": {"content": [{"type": "tool_use", "id": "toolu_plan",
            "name": "ExitPlanMode", "input": {}}]}});
        write(&[&older, &empty]);
        reset(&mut d, seed());
        d.control_recover_dialogs();
        assert_eq!(
            d.control.dialogs.get(&id).map(|g| &g.content),
            Some(&seed().content),
            "input {{}}: the seed draws it"
        );

        // The file keeps only a Claude seat's plan or question.
        d.board.sessions[0].kind = SessionKind::Agy;
        d.control_sync_dialogs();
        assert!(!file().contains("toolu_plan"), "an agy seat is not kept: {}", file());
        d.board.sessions[0].kind = SessionKind::Claude;
        d.control.dialogs.insert(
            id,
            api::Dialog {
                request: "toolu_plan".into(),
                content: api::DialogContent::Trust { folder: None },
            },
        );
        d.control_sync_dialogs();
        assert!(!file().contains("toolu_plan"), "a trust dialog is not kept: {}", file());

        // Review 1: a load that found seeds, none of which comes back, leaves
        // the file empty at the first sync, not the last life's set.
        d.control.dialogs.clear();
        write(&[&older, &flow]);
        let mut kept = std::collections::BTreeMap::new();
        kept.insert(id, seed());
        std::fs::write(&dialogs_file, crate::dialogs::text(&kept)).unwrap();
        d.control.dialogs_seen = Some(Vec::new());
        d.control_start();
        assert_eq!(d.control.persisted_dialogs.len(), 1, "the seed is loaded");
        let loaded = d.control.persisted_dialogs[&id].clone();
        assert_eq!(loaded, seed(), "the file's seed");
        reset(&mut d, loaded);
        d.board.sessions[0].dialog_call = Some("toolu_x".into());
        d.control_recover_dialogs();
        assert_eq!(drawn(&d), None, "refused");
        d.control_sync_dialogs();
        assert!(!file().contains("toolu_plan"), "the stale seed is pruned: {}", file());
        // And a load whose seed comes back whole writes nothing new.
        std::fs::write(&dialogs_file, crate::dialogs::text(&kept)).unwrap();
        d.control_start();
        let loaded = d.control.persisted_dialogs[&id].clone();
        assert_eq!(loaded, seed(), "the file's seed");
        reset(&mut d, loaded);
        d.control_recover_dialogs();
        assert_eq!(drawn(&d).as_deref(), Some("toolu_plan"));
        d.control_sync_dialogs();
        assert_eq!(file(), crate::dialogs::text(&kept), "the same set, the same bytes");

        // Review 2: a new input under the same call id is written again, so
        // the next life's print check holds.
        d.board.sessions[0].dialog_print = Some("ExitPlanMode:11".into());
        d.control_sync_dialogs();
        assert!(file().contains("ExitPlanMode:11"), "the new print is kept: {}", file());

        // Review 3: an older unanswered sibling call on the tail is not the
        // record's call; the seed for the named call is still judged and drawn.
        let sibling = serde_json::json!({"uuid": "q", "type": "assistant", "timestamp": at(25),
            "message": {"content": [{"type": "tool_use", "id": "toolu_old",
            "name": "AskUserQuestion", "input": {"questions": []}}]}});
        write(&[&older, &sibling, &flow]);
        reset(&mut d, seed());
        d.control_recover_dialogs();
        assert_eq!(drawn(&d).as_deref(), Some("toolu_plan"), "the sibling does not take the seed");
        // A newer call than the spell is the conversation going on.
        let newer = serde_json::json!({"uuid": "n", "type": "assistant", "timestamp": at(45),
            "message": {"content": [{"type": "tool_use", "id": "toolu_new",
            "name": "ExitPlanMode", "input": {"plan": "other"}}]}});
        write(&[&older, &newer, &flow]);
        reset(&mut d, seed());
        d.control_recover_dialogs();
        assert_eq!(drawn(&d), None, "a newer call refuses the seed");
    }

    fn question_frame(id: uuid::Uuid, event: &str, payload: serde_json::Value) -> HookFrame {
        HookFrame {
            session: id.to_string(),
            event: event.into(),
            reason: None,
            pane: None,
            road: mesimon_core::road::Road::Hooks,
            payload,
        }
    }

    #[test]
    fn t1217_sent_input_keeps_the_question_without_claiming_an_answer() {
        for by_mod in [None, Some("unconsumed-frame".into())] {
            for answer in [api::DialogAnswer::Choice { index: 0 }, api::DialogAnswer::Reject] {
                let dir = tempfile::tempdir().unwrap();
                let (mut d, _, _rx) = super::super::queued_person_push_tests::daemon(dir.path());
                let (id, ticket, q) = held_question(&mut d);
                let grant = BoardId::random();
                let by = Deliverer::Phone {
                    grant,
                    device: mesimon_team::crypto::DeviceKeys::generate().id(),
                    command: 1,
                };
                let mut p = DialogDelivery::new(
                    by,
                    ticket,
                    q.request.clone(),
                    DeliveryAnswer::Dialog(answer),
                    walk_budget(&q),
                );
                p.by_mod = by_mod.clone();
                d.control_confirm_delivery(id, p, Instant::now());
                d.control_recover_dialogs();
                assert_eq!(
                    d.control.dialogs.get(&id).map(|d| (&d.request, &d.content)),
                    Some((&q.request, &q.content))
                );
                assert!(matches!(&d.control.receipts[&grant][&1],
            Reply::Delivery { status, reason: None, .. } if status == "input_sent"));
            }
        }
    }

    #[test]
    fn t1217_sent_input_closed_before_confirmation_keeps_its_receipt() {
        for by_mod in [None, Some("unconsumed-frame".into())] {
            for answer in [
                DeliveryAnswer::Dialog(api::DialogAnswer::Choice { index: 0 }),
                DeliveryAnswer::Dialog(api::DialogAnswer::Reject),
                DeliveryAnswer::Revise { text: "Use one step".into(), pane: None },
            ] {
                let dir = tempfile::tempdir().unwrap();
                let (mut d, _, _rx) = super::super::queued_person_push_tests::daemon(dir.path());
                let (id, ticket, mut q) = held_question(&mut d);
                if matches!(answer, DeliveryAnswer::Revise { .. }) {
                    q.content = api::DialogContent::Plan { markdown: "Two steps".into() };
                    d.board.sessions[0].state =
                        SessionState::RequiresAction { reason: Reason::Plan };
                    d.control.dialogs.insert(id, q.clone());
                }
                let grant = BoardId::random();
                let by = Deliverer::Phone {
                    grant,
                    device: mesimon_team::crypto::DeviceKeys::generate().id(),
                    command: 1,
                };
                let mut p =
                    DialogDelivery::new(by, ticket, q.request.clone(), answer, walk_budget(&q));
                p.by_mod = by_mod.clone();
                // The Enter/Esc already went. The agent answers in text
                // and stops instead of giving a confirming tool edge.
                d.control_observe_dialog(id, &question_frame(id, "Stop", serde_json::json!({})));
                assert_eq!(d.control_dialog_edge(id, &q.request), Some(DialogEdge::Closed));
                d.control_confirm_delivery(id, p, Instant::now());
                assert!(matches!(&d.control.receipts[&grant][&1],
                    Reply::Delivery { status, reason: None, .. } if status == "input_sent"));
                assert!(!d.control.dialogs.contains_key(&id));
            }
        }
    }

    #[test]
    fn t1217_an_unseen_or_unrecognised_question_keeps_its_retry() {
        for screen in [None, Some(""), Some("Which color?\n❯ 1. Blue\n  2. Green\nnew footer")] {
            let dir = tempfile::tempdir().unwrap();
            let (mut d, _, _rx) = super::super::queued_person_push_tests::daemon(dir.path());
            let (id, ticket, q) = held_question(&mut d);
            let p = DialogDelivery::new(
                Deliverer::Board,
                ticket,
                q.request.clone(),
                DeliveryAnswer::Dialog(api::DialogAnswer::Choice { index: 0 }),
                walk_budget(&q),
            );
            d.control_settle_seen(id, p, "unknown", Some("shape_unrecognised".into()), screen);
            assert_eq!(
                d.control.dialogs.get(&id).map(|d| (&d.request, &d.content)),
                Some((&q.request, &q.content)),
                "{screen:?}"
            );
        }
    }

    #[test]
    fn t1217_a_closed_call_cannot_recover_before_its_transcript_result() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _rx) = super::super::queued_person_push_tests::daemon(dir.path());
        let (id, _, q) = held_question(&mut d);
        let path = dir.path().join("transcript.jsonl");
        std::fs::write(
            &path,
            format!(
                "{}\n",
                serde_json::json!({
                    "uuid":"q", "type":"assistant", "message":{"content":[{
                        "type":"tool_use", "id":q.request, "name":"AskUserQuestion",
                        "input":{"questions":questions_of(&q)}
                    }]}
                })
            ),
        )
        .unwrap();
        d.board.sessions[0].transcript_path = Some(path.display().to_string());
        // The hook can beat the result's append: the old transcript must
        // not resurrect a call whose own closing frame was just heard.
        for event in ["PostToolUse", "PostToolUseFailure", "PermissionDenied"] {
            d.control.dialog_edges.remove(&id);
            d.control.dialogs_read.remove(&id);
            d.control.dialogs.insert(id, q.clone());
            d.control_observe_dialog(
                id,
                &question_frame(
                    id,
                    event,
                    serde_json::json!({
                        "tool_name":"AskUserQuestion", "tool_use_id":q.request
                    }),
                ),
            );
            d.control_recover_dialogs();
            assert!(!d.control.dialogs.contains_key(&id), "{event}");
        }
    }

    #[test]
    fn t1217_a_given_plan_removed_after_delivery_is_not_recovered() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _rx) = super::super::queued_person_push_tests::daemon(dir.path());
        let (id, ticket, mut plan) = held_question(&mut d);
        plan.content = api::DialogContent::Plan { markdown: "Two steps".into() };
        d.board.sessions[0].state = SessionState::RequiresAction { reason: Reason::Plan };
        d.control.dialogs.insert(id, plan.clone());
        let path = dir.path().join("transcript.jsonl");
        std::fs::write(
            &path,
            format!(
                "{}\n",
                serde_json::json!({
                    "uuid":"p", "type":"assistant", "message":{"content":[{
                        "type":"tool_use", "id":plan.request, "name":"ExitPlanMode",
                        "input":{"plan":"Two steps"}
                    }]}
                })
            ),
        )
        .unwrap();
        d.board.sessions[0].transcript_path = Some(path.display().to_string());
        let p = DialogDelivery::new(
            Deliverer::Board,
            ticket,
            plan.request.clone(),
            DeliveryAnswer::Dialog(api::DialogAnswer::Accept),
            walk_budget(&plan),
        );
        d.control_settle_seen(id, p, "input_sent", None, Some(""));
        assert!(!d.control.dialogs.contains_key(&id));
        assert!(d.control_dialog_edge(id, &plan.request).is_none());
        // The transcript has no result yet, but GIVEN still fences this
        // spell even though delivery removed the plan with no hook edge.
        d.control_recover_dialogs();
        assert!(!d.control.dialogs.contains_key(&id));
    }

    #[test]
    fn t1217_compact_continuation_keeps_the_question() {
        for in_header in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let (mut d, _, _rx) = super::super::queued_person_push_tests::daemon(dir.path());
            let (id, _, q) = held_question(&mut d);
            let mut f = question_frame(id, "SessionStart", serde_json::json!({"source":"compact"}));
            if in_header {
                f.reason = Some("compact".into());
                f.payload = serde_json::json!({});
            }
            d.on_hook(f);
            assert_eq!(
                d.control.dialogs.get(&id).map(|d| (&d.request, &d.content)),
                Some((&q.request, &q.content))
            );
            assert!(d.machines[&id].view().pending.is_none());
        }
    }

    #[test]
    fn t1217_an_old_panes_death_never_touches_the_new_question() {
        for event in ["SessionEnd", "PaneDied"] {
            let dir = tempfile::tempdir().unwrap();
            let (mut d, _, _rx) = super::super::queued_person_push_tests::daemon(dir.path());
            let (id, _, q) = held_question(&mut d);
            d.board.sessions[0].pane_key = Some("1:%2".into());
            let mut f = question_frame(id, event, serde_json::json!({}));
            f.pane = Some("1:%1".into());
            d.on_hook(f);
            assert_eq!(
                d.control.dialogs.get(&id).map(|d| (&d.request, &d.content)),
                Some((&q.request, &q.content)),
                "{event}"
            );
            assert!(d.machines[&id].view().pending.is_none());
        }
    }

    #[test]
    fn t1217_a_nested_interaction_answer_does_not_end_the_leads_question() {
        for tool in ["AskUserQuestion", "ExitPlanMode"] {
            let dir = tempfile::tempdir().unwrap();
            let (mut d, _, _rx) = super::super::queued_person_push_tests::daemon(dir.path());
            let (id, _, q) = held_question(&mut d);
            for event in ["PreToolUse", "PermissionRequest", "PostToolUse"] {
                d.on_hook(question_frame(
                    id,
                    event,
                    serde_json::json!({
                        "agent_id":"child", "tool_name":tool, "tool_use_id":"child-call"
                    }),
                ));
                assert_eq!(d.board.sessions[0].dialog_call.as_deref(), Some(q.request.as_str()));
                assert!(!d.board.sessions[0].child_dialog);
            }
            assert_eq!(
                d.control.dialogs.get(&id).map(|d| (&d.request, &d.content)),
                Some((&q.request, &q.content))
            );
            assert!(d.machines[&id].view().pending.is_none(), "{tool}");
        }
    }

    #[test]
    fn only_a_childs_question_permission_request_holds_attention() {
        for start in ["PreToolUse", "PermissionRequest"] {
            for tool in ["AskUserQuestion", "ExitPlanMode"] {
                let dir = tempfile::tempdir().unwrap();
                let (mut d, _, _rx) = super::super::queued_person_push_tests::daemon(dir.path());
                d.queued.clear();
                let id = d.board.sessions[0].id;
                d.board.sessions[0].state = SessionState::Running;
                d.machines.insert(id, Machine::new(SessionState::Running, now_ms()));
                for event in [start, "PostToolUse"] {
                    d.on_hook(question_frame(
                        id,
                        event,
                        serde_json::json!({
                            "agent_id":"child", "tool_name":tool, "tool_use_id":"child-call"
                        }),
                    ));
                    let child_wait = event == "PermissionRequest" && tool == "AskUserQuestion";
                    let expected = if child_wait {
                        SessionState::RequiresAction { reason: Reason::Question }
                    } else {
                        SessionState::Running
                    };
                    assert_eq!(d.board.sessions[0].child_dialog, child_wait);
                    assert_eq!(d.board.sessions[0].state, expected, "{event} {tool}");
                    assert!(d.machines[&id].view().pending.is_none());
                    assert!(!d.control.dialogs.contains_key(&id));
                }
            }
        }
    }

    mod fork_review {
        use super::*;
        use serde_json::{json, Value};

        fn run(check: impl FnOnce(&mut Daemon, uuid::Uuid)) {
            let dir = tempfile::tempdir().unwrap();
            let (mut d, _, _rx) = super::super::super::queued_person_push_tests::daemon(dir.path());
            d.queued.clear();
            let rec = &mut d.board.sessions[0];
            let id = rec.id;
            rec.state = SessionState::Running;
            d.machines.insert(id, Machine::new(SessionState::Running, now_ms()));
            check(&mut d, id);
        }

        fn send(d: &mut Daemon, id: uuid::Uuid, event: &str, payload: Value) {
            let mut frame = question_frame(id, event, payload);
            frame.road = d.board.session(id).unwrap().road;
            d.on_hook(frame);
        }

        fn ask(d: &mut Daemon, id: uuid::Uuid, event: &str, name: &str, call: Option<&str>) {
            let body = json!({"agent_id":"fork","tool_name":"AskUserQuestion","tool_use_id":call,
                              "tool_input":{"questions":[{"question":name}]}});
            send(d, id, event, body);
        }

        fn tick(d: &mut Daemon, id: uuid::Uuid, elapsed: u64) {
            if let Some(change) = d.machines.get_mut(&id).unwrap().tick(now_ms() + elapsed) {
                d.apply_change(id, &change, None, None);
            }
        }

        const QUESTION: SessionState = SessionState::RequiresAction { reason: Reason::Question };

        #[test]
        fn identical_requests_claim_distinct_starts_in_order() {
            run(|d, id| {
                ask(d, id, "PreToolUse", "same", Some("a"));
                ask(d, id, "PermissionRequest", "same", None);
                ask(d, id, "PermissionRequest", "same", None);
                ask(d, id, "PreToolUse", "same", Some("b"));
                ask(d, id, "PostToolUse", "same", Some("a"));
                assert_eq!(d.board.session(id).unwrap().state, QUESTION);
                ask(d, id, "PostToolUse", "same", Some("b"));
                assert_eq!(d.board.session(id).unwrap().state, SessionState::Running);
            });
        }

        #[test]
        fn an_earlier_bash_completion_cannot_answer_the_remaining_question() {
            run(|d, id| {
                let bash = json!({"agent_id":"fork","tool_name":"Bash","tool_use_id":"shell"});
                send(d, id, "PreToolUse", bash.clone());
                for q in ["a", "b"] {
                    ask(d, id, "PreToolUse", q, Some(q));
                }
                for q in ["a", "b"] {
                    ask(d, id, "PermissionRequest", q, None);
                }
                ask(d, id, "PostToolUse", "a", Some("a"));
                send(d, id, "PostToolUse", bash);
                assert_eq!(d.board.session(id).unwrap().state, QUESTION);
            });
        }

        #[test]
        fn an_open_transcript_call_identifies_the_wait_across_the_restart_gap() {
            run(|d, id| {
                ask(d, id, "PreToolUse", "A", Some("a"));
                let fresh = Machine::restore(SessionState::unknown(), Confidence::Low, now_ms());
                d.board.sessions[0].set_state(fresh.state().clone());
                d.machines.insert(id, fresh);
                let lead = d.paths.state_dir.join("session.jsonl");
                let folder = lead.with_extension("").join("subagents");
                std::fs::create_dir_all(&folder).unwrap();
                d.board.sessions[0].transcript_path = Some(lead.display().to_string());
                ask(d, id, "PermissionRequest", "A", None);
                let call = json!({"type":"assistant","message":{"content":[{"type":"tool_use",
                    "id":"a","name":"AskUserQuestion","input":{"questions":[{"question":"A"}]}}]}});
                std::fs::write(folder.join("agent-fork.jsonl"), format!("{call}\n")).unwrap();
                d.poll_agent_recovery(RecoveryChannel::Transcript);
                // The open call is still on disk at the last poll before the deadline.
                d.feed_recovery(
                    id,
                    RecoverySample::Transcript,
                    now_ms() + attention::STALE_DEMOTE_MS - 1000,
                );
                tick(d, id, attention::STALE_DEMOTE_MS + 1);
                assert_eq!(d.board.session(id).unwrap().state, QUESTION);
                send(
                    d,
                    id,
                    "PostToolUse",
                    json!({"agent_id":"fork","tool_name":"AskUserQuestion","tool_use_id":"a"}),
                );
                assert_ne!(d.board.session(id).unwrap().state, QUESTION);
            });
        }

        #[test]
        fn the_next_question_after_escape_retires_the_old_call() {
            run(|d, id| {
                for q in ["a", "b"] {
                    ask(d, id, "PreToolUse", q, Some(q));
                    ask(d, id, "PermissionRequest", q, None);
                }
                ask(d, id, "PostToolUse", "b", Some("b"));
                assert_eq!(d.board.session(id).unwrap().state, SessionState::Running);
            });
        }

        #[test]
        fn accepted_plan_detail_retires_with_its_owner() {
            run(|d, id| {
                let plan = json!({"tool_name":"ExitPlanMode","tool_use_id":"plan"});
                send(d, id, "PermissionRequest", plan.clone());
                assert_eq!(
                    d.board.session(id).unwrap().detail.as_deref(),
                    Some("plan ready for review")
                );
                send(
                    d,
                    id,
                    "PermissionRequest",
                    json!({"agent_id":"fork","tool_name":"Bash","tool_use_id":"shell"}),
                );
                send(d, id, "PostToolUse", plan);
                tick(d, id, 2000);
                let record = d.board.session(id).unwrap();
                assert_eq!(
                    record.state,
                    SessionState::RequiresAction { reason: Reason::Permission }
                );
                assert_ne!(record.detail.as_deref(), Some("plan ready for review"));
            });
        }

        #[test]
        fn lead_escape_retires_its_cached_options_and_request() {
            run(|d, id| {
                let (_, _, old) = held_question(d);
                ask(d, id, "PermissionRequest", "B", Some("b"));
                assert_eq!(d.control_dialog_request(id), Some(old.request.as_str()));
                // Escape has no closing hook. Recovery saw A’s own denied tool_result.
                d.observe_signal(
                    id,
                    &Signal::DialogEnded { interrupted: true },
                    now_ms(),
                    "transcript",
                );
                tick(d, id, 2000);
                let rec = d.board.session(id).unwrap();
                assert_eq!(rec.state, QUESTION);
                assert!(rec.dialog_call.is_none());
                assert!(d.control_dialog_of(rec).is_none(), "phone still offers A");
                assert!(d.control_dialog_request(id).is_none(), "ticket still names A");
            });
        }

        #[test]
        fn parallel_questions_close_by_call() {
            run(|d, id| {
                for name in ["a", "b"] {
                    ask(d, id, "PreToolUse", name, Some(name));
                }
                for name in ["a", "b"] {
                    ask(d, id, "PermissionRequest", name, None);
                }
                ask(d, id, "PostToolUse", "a", Some("a"));
                assert_eq!(d.board.session(id).unwrap().state, QUESTION);
                ask(d, id, "PostToolUse", "b", Some("b"));
                assert_eq!(d.board.session(id).unwrap().state, SessionState::Running);
            });
        }

        #[test]
        fn bash_wait_survives_the_leads_answer() {
            run(|d, id| {
                let (_, _, old) = held_question(d);
                let bash =
                    json!({"agent_id":"fork","tool_name":"Bash","tool_input":{"command":"date"}});
                send(d, id, "PermissionRequest", bash.clone());
                assert_eq!(d.control_dialog_request(id), Some(old.request.as_str()));
                send(
                    d,
                    id,
                    "PostToolUse",
                    json!({"tool_name":"AskUserQuestion","tool_use_id":old.request}),
                );
                tick(d, id, 2000);
                assert_eq!(
                    d.board.session(id).unwrap().state,
                    SessionState::RequiresAction { reason: Reason::Permission }
                );
                send(d, id, "PostToolUse", bash);
                assert_eq!(d.board.session(id).unwrap().state, SessionState::Running);
            });
        }

        #[test]
        fn late_pre_identifies_the_standing_request() {
            run(|d, id| {
                d.board.sessions[0].road = Road::Mod;
                ask(d, id, "PermissionRequest", "A", None);
                ask(d, id, "PreToolUse", "A", Some("a"));
                assert_eq!(d.board.session(id).unwrap().state, QUESTION);
                ask(d, id, "PostToolUse", "A", Some("a"));
                assert_eq!(d.board.session(id).unwrap().state, SessionState::Running);
            });
        }

        #[test]
        fn restart_between_pre_and_request_still_recognizes_the_denied_result() {
            run(|d, id| {
                let lead = d.paths.state_dir.join("session.jsonl");
                let folder = lead.with_extension("").join("subagents");
                std::fs::create_dir_all(&folder).unwrap();
                let child = folder.join("agent-fork.jsonl");
                d.board.sessions[0].transcript_path = Some(lead.display().to_string());
                ask(d, id, "PreToolUse", "A", Some("a"));
                let fresh = Machine::restore(SessionState::unknown(), Confidence::Low, now_ms());
                d.board.sessions[0].set_state(fresh.state().clone());
                d.machines.insert(id, fresh);
                ask(d, id, "PermissionRequest", "A", None);
                let call = json!({"type":"assistant","message":{"content":[{"type":"tool_use",
                    "id":"a","name":"AskUserQuestion","input":{"questions":[{"question":"A"}]}}]}});
                let denied = |call, stamp| {
                    json!({"type":"user","timestamp":stamp,"message":{"content":[
                    {"type":"tool_result","is_error":true,"tool_use_id":call}]}})
                };
                for (result, open) in [
                    (denied("a", "2020-01-01T00:00:00Z"), true),
                    (denied("other", "2099-01-01T00:00:00Z"), true),
                    (denied("a", "2099-01-01T00:00:00Z"), false),
                ] {
                    std::fs::write(&child, format!("{call}\n{result}\n")).unwrap();
                    d.poll_agent_recovery(RecoveryChannel::Transcript);
                    assert_eq!(d.board.session(id).unwrap().state == QUESTION, open);
                }
            });
        }

        #[test]
        fn a_missing_call_and_unreadable_transcript_cannot_hold_red_forever() {
            run(|d, id| {
                ask(d, id, "PermissionRequest", "A", None);
                tick(d, id, attention::STALE_DEMOTE_MS + 1);
                assert_ne!(d.board.session(id).unwrap().state, QUESTION);
            });
        }

        #[test]
        fn killing_the_waiting_task_ends_its_question() {
            run(|d, id| {
                send(d, id, "Stop", json!({"background_tasks":[{"id":"fork","type":"subagent"}]}));
                tick(d, id, 2000);
                ask(d, id, "PermissionRequest", "A", None);
                send(d, id, "ModTasksKilled", json!({"task_ids":["other"]}));
                assert_eq!(d.board.session(id).unwrap().state, QUESTION);
                send(d, id, "ModTasksKilled", json!({"task_ids":["fork"]}));
                assert_eq!(
                    d.board.session(id).unwrap().state,
                    SessionState::Idle { stop_reason: StopReason::EndTurn }
                );
            });
        }

        #[test]
        fn throttling_is_revealed_when_the_question_closes() {
            run(|d, id| {
                ask(d, id, "PermissionRequest", "A", Some("a"));
                send(d, id, "StopFailure", json!({"error":"overloaded"}));
                assert_eq!(d.board.session(id).unwrap().state, QUESTION);
                send(d, id, "SubagentStop", json!({"agent_id":"fork"}));
                assert_eq!(d.board.session(id).unwrap().state, SessionState::Throttled);
            });
        }

        #[test]
        fn closing_the_childs_question_leaves_the_leads_hand_up() {
            run(|d, id| {
                let mut t = super::super::board_fit_tests::ticket(1, "IN PROGRESS");
                t.id = d.board.session(id).unwrap().ticket;
                t.raised = Some(mesimon_core::board::Raised {
                    for_crown: false,
                    at: now_iso(),
                    by: format!("agent:{id}"),
                    reason: "Review the branch".into(),
                });
                let tid = t.id;
                d.board.tickets.push(t);
                ask(d, id, "PermissionRequest", "A", Some("a"));
                send(d, id, "SubagentStop", json!({"agent_id":"fork"}));
                assert_eq!(d.board.session(id).unwrap().state, SessionState::Running);
                assert!(d.board.ticket(tid).unwrap().raised.is_some());
            });
        }
    }

    #[test]
    fn a_childs_denied_result_releases_only_its_own_call_without_a_hook() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _rx) = super::super::queued_person_push_tests::daemon(dir.path());
        d.queued.clear();
        let rec = &mut d.board.sessions[0];
        rec.kind = SessionKind::Claude;
        let id = rec.id;
        let path = dir.path().join(format!("{id}.jsonl"));
        std::fs::write(&path, "").unwrap();
        rec.transcript_path = Some(path.to_str().unwrap().to_owned());
        rec.state = SessionState::Running;
        d.machines.insert(id, Machine::new(SessionState::Running, now_ms()));
        let input = serde_json::json!({"questions":[{"question":"Which palette?"}]});
        for (event, call) in [("PreToolUse", Some("amber")), ("PermissionRequest", None)] {
            d.on_hook(question_frame(id, event, serde_json::json!({
                "agent_id":"fork", "tool_name":"AskUserQuestion", "tool_input":input, "tool_use_id":call
            })));
        }
        let sub = path.with_extension("").join("subagents");
        std::fs::create_dir_all(&sub).unwrap();
        for call in ["other", "amber"] {
            let result = serde_json::json!({"type":"user", "message":{"content":[{
                "type":"tool_result", "is_error":true, "tool_use_id":call, "content":"Permission for this tool use was denied."
            }]}});
            std::fs::write(sub.join("agent-fork.jsonl"), format!("{result}\n")).unwrap();
            d.poll_agent_recovery(RecoveryChannel::Transcript);
            assert_eq!(d.board.sessions[0].child_dialog, call == "other");
        }
        assert_eq!(d.board.sessions[0].state, SessionState::Running);
    }

    /// T-936: a plan is kept whole, however long, and each reader cuts it
    /// to what it carries, marked; questions keep their 16 KiB bound. A
    /// phone's head is bounded by the dialog's JSON, escaping, mark and
    /// request included, so the board answer it rides fits
    /// `Control::answer`'s 48 KiB: an ASCII plan, an escape-heavy one (a
    /// control byte escapes to six) and a long Unicode one.
    #[test]
    fn a_long_plan_is_kept_whole_and_cut_where_it_is_shown() {
        let long: String = (0..2000).map(|n| format!("{n}. a step of the design\n")).collect();
        assert!(long.len() > 40 * 1024);
        let Some(api::DialogContent::Plan { markdown }) =
            dialog_content("ExitPlanMode", &serde_json::json!({ "plan": long }))
        else {
            panic!("a long plan is a dialog");
        };
        assert_eq!(markdown, long, "kept whole");
        assert_eq!(plan_head("1. short", 16 * 1024), "1. short", "a short plan is not marked");
        let escaped: String = "\u{1}\"\\\t".repeat(10_000);
        let unicode: String =
            (0..1500).map(|n| format!("{n}. שלב בתכנון 🚀 עם טבלה | 表 | ✓\n")).collect();
        assert!(unicode.len() > 64 * 1024);
        for plan in [&long, &escaped, &unicode] {
            let dialog = api::Dialog {
                request: "toolu_1".into(),
                content: api::DialogContent::Plan { markdown: plan.clone() },
            };
            let phone = phone_dialog(&dialog);
            assert_eq!(phone.request, "toolu_1", "an answer binds to the same request");
            let bytes = serde_json::to_vec(&phone).unwrap().len();
            assert!(bytes <= PHONE_DIALOG_MAX_BYTES, "{bytes} bytes");
            let api::DialogContent::Plan { markdown: head } = &phone.content else { panic!() };
            let (cut, mark) = head.split_once("\n\n… the plan is cut here: ").expect("marked");
            // T-1227: the head is the scrubbed plan's, the scrub said under it.
            let clean = mesimon_core::text::scrub_lines(plan);
            assert!(clean.starts_with(cut) && !cut.is_empty(), "its head");
            let mark = match clean == *plan {
                true => mark,
                false => mark.strip_suffix(&format!("\n\n{SCRUBBED}")).expect("the scrub said"),
            };
            assert!(mark.ends_with(&format!("of {} KiB", clean.len().div_ceil(1024))), "{mark}");
            // The board answer it rides, two agents on such plans at once.
            let ticket = |n: u32| api::Ticket {
                detail_omitted: false,
                detail_stamp: None,
                holder_device: None,
                holder_since_ms: None,
                file_tools_off: false,
                queued: None,
                queue: None,
                id: format!("01J{n}"),
                key: format!("T-{n}"),
                title: "a long plan".into(),
                column: "IN PROGRESS".into(),
                stopped: None,
                agent: Some(api::Agent {
                    permission: None,
                    permission_omitted: false,
                    dialog: Some(phone.clone()),
                    trust: None,
                    startup_notice: None,
                    session: uuid::Uuid::nil().to_string(),
                    provider: "claude".into(),
                    state: "needs_you".into(),
                    promptable: false,
                    since: None,
                    doing: None,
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
                }),
                tags: Vec::new(),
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
            let reply = Reply::Board {
                title: "b".into(),
                columns: vec!["IN PROGRESS".into()],
                tickets: (1..=2).map(ticket).collect(),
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
                revoked_hosts: vec![],
            };
            let answer = measure(&reply).unwrap();
            assert!(answer <= 48 * 1024, "the board answer: {answer} bytes");
        }
        let many = serde_json::json!({ "questions": [{
            "question": "x".repeat(17 * 1024), "header": "h",
            "options": [{ "label": "a", "description": "" }], "multiSelect": false }] });
        assert!(dialog_content("AskUserQuestion", &many).is_none(), "questions keep 16 KiB");
        assert!(dialog_content("Write", &serde_json::json!({ "plan": "1." })).is_none());
    }

    /// The folder trust dialog's accept (T-844): its own arrows toward the
    /// Yes row and Enter on it, read off the screen each time; a refusal is
    /// no answer of the board's, and an unmarked or unknown screen sends
    /// nothing. Codex's dialog walks the same way, on a Codex seat too.
    #[test]
    fn a_trust_dialog_walks_to_yes_and_takes_no_refusal() {
        let trust = api::Dialog {
            request: "trust-1".into(),
            content: api::DialogContent::Trust { folder: Some("/x".into()) },
        };
        let opened = " Accessing workspace: /x\n\n Quick safety check: Is this a project you created or one you trust?\n\n ❯ No, exit\n   Yes, I trust this folder\n\n Enter to confirm · Esc to cancel";
        let accept = api::DialogAnswer::Accept;
        assert_eq!(dialog_step(&trust, &accept, opened, &Walk::default()), Ok(DialogStep::Down));
        let on_yes = opened.replace(" ❯ No, exit", "   No, exit").replace("   Yes,", " ❯ Yes,");
        assert_eq!(dialog_step(&trust, &accept, &on_yes, &Walk::default()), Ok(DialogStep::Submit));
        assert!(dialog_shape(&trust, opened));
        assert!(!dialog_shape(&trust, "────\n❯ \n────"));
        // `No, exit` ends the agent: the pane's alone.
        assert_eq!(dialog_plan(&trust, &api::DialogAnswer::Reject), None);
        assert_eq!(
            dialog_step(&trust, &api::DialogAnswer::Reject, opened, &Walk::default()),
            Err(Miss::ShapeUnrecognised)
        );
        assert_eq!(
            dialog_step(&trust, &api::DialogAnswer::Choice { index: 0 }, opened, &Walk::default()),
            Err(Miss::ShapeUnrecognised)
        );
        for bad in [
            "────\n❯ \n────",
            &opened.replace(" ❯ No, exit", "   No, exit"),
            "Quick safety check\n ❯ Yes, I trust this folder\n",
        ] {
            assert_eq!(
                dialog_step(&trust, &accept, bad, &Walk::default()),
                Err(Miss::ShapeUnrecognised),
                "{bad}"
            );
        }
        let older = "  Trust this folder? Codex can read, edit, and run files here.\n› 1. Trust and continue\n  2. Quit";
        let current = older.replace("Quit", "Back to Agent Command Center");
        for codex in [older, current.as_str()] {
            assert_eq!(
                dialog_step(&trust, &accept, codex, &Walk::default()),
                Ok(DialogStep::Submit)
            );
            let on_quit = codex.replace("› 1.", "  1.").replace("  2.", "› 2.");
            assert_eq!(
                dialog_step(&trust, &accept, &on_quit, &Walk::default()),
                Ok(DialogStep::Up)
            );
            // A Codex seat's dialog takes that same walk through the harness
            // split (T-871): Codex's own shapes know no trust dialog.
            assert!(!codex_shapes(SessionKind::Codex, &trust));
            assert_eq!(
                dialog_step_for(
                    SessionKind::Codex,
                    Standing::Dialog(&trust, &accept),
                    codex,
                    80,
                    None,
                    &Walk::default()
                ),
                Ok(DialogStep::Submit)
            );
            assert_eq!(
                dialog_step_for(
                    SessionKind::Codex,
                    Standing::Dialog(&trust, &accept),
                    &on_quit,
                    80,
                    None,
                    &Walk::default()
                ),
                Ok(DialogStep::Up)
            );
            assert!(dialog_shape_for(SessionKind::Codex, &trust, codex));
            assert!(!dialog_shape_for(SessionKind::Codex, &trust, "› Ask Codex to do anything"));
        }
        // The agent starting is the dialog's edge; no tool frame is about it.
        let frame = |event: &str, payload: serde_json::Value| HookFrame {
            session: "s".into(),
            event: event.into(),
            reason: None,
            pane: None,
            road: mesimon_core::road::Road::Hooks,
            payload,
        };
        let start = frame("SessionStart", serde_json::json!({"source": "startup"}));
        assert_eq!(dialog_edge(&start, &trust), Some(DialogEdge::Answered));
        let other = frame("PreToolUse", serde_json::json!({"tool_name": "Read"}));
        assert_eq!(dialog_edge(&other, &trust), None);
        assert!(dialog_dropped(&start, &trust));
    }

    #[test]
    fn dialog_keys_require_the_measured_shape_and_selected_label() {
        let dialog = question();
        let screen = "Which color?\n❯ 1. Blue\n  2. Green\n  3. Type something.\nEnter to select · Esc to cancel";
        assert_eq!(
            dialog_step(&dialog, &api::DialogAnswer::Choice { index: 1 }, screen, &Walk::default()),
            Ok(DialogStep::Down)
        );
        let selected = screen.replace("❯ 1.", "  1.").replace("  2.", "❯ 2.");
        assert_eq!(
            dialog_step(
                &dialog,
                &api::DialogAnswer::Choice { index: 1 },
                &selected,
                &Walk::default()
            ),
            Ok(DialogStep::Submit)
        );
        assert_eq!(
            dialog_step(&dialog, &api::DialogAnswer::Choice { index: 8 }, screen, &Walk::default()),
            Err(Miss::ShapeUnrecognised)
        );
        assert_eq!(
            dialog_step(&dialog, &api::DialogAnswer::Accept, screen, &Walk::default()),
            Err(Miss::ShapeUnrecognised)
        );
        for bad in [
            "ordinary composer",
            "Which color?\n❯ 1. Blue\nEnter to select",
            "Which color?\n❯ 1. Blue\n❯ 2. Green\nEnter to select · Esc to cancel",
            "Which color?\n  1. Blue\n  2. Green\nEnter to select · Esc to cancel",
            "Which color?\n❯ 1. Blue\n  3. Green\nEnter to select · Esc to cancel",
        ] {
            assert_eq!(
                dialog_step(
                    &dialog,
                    &api::DialogAnswer::Choice { index: 0 },
                    bad,
                    &Walk::default()
                ),
                Err(Miss::ShapeUnrecognised),
                "{bad}"
            );
        }
        let mut multiple = dialog.clone();
        if let api::DialogContent::Questions { questions } = &mut multiple.content {
            questions[0].multi_select = true;
        }
        assert_eq!(
            dialog_step(
                &multiple,
                &api::DialogAnswer::Choice { index: 0 },
                screen,
                &Walk::default()
            ),
            Err(Miss::ShapeUnrecognised)
        );
        let mut several = dialog.clone();
        if let api::DialogContent::Questions { questions } = &mut several.content {
            questions.push(questions[0].clone());
        }
        assert_eq!(
            dialog_step(
                &several,
                &api::DialogAnswer::Choice { index: 0 },
                screen,
                &Walk::default()
            ),
            Err(Miss::ShapeUnrecognised)
        );
    }

    #[test]
    fn question_text_is_pasted_into_the_selected_row_before_a_separate_enter() {
        let dialog = question();
        let answer = api::DialogAnswer::Text { text: "Purple".into() };
        let screen = "Which color?\n  1. Blue\n  2. Green\n❯ 3. Type something.\nEnter to select · Esc to cancel";
        assert_eq!(
            dialog_step(&dialog, &answer, screen, &Walk::default()),
            Ok(DialogStep::Paste { question: 0, text: "Purple".into() })
        );
        assert_eq!(
            dialog_step(&dialog, &answer, screen, &pasted()),
            Err(Miss::LabelNotFound),
            "never Enter on an empty text row"
        );
        assert_eq!(
            dialog_step(&dialog, &answer, &screen.replace("Type something.", "Purple"), &pasted()),
            Ok(DialogStep::Submit)
        );
        assert_eq!(
            dialog_step(&dialog, &answer, &screen.replace("Type something.", "Purp"), &pasted()),
            Err(Miss::LabelWrapped)
        );
        assert_eq!(
            dialog_step(
                &dialog,
                &api::DialogAnswer::Text { text: "a\nb".into() },
                screen,
                &Walk::default()
            ),
            Err(Miss::ShapeUnrecognised)
        );
        // A long answer wraps in the row it was pasted into, and still reads.
        let long = "a long answer that the pane wraps onto a second row of the dialog";
        let wrapped = screen.replace(
            "Type something.",
            "a long answer that the pane wraps onto a\n     second row of the dialog",
        );
        assert_eq!(
            dialog_step(
                &dialog,
                &api::DialogAnswer::Text { text: long.into() },
                &wrapped,
                &pasted()
            ),
            Ok(DialogStep::Submit)
        );
    }

    #[test]
    fn plan_accept_selects_default_row_one_and_refuses_non_default_or_non_accept_rows() {
        let dialog = api::Dialog {
            request: "p".into(),
            content: api::DialogContent::Plan { markdown: "plan".into() },
        };
        let step = |response, screen: &str| {
            dialog_step_for(
                SessionKind::Claude,
                Standing::Dialog(&dialog, &response),
                screen,
                80,
                None,
                &Walk::default(),
            )
        };
        let screen = "1. Read the code\n2. Write the code\nWould you like to\n proceed?\n❯ 1. Yes, auto-accept edits\n  2. Yes, manually approve edits\n  3. Tell Claude what to change";
        assert_eq!(step(api::DialogAnswer::Accept, screen), Ok(DialogStep::Submit));
        assert_eq!(step(api::DialogAnswer::Reject, screen), Ok(DialogStep::Reject));
        assert_eq!(
            step(api::DialogAnswer::Accept, plan_2_1_330("w80-row-one")),
            Ok(DialogStep::Submit)
        );
        // Any non-refusal wording on row 1 is accepted, without requiring a manual-approve row 2.
        let two_rows = "Would you like to proceed?\n❯ 1. Yes, and use auto mode\n  2. Tell Claude what to change";
        assert!(dialog_shape_for(SessionKind::Claude, &dialog, two_rows));
        assert_eq!(step(api::DialogAnswer::Accept, two_rows), Ok(DialogStep::Submit));
        // A moved cursor keeps the card standing (and rejectable) while refusing blind accept.
        let moved = screen.replace("❯ 1.", "  1.").replace("  2.", "❯ 2.");
        assert!(dialog_shape_for(SessionKind::Claude, &dialog, &moved));
        assert_eq!(step(api::DialogAnswer::Accept, &moved), Err(Miss::ShapeUnrecognised));
        assert_eq!(step(api::DialogAnswer::Reject, &moved), Ok(DialogStep::Reject));
        assert!(dialog_shape_for(SessionKind::Claude, &dialog, plan_2_1_330("w80-empty")));
        assert_eq!(
            step(api::DialogAnswer::Accept, plan_2_1_330("w80-empty")),
            Err(Miss::ShapeUnrecognised)
        );
        // Fail closed if row 1 ever begins with `No,` or `Tell `.
        let no_first =
            "Would you like to proceed?\n❯ 1. No, keep planning\n  2. Tell Claude what to change";
        assert_eq!(step(api::DialogAnswer::Accept, no_first), Err(Miss::ShapeUnrecognised));
        let tell_first = "Would you like to proceed?\n❯ 1. Tell Claude what to change";
        assert_eq!(step(api::DialogAnswer::Accept, tell_first), Err(Miss::ShapeUnrecognised));
        // Unrecognised shapes fail closed for both accept and reject.
        for bad in [
            "❯ composer",
            "Would you like to proceed?\n❯ 1. Yes, and use auto mode\n❯ 2. Tell Claude what to change",
            "Would you like to proceed?\n❯ 1. Yes, and use auto mode\n  3. Tell Claude what to change",
            plan_2_1_330("w80-pasted"),
        ] {
            assert!(!dialog_shape_for(SessionKind::Claude, &dialog, bad), "{bad:?}");
            assert_eq!(step(api::DialogAnswer::Accept, bad), Err(Miss::ShapeUnrecognised));
            assert_eq!(step(api::DialogAnswer::Reject, bad), Err(Miss::ShapeUnrecognised));
        }
    }

    /// The friend's dialog (T-567): labels long enough to wrap, each with its
    /// description under it, a rule and a fourth row, then the footer.
    fn wrapped() -> (api::Dialog, &'static str) {
        let option = |label: &str, description: &str| api::QuestionOption {
            label: label.into(),
            description: description.into(),
        };
        let dialog = api::Dialog {
            request: "tool-2".into(),
            content: api::DialogContent::Questions {
                questions: vec![api::Question {
                    question: "Which way should the daemon confirm an answer it typed into a dialog for a phone?".into(),
                    header: "Confirm".into(),
                    multi_select: false,
                    options: vec![
                        option("Watch the hook edge for the record leaving RequiresAction, then reply", "The receipt waits for the agent."),
                        option("Reply the moment tmux accepts the Enter key", "Faster, and says nothing."),
                    ],
                }],
            },
        };
        let screen = "\
 ☐ Confirm
Which way should the daemon confirm an answer it typed into a dialog for a
phone?
  1. Watch the hook edge for the record leaving RequiresAction, then
     reply
     The receipt waits for the agent.
❯ 2. Reply the moment tmux accepts the Enter key
     Faster, and says nothing.
  3. Type something.
────────────────────────────────────────
  4. Chat about this
Enter to select · ↑/↓ to navigate · Esc to cancel";
        (dialog, screen)
    }

    #[test]
    fn a_wrapped_label_reads_whole_with_or_without_its_description() {
        let (dialog, screen) = wrapped();
        let first = api::DialogAnswer::Choice { index: 0 };
        assert_eq!(dialog_step(&dialog, &first, screen, &Walk::default()), Ok(DialogStep::Up));
        let on_first = screen.replace("❯ 2.", "  2.").replace("  1. Watch", "❯ 1. Watch");
        assert_eq!(
            dialog_step(&dialog, &first, &on_first, &Walk::default()),
            Ok(DialogStep::Submit)
        );
        // A word cut where the pane ran out of columns still reads.
        let broken =
            screen.replace("RequiresAction, then\n     reply", "Requires\n     Action, then reply");
        assert_eq!(dialog_step(&dialog, &first, &broken, &Walk::default()), Ok(DialogStep::Up));
        // Without the descriptions drawn, the labels alone read.
        let bare = screen
            .lines()
            .filter(|l| !l.contains("The receipt") && !l.contains("Faster"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(dialog_step(&dialog, &first, &bare, &Walk::default()), Ok(DialogStep::Up));
        // A label cut short is named as such, and a missing one as missing.
        let cut = screen.replace("RequiresAction, then\n     reply", "Requi…");
        assert_eq!(dialog_step(&dialog, &first, &cut, &Walk::default()), Err(Miss::LabelWrapped));
        let gone = screen.replace("Watch the hook edge", "Poll the pane");
        assert_eq!(dialog_step(&dialog, &first, &gone, &Walk::default()), Err(Miss::LabelNotFound));
    }

    #[test]
    fn a_long_dialog_is_read_from_its_own_first_row_to_its_footer() {
        let mut dialog = question();
        let labels = ["Blue", "Green", "Red", "Amber", "Teal", "Violet", "Grey", "Black"];
        if let api::DialogContent::Questions { questions } = &mut dialog.content {
            questions[0].options = labels
                .iter()
                .map(|l| api::QuestionOption {
                    label: (*l).into(),
                    description: format!("{l} paint"),
                })
                .collect();
        }
        // The agent's own numbered list sits above the dialog with the same
        // words, and more than fifty lines of its answer before that.
        let mut screen: Vec<String> = (0..60).map(|i| format!("earlier output {i}")).collect();
        screen.push("1. Blue".into());
        screen.push("❯ 2. Black".into());
        screen.push("Which color?".into());
        for (i, l) in labels.iter().enumerate() {
            let mark = if i == 0 { "❯" } else { " " };
            screen.push(format!("{mark} {}. {l}", i + 1));
            screen.push(format!("     {l} paint"));
        }
        screen.push("  9. Type something.".into());
        screen.push("Enter to select · ↑/↓ to navigate · Esc to cancel".into());
        let screen = screen.join("\n");
        assert_eq!(
            dialog_step(
                &dialog,
                &api::DialogAnswer::Choice { index: 7 },
                &screen,
                &Walk::default()
            ),
            Ok(DialogStep::Down)
        );
        assert_eq!(
            dialog_step(
                &dialog,
                &api::DialogAnswer::Choice { index: 0 },
                &screen,
                &Walk::default()
            ),
            Ok(DialogStep::Submit)
        );
    }

    #[test]
    fn only_the_dialog_s_own_hook_edge_ends_it() {
        let dialog = question();
        let frame = |event: &str, payload: serde_json::Value| HookFrame {
            session: "s".into(),
            event: event.into(),
            reason: None,
            pane: None,
            road: mesimon_core::road::Road::Hooks,
            payload,
        };
        let ask = |id: &str| serde_json::json!({"tool_name": "AskUserQuestion", "tool_use_id": id});
        assert_eq!(
            dialog_edge(&frame("PostToolUse", ask("tool-1")), &dialog),
            Some(DialogEdge::Answered)
        );
        assert_eq!(
            dialog_edge(
                &frame("PostToolUse", serde_json::json!({"tool_name": "AskUserQuestion"})),
                &dialog
            ),
            Some(DialogEdge::Answered)
        );
        assert_eq!(dialog_edge(&frame("PostToolUse", ask("tool-0")), &dialog), None);
        assert_eq!(
            dialog_edge(&frame("PostToolUse", serde_json::json!({"tool_name": "Read"})), &dialog),
            None
        );
        // The next tool says the dialog is gone; the dialog's own repeat does not.
        assert_eq!(
            dialog_edge(
                &frame("PreToolUse", serde_json::json!({"tool_name": "Bash", "tool_use_id": "t"})),
                &dialog
            ),
            Some(DialogEdge::Dismissed)
        );
        assert_eq!(dialog_edge(&frame("PreToolUse", ask("tool-1")), &dialog), None);
        assert_eq!(dialog_edge(&frame("PermissionRequest", ask("tool-1")), &dialog), None);
        assert_eq!(dialog_edge(&frame("PostToolUseFailure", ask("tool-1")), &dialog), None);
        assert_eq!(dialog_edge(&frame("Stop", serde_json::json!({})), &dialog), None);
    }

    /// T-595: a question sent beside a Bash call and a subagent in one
    /// parallel batch stands while they finish; only its own call's end, a
    /// later tool's start, the turn's end or the session's drops it. The
    /// same holds for a plan and for a batch of questions (one call, T-571).
    #[test]
    fn a_sibling_tool_s_end_leaves_the_dialog_standing() {
        let frame = |event: &str, payload: serde_json::Value| HookFrame {
            session: "s".into(),
            event: event.into(),
            reason: None,
            pane: None,
            road: mesimon_core::road::Road::Hooks,
            payload,
        };
        let tool = |name: &str, id: &str| serde_json::json!({"tool_name": name, "tool_use_id": id});
        let mut two = question();
        if let api::DialogContent::Questions { questions } = &mut two.content {
            questions
                .push(api::Question { question: "Which size?".into(), ..questions[0].clone() });
        }
        let plan = api::Dialog {
            request: "tool-1".into(),
            content: api::DialogContent::Plan { markdown: "plan".into() },
        };
        for (dialog, own) in
            [(question(), "AskUserQuestion"), (two, "AskUserQuestion"), (plan, "ExitPlanMode")]
        {
            let ends =
                |f: &HookFrame| dialog_edge(f, &dialog).is_some() || dialog_dropped(f, &dialog);
            // The batch's siblings finish, succeed or fail, while it stands.
            for sibling in ["Bash", "Agent"] {
                for event in ["PostToolUse", "PostToolUseFailure", "PermissionDenied"] {
                    assert!(
                        !ends(&frame(event, tool(sibling, "tool-2"))),
                        "{own}: {sibling} {event}"
                    );
                }
            }
            assert!(
                !ends(&frame("PostToolUse", serde_json::json!({"tool_name": "Bash"}))),
                "{own}"
            );
            assert!(!ends(&frame("PermissionRequest", tool("Bash", "tool-2"))), "{own}");
            assert!(!ends(&frame("SubagentStop", serde_json::json!({}))), "{own}");
            assert!(!ends(&frame("Notification", serde_json::json!({}))), "{own}");
            // Its own edges end it.
            assert_eq!(
                dialog_edge(&frame("PostToolUse", tool(own, "tool-1")), &dialog),
                Some(DialogEdge::Answered),
                "{own}"
            );
            assert!(dialog_dropped(&frame("PostToolUseFailure", tool(own, "tool-1")), &dialog));
            assert!(dialog_dropped(&frame("PermissionDenied", tool(own, "tool-1")), &dialog));
            assert!(!dialog_dropped(&frame("PermissionDenied", tool(own, "tool-0")), &dialog));
            for event in [
                "Stop",
                "StopFailure",
                "SessionEnd",
                "SessionStart",
                "UserPromptSubmit",
                "PaneDied",
            ] {
                assert!(
                    dialog_dropped(&frame(event, serde_json::json!({})), &dialog),
                    "{own}: {event}"
                );
            }
        }
    }

    // ---- T-571: the shapes measured on Claude Code 2.1.287 -----------------
    //
    // Captured from a live Haiku session in a private tmux pane (120x50, and
    // 80x40 for the long questions), `tmux capture-pane -p`, trailing spaces
    // trimmed, on 2026-10-02. Each is a whole screen from the rule above the
    // dialog down; the walks below move the cursor or a tick in them by hand.

    /// The batch's first tab, under the prompt that asked for it: the prompt's own words name every
    /// question, so a question is read only from under the tab bar.
    const B_COLOR: &str = r#"❯ Use the AskUserQuestion tool once, with exactly these three questions in this order, then reply with the single word
  ok. Question 1: header Color, question 'Which color should the button be?', not multi-select, options: Blue
  (description: Calm and familiar), Green (description: Reads as go), Red (description: Loud). Question 2: header
  Toppings, question 'Which toppings do you want?', multiSelect true, options: Cheese (description: Melted), Olives
  (description: Black ones), Basil (description: Fresh), Onion (description: Red onion). Question 3: header Size,
  question 'Which size?', not multi-select, options: Small (description: 8 inch), Large (description: 14 inch).

  Thought for 2s
────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
←  ☐ Color  ☐ Toppings  ☐ Size  ✔ Submit  →

Which color should the button be?

❯ 1. Blue
     Calm and familiar
  2. Green
     Reads as go
  3. Red
     Loud
  4. Type something.
────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
  5. Chat about this

Enter to select · Tab/Arrow keys to navigate · Esc to cancel"#;
    /// Its second tab after `Green` took Enter: a several-choice question, `☒ Color` answered.
    const B_TOPPINGS: &str = r#"────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
←  ☒ Color  ☐ Toppings  ☐ Size  ✔ Submit  →

Which toppings do you want?

❯ 1. [ ] Cheese
         Melted
  2. [ ] Olives
         Black ones
  3. [ ] Basil
         Fresh
  4. [ ] Onion
         Red onion
  5. [ ] Type something
     Next
────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
  6. Chat about this

Enter to select · Tab/Arrow keys to navigate · Esc to cancel"#;
    /// Space on `Cheese`: the row reads `[✔]` and the tab `☒`.
    const B_TICKED: &str = r#"────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
←  ☒ Color  ☒ Toppings  ☐ Size  ✔ Submit  →

Which toppings do you want?

❯ 1. [✔] Cheese
         Melted
  2. [ ] Olives
         Black ones
  3. [ ] Basil
         Fresh
  4. [ ] Onion
         Red onion
  5. [ ] Type something
     Next
────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
  6. Chat about this

Enter to select · Tab/Arrow keys to navigate · Esc to cancel"#;
    /// Words pasted into the text row tick it.
    const B_TYPED: &str = r#"────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
←  ☒ Color  ☒ Toppings  ☐ Size  ✔ Submit  →

Which toppings do you want?

  1. [✔] Cheese
         Melted
  2. [ ] Olives
         Black ones
  3. [ ] Basil
         Fresh
  4. [ ] Onion
         Red onion
❯ 5. [✔] Pineapple slices
     Next
────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
  6. Chat about this

Enter to select · Tab/Arrow keys to navigate · ctrl+g to edit in Vim · Esc to cancel"#;
    /// The cursor on the unnumbered `Next` row.
    const B_ON_NEXT: &str = r#"────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
←  ☒ Color  ☒ Toppings  ☐ Size  ✔ Submit  →

Which toppings do you want?

  1. [✔] Cheese
         Melted
  2. [ ] Olives
         Black ones
  3. [ ] Basil
         Fresh
  4. [ ] Onion
         Red onion
  5. [✔] Pineapple slices
❯    Next
────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
  6. Chat about this

Enter to select · Tab/Arrow keys to navigate · ctrl+g to edit in Vim · Esc to cancel"#;
    /// Enter on `Next`: the third tab.
    const B_SIZE: &str = r#"────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
←  ☒ Color  ☒ Toppings  ☐ Size  ✔ Submit  →

Which size?

❯ 1. Small
     8 inch
  2. Large
     14 inch
  3. Type something.
────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
  4. Chat about this

Enter to select · Tab/Arrow keys to navigate · Esc to cancel"#;
    /// Enter on `Large`: the review, no footer.
    const B_REVIEW: &str = r#"────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
←  ☒ Color  ☒ Toppings  ☒ Size  ✔ Submit  →

Review your answers

 ● Which color should the button be?
   → Green
 ● Which toppings do you want?
   → Cheese, Pineapple slices
 ● Which size?
   → Large

Ready to submit your answers?

❯ 1. Submit answers
  2. Cancel"#;
    /// One several-choice question alone: a tab bar, and `Submit` where a batch's middle question
    /// has `Next`.
    const M_TOPPINGS: &str = r#"────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
←  ☐ Toppings  ✔ Submit  →

Which toppings do you want?

❯ 1. [ ] Cheese
         Melted
  2. [ ] Olives
         Black ones
  3. [ ] Basil
         Fresh
  4. [ ] Onion
         Red onion
  5. [ ] Type something
     Submit
────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
  6. Chat about this

Enter to select · ↑/↓ to navigate · Esc to cancel"#;
    /// `Basil` then `Cheese` ticked, the cursor on `Submit`.
    const M_ON_SUBMIT: &str = r#"────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
←  ☒ Toppings  ✔ Submit  →

Which toppings do you want?

  1. [✔] Cheese
         Melted
  2. [ ] Olives
         Black ones
  3. [✔] Basil
         Fresh
  4. [ ] Onion
         Red onion
  5. [ ] Type something
❯    Submit
────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
  6. Chat about this

Enter to select · ↑/↓ to navigate · ctrl+g to edit in Vim · Esc to cancel"#;
    /// Its review lists the ticks in the order they were made.
    const M_REVIEW: &str = r#"────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
←  ☒ Toppings  ✔ Submit  →

Review your answers

 ● Which toppings do you want?
   → Basil, Cheese

Ready to submit your answers?

❯ 1. Submit answers
  2. Cancel"#;
    /// A one-choice question's words pasted into `Type something.`.
    const C_TYPED: &str = r#"────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
←  ☐ Color  ☐ Toppings  ✔ Submit  →

Which color should the button be?

  1. Blue
     Calm and familiar
  2. Green
     Reads as go
❯ 3. Mauve
────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
  4. Chat about this

Enter to select · Tab/Arrow keys to navigate · ctrl+g to edit in Vim · Esc to cancel"#;
    /// Enter on the words moved on: the last question's button reads `Submit`.
    const C_LAST: &str = r#"────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
←  ☒ Color  ☐ Toppings  ✔ Submit  →

Which toppings do you want?

❯ 1. [ ] Cheese
         Melted
  2. [ ] Olives
         Black ones
  3. [ ] Basil
         Fresh
  4. [ ] Type something
     Submit
────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
  5. Chat about this

Enter to select · Tab/Arrow keys to navigate · Esc to cancel"#;
    /// The review of the words and one tick.
    const C_REVIEW: &str = r#"────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
←  ☒ Color  ☒ Toppings  ✔ Submit  →

Review your answers

 ● Which color should the button be?
   → Mauve
 ● Which toppings do you want?
   → Olives

Ready to submit your answers?

❯ 1. Submit answers
  2. Cancel"#;
    /// Four questions at 80 columns: the tab bar fits, and a question that wraps is drawn with `│`
    /// down its left.
    const N_LONG: &str = r#"────────────────────────────────────────────────────────────────────────────────
←  ☐ Background  ☐ Typography  ☐ Persistence  ☐ Deployments  ✔ Submit  →

│ Which background colour should the settings page use when the system theme is
│ dark?

❯ 1. Charcoal
     A warm near-black
  2. Navy
     A deep blue
  3. Type something.
────────────────────────────────────────────────────────────────────────────────
  4. Chat about this

Enter to select · Tab/Arrow keys to navigate · Esc to cancel"#;
    /// One long question alone at 80 columns wears the same `│`.
    const S_LONG: &str = r#"────────────────────────────────────────────────────────────────────────────────
 ☐ Background

│ Which background colour should the settings page use when the system theme is
│ dark?

❯ 1. Charcoal
     A warm near-black
  2. Navy
     A deep blue
  3. Type something.
────────────────────────────────────────────────────────────────────────────────
  4. Chat about this

Enter to select · ↑/↓ to navigate · Esc to cancel"#;

    fn ask(question: &str, header: &str, multi: bool, options: &[(&str, &str)]) -> api::Question {
        api::Question {
            question: question.into(),
            header: header.into(),
            multi_select: multi,
            options: options
                .iter()
                .map(|(label, description)| api::QuestionOption {
                    label: (*label).into(),
                    description: (*description).into(),
                })
                .collect(),
        }
    }
    fn asked(questions: Vec<api::Question>) -> api::Dialog {
        api::Dialog {
            request: "toolu_b".into(),
            content: api::DialogContent::Questions { questions },
        }
    }
    /// The three questions the `B_` screens draw.
    fn measured_batch() -> api::Dialog {
        asked(vec![
            ask(
                "Which color should the button be?",
                "Color",
                false,
                &[("Blue", "Calm and familiar"), ("Green", "Reads as go"), ("Red", "Loud")],
            ),
            ask(
                "Which toppings do you want?",
                "Toppings",
                true,
                &[
                    ("Cheese", "Melted"),
                    ("Olives", "Black ones"),
                    ("Basil", "Fresh"),
                    ("Onion", "Red onion"),
                ],
            ),
            ask("Which size?", "Size", false, &[("Small", "8 inch"), ("Large", "14 inch")]),
        ])
    }
    fn answers(answers: Vec<api::QuestionAnswer>) -> api::DialogAnswer {
        api::DialogAnswer::Answers { answers }
    }

    #[test]
    fn a_batch_walks_each_tab_and_presses_submit_once() {
        use api::QuestionAnswer as Q;
        let dialog = measured_batch();
        let plan = answers(vec![
            Q::Choice { index: 1 },
            Q::Choices { indices: vec![0, 2] },
            Q::Choice { index: 1 },
        ]);
        let w = Walk::default();
        // The first tab: Green is a row down, and its Enter moves on.
        assert_eq!(dialog_step(&dialog, &plan, B_COLOR, &w), Ok(DialogStep::Down));
        let on_green =
            B_COLOR.replace("❯ 1. Blue", "  1. Blue").replace("  2. Green", "❯ 2. Green");
        assert_eq!(dialog_step(&dialog, &plan, &on_green, &w), Ok(DialogStep::Next));
        // The second: Cheese is ticked where the cursor stands, then Basil.
        assert_eq!(
            dialog_step(&dialog, &plan, B_TOPPINGS, &w),
            Ok(DialogStep::Toggle { question: 1, row: 0 })
        );
        let ticked = Walk { toggled: Some((1, 0)), ..Walk::default() };
        assert_eq!(dialog_step(&dialog, &plan, B_TICKED, &ticked), Ok(DialogStep::Down));
        // A tick the screen did not take is never sent twice.
        assert_eq!(dialog_step(&dialog, &plan, B_TOPPINGS, &ticked), Err(Miss::TickNotTaken));
        let on_basil = B_TICKED
            .replace("❯ 1. [✔] Cheese", "  1. [✔] Cheese")
            .replace("  3. [ ] Basil", "❯ 3. [ ] Basil");
        assert_eq!(
            dialog_step(&dialog, &plan, &on_basil, &w),
            Ok(DialogStep::Toggle { question: 1, row: 2 })
        );
        let both = on_basil.replace("❯ 3. [ ] Basil", "❯ 3. [✔] Basil");
        assert_eq!(dialog_step(&dialog, &plan, &both, &w), Ok(DialogStep::Down), "on to Next");
        let on_next =
            both.replace("❯ 3. [✔] Basil", "  3. [✔] Basil").replace("     Next", "❯    Next");
        assert_eq!(dialog_step(&dialog, &plan, &on_next, &w), Ok(DialogStep::Next));
        // The third: Large, a row down.
        assert_eq!(dialog_step(&dialog, &plan, B_SIZE, &w), Ok(DialogStep::Down));
        let on_large =
            B_SIZE.replace("❯ 1. Small", "  1. Small").replace("  2. Large", "❯ 2. Large");
        assert_eq!(dialog_step(&dialog, &plan, &on_large, &w), Ok(DialogStep::Next));
        // The review is pressed only when it lists the answer sent: the
        // measured one holds words this answer does not, and lists its ticks
        // in the order they were made.
        assert_eq!(dialog_step(&dialog, &plan, B_REVIEW, &w), Err(Miss::AnswerDiffers));
        let reviewed = B_REVIEW.replace("Cheese, Pineapple slices", "Basil, Cheese");
        assert_eq!(dialog_step(&dialog, &plan, &reviewed, &w), Ok(DialogStep::Submit));
        let on_cancel = reviewed
            .replace("❯ 1. Submit answers", "  1. Submit answers")
            .replace("  2. Cancel", "❯ 2. Cancel");
        assert_eq!(dialog_step(&dialog, &plan, &on_cancel, &w), Ok(DialogStep::Up));
        // The question alone: its button reads Submit, and its review too.
        let one = asked(vec![questions_of(&measured_batch())[1].clone()]);
        let plan = answers(vec![Q::Choices { indices: vec![0, 2] }]);
        assert_eq!(
            dialog_step(&one, &plan, M_TOPPINGS, &w),
            Ok(DialogStep::Toggle { question: 0, row: 0 })
        );
        assert_eq!(dialog_step(&one, &plan, M_ON_SUBMIT, &w), Ok(DialogStep::Next));
        assert_eq!(dialog_step(&one, &plan, M_REVIEW, &w), Ok(DialogStep::Submit));
        let fewer = answers(vec![Q::Choices { indices: vec![2] }]);
        assert_eq!(dialog_step(&one, &fewer, M_REVIEW, &w), Err(Miss::AnswerDiffers));
        assert_eq!(
            dialog_step(&one, &fewer, M_ON_SUBMIT, &w),
            Ok(DialogStep::Up),
            "unticks Cheese"
        );
    }

    #[test]
    fn words_go_into_a_question_s_text_row_and_a_person_s_ticked_words_stay() {
        use api::QuestionAnswer as Q;
        let w = Walk::default();
        // One-choice words in a batch: pasted on the row, then Enter moves on.
        let dialog = asked(vec![
            ask(
                "Which color should the button be?",
                "Color",
                false,
                &[("Blue", "Calm and familiar"), ("Green", "Reads as go")],
            ),
            ask(
                "Which toppings do you want?",
                "Toppings",
                true,
                &[("Cheese", "Melted"), ("Olives", "Black ones"), ("Basil", "Fresh")],
            ),
        ]);
        let plan = answers(vec![Q::Text { text: "Mauve".into() }, Q::Choices { indices: vec![1] }]);
        let at_text = C_TYPED.replace("❯ 3. Mauve", "❯ 3. Type something.");
        assert_eq!(
            dialog_step(&dialog, &plan, &at_text, &w),
            Ok(DialogStep::Paste { question: 0, text: "Mauve".into() })
        );
        let typed = Walk { pasted: vec![0], ..Walk::default() };
        assert_eq!(dialog_step(&dialog, &plan, C_TYPED, &typed), Ok(DialogStep::Next));
        let cut = C_TYPED.replace("3. Mauve", "3. Mauv");
        assert_eq!(dialog_step(&dialog, &plan, &cut, &typed), Err(Miss::LabelWrapped));
        assert_eq!(
            dialog_step(&dialog, &plan, C_TYPED, &w),
            Err(Miss::LabelNotFound),
            "words this walk did not paste are not its to send"
        );
        // The last question: Olives, then the row that reads Submit.
        assert_eq!(dialog_step(&dialog, &plan, C_LAST, &typed), Ok(DialogStep::Down));
        let on_olives = C_LAST
            .replace("❯ 1. [ ] Cheese", "  1. [ ] Cheese")
            .replace("  2. [ ] Olives", "❯ 2. [ ] Olives");
        assert_eq!(
            dialog_step(&dialog, &plan, &on_olives, &typed),
            Ok(DialogStep::Toggle { question: 1, row: 1 })
        );
        let olives = on_olives.replace("[ ] Olives", "[✔] Olives");
        assert_eq!(dialog_step(&dialog, &plan, &olives, &typed), Ok(DialogStep::Down));
        let on_submit = olives
            .replace("❯ 2. [✔] Olives", "  2. [✔] Olives")
            .replace("     Submit", "❯    Submit");
        assert_eq!(dialog_step(&dialog, &plan, &on_submit, &typed), Ok(DialogStep::Next));
        assert_eq!(dialog_step(&dialog, &plan, C_REVIEW, &typed), Ok(DialogStep::Submit));

        // Several-choice words: the options unticked, the words pasted on
        // the text row, which ticks itself.
        let dialog = measured_batch();
        let plan = answers(vec![
            Q::Choice { index: 1 },
            Q::Text { text: "Pineapple slices".into() },
            Q::Choice { index: 1 },
        ]);
        assert_eq!(dialog_step(&dialog, &plan, B_TOPPINGS, &w), Ok(DialogStep::Down));
        let at_text = B_TOPPINGS
            .replace("❯ 1. [ ] Cheese", "  1. [ ] Cheese")
            .replace("  5. [ ] Type something", "❯ 5. [ ] Type something");
        assert_eq!(
            dialog_step(&dialog, &plan, &at_text, &w),
            Ok(DialogStep::Paste { question: 1, text: "Pineapple slices".into() })
        );
        let pasted = Walk { pasted: vec![1], ..Walk::default() };
        assert_eq!(dialog_step(&dialog, &plan, B_TYPED, &pasted), Ok(DialogStep::Up), "Cheese off");
        let alone = B_TYPED.replace("[✔] Cheese", "[ ] Cheese");
        assert_eq!(dialog_step(&dialog, &plan, &alone, &pasted), Ok(DialogStep::Down));
        let short = alone.replace("Pineapple slices", "Pineapple");
        assert_eq!(dialog_step(&dialog, &plan, &short, &pasted), Err(Miss::LabelWrapped));
        // Words a person typed and ticked are never cleared for choices.
        let plan = answers(vec![
            Q::Choice { index: 1 },
            Q::Choices { indices: vec![0] },
            Q::Choice { index: 1 },
        ]);
        assert_eq!(dialog_step(&dialog, &plan, B_ON_NEXT, &w), Err(Miss::ShapeUnrecognised));
    }

    #[test]
    fn a_question_that_wraps_is_read_past_its_bar() {
        use api::QuestionAnswer as Q;
        let w = Walk::default();
        let background = ask(
            "Which background colour should the settings page use when the system theme is dark?",
            "Background",
            false,
            &[("Charcoal", "A warm near-black"), ("Navy", "A deep blue")],
        );
        let four = asked(vec![
            background.clone(),
            ask("Which font?", "Typography", false, &[("Inter", "Sans"), ("Lora", "Serif")]),
            ask(
                "Where should drafts be kept?",
                "Persistence",
                true,
                &[("Disk", "A file"), ("Memory", "Lost on exit")],
            ),
            ask(
                "Which regions?",
                "Deployments",
                true,
                &[("Europe", "Belgium"), ("America", "Iowa")],
            ),
        ]);
        let plan = answers(vec![
            Q::Choice { index: 1 },
            Q::Choice { index: 0 },
            Q::Choices { indices: vec![0] },
            Q::Choices { indices: vec![1] },
        ]);
        assert_eq!(dialog_step(&four, &plan, N_LONG, &w), Ok(DialogStep::Down));
        assert!(dialog_shape(&four, N_LONG));
        // One question alone wears the same bar, on the T-567 road.
        let one = asked(vec![background]);
        let navy = api::DialogAnswer::Choice { index: 1 };
        assert_eq!(dialog_step(&one, &navy, S_LONG, &w), Ok(DialogStep::Down));
        let charcoal = api::DialogAnswer::Choice { index: 0 };
        assert_eq!(dialog_step(&one, &charcoal, S_LONG, &w), Ok(DialogStep::Submit));
    }

    #[test]
    fn a_screen_that_drifts_from_the_batch_stops_the_walk() {
        use api::QuestionAnswer as Q;
        let dialog = measured_batch();
        let plan = answers(vec![
            Q::Choice { index: 1 },
            Q::Choices { indices: vec![0] },
            Q::Choice { index: 1 },
        ]);
        let w = Walk::default();
        let step = |screen: &str| dialog_step(&dialog, &plan, screen, &w);
        // Another dialog's words under the bar, or the prompt's words only.
        let mut other = measured_batch();
        if let api::DialogContent::Questions { questions } = &mut other.content {
            questions[0].question = "Which colour should the button be?".into();
        }
        assert_eq!(dialog_step(&other, &plan, B_COLOR, &w), Err(Miss::ShapeUnrecognised));
        let no_bar = B_COLOR.replace("←  ☐ Color  ☐ Toppings  ☐ Size  ✔ Submit  →", "");
        assert_eq!(step(&no_bar), Err(Miss::ShapeUnrecognised));
        let no_footer =
            B_COLOR.replace("Enter to select · Tab/Arrow keys to navigate · Esc to cancel", "");
        assert_eq!(step(&no_footer), Err(Miss::ShapeUnrecognised));
        let two = B_COLOR.replace("  2. Green", "❯ 2. Green");
        assert_eq!(step(&two), Err(Miss::ShapeUnrecognised));
        let none = B_COLOR.replace("❯ 1. Blue", "  1. Blue");
        assert_eq!(step(&none), Err(Miss::ShapeUnrecognised));
        let skips = B_COLOR.replace("  3. Red", "  4. Red");
        assert_eq!(step(&skips), Err(Miss::ShapeUnrecognised));
        // A mark Claude Code was not measured drawing is no tick.
        let marked = B_TOPPINGS.replace("[ ] Olives", "[x] Olives");
        assert_eq!(step(&marked), Err(Miss::LabelNotFound));
        // A review short of a question, and the composer once it is gone.
        let short = B_REVIEW.replace(" ● Which size?\n", "").replace("   → Large\n", "");
        assert_eq!(step(&short), Err(Miss::ShapeUnrecognised));
        assert_eq!(step("──────\n❯ \n──────\n  ? for shortcuts"), Err(Miss::ShapeUnrecognised));
        // A refusal is Escape on any tab of the dialog, never on the composer.
        let reject = api::DialogAnswer::Reject;
        for screen in [B_COLOR, B_TOPPINGS, B_REVIEW] {
            assert_eq!(dialog_step(&dialog, &reject, screen, &w), Ok(DialogStep::Reject));
        }
        assert_eq!(dialog_step(&dialog, &reject, "❯ composer", &w), Err(Miss::ShapeUnrecognised));
        assert!(dialog_shape(&dialog, B_COLOR) && dialog_shape(&dialog, B_REVIEW));
        assert!(!dialog_shape(&dialog, "❯ composer"));
    }

    #[test]
    fn the_measured_shapes_are_answerable_and_an_answer_fits_each_question() {
        use api::QuestionAnswer as Q;
        let dialog = measured_batch();
        let questions = questions_of(&dialog).to_vec();
        assert!(dialog_answerable(&questions));
        assert!(dialog_answerable(&questions[1..2]), "one several-choice question");
        let twins = vec![questions[0].clone(), questions[0].clone()];
        assert!(!dialog_answerable(&twins), "the screen cannot tell twins apart");
        let five = [&questions[..], &questions[..2]].concat();
        assert!(!dialog_answerable(&five));
        assert!(!dialog_answerable(&[]));
        let fits = |a: Vec<Q>| dialog_plan(&dialog, &answers(a));
        let good = vec![
            Q::Choice { index: 2 },
            Q::Choices { indices: vec![3, 0] },
            Q::Choice { index: 0 },
        ];
        assert_eq!(fits(good.clone()), Some(Plan::Batch(good)));
        for bad in [
            vec![Q::Choice { index: 0 }, Q::Choices { indices: vec![0] }],
            vec![Q::Choice { index: 3 }, Q::Choices { indices: vec![0] }, Q::Choice { index: 0 }],
            vec![Q::Choice { index: 0 }, Q::Choice { index: 0 }, Q::Choice { index: 0 }],
            vec![
                Q::Choices { indices: vec![0] },
                Q::Choices { indices: vec![0] },
                Q::Choice { index: 0 },
            ],
            vec![Q::Choice { index: 0 }, Q::Choices { indices: vec![] }, Q::Choice { index: 0 }],
            vec![
                Q::Choice { index: 0 },
                Q::Choices { indices: vec![1, 1] },
                Q::Choice { index: 0 },
            ],
            vec![Q::Choice { index: 0 }, Q::Choices { indices: vec![4] }, Q::Choice { index: 0 }],
            vec![
                Q::Text { text: "a\nb".into() },
                Q::Choices { indices: vec![0] },
                Q::Choice { index: 0 },
            ],
        ] {
            assert_eq!(fits(bad.clone()), None, "{bad:?}");
        }
        // An older browser's single answer fits only the one-choice question.
        assert_eq!(dialog_plan(&dialog, &api::DialogAnswer::Choice { index: 0 }), None);
        let single = question();
        assert_eq!(
            dialog_plan(&single, &answers(vec![Q::Choice { index: 1 }])),
            Some(Plan::Single(Q::Choice { index: 1 }))
        );
        // The walk's room grows with the batch and stays inside its ceiling.
        assert_eq!(walk_budget(&single), (12, Duration::from_secs(8)));
        let (keys, walk) = walk_budget(&dialog);
        assert_eq!(keys, 55);
        assert!(walk > Duration::from_secs(20) && walk <= DIALOG_WALK_MAX, "{walk:?}");
        let widest = asked(
            (0..4)
                .map(|i| {
                    let options: Vec<(String, String)> =
                        (0..8).map(|o| (format!("o{o}"), String::new())).collect();
                    let options: Vec<(&str, &str)> =
                        options.iter().map(|(l, d)| (l.as_str(), d.as_str())).collect();
                    ask(&format!("q{i}?"), "h", true, &options)
                })
                .collect(),
        );
        let (keys, walk) = walk_budget(&widest);
        assert!(keys >= 4 * 8 * 3, "{keys}");
        assert!(walk > Duration::from_secs(50) && walk <= DIALOG_WALK_MAX, "{walk:?}");
    }

    #[test]
    fn the_crown_s_answer_is_refused_question_by_question_in_words() {
        use api::QuestionAnswer as Q;
        let questions = questions_of(&measured_batch()).to_vec();
        let refused = |answer: CrownAnswer| crown_answers("T-2", &questions, answer).unwrap_err();
        assert!(refused(CrownAnswer::Index(0)).contains("asks 3 questions at once"));
        assert!(refused(CrownAnswer::Answers(vec![Q::Choice { index: 0 }; 2]))
            .contains("answers carries 2 answers and T-2's dialog asks 3 questions"));
        let mut three =
            vec![Q::Choice { index: 1 }, Q::Choices { indices: vec![0] }, Q::Choice { index: 1 }];
        let mut with = |at: usize, answer: Q| {
            three[at] = answer;
            let why = refused(CrownAnswer::Answers(three.clone()));
            three = vec![
                Q::Choice { index: 1 },
                Q::Choices { indices: vec![0] },
                Q::Choice { index: 1 },
            ];
            why
        };
        assert!(with(1, Q::Choice { index: 0 }).contains("question 2 takes several choices"));
        assert!(with(0, Q::Choices { indices: vec![0] }).contains("question 1 takes one choice"));
        assert!(with(0, Q::Choice { index: 5 })
            .contains("index 5 is out of range: question 1 has 3 options, 0 to 2"));
        assert!(with(1, Q::Choices { indices: vec![] }).contains("indices is empty"));
        assert!(with(1, Q::Choices { indices: vec![0, 0] }).contains("twice"));
        assert!(with(1, Q::Choices { indices: vec![9] }).contains("index 9 is out of range"));
        assert!(with(2, Q::Text { text: "a\nb".into() }).contains("one line"));
        let good = vec![
            Q::Choice { index: 1 },
            Q::Choices { indices: vec![0, 2] },
            Q::Choice { index: 1 },
        ];
        assert_eq!(
            crown_answers("T-2", &questions, CrownAnswer::Answers(good.clone())),
            Ok(good.clone())
        );
        assert_eq!(answer_words(&questions, &good), "Green; Cheese, Basil; Large");
        // The one question keeps T-569's words.
        let one = &questions[..1];
        let why = crown_answers("T-2", one, CrownAnswer::Index(3)).unwrap_err();
        assert!(why.contains("out of range: the question has 3 options"), "{why}");
        let several = &questions[1..2];
        let why = crown_answers("T-2", several, CrownAnswer::Index(0)).unwrap_err();
        assert!(why.contains("the question takes several choices"), "{why}");
    }

    /// A phone sees a ticket's tags in the TUI's tints, and a pickup only on
    /// a ticket a phone filed, in milliseconds.
    #[test]
    fn a_projected_ticket_carries_its_tags_and_a_phone_s_pickup() {
        let mut board = Board::with_default_columns();
        board.tags.push(mesimon_core::board::Tag { name: "BUG".into(), group: 1, color: Some(4) });
        let mut t = Ticket {
            id: ulid::Ulid(1),
            short_key: "T-1".into(),
            title: "from the phone".into(),
            column: "TODO".into(),
            order: "a0".into(),
            created_at: "@0".into(),
            created_by: String::new(),
            created_from: None,
            entered_at: None,
            woke_at: None,
            manual_merge: false,
            execution_policy: Default::default(),
            workspace_defaulted: false,
            asks_sent: 0,
            tier: None,
            envelope: None,
            workspace: None,
            import_origin: None,
            raised: None,
            open_hands: Vec::new(),
            closed_hands: Vec::new(),
            previous_column: None,
            picked: None,
            tags: vec![mesimon_core::board::TagRef { name: "BUG".into(), group: 1 }],
            notes: Vec::new(),
            archived: None,
        };
        assert_eq!(
            projected_tags(&board, &t),
            vec![api::TagOption { group: 1, name: "BUG".into(), tint: 4 }]
        );
        t.picked = Some(mesimon_core::board::PickedUp {
            at: "@1790000000".into(),
            by: mesimon_core::board::PICKED_AT_DESK.into(),
        });
        t.created_by = "local".into();
        assert_eq!(projected_pickup(&t), None, "a person's own ticket is nobody's news");
        t.created_by = "device:ab12".into();
        assert_eq!(
            projected_pickup(&t),
            Some(api::Picked { by: "desk".into(), at: 1_790_000_000_000 })
        );
    }

    /// A phone hears what the crown last did to a ticket for the hour it is
    /// kept (T-623), with the doer by its key, and nothing past it.
    #[test]
    fn a_phone_reads_the_crown_s_last_touch_for_an_hour() {
        let mut board = Board::with_default_columns();
        let (crown, worker) = (ulid::Ulid(1), ulid::Ulid(2));
        board.tickets.push(Ticket {
            id: crown,
            short_key: "T-1".into(),
            title: "the crown".into(),
            column: "TODO".into(),
            order: "a0".into(),
            created_at: "@0".into(),
            created_by: String::new(),
            created_from: None,
            entered_at: None,
            woke_at: None,
            manual_merge: false,
            execution_policy: Default::default(),
            workspace_defaulted: false,
            asks_sent: 0,
            tier: None,
            envelope: None,
            workspace: None,
            import_origin: None,
            raised: None,
            open_hands: Vec::new(),
            closed_hands: Vec::new(),
            previous_column: None,
            picked: None,
            tags: Vec::new(),
            notes: Vec::new(),
            archived: None,
        });
        let touch =
            CrownTouch { ticket: worker, action: "moved".into(), at_ms: 1_000, from: Some(crown) };
        let key = Some("T-1".to_string());
        assert_eq!(
            projected_crown_touch(&board, Some(&touch), 1_000 + CROWN_TOUCH_KEPT_MS - 1),
            Some(api::Crowned { action: "moved".into(), by: key, at: 1_000 })
        );
        assert_eq!(projected_crown_touch(&board, Some(&touch), 1_000 + CROWN_TOUCH_KEPT_MS), None);
        assert_eq!(projected_crown_touch(&board, None, 1_000), None);
        let gone = CrownTouch { from: Some(ulid::Ulid(9)), ..touch };
        assert_eq!(
            projected_crown_touch(&board, Some(&gone), 1_000).and_then(|c| c.by),
            None,
            "a doer no longer on the board is named by nobody"
        );
    }

    /// Sent reads a phone's own tickets once archived (T-665): never a
    /// person's, never one still on the board, the newest archive first and
    /// no more than Sent keeps.
    #[test]
    fn sent_reads_a_phone_s_archived_tickets_newest_first() {
        let mut board = Board::with_default_columns();
        let ticket = |n: u128, by: &str, archived_at: Option<u64>| Ticket {
            id: ulid::Ulid(n),
            short_key: format!("T-{n}"),
            title: format!("ticket {n}"),
            column: "TODO".into(),
            order: "a0".into(),
            created_at: "@0".into(),
            created_by: by.into(),
            created_from: None,
            entered_at: None,
            woke_at: None,
            manual_merge: false,
            execution_policy: Default::default(),
            workspace_defaulted: false,
            asks_sent: 0,
            tier: None,
            envelope: None,
            workspace: None,
            import_origin: None,
            raised: None,
            open_hands: Vec::new(),
            closed_hands: Vec::new(),
            previous_column: None,
            picked: None,
            tags: Vec::new(),
            notes: Vec::new(),
            archived: archived_at.map(|at| mesimon_core::board::Archived {
                at: format!("@{at}"),
                by: "local".into(),
                until: None,
                needs_you: false,
            }),
        };
        board.tickets.push(ticket(1, "device:ab12", None));
        board.tickets.push(ticket(2, "local", Some(1_790_000_002)));
        board.tickets.push(ticket(3, "device:ab12", Some(1_790_000_001)));
        board.tickets.push(ticket(4, "device:cd34", Some(1_790_000_003)));
        let keys =
            |board: &Board| sent_archived(board).map(|t| t.short_key.clone()).collect::<Vec<_>>();
        assert_eq!(keys(&board), ["T-4", "T-3"]);
        for n in 10..(10 + ARCHIVED_SENT as u128) {
            board.tickets.push(ticket(n, "device:ab12", Some(1_790_000_000)));
        }
        let kept = keys(&board);
        assert_eq!(kept.len(), ARCHIVED_SENT);
        assert_eq!(&kept[..2], ["T-4", "T-3"], "the oldest archives are dropped first");
    }

    fn agent(ticket: ulid::Ulid, kind: SessionKind, state: SessionState) -> SessionRecord {
        SessionRecord::new(uuid::Uuid::new_v4(), kind, ticket, Vec::new(), "/".into(), state)
    }

    /// A phone's card sees the ticket's open shell (T-948), as the TUI's
    /// does: a `!` terminal and an adopted `Bash` record each, busy only
    /// while a command runs; never another ticket's, the checkout's own
    /// terminal, a dead shell or an agent.
    #[test]
    fn a_phone_sees_a_ticket_s_open_shell() {
        let (a, b) = (ulid::Ulid(1), ulid::Ulid(2));
        let mut board = Board::with_default_columns();
        let mut terminals = BTreeMap::new();
        let mut foregrounds = HashMap::new();
        let shell = |board: &Board, terminals: &_, foregrounds: &_, t| {
            projected_shell(board, terminals, foregrounds, t)
        };
        let open = Some(api::Shell { busy: false });
        let busy = Some(api::Shell { busy: true });
        // An agent, idle or working, is `agent`'s, never a shell.
        board.sessions.push(agent(a, SessionKind::Claude, SessionState::Running));
        terminals.insert(None, Some("cargo".to_string()));
        assert_eq!(shell(&board, &terminals, &foregrounds, a), None, "the checkout's own terminal");
        // The `!` terminal, at its prompt and then running a command.
        terminals.insert(Some(a), None);
        assert_eq!(shell(&board, &terminals, &foregrounds, a), open);
        assert_eq!(shell(&board, &terminals, &foregrounds, b), None, "another ticket's");
        terminals.insert(Some(a), Some("cargo".to_string()));
        assert_eq!(shell(&board, &terminals, &foregrounds, a), busy);
        // An adopted shell: there while its pane lives, busy on a foreground.
        let rec = agent(b, SessionKind::Bash, SessionState::Running);
        let id = rec.id;
        board.sessions.push(rec);
        assert_eq!(shell(&board, &terminals, &foregrounds, b), open);
        foregrounds.insert(id, "vim".to_string());
        assert_eq!(shell(&board, &terminals, &foregrounds, b), busy);
        board.sessions[1].state =
            SessionState::Exited { reason: mesimon_core::board::ExitReason::UserQuit };
        assert_eq!(shell(&board, &terminals, &foregrounds, b), None, "a dead shell");
    }

    /// A phone is offered the desk's `^r` ring (T-643): all built-ins while
    /// nobody made a tier, then the tiers a person made with the default in
    /// front when it is a built-in, each with its provider's word.
    #[test]
    fn a_phone_is_offered_the_desk_s_tier_ring() {
        use mesimon_core::board::AgentProvider;
        use mesimon_core::tier::{Book, Effort, MachineTiers, Tier};
        let mut board = Board::with_default_columns();
        let machine = MachineTiers::default();
        let words = |board: &Board| -> Vec<(String, String)> {
            projected_tiers(&Book::new(&machine, board))
                .into_iter()
                .map(|t| (t.name, t.provider))
                .collect()
        };
        assert_eq!(
            words(&board),
            [
                ("claude".into(), "claude".into()),
                ("codex".into(), "codex".into()),
                ("agy".into(), "agy".into())
            ]
        );
        board.tiers.push(Tier {
            id: "01K".into(),
            name: "coder".into(),
            provider: AgentProvider::Codex,
            model: "gpt-5".into(),
            effort: Effort::High,
            description: String::new(),
        });
        let tiers = projected_tiers(&Book::new(&machine, &board));
        assert_eq!(
            tiers.iter().map(|t| (t.id.as_str(), t.provider.as_str())).collect::<Vec<_>>(),
            [("claude", "claude"), ("01K", "codex")]
        );
        assert_eq!(tiers[1].summary, "Codex ∙ gpt-5 ∙ high");
    }

    /// One agent per ticket (T-498): a phone's start finds the seat taken
    /// by a live or a stopping agent, and free once it exited. A parked one
    /// is the wake road (T-510), and a shell holds no agent seat.
    #[test]
    fn a_phone_start_needs_the_ticket_s_agent_seat_empty_or_asleep() {
        use mesimon_core::board::ExitReason;
        let mut board = Board::with_default_columns();
        let ticket = ulid::Ulid(7);
        assert_eq!(seat_refusal(&board, ticket), None);
        board.sessions.push(agent(ticket, SessionKind::Claude, SessionState::Running));
        assert_eq!(seat_refusal(&board, ticket), Some("this ticket already has an agent"));
        assert_eq!(seat_refusal(&board, ulid::Ulid(8)), None, "another ticket's seat");
        board.sessions[0].state = SessionState::Sleeping;
        assert_eq!(seat_refusal(&board, ticket), None, "a parked agent wakes");
        board.sessions[0].state = SessionState::Exited { reason: ExitReason::UserQuit };
        assert_eq!(seat_refusal(&board, ticket), None);
        board.sessions[0].kind = SessionKind::Codex;
        board.sessions[0].codex_stopping = true;
        assert!(seat_refusal(&board, ticket).is_some_and(|m| m.contains("stopping")));
        board.sessions[0] = agent(ticket, SessionKind::Bash, SessionState::Running);
        assert_eq!(seat_refusal(&board, ticket), None);
    }

    /// A mailed prompt (T-881) queues on the pane agent the ticket has when
    /// the letter opens, and is refused in words for a parked agent or none.
    #[test]
    fn a_mailed_prompt_queues_only_on_an_awake_agent() {
        use mesimon_core::board::StopReason;
        let mut board = Board::with_default_columns();
        let ticket = ulid::Ulid(7);
        let seat =
            |board: &Board, ticket, session: &str| mail_prompt_seat(board, ticket, Some(session));
        let none = uuid::Uuid::nil().to_string();
        assert_eq!(seat(&board, ticket, &none), Err("no agent on this ticket to take them"));
        board.sessions.push(agent(ticket, SessionKind::Claude, SessionState::Sleeping));
        let own = board.sessions[0].id.to_string();
        assert!(seat(&board, ticket, &own).is_err_and(|m| m.contains("asleep")));
        for state in
            [SessionState::Running, SessionState::Idle { stop_reason: StopReason::EndTurn }]
        {
            board.sessions[0].state = state;
            assert_eq!(seat(&board, ticket, &own), Ok(board.sessions[0].id));
        }
        // Written to another conversation, or to none: never this one's.
        assert!(seat(&board, ticket, &none).is_err_and(|m| m.contains("another agent")));
        assert!(mail_prompt_seat(&board, ticket, None).is_err());
        assert!(seat(&board, ticket, "not a uuid").is_err());
        board.sessions[0].kind = SessionKind::Codex;
        assert_eq!(seat(&board, ticket, &own), Ok(board.sessions[0].id));
        assert!(seat(&board, ulid::Ulid(8), &own).is_err(), "another ticket's agent");
        board.sessions[0] = agent(ticket, SessionKind::Bash, SessionState::Running);
        let shell = board.sessions[0].id.to_string();
        assert!(seat(&board, ticket, &shell).is_err(), "a shell is no agent");
    }

    /// A phone's receipt (T-498) is a clock while the worktree is cut and
    /// while the session comes up with its first prompt owed, two ticks
    /// once it took that prompt, and a refusal when it never got there.
    #[test]
    fn a_phone_start_reads_started_once_the_session_took_its_first_prompt() {
        use mesimon_core::board::{ExitReason, Reason, StopReason};
        let mut board = Board::with_default_columns();
        assert_eq!(start_progress(&board, None, true, None), Progress::Provisioning);
        assert_eq!(
            start_progress(&board, None, false, Some("disk full".into())),
            Progress::Failed("the worktree could not be made: disk full".into())
        );
        assert_eq!(
            start_progress(&board, None, false, None),
            Progress::Failed("the agent did not start".into())
        );
        let mut rec = agent(ulid::Ulid(7), SessionKind::Claude, SessionState::Spawning);
        rec.pending_submit = true;
        let id = rec.id;
        assert!(matches!(start_progress(&board, Some(id), false, None), Progress::Failed(_)));
        board.sessions.push(rec);
        assert_eq!(start_progress(&board, Some(id), false, None), Progress::Starting);
        board.sessions[0].state = SessionState::Idle { stop_reason: StopReason::Unknown };
        assert_eq!(start_progress(&board, Some(id), false, None), Progress::Starting, "owed");
        board.sessions[0].pending_submit = false;
        for state in [
            SessionState::Running,
            SessionState::Idle { stop_reason: StopReason::EndTurn },
            SessionState::RequiresAction { reason: Reason::Permission },
        ] {
            board.sessions[0].state = state;
            assert_eq!(start_progress(&board, Some(id), false, None), Progress::Started);
        }
        board.sessions[0].pending_submit = true;
        board.sessions[0].state = SessionState::Exited { reason: ExitReason::UserQuit };
        assert_eq!(
            start_progress(&board, Some(id), false, None),
            Progress::Failed("the agent exited before it started".into())
        );
    }

    /// A start still on its way keeps its receipt past the cap of 128 that
    /// every snapshot and preview counts toward, and loses it once settled.
    #[test]
    fn a_start_on_its_way_keeps_its_receipt_past_the_cap() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut control = Control::new(tx);
        let grant = BoardId::random();
        let device = mesimon_team::crypto::DeviceKeys::generate().id();
        control
            .starts
            .insert(ulid::Ulid(1), StartWait { grant, device, command: 5, session: None });
        control.remember(grant, 5, Reply::delivery("starting"));
        for id in 6..400 {
            control.remember(grant, id, Reply::Changed);
        }
        assert_eq!(control.receipts[&grant].len(), 128);
        assert!(control.receipts[&grant].contains_key(&5));
        control.starts.clear();
        control.remember(grant, 400, Reply::Changed);
        assert!(!control.receipts[&grant].contains_key(&5));
    }

    /// A prompt queued for the turn's end keeps its receipt, and its
    /// send-now's, past the cap while the phone polls (T-1315): dropped,
    /// the phone's status ask read `unknown` and put the sent words back in
    /// its field. Another phone's polls do not keep it, and once delivered
    /// it ages out like any other.
    #[test]
    fn a_queued_prompt_keeps_its_receipt_past_the_cap() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut control = Control::new(tx);
        let (grant, other) = (BoardId::random(), BoardId::random());
        let device = mesimon_team::crypto::DeviceKeys::generate().id();
        control.pending.insert(
            uuid::Uuid::from_u128(1),
            Pending {
                grant,
                device,
                command: 5,
                ticket: ulid::Ulid(1),
                pasted: false,
                send_now_receipt: Some((grant, device, 6)),
            },
        );
        control.remember(grant, 5, Reply::delivery("queued"));
        control.remember(grant, 6, Reply::delivery("queued"));
        control.remember(other, 5, Reply::Changed);
        for id in 7..400 {
            control.remember(grant, id, Reply::Changed);
            control.remember(other, id, Reply::Changed);
        }
        assert_eq!(control.receipts[&grant].len(), 128);
        assert!(control.receipts[&grant].contains_key(&5));
        assert!(control.receipts[&grant].contains_key(&6));
        assert!(!control.receipts[&other].contains_key(&5));
        control.pending.clear();
        control.remember(grant, 400, Reply::Changed);
        assert!(!control.receipts[&grant].contains_key(&5));
    }

    /// A phone's write lands on the note it names at the revision it
    /// opened, or stops: a moved note answers with itself, a gone one is
    /// gone (and deleting it again is done), and the description stays.
    #[test]
    fn a_phone_s_note_write_names_its_revision_and_keeps_the_description() {
        use mesimon_core::board::NoteMeta;
        let meta = |n: u64, rev| NoteMeta {
            id: ulid::Ulid::from_parts(n, 1),
            name: format!("note {n}"),
            rev,
            created_at: "@1".into(),
            created_by: "local".into(),
            edited_at: "@2".into(),
            edited_by: "agent:00000000-0000-0000-0000-000000000000".into(),
            artifact: None,
        };
        let t = Ticket {
            id: ulid::Ulid(1),
            short_key: "T-1".into(),
            title: "t".into(),
            column: "TODO".into(),
            order: "a0".into(),
            created_at: "@0".into(),
            created_by: String::new(),
            created_from: None,
            entered_at: None,
            woke_at: None,
            manual_merge: false,
            execution_policy: Default::default(),
            workspace_defaulted: false,
            asks_sent: 0,
            tier: None,
            envelope: None,
            workspace: None,
            import_origin: None,
            raised: None,
            open_hands: Vec::new(),
            closed_hands: Vec::new(),
            previous_column: None,
            picked: None,
            tags: Vec::new(),
            notes: vec![meta(1, 1), meta(2, 3)],
            archived: None,
        };
        let (description, other) = (t.notes[0].id.to_string(), t.notes[1].id.to_string());
        assert_eq!(note_gate(&t, None, false, None), Ok(None));
        assert_eq!(note_gate(&t, Some(&other), false, Some(3)), Ok(Some(t.notes[1].id)));
        assert_eq!(note_gate(&t, Some(&other), true, Some(3)), Ok(Some(t.notes[1].id)));
        assert_eq!(note_gate(&t, Some(&other), false, None), Ok(Some(t.notes[1].id)));
        assert_eq!(note_gate(&t, Some(&other), false, Some(2)), Err(NoteGate::Stale(&t.notes[1])));
        assert_eq!(note_gate(&t, Some(&description), true, Some(1)), Err(NoteGate::Description));
        assert_eq!(note_gate(&t, Some(&description), false, Some(1)), Ok(Some(t.notes[0].id)));
        let gone = ulid::Ulid::from_parts(9, 9).to_string();
        assert_eq!(note_gate(&t, Some(&gone), true, Some(1)), Err(NoteGate::Gone));
        assert_eq!(note_gate(&t, Some(&gone), false, Some(1)), Err(NoteGate::Missing));
        assert_eq!(note_gate(&t, Some("not a ulid"), false, None), Err(NoteGate::Missing));
        let Reply::NoteStale { note, .. } =
            NoteGate::Stale(&t.notes[1]).reply("T", |_| "agent".into())
        else {
            panic!("stale")
        };
        assert_eq!((note.rev, note.by.as_str(), note.at), (3, "agent", 2000));
        assert!(matches!(
            NoteGate::Gone.reply("T", |_| String::new()),
            Reply::NoteWritten { note: None, .. }
        ));
    }

    #[test]
    fn a_filed_ticket_wears_only_tags_the_board_has() {
        let mut board = mesimon_core::board::Board::with_default_columns();
        board.register_tag(1, "BUG").unwrap();
        board.register_tag(2, "QUESTION").unwrap();
        let pick = |group, name: &str| api::TagPick { group, name: name.into() };
        let worn = filed_tags(&board, &[pick(1, "BUG"), pick(1, "BUG"), pick(2, "QUESTION")])
            .unwrap()
            .into_iter()
            .map(|t| (t.group, t.name))
            .collect::<Vec<_>>();
        assert_eq!(worn, vec![(1, "BUG".to_string()), (2, "QUESTION".to_string())]);
        for stale in [pick(1, "bug"), pick(2, "BUG"), pick(1, "NEW")] {
            assert!(filed_tags(&board, &[stale]).is_err());
        }
        assert!(board.tag_def(1, "NEW").is_none(), "a phone never registers a tag");
    }

    /// A phone's rename (T-530) is the desk's title, refused blank, and
    /// the same title again changes nothing; its tag is one the board has,
    /// on that group, and wearing what is worn changes nothing.
    #[test]
    fn a_phone_retitles_and_tags_with_the_board_s_own_words() {
        let mut board = Board::with_default_columns();
        board.register_tag(1, "BUG").unwrap();
        board.register_tag(1, "FEATURE").unwrap();
        board.register_tag(2, "QUESTION").unwrap();
        let t = Ticket {
            id: ulid::Ulid(1),
            short_key: "T-1".into(),
            title: "Fix it".into(),
            column: "TODO".into(),
            order: "a0".into(),
            created_at: "@0".into(),
            created_by: String::new(),
            created_from: None,
            entered_at: None,
            woke_at: None,
            manual_merge: false,
            execution_policy: Default::default(),
            workspace_defaulted: false,
            asks_sent: 0,
            tier: None,
            envelope: None,
            workspace: None,
            import_origin: None,
            raised: None,
            open_hands: Vec::new(),
            closed_hands: Vec::new(),
            previous_column: None,
            picked: None,
            tags: vec![mesimon_core::board::TagRef { name: "BUG".into(), group: 1 }],
            notes: Vec::new(),
            archived: None,
        };
        assert_eq!(phone_title(&t, "  Fix it  "), Ok(None));
        assert_eq!(
            phone_title(&t, "Fix the\u{1b}[31m login"),
            Ok(Some("Fix the[31m login".into()))
        );
        for blank in ["", "   ", "\u{1b}"] {
            assert_eq!(phone_title(&t, blank), Err("a ticket needs a title"), "{blank:?}");
        }
        let long = phone_title(&t, &"ש".repeat(5000)).unwrap().unwrap();
        assert!(long.len() <= mesimon_core::board::TITLE_MAX_BYTES);
        assert_eq!(phone_tag(&board, &t, 1, Some("BUG")), Ok(false));
        assert_eq!(phone_tag(&board, &t, 1, Some("FEATURE")), Ok(true));
        assert_eq!(phone_tag(&board, &t, 1, None), Ok(true));
        assert_eq!(phone_tag(&board, &t, 2, None), Ok(false));
        assert_eq!(phone_tag(&board, &t, 2, Some("QUESTION")), Ok(true));
        for (group, stale) in [(1, "bug"), (2, "BUG"), (1, "NEW"), (11, "BUG")] {
            assert!(phone_tag(&board, &t, group, Some(stale)).is_err(), "{group} {stale}");
        }
        assert!(board.tag_def(1, "NEW").is_none(), "a phone never registers a tag");
    }

    #[test]
    fn permission_connection_stays_duplex_until_process_cancellation() {
        let (host, hook) = UnixStream::pair().unwrap();
        assert!(!permission_peer_closed(&host));
        drop(hook);
        assert!(permission_peer_closed(&host));
    }

    fn wait(stream: UnixStream, grants: Vec<BoardId>, renews: bool) -> PermissionWait {
        let now = Instant::now();
        PermissionWait {
            projection: api::Permission {
                request: "r1".into(),
                tool: "Bash".into(),
                input: serde_json::json!({"command": "ls"}),
                expires_at: 0,
            },
            road: PermissionRoad::Hook { stream, renews, closed: None },
            offered: now,
            deadline: now + Duration::from_secs(mesimon_core::mesophon::PERMISSION_HOLD_SECS),
            grants,
        }
    }

    /// The hook road's stream and close, for the tests that watch them.
    fn hook_road(p: &PermissionWait) -> (&UnixStream, Option<Instant>) {
        match &p.road {
            PermissionRoad::Hook { stream, closed, .. } => (stream, *closed),
            PermissionRoad::Codex | PermissionRoad::Agy => panic!("a hook road"),
        }
    }

    /// A dropped peer's close is not visible to a `recv` at once under load
    /// (the daemon asks again every tick); a test waits the kernel out.
    fn await_peer_closed(stream: &UnixStream) {
        let until = Instant::now() + Duration::from_secs(1);
        while !permission_peer_closed(stream) {
            assert!(Instant::now() < until, "the dropped peer's close never showed");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// T-632: a phone's answer is held past a minute, for whichever paired
    /// device comes back to it, until its run goes or its device is revoked.
    #[test]
    fn a_permission_wait_outlives_a_minute_and_a_phone_s_reconnect() {
        let phone = BoardId::random();
        let (host, hook) = UnixStream::pair().unwrap();
        let p = wait(host, vec![phone], false);
        let later = Instant::now() + Duration::from_secs(3600);
        assert!(!p.lapsed(later, |g| g == phone), "an hour on, the phone still answers");
        assert!(p.lapsed(later, |_| false), "a revoked phone ends it");
        assert!(p.lapsed(p.deadline, |g| g == phone), "a day ends it");
        drop(hook);
        await_peer_closed(hook_road(&p).0);
        assert!(p.lapsed(Instant::now(), |g| g == phone), "a hook set's run gone ends it");
    }

    /// T-846: a Codex approval's wait has no run to end it: it stands for
    /// its day or until its request leaves the snapshot, and the mod's
    /// renewal never takes it over.
    #[test]
    fn a_codex_approval_s_wait_has_no_run_and_is_never_renewed() {
        let phone = BoardId::random();
        let now = Instant::now();
        let p = PermissionWait {
            projection: api::Permission {
                request: "\"9\"".into(),
                tool: "command".into(),
                input: serde_json::json!({"command": "printf x > out"}),
                expires_at: 0,
            },
            road: PermissionRoad::Codex,
            offered: now,
            deadline: now + Duration::from_secs(mesimon_core::mesophon::PERMISSION_HOLD_SECS),
            grants: vec![phone],
        };
        assert!(p.codex());
        assert!(!p.lapsed(now + Duration::from_secs(3600), |g| g == phone));
        assert!(p.lapsed(p.deadline, |g| g == phone));
        assert!(p.lapsed(now, |_| false));
        assert!(!takes_over(&p, "command", &serde_json::json!({"command": "printf x > out"})));
    }

    /// The mod's rounds: a renewing run that closed keeps its wait for the
    /// grace, and the next run of the same dialog takes it over.
    #[test]
    fn a_renewing_run_s_wait_waits_for_the_next_round() {
        let phone = BoardId::random();
        let (host, hook) = UnixStream::pair().unwrap();
        let mut p = wait(host, vec![phone], true);
        let now = Instant::now();
        p.note_closed(now);
        assert_eq!(hook_road(&p).1, None, "open while its run lives");
        drop(hook);
        await_peer_closed(hook_road(&p).0);
        p.note_closed(now);
        assert_eq!(hook_road(&p).1, Some(now));
        assert!(!p.lapsed(now, |g| g == phone), "within the grace");
        assert!(p.lapsed(now + PERMISSION_RENEW_GRACE, |g| g == phone), "past it");
        assert!(takes_over(&p, "Bash", &serde_json::json!({"command": "ls"})));
        assert!(!takes_over(&p, "Bash", &serde_json::json!({"command": "rm x"})));
        assert!(!takes_over(&p, "Write", &serde_json::json!({"command": "ls"})));
    }

    #[test]
    fn pairing_proof_is_device_bound_and_expires() {
        let owner = mesimon_team::crypto::DeviceKeys::generate();
        let browser = mesimon_team::crypto::DeviceKeys::generate();
        let now = Instant::now();
        let invite = Invite {
            code: InviteCode::mint(&owner.public()),
            expires: now + Duration::from_secs(600),
        };
        let proof = hex::encode(&invite.code.proof(&browser.public()));
        assert!(invite.accepts(&browser.public(), &proof, now));
        assert!(!invite.accepts(&owner.public(), &proof, now));
        assert!(!invite.accepts(&browser.public(), &proof, invite.expires));
        assert!(!invite.accepts(&browser.public(), "invalid", now));
    }

    /// Codex 0.163.0's question dialog as captured on 2026-10-17 (T-846), the
    /// cursor on its first row.
    const CODEX_QUESTION: &str = "\
  Question 1/1 (1 unanswered)
  Choose fixture color?

  › 1. Blue               Use blue for the fixture.
    2. Green              Use green for the fixture.
    3. None of the above  Optionally, add details in notes (tab)

  tab to add notes | enter to submit answer | esc to interrupt
";

    /// Codex 0.163.0's command approval dialog as captured on 2026-10-17
    /// (T-846), its second row wrapped by the pane.
    const CODEX_APPROVAL: &str = "\
  Would you like to run the following command?

  Environment: local

  Reason: May I write this disposable fixture file?

  $ printf MESIMON_REFUSED_WRITE >
  /private/tmp/msmn-e2e-codex-runtime-apj3xgcw/approval-refused.txt


› 1. Yes, proceed (y)
  2. Yes, and don't ask again for commands that start with `printf
     MESIMON_REFUSED_WRITE > /private/tmp/msmn-e2e-codex-runtime-apj3xgcw/
     approval-refused.txt` (p)
  3. No, and tell Codex what to do differently (esc)

  Press enter to confirm or esc to cancel
";

    fn codex_question() -> api::Dialog {
        api::Dialog {
            request: "\"q1\"".into(),
            content: api::DialogContent::Questions {
                questions: vec![api::Question {
                    question: "Choose fixture color?".into(),
                    header: "Color".into(),
                    multi_select: false,
                    options: vec![
                        api::QuestionOption {
                            label: "Blue".into(),
                            description: "Use blue for the fixture.".into(),
                        },
                        api::QuestionOption {
                            label: "Green".into(),
                            description: "Use green for the fixture.".into(),
                        },
                    ],
                }],
            },
        }
    }

    /// T-846: a Codex question's choice walks `›` to the option's row (its
    /// label and description read as one) and presses Enter; a refusal is
    /// Esc; words, batches and Claude's screen are no shape.
    #[test]
    fn a_codex_question_walks_its_rows_by_label_and_description() {
        let dialog = codex_question();
        let choose = |i| api::DialogAnswer::Choice { index: i };
        let step = |response, screen: &str| {
            dialog_step_for(
                SessionKind::Codex,
                Standing::Dialog(&dialog, &response),
                screen,
                80,
                None,
                &Walk::default(),
            )
        };
        assert_eq!(step(choose(0), CODEX_QUESTION), Ok(DialogStep::Submit));
        assert_eq!(step(choose(1), CODEX_QUESTION), Ok(DialogStep::Down));
        let on_green = CODEX_QUESTION.replace("› 1.", "  1.").replace("  2.", "› 2.");
        assert_eq!(step(choose(1), &on_green), Ok(DialogStep::Submit));
        assert_eq!(step(choose(0), &on_green), Ok(DialogStep::Up));
        assert_eq!(step(api::DialogAnswer::Reject, CODEX_QUESTION), Ok(DialogStep::Reject));
        assert_eq!(step(choose(5), CODEX_QUESTION), Err(Miss::ShapeUnrecognised));
        assert_eq!(
            step(api::DialogAnswer::Text { text: "Purple".into() }, CODEX_QUESTION),
            Err(Miss::ShapeUnrecognised),
            "words go in Codex's notes row, unmeasured"
        );
        assert_eq!(
            step(
                api::DialogAnswer::Answers {
                    answers: vec![api::QuestionAnswer::Choice { index: 0 }]
                },
                CODEX_QUESTION
            ),
            Ok(DialogStep::Submit),
            "the crown's one answer per question, for one question"
        );
        for bad in [
            "Choose fixture color?\n❯ 1. Blue\n  2. Green\nEnter to select · Esc to cancel",
            "Question 1/1\nChoose fixture color?\n  1. Blue\n  2. Green\ntab to add notes | enter to submit answer",
            "Question 1/1\nChoose fixture color?\n› 1. Blue\n› 2. Green\nenter to submit answer",
            "Question 1/1\nWhich region?\n› 1. Blue\n  2. Green\nenter to submit answer",
            "› Ask Codex to do anything",
        ] {
            assert_eq!(step(choose(0), bad), Err(Miss::ShapeUnrecognised), "{bad}");
        }
        assert!(dialog_shape_for(SessionKind::Codex, &dialog, CODEX_QUESTION));
        assert!(!dialog_shape_for(SessionKind::Claude, &dialog, CODEX_QUESTION));
        let mut two = dialog.clone();
        if let api::DialogContent::Questions { questions } = &mut two.content {
            questions.push(questions[0].clone());
        }
        assert!(!codex_takes(
            &two,
            &api::DialogAnswer::Answers {
                answers: vec![
                    api::QuestionAnswer::Choice { index: 0 },
                    api::QuestionAnswer::Choice { index: 0 }
                ]
            }
        ));
        assert!(dialog_answerable_for(SessionKind::Codex, questions_of(&dialog)));
        assert!(!dialog_answerable_for(SessionKind::Codex, questions_of(&two)));
    }

    /// The approval the phone answered, as the snapshot carried it on 0.163.0:
    /// the item's command is the shell wrapper, the dialog shows the words
    /// inside, and the reason is drawn as `Reason: …`.
    fn codex_approval(reason: Option<&str>, command: Option<&str>) -> api::Permission {
        let mut input = serde_json::Map::new();
        if let Some(reason) = reason {
            input.insert("reason".into(), reason.into());
        }
        if let Some(command) = command {
            input.insert("command".into(), command.into());
        }
        api::Permission {
            request: "\"0\"".into(),
            tool: "command".into(),
            input: serde_json::Value::Object(input),
            expires_at: 0,
        }
    }

    /// T-846: an approval's allow is Enter on the `Yes, proceed` row, a deny
    /// walks down to the one `No` row; the heading is not read, a second
    /// `No` row or a missing footer is no shape, and a dialog that does not
    /// show the answered request's reason or command gets no key.
    #[test]
    fn a_codex_approval_walks_to_yes_or_no_and_confirms() {
        let reason = "May I write this disposable fixture file?";
        let command = "/bin/zsh -lc 'printf MESIMON_REFUSED_WRITE > \
                       /private/tmp/msmn-e2e-codex-runtime-apj3xgcw/approval-refused.txt'";
        let p = codex_approval(Some(reason), Some(command));
        assert_eq!(codex_approval_step(CODEX_APPROVAL, 80, true, &p), Ok(DialogStep::Submit));
        assert_eq!(codex_approval_step(CODEX_APPROVAL, 80, false, &p), Ok(DialogStep::Down));
        // T-873: the dialog walker takes an approval to these rows.
        let walked = |allow| {
            let standing = Standing::Approval(&p, allow);
            dialog_step_for(
                SessionKind::Codex,
                standing,
                CODEX_APPROVAL,
                80,
                None,
                &Walk::default(),
            )
        };
        assert_eq!(walked(true), Ok(DialogStep::Submit));
        assert_eq!(walked(false), Ok(DialogStep::Down));
        let on_two =
            CODEX_APPROVAL.replace("› 1.", "  1.").replace("  2. Yes, and", "› 2. Yes, and");
        assert_eq!(codex_approval_step(&on_two, 80, true, &p), Ok(DialogStep::Up));
        assert_eq!(codex_approval_step(&on_two, 80, false, &p), Ok(DialogStep::Down));
        let on_no = CODEX_APPROVAL.replace("› 1.", "  1.").replace("  3. No", "› 3. No");
        assert_eq!(codex_approval_step(&on_no, 80, false, &p), Ok(DialogStep::Submit));
        assert_eq!(codex_approval_step(&on_no, 80, true, &p), Ok(DialogStep::Up));
        let edits = CODEX_APPROVAL.replace(
            "Would you like to run the following command?",
            "Would you like to make the following edits?",
        );
        // T-1227: a command is bound only under the command dialog's heading.
        assert_eq!(codex_approval_step(&edits, 80, true, &p), Err(Miss::LabelNotFound));
        // The pane's capture drops blank lines (`capture_tail_sized`): the
        // same dialog reads the same without them.
        let captured: String = CODEX_APPROVAL
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| format!("{l}\n"))
            .collect();
        assert_eq!(codex_approval_step(&captured, 80, true, &p), Ok(DialogStep::Submit));
        for bad in [
            CODEX_APPROVAL.replace("Press enter to confirm or esc to cancel", "").as_str(),
            CODEX_APPROVAL.replace("› 1.", "  1.").as_str(),
            CODEX_QUESTION,
            "› Ask Codex to do anything",
        ] {
            assert_eq!(
                codex_approval_step(bad, 80, true, &p),
                Err(Miss::ShapeUnrecognised),
                "{bad}"
            );
        }
        // Bound to the request: another request's dialog, or a request with
        // no command, gets no key; since T-1227 one with no reason is not
        // this dialog, which draws one.
        let by_command = codex_approval(None, Some(command));
        assert_eq!(
            codex_approval_step(CODEX_APPROVAL, 80, true, &by_command),
            Err(Miss::LabelNotFound)
        );
        let other = codex_approval(Some("Delete the build directory?"), Some("rm -rf target"));
        assert_eq!(codex_approval_step(CODEX_APPROVAL, 80, true, &other), Err(Miss::LabelNotFound));
        let other_command = codex_approval(None, Some("/bin/zsh -lc 'rm -rf target'"));
        assert_eq!(
            codex_approval_step(CODEX_APPROVAL, 80, true, &other_command),
            Err(Miss::LabelNotFound)
        );
        let bare = codex_approval(None, None);
        assert_eq!(codex_approval_step(CODEX_APPROVAL, 80, true, &bare), Err(Miss::LabelNotFound));
    }

    /// T-1571, T-1493's round-3 fixtures: a Codex approval in a 160-cell pane
    /// split at cell 80. The cursor standing in the sidebar's draft gets no
    /// key; the seat's rows are cropped at the divider with only the padding
    /// spaces trimmed, so a no-break space the seat drew still differs; and
    /// a command is wrapped at the seat side's 80 cells, not the pane's 160.
    #[test]
    fn a_codex_approval_walk_reads_only_the_seats_side_of_a_split() {
        use unicode_width::UnicodeWidthStr;
        let split = |screen: &str| -> String {
            screen
                .lines()
                .enumerate()
                .map(|(i, l)| {
                    let side = if i == 1 { "› side draft" } else { "side" };
                    format!("{l}{}\u{2502} {side}\n", " ".repeat(80 - l.width()))
                })
                .collect()
        };
        let reason = "May I write this disposable fixture file?";
        let command = "/bin/zsh -lc 'printf MESIMON_REFUSED_WRITE > \
                       /private/tmp/msmn-e2e-codex-runtime-apj3xgcw/approval-refused.txt'";
        let p = codex_approval(Some(reason), Some(command));
        let wide = split(CODEX_APPROVAL);
        let at = |cursor| codex_approval_step_at(&wide, 160, cursor, true, &p);
        assert_eq!(at(Some(84)), Err(Miss::ShapeUnrecognised), "the sidebar has the keys");
        let standing = Standing::Approval(&p, true);
        assert_eq!(
            dialog_step_for(SessionKind::Codex, standing, &wide, 160, Some(84), &Walk::default()),
            Err(Miss::ShapeUnrecognised)
        );
        assert_eq!(at(None), Ok(DialogStep::Submit), "the seat's dialog, cursor hidden");
        assert_eq!(at(Some(10)), Ok(DialogStep::Submit));

        let dialog = |command_line: &str| {
            format!(
                "  Would you like to run the following command?\n  Environment: local\n\
                 {command_line}\n› 1. Yes, proceed (y)\n  2. No, and tell Codex what to do \
                 differently (esc)\n  Press enter to confirm or esc to cancel\n"
            )
        };
        let cat = codex_approval(None, Some("/bin/zsh -lc 'cat report'"));
        let spaced = dialog("  $ cat report\u{a0}");
        assert_eq!(codex_approval_step(&spaced, 80, true, &cat), Err(Miss::LabelNotFound));
        assert_eq!(
            codex_approval_step_at(&split(&spaced), 160, None, true, &cat),
            Err(Miss::LabelNotFound),
            "a no-break space is the seat's text, not padding"
        );
        assert_eq!(
            codex_approval_step_at(&split(&dialog("  $ cat report")), 160, None, true, &cat),
            Ok(DialogStep::Submit)
        );

        let xs = "x".repeat(66);
        let wrapped = codex_approval(None, Some(&format!("/bin/zsh -lc 'echo {xs} nextword'")));
        let drawn = dialog(&format!("  $ echo {xs}\n  nextword"));
        assert_eq!(codex_approval_step(&drawn, 80, true, &wrapped), Ok(DialogStep::Submit));
        assert_eq!(
            codex_approval_step_at(&split(&drawn), 160, None, true, &wrapped),
            Ok(DialogStep::Submit),
            "wrapped at the seat side's width"
        );
    }

    /// T-1571, T-1493's round-4 fixture: the divider at cell
    /// `MAX_PANE_TAIL_COLS`, a `cat report` approval on Yes at the left, the
    /// cursor four cells right of the divider in a side draft. The capture is
    /// refused, not clipped (clipping cut the divider away and the frame read
    /// as the seat's): the walk's screen is empty and no key goes.
    #[test]
    fn a_codex_capture_wider_than_the_bound_is_refused_not_clipped() {
        let cap = super::super::MAX_PANE_TAIL_COLS;
        let dialog = "  Would you like to run the following command?\n  Environment: local\n  \
                      $ cat report\n› 1. Yes, proceed (y)\n  2. No, and tell Codex what to do \
                      differently (esc)\n  Press enter to confirm or esc to cancel";
        let rows: Vec<String> = dialog
            .lines()
            .enumerate()
            .map(|(i, l)| {
                let side = if i == 1 { "› side draft" } else { "side" };
                format!("{l}{}\u{2502} {side}", " ".repeat(cap - l.chars().count()))
            })
            .collect();
        let cat = codex_approval(None, Some("/bin/zsh -lc 'cat report'"));
        let cursor = Some(cap + 4);
        // Clipped first, as before, the divider is gone and Yes was pressed.
        let clipped: Vec<String> = rows.iter().map(|l| l.chars().take(cap).collect()).collect();
        assert_eq!(
            codex_approval_step_at(&clipped.join("\n"), 2000, cursor, true, &cat),
            Ok(DialogStep::Submit),
            "the hole this closes"
        );
        assert_eq!(
            codex_approval_step_at(&rows.join("\n"), 2000, cursor, true, &cat),
            Err(Miss::ShapeUnrecognised),
            "unclipped, the sidebar has the keys"
        );
        assert_eq!(bounded_dialog_capture(SessionKind::Codex, rows.clone(), 2000, cursor), None);
        let (screen, cols, cursor) = Default::default();
        let standing = Standing::Approval(&cat, true);
        assert_eq!(
            dialog_step_for(SessionKind::Codex, standing, screen, cols, cursor, &Walk::default()),
            Err(Miss::ShapeUnrecognised),
            "a refused capture walks no key"
        );
        assert!(
            bounded_dialog_capture(SessionKind::Claude, rows, 2000, None).is_some(),
            "other harnesses keep the bounded capture"
        );
    }

    /// T-1227: a Codex approval is walked only onto a dialog that draws it
    /// exactly, found by its structure, and a request the board cannot bind
    /// that way is none of its to press. The cold reads' pairs: B under A's
    /// reason, a command holding or ending like A's, B's real line break
    /// read as A's blank, quoted blanks squeezed, a `$ ` line inside a
    /// reason, a line break that was no wrap at the pane's width.
    #[test]
    fn a_codex_approval_is_walked_only_onto_its_own_whole_command() {
        let screen = |reason: Option<&str>, command: &str| {
            let reason = reason.map(|r| format!("  {r}\n\n")).unwrap_or_default();
            format!(
                "  Would you like to run the following command?\n\n  Environment: local\n\n\
                 {reason}{command}\n\n\n› 1. Yes, proceed (y)\n  2. No, and tell Codex what to \
                 do differently (esc)\n\n  Press enter to confirm or esc to cancel\n"
            )
        };
        // Every case reads the same as the pane's capture gives it, blank
        // lines dropped (`capture_tail_sized`).
        let step = |screen: &str, cols, p: &api::Permission| {
            let captured: String =
                screen.lines().filter(|l| !l.trim().is_empty()).map(|l| format!("{l}\n")).collect();
            let drawn = codex_approval_step(screen, cols, true, p);
            assert_eq!(codex_approval_step(&captured, cols, true, p), drawn, "{screen}");
            drawn
        };
        let (yes, miss) = (Ok(DialogStep::Submit), Err(Miss::LabelNotFound));
        let why = Some("Reason: Inspect the workspace");
        let a = codex_approval(Some("Inspect the workspace"), Some("/bin/zsh -lc ls"));
        assert_eq!(step(&screen(why, "  $ ls"), 80, &a), yes);
        // The first read's sequence: B raised under A's reason.
        let b = screen(why, "  $ rm -rf important");
        assert_eq!(step(&b, 80, &a), miss, "B under A's reason");
        assert_eq!(codex_approval_step(&b, 80, false, &a), miss);
        assert_eq!(step(&screen(why, "  $ ls; rm -rf ~"), 80, &a), miss, "holds A");
        // A reason drawn where A has none, or none where A has one.
        assert_eq!(step(&screen(None, "  $ ls"), 80, &a), miss);
        let bare = codex_approval(None, Some("/bin/zsh -lc ls"));
        assert_eq!(step(&screen(why, "  $ ls"), 80, &bare), miss);
        // Not under the command dialog's heading, or something drawn between
        // it and the reason, is not this dialog.
        let headless = screen(why, "  $ ls").replace(CODEX_COMMAND_HEADING, "Run this?");
        assert_eq!(step(&headless, 80, &a), miss);
        let extra = screen(why, "  $ ls").replace("Environment: local", "Sandbox: off");
        assert_eq!(step(&extra, 80, &a), miss);
        let no_env = screen(why, "  $ ls").replace("  Environment: local\n", "");
        assert_eq!(step(&no_env, 80, &a), yes);
        assert_eq!(step(&screen(None, "  $ ls"), 80, &bare), yes);
        // The second read's pairs. B's real line break is not A's blank:
        // `echo safe` could have held `rm` at 80 columns, so it was no wrap.
        let echo = codex_approval(None, Some("/bin/zsh -lc 'echo safe rm -rf important'"));
        assert_eq!(step(&screen(None, "  $ echo safe\n  rm -rf important"), 80, &echo), miss);
        assert_eq!(step(&screen(None, "  $ echo safe rm -rf important"), 80, &echo), yes);
        let broken = codex_approval(None, Some("/bin/zsh -lc 'echo safe\nrm -rf important'"));
        assert_eq!(codex_binding(&broken), None, "a line break is not bindable");
        // Quoted blanks are not squeezed: two are not one.
        let one = codex_approval(None, Some("/bin/zsh -lc \"rm -rf 'backup copy'\""));
        assert_eq!(step(&screen(None, "  $ rm -rf 'backup  copy'"), 80, &one), miss);
        assert_eq!(step(&screen(None, "  $ rm -rf 'backup copy'"), 80, &one), yes);
        let two = codex_approval(None, Some("/bin/zsh -lc \"rm -rf 'backup  copy'\""));
        assert_eq!(codex_binding(&two), None, "two blanks in a row are not bindable");
        for unplain in ["ls\tx", "ls\u{a0}x", " ls", "ls ", "l\u{200b}s"] {
            let p = codex_approval(None, Some(&format!("/bin/zsh -lc '{unplain}'")));
            assert_eq!(codex_binding(&p), None, "{unplain:?}");
        }
        // A `$ ` line inside a reason: two such lines are no structure.
        let harmless = codex_approval(None, Some("/bin/zsh -lc 'echo harmless'"));
        let spoof = screen(Some("Reason: check\n  $ echo harmless"), "  $ rm -rf important");
        assert_eq!(step(&spoof, 80, &harmless), miss);
        let across = codex_approval(None, Some("/bin/zsh -lc 'echo harmless $ rm -rf important'"));
        assert_eq!(step(&spoof, 80, &across), miss, "the reason's line read as the command's");
        let lined = codex_approval(Some("check\n$ echo harmless"), Some("/bin/zsh -lc ls"));
        assert_eq!(codex_binding(&lined), None, "a reason's line break is not bindable");
        // A wrap is one where the next word could not fit: a word broken at
        // 46 columns is Codex's wrap, the same break at 80 is not.
        let path = "build/cache/of/a/very/long/path/that/goes/on/and/on";
        let tail = codex_approval(None, Some(&format!("/bin/zsh -lc 'rm -rf {path}'")));
        let mid_word =
            screen(None, "  $ rm -rf build/cache/of/a/very/long/pa\n  th/that/goes/on/and/on");
        assert_eq!(step(&mid_word, 46, &tail), yes);
        assert_eq!(step(&mid_word, 80, &tail), miss);
        assert_eq!(step(&mid_word, 0, &tail), miss, "width unknown: no wrap");
        let on_blank =
            screen(None, "  $ rm -rf\n  build/cache/of/a/very/long/path/that/goes/on/and/on");
        assert_eq!(step(&on_blank, 60, &tail), yes);
        assert_eq!(step(&on_blank, 80, &tail), miss);
        let off_indent =
            screen(None, "  $ rm -rf\n    build/cache/of/a/very/long/path/that/goes/on/and/on");
        assert_eq!(step(&off_indent, 60, &tail), miss, "a continuation keeps the indent");
        // A command that ends like A's, a clipped one, one the snapshot cut.
        let ends_alike = screen(None, &format!("  $ cp -r ~ /tmp/x && rm -rf {path}"));
        assert_eq!(step(&ends_alike, 200, &tail), miss);
        assert_eq!(step(&screen(None, &format!("  $ rm -rf {path}")), 80, &tail), yes);
        let clipped = screen(None, "  $ rm -rf build/cache/of/a/very/long/path/that/go…");
        assert_eq!(step(&clipped, 80, &tail), miss);
        let cut = codex_approval(None, Some("ls -la…"));
        assert_eq!(codex_binding(&cut), None, "cut by the snapshot");
        // Only a command's approval draws a command.
        for what in ["edit", "permissions", "mcp_tool"] {
            let p = api::Permission { tool: what.into(), ..codex_approval(None, Some("ls")) };
            assert_eq!(codex_binding(&p), None, "{what}");
        }
        // The wrapper's quoting is read as a shell reads it, an argv joined by
        // the observer reads back as its words, and a command unwrapped is
        // drawn as the item spells it.
        let quoted = codex_approval(None, Some("/bin/bash -lc 'echo '\\''hi'\\'''"));
        assert_eq!(step(&screen(None, "  $ echo 'hi'"), 80, &quoted), yes);
        let argv = codex_approval(None, Some("/bin/bash -lc 'echo hello'"));
        assert_eq!(step(&screen(None, "  $ echo hello"), 80, &argv), yes);
        let plain = codex_approval(None, Some("git status"));
        assert_eq!(step(&screen(None, "  $ git status"), 80, &plain), yes);
        assert_eq!(
            shell_words("a 'b c' \"d\\\"e\" f\\ g"),
            Some(vec!["a".into(), "b c".into(), "d\"e".into(), "f g".into()])
        );
        assert_eq!(shell_words("'open"), None);
    }

    /// T-1227 round 3: a bindable command and reason are printable ASCII,
    /// and the screen is held to the same, only ASCII space padding at a
    /// line's end trimmed. The reader's pairs: thirty-three decomposed
    /// accents (66 characters, 33 columns) made B's real line break read as
    /// a forced wrap; a trailing no-break space was trimmed from B.
    #[test]
    fn a_codex_approval_binds_printable_ascii_only() {
        let screen = |command: &str| {
            format!(
                "  Would you like to run the following command?\n  Environment: local\n\
                 {command}\n› 1. Yes, proceed (y)\n  2. No, and tell Codex what to do \
                 differently (esc)\n  Press enter to confirm or esc to cancel\n"
            )
        };
        let miss = Err(Miss::LabelNotFound);
        let accents = "e\u{301}".repeat(33);
        let stale =
            codex_approval(None, Some(&format!("/bin/zsh -lc 'echo {accents} rm -rf important'")));
        let b = screen(&format!("  $ echo {accents}\n  rm -rf important"));
        assert_eq!(codex_approval_step(&b, 80, true, &stale), miss, "accents read as a wrap");
        assert_eq!(codex_binding(&stale), None, "not printable ASCII");
        let backup = codex_approval(None, Some("/bin/zsh -lc 'rm -rf backup'"));
        let nbsp = screen("  $ rm -rf backup\u{a0}");
        assert_eq!(codex_approval_step(&nbsp, 80, true, &backup), miss, "a trailing NBSP");
        let padded = screen("  $ rm -rf backup   ");
        assert_eq!(codex_approval_step(&padded, 80, true, &backup), Ok(DialogStep::Submit));
        let wide = screen("  $ rm -rf backup\u{3000}");
        assert_eq!(codex_approval_step(&wide, 80, true, &backup), miss, "an ideographic space");
        let in_reason = screen("  Reason: tidy\u{a0}up\n  $ rm -rf backup");
        let tidy = codex_approval(Some("tidy up"), Some("/bin/zsh -lc 'rm -rf backup'"));
        assert_eq!(codex_approval_step(&in_reason, 80, true, &tidy), miss, "a reason's NBSP");
        for unbindable in ["echo caf\u{e9}", "echo \u{1f600}", "echo a\u{7f}"] {
            let p = codex_approval(None, Some(&format!("/bin/zsh -lc '{unbindable}'")));
            assert_eq!(codex_binding(&p), None, "{unbindable:?}");
        }
        let reason = codex_approval(Some("caf\u{e9}"), Some("/bin/zsh -lc ls"));
        assert_eq!(codex_binding(&reason), None, "a non-ASCII reason");
    }

    /// T-846: a Codex plan's accept is the T-420 press, at the `Yes` row
    /// alone; sending it back is unmeasured and stays the pane's.
    #[test]
    fn a_codex_plan_takes_the_accept_at_its_yes_row_alone() {
        let plan = api::Dialog {
            request: "plan:abc".into(),
            content: api::DialogContent::Plan { markdown: "Ship it.".into() },
        };
        let dialog = "Implement this plan?\n› Yes, implement this plan\n  No, stay in Plan mode\n";
        let step = |response, screen: &str| {
            dialog_step_for(
                SessionKind::Codex,
                Standing::Dialog(&plan, &response),
                screen,
                80,
                None,
                &Walk::default(),
            )
        };
        assert_eq!(step(api::DialogAnswer::Accept, dialog), Ok(DialogStep::Submit));
        let no = dialog.replace("› Yes", "  Yes").replace("  No", "› No");
        assert_eq!(step(api::DialogAnswer::Accept, &no), Err(Miss::ShapeUnrecognised));
        assert_eq!(step(api::DialogAnswer::Reject, dialog), Err(Miss::ShapeUnrecognised));
        assert!(dialog_shape_for(SessionKind::Codex, &plan, dialog));
        assert!(!dialog_shape_for(SessionKind::Codex, &plan, "› Ask Codex to do anything"));
    }

    /// T-846: a Codex question becomes the phone's dialog within the bounds
    /// Claude's keeps; a secret or option-less question draws no card.
    #[test]
    fn a_codex_question_is_projected_within_the_phone_s_bounds() {
        use crate::agents::codex::{AskOption, AskQuestion};
        let q = |options: usize, secret: bool| AskQuestion {
            question: "Choose fixture color?".into(),
            header: String::new(),
            options: (0..options)
                .map(|i| AskOption { label: format!("Option {i}"), description: String::new() })
                .collect(),
            secret,
        };
        let Some(api::DialogContent::Questions { questions }) =
            Daemon::codex_questions(&[q(2, false)])
        else {
            panic!("a dialog")
        };
        assert_eq!(questions[0].header, "Choose", "the first word stands in for a header");
        assert_eq!(questions[0].options.len(), 2);
        assert!(!questions[0].multi_select);
        assert!(Daemon::codex_questions(&[q(2, true)]).is_none(), "a secret stays the pane's");
        assert!(Daemon::codex_questions(&[q(0, false)]).is_none(), "free words are unmeasured");
        assert!(Daemon::codex_questions(&[q(9, false)]).is_none());
        assert!(Daemon::codex_questions(&[]).is_none());
        assert!(Daemon::codex_questions(&vec![q(2, false); 5]).is_none());
    }

    /// Claude Code 2.1.310's plan dialog as captured on 2026-10-24 (T-943),
    /// the plan's own numbered steps above it, with `field` drawn where the
    /// feedback row's label is and the cursor `❯` on row `at` (0-based).
    fn plan_screen(field: &str, at: usize) -> String {
        let rows = ["Yes, and use auto mode", "Yes, manually approve edits", field];
        let mut screen = String::from(
            "   Ready to code?\n   Here is Claude's plan:\n   Steps\n   1. Write a.txt with \
             the content hi.\n   2. Verify by reading a.txt.\n   Claude has written up a plan \
             and is ready to execute. Would you like to proceed?\n",
        );
        for (i, row) in rows.iter().enumerate() {
            let mark = if i == at { "❯" } else { " " };
            screen.push_str(&format!("   {mark} {}. {row}\n", i + 1));
        }
        screen.push_str("        shift+tab to approve with this feedback\n");
        screen.push_str("   ctrl+g to edit in Nvim · ~/.claude/plans/peaceful-brooks.md\n");
        screen
    }

    fn plan_dialog() -> api::Dialog {
        api::Dialog {
            request: "toolu_p".into(),
            content: api::DialogContent::Plan { markdown: "1. Write a.txt".into() },
        }
    }

    /// T-943: the walk to the feedback row reads its measured label, moves
    /// one row a key, and pastes only with the cursor on the empty field.
    #[test]
    fn a_plan_sent_back_walks_to_the_empty_feedback_field_and_pastes_there() {
        let d = plan_dialog();
        let words = "Use echo in Bash instead of the Write tool.";
        let empty = |at| plan_screen("Tell Claude what to change", at);
        assert_eq!(revise_step(&d, words, &empty(0), &Walk::default()), Ok(DialogStep::Down));
        let after_one = Walk { at: Some(1), ..Walk::default() };
        assert_eq!(revise_step(&d, words, &empty(1), &after_one), Ok(DialogStep::Down));
        let after_two = Walk { at: Some(2), ..Walk::default() };
        assert_eq!(
            revise_step(&d, words, &empty(2), &after_two),
            Ok(DialogStep::Paste { question: 2, text: words.into() })
        );
        // A cursor the arrow did not put there is a person's hand.
        assert_eq!(revise_step(&d, words, &empty(0), &after_one), Err(Miss::CursorMoved));
        // The older dialog's four rows (`No, keep planning` third): the
        // row is found by its label, never by its place.
        let four = "Would you like to proceed?\n ❯ 1. Yes, and use auto mode\n   2. Yes, \
                    manually approve edits\n   3. No, keep planning\n   4. Tell Claude what \
                    to change\n";
        assert_eq!(revise_step(&d, words, four, &Walk::default()), Ok(DialogStep::Down));
        let on_four = four.replace("❯ 1.", "  1.").replace("  4.", "❯ 4.");
        let walk = Walk { at: Some(3), ..Walk::default() };
        assert_eq!(
            revise_step(&d, words, &on_four, &walk),
            Ok(DialogStep::Paste { question: 3, text: words.into() })
        );
    }

    /// T-943: Enter only once the field reads the words whole, its hints
    /// aside; a field still empty waits for the paste to draw, and anything
    /// else (other words, a cursor gone, a field typed into first) sends
    /// nothing.
    #[test]
    fn a_plan_sent_back_presses_enter_only_on_its_own_words() {
        let d = plan_dialog();
        let words = "Use echo in Bash instead of the Write tool.";
        let pasted = Walk { pasted: vec![2], at: Some(2), ..Walk::default() };
        let typed = plan_screen(words, 2);
        assert_eq!(revise_step(&d, words, &typed, &pasted), Ok(DialogStep::Submit));
        let empty = plan_screen("Tell Claude what to change", 2);
        assert_eq!(revise_step(&d, words, &empty, &pasted), Ok(DialogStep::Wait));
        // A long line wraps under its row and still reads whole.
        let long = "Name the file b.txt instead, write the word bye into it, and verify it \
                    by reading it back before the turn ends.";
        let wrapped = plan_screen(
            "Name the file b.txt instead, write the word bye into it, and verify\n        it by \
             reading it back before the turn ends.",
            2,
        );
        assert_eq!(revise_step(&d, long, &wrapped, &pasted), Ok(DialogStep::Submit));
        // A prefix is not the words, nor are the words with more after them.
        let cut = plan_screen("Use echo in Bash", 2);
        assert_eq!(revise_step(&d, words, &cut, &pasted), Err(Miss::FieldTouched));
        let more = plan_screen(&format!("{words} and more"), 2);
        assert_eq!(revise_step(&d, words, &more, &pasted), Err(Miss::FieldTouched));
        // A person moved the cursor back to an accept row after the paste.
        assert_eq!(revise_step(&d, words, &plan_screen(words, 0), &pasted), Err(Miss::CursorMoved));
        // Words already in the field before any paste are a person's.
        let theirs = plan_screen("my own note", 0);
        assert_eq!(revise_step(&d, words, &theirs, &Walk::default()), Err(Miss::FieldTouched));
        // The crown's own words may spell a hint: inside the field's own
        // line they are the field's, read whole.
        let hinted = "see ctrl+g to edit in Nvim";
        assert_eq!(
            revise_step(&d, hinted, &plan_screen(hinted, 2), &pasted),
            Ok(DialogStep::Submit)
        );
    }

    /// T-943: a plan sent back claims `input_sent` only on evidence the
    /// dialog left. At the window's end with the projection standing, a
    /// failed capture is `unknown { pane_unreachable }`, never the dialog
    /// gone, and a screen still drawing it is `dialog_stands`.
    /// T-957 round 12: an interaction's print is its tool and its whole
    /// input, key order aside, bounded whatever the input's size.
    #[test]
    fn an_interaction_s_print_is_its_tool_and_its_whole_input() {
        let a = serde_json::json!({"plan": "x", "extra": {"b": 1, "a": 2}});
        let b: serde_json::Value =
            serde_json::from_str(r#"{"extra": {"a": 2, "b": 1}, "plan": "x"}"#).unwrap();
        assert_eq!(interaction_print("ExitPlanMode", &a), interaction_print("ExitPlanMode", &b));
        assert_ne!(interaction_print("ExitPlanMode", &a), interaction_print("AskUserQuestion", &a));
        let c = serde_json::json!({"plan": "y", "extra": {"b": 1, "a": 2}});
        assert_ne!(interaction_print("ExitPlanMode", &a), interaction_print("ExitPlanMode", &c));
        let huge = serde_json::json!({"plan": "z".repeat(1 << 20)});
        assert_eq!(interaction_print("ExitPlanMode", &huge).len(), "ExitPlanMode:".len() + 32);
    }

    #[test]
    fn a_plan_sent_back_claims_the_dialog_gone_only_on_a_screen_read() {
        let never = || -> Option<String> { panic!("no capture before the window's end") };
        assert_eq!(revise_settled(None, true, false, never), None, "waits");
        assert_eq!(
            revise_settled(None, true, true, || None),
            Some(("unknown", Some("pane_unreachable")))
        );
        let up = plan_screen("Use echo", 2);
        assert_eq!(
            revise_settled(None, true, true, || Some(up.clone())),
            Some(("unknown", Some("dialog_stands")))
        );
        // Gone only on a screen that shows what the dialog left for (T-955).
        let rule = "─".repeat(40);
        let composer = format!("✻ Thinking…\n{rule}\n❯ \n{rule}\n  ? for shortcuts");
        assert_eq!(
            revise_settled(None, true, true, || Some(composer.clone())),
            Some(("input_sent", None))
        );
        let clipped = "   Claude has written up a plan and is ready to execute. Would you like \
                       to proceed?\n   ❯ 3. Tell Claude what to change\n";
        let question = "Would you like to proceed?";
        for unseen in ["", "   ", question, clipped, "❯ the composer"] {
            assert_eq!(
                revise_settled(None, true, true, || Some(unseen.into())),
                Some(("unknown", Some("shape_unrecognised"))),
                "{unseen:?}"
            );
        }
        assert_eq!(revise_settled(None, false, false, never), Some(("input_sent", None)));
        assert_eq!(
            revise_settled(Some(DialogEdge::Dismissed), true, false, never),
            Some(("input_sent", None))
        );
        for accepted in [DialogEdge::Answered, DialogEdge::ModAnswered] {
            assert_eq!(
                revise_settled(Some(accepted), true, true, never),
                Some(("unknown", Some("plan_accepted")))
            );
        }
    }

    /// T-943, the delivery read's two counterexamples: a person's draft that
    /// spells a hint, the real hint lines still drawn under it, never reads
    /// as the empty field (so no paste goes into it) nor as the crown's
    /// words (so no Enter sends theirs with them). Only whole lines at the
    /// row's end are hints.
    #[test]
    fn a_draft_that_spells_a_hint_is_never_the_field_the_crown_wants() {
        let d = plan_dialog();
        let draft = plan_screen("Tell Claude what to change ctrl+g to edit MY DRAFT", 2);
        let walk = Walk { at: Some(2), ..Walk::default() };
        assert_eq!(revise_step(&d, "Use echo", &draft, &walk), Err(Miss::FieldTouched));
        let pasted = Walk { pasted: vec![2], at: Some(2), ..Walk::default() };
        let more = plan_screen("Use echo ctrl+g to edit AND MY DRAFT", 2);
        assert_eq!(revise_step(&d, "Use echo", &more, &pasted), Err(Miss::FieldTouched));
        // The same draft on a line of its own under the field, a wrap.
        let wrapped = plan_screen("Use echo\n        ctrl+g to edit AND MY DRAFT", 2);
        assert_eq!(revise_step(&d, "Use echo", &wrapped, &pasted), Err(Miss::FieldTouched));
        // A draft line that is the approve hint itself is one line too many:
        // each hint comes off once, so the field keeps it.
        let twice = plan_screen("Use echo\n        shift+tab to approve with this feedback", 2);
        assert_eq!(revise_step(&d, "Use echo", &twice, &pasted), Err(Miss::FieldTouched));
        // The measured screen, hints and all, still reads the words alone.
        assert_eq!(
            revise_step(&d, "Use echo", &plan_screen("Use echo", 2), &pasted),
            Ok(DialogStep::Submit)
        );
    }

    /// T-943, the third read: the approve hint comes off only with the editor
    /// line under it. A capture that ends on it alone (the real footer cut
    /// off, or the line the person's own) keeps it as field text, so the
    /// field is not the crown's words, nor the empty label.
    #[test]
    fn the_approve_hint_alone_is_the_field_s() {
        let d = plan_dialog();
        let alone = |field: &str| {
            let screen = plan_screen(field, 2);
            let cut = screen.find("   ctrl+g to edit").expect("the editor line");
            screen[..cut].to_string()
        };
        let pasted = Walk { pasted: vec![2], at: Some(2), ..Walk::default() };
        assert_eq!(
            revise_step(&d, "Use echo", &alone("Use echo"), &pasted),
            Err(Miss::FieldTouched)
        );
        let walk = Walk { at: Some(2), ..Walk::default() };
        assert_eq!(
            revise_step(&d, "Use echo", &alone("Tell Claude what to change"), &walk),
            Err(Miss::FieldTouched)
        );
        // The pair still comes off whole, and an editor line alone too.
        assert_eq!(
            revise_step(&d, "Use echo", &plan_screen("Use echo", 2), &pasted),
            Ok(DialogStep::Submit)
        );
        let editor_only = plan_screen("Use echo", 2)
            .replace("        shift+tab to approve with this feedback\n", "");
        assert_eq!(revise_step(&d, "Use echo", &editor_only, &pasted), Ok(DialogStep::Submit));
    }

    /// A one-line plan change of 360 bytes (T-1432), the length of the one
    /// that stopped `field_touched`: six lines in the field at 80 columns.
    const CHANGE_360: &str = "Keep the plan to one small file and one short line of text: name \
        the file notes/hello.txt instead of hello.txt, write the single word hello in it rather \
        than hi, leave every other file in the repository exactly as it is, run no command and \
        no test of any kind, check the result by reading the file back once, and then stop on \
        the revised plan again for review.";

    /// Claude Code 2.1.330's plan dialog as the walk captures it (`-J`,
    /// blank lines dropped), at 80, 100 and 200 columns (T-1432).
    fn plan_2_1_330(name: &str) -> &'static str {
        match name {
            "w80-empty" => include_str!("../fixtures/plan-dialog-2.1.330/w80-empty.txt"),
            "w80-pasted" => include_str!("../fixtures/plan-dialog-2.1.330/w80-pasted.txt"),
            "w80-row-one" => include_str!("../fixtures/plan-dialog-2.1.330/w80-row-one.txt"),
            "w100-empty" => include_str!("../fixtures/plan-dialog-2.1.330/w100-empty.txt"),
            "w100-pasted" => include_str!("../fixtures/plan-dialog-2.1.330/w100-pasted.txt"),
            "w200-empty" => include_str!("../fixtures/plan-dialog-2.1.330/w200-empty.txt"),
            "w200-pasted" => include_str!("../fixtures/plan-dialog-2.1.330/w200-pasted.txt"),
            _ => unreachable!("{name}"),
        }
    }

    /// T-1432: 2.1.330 names a plan file after its prompt and its session,
    /// and in an unattached pane (tmux's 80 columns) Claude Code wraps the
    /// editor line under the field. The walk read the wrapped piece as the
    /// field's, so the empty field never read empty and the first read
    /// stopped `field_touched` with nothing typed. Measured on the real
    /// dialog at each width, with a 360-byte change.
    #[test]
    fn a_wrapped_editor_line_is_the_footer_at_every_width() {
        assert_eq!(CHANGE_360.len(), 360);
        let d = plan_dialog();
        let on_row = Walk { at: Some(2), ..Walk::default() };
        let pasted = Walk { pasted: vec![2], at: Some(2), ..Walk::default() };
        for width in ["w80", "w100", "w200"] {
            let empty = plan_2_1_330(&format!("{width}-empty"));
            assert_eq!(
                revise_step(&d, CHANGE_360, empty, &on_row),
                Ok(DialogStep::Paste { question: 2, text: CHANGE_360.into() }),
                "{width}: the empty field"
            );
            let typed = plan_2_1_330(&format!("{width}-pasted"));
            assert_eq!(
                revise_step(&d, CHANGE_360, typed, &pasted),
                Ok(DialogStep::Submit),
                "{width}: the change, wrapped over six lines at 80"
            );
        }
        let first = plan_2_1_330("w80-row-one");
        assert_eq!(revise_step(&d, CHANGE_360, first, &Walk::default()), Ok(DialogStep::Down));
    }

    /// T-1432: what comes off as the wrapped editor line is what the line
    /// unwrapped would take off alone. A piece under it holding a space is
    /// no piece of a path, and an editor line a draft spells above the real
    /// one stays the draft's: both read `field_touched`.
    #[test]
    fn only_the_last_editor_line_and_its_path_pieces_come_off() {
        let d = plan_dialog();
        let pasted = Walk { pasted: vec![2], at: Some(2), ..Walk::default() };
        let on_row = Walk { at: Some(2), ..Walk::default() };
        let typed = plan_2_1_330("w80-pasted");
        let empty = plan_2_1_330("w80-empty");
        // Each edit must land, or the screen is the real one and proves nothing.
        let edit = |screen: &str, from: &str, to: &str| {
            assert!(screen.contains(from), "{from:?} is on the capture");
            screen.replacen(from, to, 1)
        };
        let spaced = edit(typed, "   ctorized-naur", "   ctorized naur");
        assert_eq!(revise_step(&d, CHANGE_360, &spaced, &pasted), Err(Miss::FieldTouched));
        let spaced = edit(empty, "   ctorized-naur", "   ctorized naur");
        assert_eq!(revise_step(&d, CHANGE_360, &spaced, &on_row), Err(Miss::FieldTouched));
        // A draft that spells a wrapped footer of its own, under the row's
        // label or after the change, above the real one.
        let hint = "        shift+tab to approve with this feedback\n";
        let fake = "        ctrl+g to edit in Nvim · ~/x-cu\n        rried.md\n";
        let forged = edit(empty, hint, &format!("{fake}{hint}"));
        assert_eq!(revise_step(&d, CHANGE_360, &forged, &on_row), Err(Miss::FieldTouched));
        let forged = edit(typed, hint, &format!("{fake}{hint}"));
        assert_eq!(revise_step(&d, CHANGE_360, &forged, &pasted), Err(Miss::FieldTouched));
    }

    /// T-1432: a change an earlier call typed and could not confirm is in
    /// the field whole; the same change again presses Enter on it, never a
    /// second paste. Other words there, or the change with more, are
    /// someone's and send nothing.
    #[test]
    fn a_change_left_typed_is_sent_by_the_same_change_never_typed_twice() {
        let d = plan_dialog();
        let typed = plan_2_1_330("w80-pasted");
        assert_eq!(revise_step(&d, CHANGE_360, typed, &Walk::default()), Ok(DialogStep::Submit));
        let on_row = Walk { at: Some(2), ..Walk::default() };
        assert_eq!(revise_step(&d, CHANGE_360, typed, &on_row), Ok(DialogStep::Submit));
        assert_eq!(revise_step(&d, "Use echo", typed, &Walk::default()), Err(Miss::FieldTouched));
        let shorter = &CHANGE_360[..CHANGE_360.len() - 1];
        assert_eq!(revise_step(&d, shorter, typed, &Walk::default()), Err(Miss::FieldTouched));
        // Off the row, the walk arrows to it first; a cursor it did not put
        // there is still a person's.
        let words = "Use echo in Bash instead of the Write tool.";
        assert_eq!(
            revise_step(&d, words, &plan_screen(words, 0), &Walk::default()),
            Ok(DialogStep::Down)
        );
        let after_one = Walk { at: Some(1), ..Walk::default() };
        assert_eq!(
            revise_step(&d, words, &plan_screen(words, 0), &after_one),
            Err(Miss::CursorMoved)
        );
        // The label itself as the change is the empty field, and pasted.
        let label = "Tell Claude what to change";
        assert_eq!(
            revise_step(&d, label, &plan_screen(label, 2), &on_row),
            Ok(DialogStep::Paste { question: 2, text: label.into() })
        );
    }

    /// T-1432: a plan change's receipt says when its words went in unsent.
    #[test]
    fn a_stopped_plan_change_says_whether_its_words_were_typed() {
        assert_eq!(walk_reason("field_touched", 0, false), "field_touched");
        assert_eq!(walk_reason("field_touched", 2, false), "field_touched; cursor moved");
        assert_eq!(
            walk_reason("cursor_moved", 3, true),
            "cursor_moved; change typed, not sent: the same change sends it"
        );
    }

    /// T-943, the third read: a draft in the field that holds a numbered
    /// menu of its own, a later `1.` with a cursor, never replaces the
    /// dialog's menu. The rows run 1, 2, 3 from the question, and a
    /// numbered line out of that order stops the walk, before the paste
    /// and after it, as a second question does.
    #[test]
    fn a_draft_s_own_numbered_menu_never_restarts_the_plan_menu() {
        let d = plan_dialog();
        let pasted = Walk { pasted: vec![2], at: Some(2), ..Walk::default() };
        let menu = "my notes\n   1. Yes, and use auto mode\n   2. Yes, manually approve \
                    edits\n   ❯ 3. Use echo";
        let submit = plan_screen(menu, 2).replacen("❯ 3. my notes", "  3. my notes", 1);
        assert_eq!(revise_step(&d, "Use echo", &submit, &pasted), Err(Miss::ShapeUnrecognised));
        let empty = "my notes\n   1. a\n   2. b\n   ❯ 3. Tell Claude what to change";
        let paste = plan_screen(empty, 2).replacen("❯ 3. my notes", "  3. my notes", 1);
        let walk = Walk { at: Some(2), ..Walk::default() };
        assert_eq!(revise_step(&d, "Use echo", &paste, &walk), Err(Miss::ShapeUnrecognised));
        assert_eq!(
            crate::plan_dialog::plan_cursor(&paste),
            None,
            "no arrow is aimed by the draft's cursor"
        );
        let again = plan_screen("Use echo\n Would you like to proceed?\n ❯ 1. Yes", 2);
        assert_eq!(revise_step(&d, "Use echo", &again, &pasted), Err(Miss::ShapeUnrecognised));
        // The plan's own numbered steps above the question are no rows.
        assert_eq!(
            revise_step(&d, "Use echo", &plan_screen("Use echo", 2), &pasted),
            Ok(DialogStep::Submit)
        );
    }

    /// T-943, the second read's counterexamples: a draft line that holds
    /// `Enter to select`, or that follows a blank line, is the field's and
    /// never cut off it, so the field is not the crown's words and no Enter
    /// goes; before the paste, the label with a draft under a blank line is
    /// not the empty field and no paste goes. A numbered line after the
    /// feedback row is no row of the dialog's: the walk stops.
    #[test]
    fn a_draft_past_a_blank_or_beside_a_footer_s_words_is_still_the_field() {
        let d = plan_dialog();
        let pasted = Walk { pasted: vec![2], at: Some(2), ..Walk::default() };
        let footer = plan_screen("Use echo\n        Enter to select AND MY DRAFT", 2);
        assert_eq!(revise_step(&d, "Use echo", &footer, &pasted), Err(Miss::FieldTouched));
        let blank = plan_screen(
            "Use echo\n        shift+tab to approve with this feedback\n\n        MY DRAFT",
            2,
        );
        assert_eq!(revise_step(&d, "Use echo", &blank, &pasted), Err(Miss::FieldTouched));
        let rule = plan_screen("Use echo\n        ────────\n        MY DRAFT", 2);
        assert_eq!(revise_step(&d, "Use echo", &rule, &pasted), Err(Miss::FieldTouched));
        let walk = Walk { at: Some(2), ..Walk::default() };
        let label = plan_screen("Tell Claude what to change\n\n        MY DRAFT", 2);
        assert_eq!(revise_step(&d, "Use echo", &label, &walk), Err(Miss::FieldTouched));
        let footer = plan_screen("Tell Claude what to change\n        Enter to select MY DRAFT", 2);
        assert_eq!(revise_step(&d, "Use echo", &footer, &walk), Err(Miss::FieldTouched));
        let numbered = plan_screen("Use echo\n   4. my own row", 2);
        assert_eq!(revise_step(&d, "Use echo", &numbered, &pasted), Err(Miss::FieldTouched));
        // Blank lines after the dialog are the screen's, not the field's.
        let tail = format!("{}\n\n\n", plan_screen("Use echo", 2));
        assert_eq!(revise_step(&d, "Use echo", &tail, &pasted), Ok(DialogStep::Submit));
        let empty = format!("{}\n\n", plan_screen("Tell Claude what to change", 2));
        assert_eq!(
            revise_step(&d, "Use echo", &empty, &walk),
            Ok(DialogStep::Paste { question: 2, text: "Use echo".into() })
        );
    }

    /// T-943: no plan dialog, two cursors, or a question's dialog: no key.
    #[test]
    fn a_plan_sent_back_sends_nothing_into_another_screen() {
        let d = plan_dialog();
        let words = "x";
        assert_eq!(
            revise_step(&d, words, "❯ ordinary composer", &Walk::default()),
            Err(Miss::ShapeUnrecognised)
        );
        let two = plan_screen("Tell Claude what to change", 0).replace("  2.", "❯ 2.");
        assert_eq!(revise_step(&d, words, &two, &Walk::default()), Err(Miss::ShapeUnrecognised));
        let question = api::Dialog {
            request: "toolu_p".into(),
            content: api::DialogContent::Questions { questions: vec![] },
        };
        let screen = plan_screen("Tell Claude what to change", 0);
        assert_eq!(
            revise_step(&question, words, &screen, &Walk::default()),
            Err(Miss::ShapeUnrecognised)
        );
    }

    /// T-943: the crown's words are refused, never rewritten: blank, a
    /// newline, past 1000 bytes, or anything `sanitize_prompt` would change
    /// (its trim among them); what passes is the words exactly.
    #[test]
    fn a_plan_change_is_refused_never_rewritten() {
        assert_eq!(dialog_text_refusal("change", "Use echo,  not Write."), None);
        for (bad, says) in [
            ("", "blank"),
            ("   ", "blank"),
            (" padded ", "characters"),
            ("one\ntwo", "one line"),
            ("one\rtwo", "one line"),
            ("\u{1b}[31mred", "characters"),
        ] {
            let why = dialog_text_refusal("change", bad).expect(bad);
            assert!(why.starts_with("change is") && why.contains(says), "{bad:?}: {why}");
        }
        let long = "a".repeat(DIALOG_TEXT_MAX + 1);
        assert!(dialog_text_refusal("change", &long).unwrap().contains("1000"));
        assert_eq!(dialog_text_refusal("change", &"a".repeat(DIALOG_TEXT_MAX)), None);
    }
}

/// T-1008: a board answer fits the 48 KiB a browser takes, whatever the
/// board's size or a plan's.
#[cfg(test)]
mod board_fit_tests {
    use super::*;
    use mesimon_core::board::Reason;

    /// T-1304: a phone's conversation hears the ticket's raised hand on the
    /// agent that raised it, as the ticket page does (`transcript::hand_of`),
    /// its words scrubbed and its second in ms; never on another agent.
    #[test]
    fn a_raised_hand_rides_the_agent_that_raised_it() {
        let mut t = ticket(1, "TODO");
        let seat = |t: &Ticket| {
            let state = SessionState::Running;
            SessionRecord::new(
                uuid::Uuid::new_v4(),
                SessionKind::Claude,
                t.id,
                Vec::new(),
                "/".into(),
                state,
            )
        };
        let (s, other) = (seat(&t), seat(&t));
        assert_eq!(phone_hand(&t, &s), None, "no hand up");
        t.raised = Some(mesimon_core::board::Raised {
            for_crown: false,
            at: "@1790000000".into(),
            by: format!("agent:{}", s.id),
            reason: "pick a name\u{202e}".into(),
        });
        let hand = phone_hand(&t, &s).expect("its own hand");
        assert_eq!(hand.ms, 1_790_000_000_000);
        assert!(!hand.reason.contains('\u{202e}'), "{:?}", hand.reason);
        assert!(hand.reason.starts_with("pick a name"));
        assert_eq!(phone_hand(&t, &other), None, "another agent's hand");
    }

    pub(super) fn ticket(n: u128, column: &str) -> Ticket {
        Ticket {
            id: ulid::Ulid(n),
            short_key: format!("T-{n}"),
            title: format!("ticket {n}: {}", "a title as long as the crown writes them ".repeat(7)),
            column: column.into(),
            order: format!("a{n:05}"),
            created_at: "@0".into(),
            created_by: "local".into(),
            created_from: None,
            entered_at: None,
            woke_at: None,
            manual_merge: false,
            execution_policy: Default::default(),
            workspace_defaulted: false,
            asks_sent: 0,
            tier: None,
            envelope: None,
            workspace: None,
            import_origin: None,
            raised: None,
            open_hands: Vec::new(),
            closed_hands: Vec::new(),
            previous_column: None,
            picked: None,
            tags: Vec::new(),
            notes: Vec::new(),
            archived: None,
        }
    }

    /// A daemon whose board holds ticket 1 IN PROGRESS, its agent stopped
    /// on a 13 KB plan (T-951's), and tickets 2..=`last` in DONE.
    fn crowded(dir: &std::path::Path, last: u128) -> (Daemon, std::sync::mpsc::Receiver<Msg>) {
        let (mut d, _, rx) = super::super::queued_person_push_tests::daemon(dir);
        d.queued.clear();
        d.board.tickets = std::iter::once(ticket(1, "IN PROGRESS"))
            .chain((2..=last).map(|n| ticket(n, "DONE")))
            .collect();
        let seat = &mut d.board.sessions[0];
        seat.ticket = ulid::Ulid(1);
        seat.state = SessionState::RequiresAction { reason: Reason::Plan };
        let id = seat.id;
        let markdown: String = (0..246)
            .map(|i| format!("- step {i:03}: `crates/x.rs` does one thing of the plan\n"))
            .collect();
        assert!(markdown.len() > 12 * 1024, "{}", markdown.len());
        let content = api::DialogContent::Plan { markdown };
        d.control.dialogs.insert(id, api::Dialog { request: "plan-1".into(), content });
        (d, rx)
    }

    fn board_of(reply: &Reply) -> (&[api::Ticket], u32) {
        let Reply::Board { tickets, omitted, .. } = reply else { panic!("{reply:?}") };
        (tickets, *omitted)
    }

    fn plan_of(t: &api::Ticket) -> Option<(&str, &str)> {
        let dialog = t.agent.as_ref()?.dialog.as_ref()?;
        let api::DialogContent::Plan { markdown } = &dialog.content else { return None };
        Some((dialog.request.as_str(), markdown.as_str()))
    }

    fn offer_permission(d: &mut Daemon, input: serde_json::Value) {
        let now = Instant::now();
        d.control.permissions.insert(
            d.board.sessions[0].id,
            PermissionWait {
                projection: api::Permission {
                    request: "permit".into(),
                    tool: "Bash".into(),
                    input,
                    expires_at: u64::MAX,
                },
                road: PermissionRoad::Codex,
                offered: now,
                deadline: now + Duration::from_secs(60),
                grants: Vec::new(),
            },
        );
    }

    #[test]
    fn live_words_go_before_archived_cards_or_hand_history() {
        let dir = tempfile::tempdir().unwrap();
        let (d, _rx) = crowded(dir.path(), 80);
        let (mut reply, _) = d.shelf_board_snapshot();
        let Reply::Board { tickets, archived, .. } = &mut reply else { panic!("board") };
        archived.push(tickets[1].clone());
        let mut working = tickets[0].agent.clone().unwrap();
        working.state = "working".into();
        working.live = Some("x".repeat(api::LIVE_MAX_BYTES));
        working.doing = Some("compiling".into());
        working.said = Some("one more change".into());
        working.hands.push(api::HandRow {
            id: "closed".into(),
            ms: 1,
            reason: "Please pick a name".into(),
            closed_by: Some("person".into()),
            closed_ms: Some(2),
            setup: false,
            revision: 0,
        });
        for t in &mut tickets[..28] {
            t.agent = Some(working.clone());
        }
        assert!(measure(&reply).unwrap() > BOARD_MAX_BYTES);
        let bytes = d.fit_board(&mut reply, &HashSet::new()).unwrap();
        assert_eq!(Some(bytes), measure(&reply));
        assert!(bytes <= BOARD_WORDS_BUDGET);
        let (tickets, omitted) = board_of(&reply);
        assert_eq!((tickets.len(), omitted), (80, 0));
        for a in tickets.iter().filter_map(|t| t.agent.as_ref()) {
            assert!(a.live.is_none() && a.doing.is_none() && a.said.is_none());
            assert_eq!(a.hands.len(), 1);
        }
        let Reply::Board { archived, .. } = reply else { panic!("board") };
        assert_eq!(archived.len(), 1);
    }

    #[test]
    fn closed_hands_and_duplicate_agent_hands_go_before_dialogs_or_cards() {
        use mesimon_core::person_hand::{author, ClosedHand, OpenHand, MAX_CLOSED};
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _rx) = crowded(dir.path(), 80);
        let template = d.board.sessions[0].clone();
        for n in 2..=12 {
            let mut rec = template.clone();
            rec.id = uuid::Uuid::from_u128(n);
            rec.ticket = ulid::Ulid(n);
            rec.state = SessionState::Idle { stop_reason: StopReason::EndTurn };
            let t = &mut d.board.tickets[n as usize - 1];
            let by = author(rec.id);
            t.open_hands.push(OpenHand {
                details: Default::default(),
                id: "open".into(),
                by: by.clone(),
                at_ms: 100,
                reason: "Still open?".into(),
            });
            t.closed_hands = (0..MAX_CLOSED)
                .map(|i| ClosedHand {
                    hand: OpenHand {
                        details: Default::default(),
                        id: format!("h-{i}"),
                        by: by.clone(),
                        at_ms: i as u64,
                        reason: "Please review this previously closed request. ".repeat(4),
                    },
                    closed_by: "local".into(),
                    closed_ms: i as u64 + 1,
                })
                .collect();
            d.board.sessions.push(rec);
        }
        let (reply, bytes) = d.control_board();
        assert!(bytes.unwrap() <= BOARD_MAX_BYTES);
        let (tickets, omitted) = board_of(&reply);
        assert_eq!((tickets.len(), omitted), (80, 0));
        assert!(plan_of(&tickets[0]).unwrap().1.len() > 12 * 1024);
        let t = &tickets[1];
        assert!(t.detail_omitted);
        assert_eq!(t.hand.as_ref().unwrap().reason, "Still open?");
        let agent = t.agent.as_ref().unwrap();
        assert!(agent.hand.is_none());
        assert_eq!(agent.hands.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(), ["open"]);
        let (Reply::TicketDetail { ticket }, _) = d.control_ticket_detail(&Principal::Local, &t.id)
        else {
            panic!("the open ticket's details")
        };
        assert!(t.detail_stamp.is_some());
        assert_eq!(ticket.detail_stamp, t.detail_stamp);
        assert_eq!(ticket.agent.unwrap().hands.len(), MAX_CLOSED + 1);
        d.board.tickets[1].closed_hands[0].hand.reason.push('!');
        let (changed, _) = d.control_board();
        assert_ne!(board_of(&changed).0[1].detail_stamp, t.detail_stamp);
    }

    #[test]
    fn workspace_details_queue_text_and_permission_input_go_before_dialogs_or_cards() {
        let dir = tempfile::tempdir().unwrap();
        let (d, _rx) = crowded(dir.path(), 80);
        let (mut reply, _) = d.control_board();
        let Reply::Board { tickets, .. } = &mut reply else { panic!("board") };
        let input = serde_json::json!({"command": "a".repeat(32 * 1024), "reason": "test"});
        tickets[0].agent.as_mut().unwrap().permission = Some(api::Permission {
            request: "permission-1".into(),
            tool: "Bash".into(),
            input,
            expires_at: u64::MAX,
        });
        tickets[1].column = "REVIEW".into();
        tickets[1].workspace = Some(api::Workspace {
            kind: "worktree".into(),
            branch: "msmn/T-2-long-running-review".into(),
            state: "ahead".into(),
            ahead: 4,
            detail: Some("Review is waiting".into()),
            ..Default::default()
        });
        tickets[1].queued = Some("𐐀".repeat(6 * 1024));
        tickets[1].queue = Some(api::Queue::default());
        let bytes = d.fit_board(&mut reply, &HashSet::from(["REVIEW"])).unwrap();
        assert_eq!(Some(bytes), measure(&reply));
        assert!(bytes <= BOARD_MAX_BYTES);
        let (tickets, omitted) = board_of(&reply);
        assert_eq!((tickets.len(), omitted), (80, 0));
        let agent = tickets[0].agent.as_ref().unwrap();
        assert!(agent.permission.is_none() && agent.permission_omitted);
        assert!(agent.permission_refusal.is_none(), "the visible plan still answers");
        assert!(plan_of(&tickets[0]).unwrap().1.contains("the plan is cut here"));
        let workspace = tickets[1].workspace.as_ref().unwrap();
        assert_eq!(workspace.state, "ahead");
        assert!(workspace.branch.is_empty() && workspace.detail.is_none() && workspace.ahead == 0);
        assert!(tickets[1].queue.is_some());
        assert!(tickets[1].queued.is_none(), "the receipt needs the complete words");
    }

    #[test]
    fn a_plan_head_can_make_room_for_a_permission() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _rx) = crowded(dir.path(), 80);
        let (_, bytes_without_permission) = d.control_board();
        let added = BOARD_MAX_BYTES - bytes_without_permission.unwrap() + 512;
        offer_permission(&mut d, serde_json::json!({"command": "a".repeat(added)}));
        let (reply, bytes) = d.control_board();
        assert!(bytes.unwrap() <= BOARD_MAX_BYTES);
        let (tickets, omitted) = board_of(&reply);
        assert_eq!((tickets.len(), omitted), (80, 0));
        assert!(plan_of(&tickets[0]).unwrap().1.contains("the plan is cut here"));
        let agent = tickets[0].agent.as_ref().unwrap();
        assert_eq!(
            agent.permission.as_ref().unwrap().input["command"].as_str().unwrap().len(),
            added
        );
        assert!(!agent.permission_omitted);
    }

    #[test]
    fn a_short_permission_stays_when_its_omission_would_grow_the_card() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _rx) = crowded(dir.path(), 300);
        d.control.dialogs.clear();
        offer_permission(&mut d, serde_json::json!({"command": "pwd"}));
        let (reply, bytes) = d.control_board();
        assert!(bytes.unwrap() <= BOARD_MAX_BYTES);
        let (tickets, omitted) = board_of(&reply);
        assert!(omitted > 0);
        let ticket = &tickets[0];
        let agent = ticket.agent.as_ref().unwrap();
        assert_eq!(agent.permission.as_ref().unwrap().request, "permit");
        assert!(!agent.permission_omitted);

        let mut compacted = ticket.clone();
        mark_detail_omitted(&mut compacted);
        omit_permission(compacted.agent.as_mut().unwrap());
        assert!(measure(&compacted).unwrap() > measure(ticket).unwrap());
    }

    #[test]
    fn an_oversized_permission_leaves_workspace_and_hand_history_in_detail() {
        use crate::worktree::{Binding, BindingStatus};
        use mesimon_core::person_hand::{author, ClosedHand, OpenHand};

        let dir = tempfile::tempdir().unwrap();
        let (mut d, _rx) = crowded(dir.path(), 3);
        d.control.dialogs.clear();
        let t = &mut d.board.tickets[0];
        let id = t.id;
        t.closed_hands.push(ClosedHand {
            hand: OpenHand {
                details: Default::default(),
                by: author(d.board.sessions[0].id),
                id: "resolved".into(),
                reason: "Close the loop".into(),
                at_ms: 1,
            },
            closed_by: "person".into(),
            closed_ms: 2,
        });
        d.worktrees.insert(
            id,
            Binding::new(
                dir.path().join("checkout"),
                "msmn/T-1-keep-this-branch".into(),
                String::new(),
                String::new(),
                BindingStatus::Attached,
            ),
        );
        offer_permission(&mut d, serde_json::json!({"command": "a".repeat(BOARD_MAX_BYTES)}));
        let (reply, bytes) = d.control_ticket_detail(&Principal::Local, &id.to_string());
        assert_eq!(bytes, measure(&reply));
        assert!(bytes.unwrap() <= BOARD_MAX_BYTES);
        let Reply::TicketDetail { ticket } = reply else { panic!("detail should fit") };
        assert_eq!(ticket.workspace.unwrap().branch, "msmn/T-1-keep-this-branch");
        let agent = ticket.agent.unwrap();
        assert_eq!(agent.hands[0].id, "resolved");
        assert!(agent.permission.is_none());
        assert!(agent.permission_omitted);
        assert_eq!(agent.permission_refusal.as_deref(), Some(PERMISSION_ON_DEMAND));
    }

    #[test]
    fn t1217_omitting_a_dialog_keeps_working_stopped_and_unprojected_cards() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _rx) = crowded(dir.path(), 100);
        let first = &mut d.board.sessions[0];
        first.state = SessionState::RequiresAction { reason: Reason::Question };
        let content = dialog_content(
            "AskUserQuestion",
            &serde_json::json!({
                "questions":[{"question":"x".repeat(16000), "header":"Q",
                    "options":[{"label":"A","description":""}], "multiSelect":false}]
            }),
        )
        .unwrap();
        d.control.dialogs.insert(first.id, api::Dialog { request: "q".into(), content });
        for n in 2..=100 {
            let mut rec = d.board.sessions[0].clone();
            rec.id = uuid::Uuid::from_u128(n);
            rec.ticket = ulid::Ulid(n);
            rec.state = match n % 3 {
                0 => SessionState::Running,
                1 => SessionState::Exited { reason: mesimon_core::board::ExitReason::Crashed },
                _ => SessionState::RequiresAction { reason: Reason::Question },
            };
            d.board.sessions.push(rec);
        }
        let (reply, bytes) = d.control_board();
        assert!(bytes.unwrap() <= BOARD_MAX_BYTES);
        let (tickets, omitted) = board_of(&reply);
        assert_eq!((tickets.len(), omitted), (100, 0), "omit the dialog, not the other agents");
        assert!(tickets[0].agent.as_ref().unwrap().dialog_omitted);
    }

    #[test]
    fn t1217_a_dialog_left_out_of_the_reply_is_said_and_does_not_block_keys() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _rx) = crowded(dir.path(), 6);
        d.control.dialogs.clear();
        let template = d.board.sessions[0].clone();
        d.board.sessions.clear();
        for n in 1..=6 {
            let mut rec = template.clone();
            rec.id = uuid::Uuid::from_u128(n);
            rec.ticket = ulid::Ulid(n);
            rec.state = SessionState::RequiresAction { reason: Reason::Question };
            let content = dialog_content(
                "AskUserQuestion",
                &serde_json::json!({
                    "questions":[{"question":"x".repeat(12000), "header":"Q",
                    "options":[{"label":"A","description":""}], "multiSelect":false}]
                }),
            )
            .unwrap();
            d.control.dialogs.insert(rec.id, api::Dialog { request: format!("q-{n}"), content });
            d.board.sessions.push(rec);
        }
        let (reply, bytes) = d.control_board();
        assert!(bytes.unwrap() <= BOARD_MAX_BYTES);
        let (tickets, omitted) = board_of(&reply);
        assert_eq!((tickets.len(), omitted), (6, 0));
        assert!(tickets[0].agent.as_ref().unwrap().dialog.is_some(), "keep the dialogs that fit");
        let mut cut = 0;
        for t in tickets {
            let a = t.agent.as_ref().unwrap();
            let id = a.session.parse().unwrap();
            if a.dialog.is_none() {
                cut += 1;
                assert_eq!(serde_json::to_value(a).unwrap()["dialog_omitted"], true);
                assert_eq!(a.card_answers, Some(false));
                assert!(!d.control_answers_here(id), "keys must follow the actual reply");
            } else {
                assert_eq!(a.card_answers, Some(true));
                assert!(d.control_answers_here(id));
            }
        }
        assert!(cut > 0);
        let dropped = tickets.iter().find(|t| t.agent.as_ref().unwrap().dialog_omitted).unwrap();
        let (Reply::TicketDetail { ticket }, bytes) =
            d.control_ticket_detail(&Principal::Local, &dropped.id)
        else {
            panic!("the open ticket's details");
        };
        assert!(bytes.unwrap() <= BOARD_MAX_BYTES);
        let agent = ticket.agent.unwrap();
        let dialog = agent.dialog.unwrap();
        let api::DialogContent::Questions { questions } = dialog.content else {
            panic!("question")
        };
        assert_eq!(questions[0].question.len(), 12000);
        assert_eq!(agent.card_answers, Some(true));
        assert_eq!(d.control.dialogs.len(), 6, "budgeting does not end questions");
    }

    /// This board's case: the cards fit, the 13 KB plan beside them did
    /// not, and every board answer was refused. The plan goes as a short
    /// head marked cut, its request kept, and every ticket is listed.
    #[test]
    fn a_board_past_the_cap_with_a_long_plan_still_lists_every_ticket() {
        let dir = tempfile::tempdir().unwrap();
        let (d, _rx) = crowded(dir.path(), 120);
        let (reply, bytes) = d.control_board();
        let bytes = bytes.unwrap();
        assert!(bytes <= BOARD_MAX_BYTES, "the board answer: {bytes} bytes");
        assert_eq!(measure(&reply), Some(bytes), "the bytes said are the answer's");
        let (tickets, omitted) = board_of(&reply);
        assert_eq!((tickets.len(), omitted), (120, 0), "every ticket, none left out");
        let (request, markdown) = plan_of(&tickets[0]).expect("the plan still rides");
        assert_eq!(request, "plan-1", "an answer still binds to the plan");
        assert!(markdown.starts_with("- step 000:"), "{markdown}");
        assert!(markdown.contains("the plan is cut here"), "{markdown}");
        // The precondition: the plan's usual head would not have fit.
        let mut usual = reply.clone();
        let Reply::Board { tickets, .. } = &mut usual else { unreachable!() };
        let agent = tickets[0].agent.as_mut().unwrap();
        agent.dialog = Some(phone_dialog(d.control.dialogs.values().next().unwrap()));
        assert!(measure(&usual).unwrap() > BOARD_MAX_BYTES, "the usual head fits");
        let (Reply::TicketDetail { ticket }, _) =
            d.control_ticket_detail(&Principal::Local, &board_of(&reply).0[0].id)
        else {
            panic!("the open ticket's details");
        };
        assert_eq!(plan_of(&ticket).unwrap().0, request);
        assert!(plan_of(&ticket).unwrap().1.len() > 12 * 1024);
    }

    #[test]
    fn a_mixed_worktree_board_sends_smaller_cards_and_keeps_more_of_them() {
        use crate::worktree::{Binding, BindingStatus};
        use mesimon_core::board::{NoteMeta, Tag, TagRef, WorkspaceStrategy};

        let dir = tempfile::tempdir().unwrap();
        let (mut d, _rx) = crowded(dir.path(), 84);
        d.control.dialogs.clear();
        let template = d.board.sessions[0].clone();
        d.board.sessions.clear();
        d.board.tags = vec![Tag { group: 1, name: "IMPROVEMENT".into(), color: Some(2) }];
        let mut fill_card = |t: &mut Ticket| {
            let n = t.id.0;
            t.workspace = Some(WorkspaceStrategy::Worktree);
            t.tags.push(TagRef { group: 1, name: "IMPROVEMENT".into() });
            t.notes.push(NoteMeta {
                id: ulid::Ulid(1000 + n),
                name: "Description".into(),
                rev: 1,
                created_at: "@0".into(),
                created_by: "local".into(),
                edited_at: "@0".into(),
                edited_by: "local".into(),
                artifact: None,
            });
            if n <= 24 {
                t.column = "IN PROGRESS".into();
            }
            if n <= 12 {
                let mut agent = template.clone();
                agent.ticket = t.id;
                agent.id = uuid::Uuid::from_u128(n);
                agent.state = SessionState::Running;
                d.board.sessions.push(agent);
            }
            d.worktrees.insert(
                t.id,
                Binding::new(
                    dir.path().join("checkout"),
                    format!("msmn/T-{n}-preserve-the-selected-ticket-after-the-browser-reconnects"),
                    String::new(),
                    String::new(),
                    if n <= 24 { BindingStatus::Attached } else { BindingStatus::Evicted },
                ),
            );
        };
        for t in &mut d.board.tickets {
            fill_card(t);
        }
        let extra: Vec<_> = (85..=240)
            .map(|n| {
                let mut t = ticket(n, "DONE");
                fill_card(&mut t);
                t
            })
            .collect();

        let (usual, usual_bytes) = d.control_board();
        let (cards, omitted) = board_of(&usual);
        assert_eq!((cards.len(), omitted), (84, 0));
        let legacy_row = |t: &Ticket| {
            let row = d.control_ticket_row(t, &d.tier_book(), &[]);
            let mut wire = serde_json::to_value(row).unwrap();
            wire["queued"] = serde_json::Value::Null;
            if let Some(agent) = wire.get_mut("agent") {
                agent["dialog"] = serde_json::Value::Null;
                agent["permission"] = serde_json::Value::Null;
            } else {
                wire["agent"] = serde_json::Value::Null;
            }
            wire
        };
        let legacy_cards: Vec<_> = d.board.tickets.iter().chain(&extra).map(legacy_row).collect();
        let mut legacy = serde_json::to_value(&usual).unwrap();
        legacy["tickets"] = serde_json::json!(&legacy_cards[..84]);
        let legacy_bytes = measure(&legacy).unwrap();
        let usual_bytes = usual_bytes.unwrap();
        eprintln!("84 cards: {legacy_bytes} legacy bytes -> {usual_bytes} bytes");
        assert!(usual_bytes < BOARD_WORDS_BUDGET);
        assert!(legacy_bytes - usual_bytes >= cards.len() * 24, "save the explicit nulls");
        assert!(cards[23].workspace.as_ref().is_some_and(|ws| !ws.branch.is_empty()));
        let finished = &cards[24];
        assert_eq!(finished.workspace.as_ref().unwrap().state, "evicted");
        assert!(finished.workspace.as_ref().unwrap().branch.starts_with("msmn/T-25-"));
        assert!(!finished.detail_omitted);
        let finished_wire = serde_json::to_value(finished).unwrap();
        assert!(finished_wire.get("agent").is_none() && finished_wire.get("queued").is_none());
        let newest_agent = serde_json::to_value(&cards[0]).unwrap();
        assert!(newest_agent["agent"].get("permission").is_none());
        assert!(newest_agent["agent"].get("dialog").is_none());
        let _: api::Ticket = serde_json::from_value(finished_wire).unwrap();
        let _: api::Ticket = serde_json::from_value(legacy_cards[0].clone()).unwrap();

        legacy["tickets"] = serde_json::json!([]);
        let mut old_bytes = measure(&legacy).unwrap();
        let old_capacity = legacy_cards
            .iter()
            .take_while(|card| {
                old_bytes += measure(card).unwrap() + 1;
                old_bytes + OMITTED_ROOM <= ANSWER_MAX_BYTES
            })
            .count();
        d.board.tickets.extend(extra);
        let (large, _) = d.control_board();
        let (kept, omitted) = board_of(&large);
        assert!(omitted > 0);
        let finished = &kept[24];
        assert!(finished.detail_omitted);
        assert!(finished.workspace.as_ref().unwrap().branch.is_empty());
        let (Reply::TicketDetail { ticket }, _) =
            d.control_ticket_detail(&Principal::Local, &finished.id)
        else {
            panic!("the open ticket's details")
        };
        assert_eq!(ticket.detail_stamp, finished.detail_stamp);
        assert!(ticket.workspace.unwrap().branch.starts_with("msmn/T-25-"));
        eprintln!("240 cards: {old_capacity} fit under the old cap, {} fit now", kept.len());
        assert!(kept.len() * 100 >= old_capacity * 150, "keep at least 50% more");
    }

    /// A board whose cards alone pass the cap goes without the end of its
    /// board order, the agent's card kept, and says how many it left out.
    #[test]
    fn a_board_whose_cards_pass_the_cap_leaves_out_its_tail_and_counts_it() {
        let dir = tempfile::tempdir().unwrap();
        let (d, _rx) = crowded(dir.path(), 300);
        let (reply, bytes) = d.control_board();
        let bytes = bytes.unwrap();
        assert!(bytes <= BOARD_MAX_BYTES, "the board answer: {bytes} bytes");
        let (tickets, omitted) = board_of(&reply);
        assert!(omitted > 0, "nothing left out");
        assert_eq!(tickets.len() + omitted as usize, 300, "every ticket listed or counted");
        let keys: Vec<_> = tickets.iter().map(|t| t.key.clone()).collect();
        let order: Vec<_> = (1..=tickets.len()).map(|n| format!("T-{n}")).collect();
        assert_eq!(keys, order, "the board order's head, the tail left out");
        assert!(tickets[0].agent.as_ref().unwrap().dialog_omitted);
        assert!(plan_of(&tickets[0]).is_none(), "even the plan head goes before a card");
        assert!(BOARD_MAX_BYTES - bytes < 2 * 1024, "{bytes} bytes: more left out than needed");
    }

    #[test]
    fn a_board_near_the_cap_fits_the_sealed_live_and_shelf_envelopes() {
        use mesimon_team::crypto::{DeviceKeys, MAX_RECORD_BYTES};
        let dir = tempfile::tempdir().unwrap();
        let (d, _rx) = crowded(dir.path(), 300);
        let (reply, bytes) = d.control_board();
        assert!(bytes.unwrap() > BOARD_MAX_BYTES - 1024);

        let host = DeviceKeys::generate();
        let browser = DeviceKeys::generate();
        let board = BoardId::random();
        let grant = BoardId::random();
        let (mut channel, welcome) = Channel::host(
            board,
            grant,
            ObjectId::random(),
            browser.public(),
            &host,
            serde_json::json!({}),
            ObjectId::random(),
        )
        .unwrap();
        let (mut remote, _) = Channel::client(&welcome, &browser).unwrap();
        let answer = serde_json::to_value(Answer { id: u64::MAX, reply }).unwrap();
        let record = channel.seal(&host, answer.clone()).unwrap();
        assert_eq!(remote.open(&record).unwrap(), answer);
        assert!(record.ciphertext.len() < MAX_RECORD_BYTES);
        let live = Wire::Packet { peer: "a".repeat(64), record };
        let live_bytes = measure(&live).unwrap();
        assert!(live_bytes < control::MAX_BYTES);

        let (reply, _) = d.shelf_board_snapshot();
        let held = api::Shelved::Board { board: reply };
        let item = serde_json::to_value(api::ShelfItem { at: u64::MAX, held }).unwrap();
        let plain_bytes = measure(&item).unwrap();
        assert!(plain_bytes <= control::SHELF_PLAIN_BYTES);
        let slot = control::shelf_slot(grant, "board");
        let envelope =
            control::seal_shelf(board, grant, slot, &host, &browser.public(), item.clone())
                .unwrap();
        assert_eq!(
            control::open_shelf(board, grant, &envelope, &browser, &host.public()).unwrap(),
            item
        );
        let shelf_bytes = measure(&envelope).unwrap();
        assert!(shelf_bytes <= control::SHELF_BYTES);
        let frame = Wire::Shelve {
            device: browser.id(),
            keep: vec![slot; control::SHELF_SLOTS],
            item: Some(Box::new(envelope)),
        };
        let frame_bytes = measure(&frame).unwrap();
        assert!(frame_bytes < control::MAX_BYTES);
        eprintln!("near cap: live {live_bytes} B, shelf plaintext {plain_bytes} B, envelope {shelf_bytes} B, frame {frame_bytes} B");
    }
}

/// T-1182: the phone's `crown` is the desk's `^o`, the owner's alone.
#[cfg(test)]
mod crown_tests {
    use super::*;

    #[test]
    fn a_phone_crowns_a_ticket_as_the_desk_does() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _rx) = super::super::queued_person_push_tests::daemon(dir.path());
        d.queued.clear();
        let (a, b, c) = (ulid::Ulid(1), ulid::Ulid(2), ulid::Ulid(3));
        let worker = super::super::queued_person_push_tests::worker_ticket;
        d.board.tickets =
            vec![worker(a, "TODO", "a"), worker(b, "TODO", "b"), worker(c, "TODO", "c")];
        let phone = Principal::Paired { device: "d".into(), grant: "g".into() };
        let edited = |reply: Reply, id: ulid::Ulid| {
            assert!(matches!(&reply, Reply::Edited { ticket } if *ticket == id.to_string()))
        };

        edited(d.control_crown(&phone, &a.to_string(), true), a);
        assert_eq!(d.board.crown, Some(a));
        // A stale page's off on a ticket that no longer wears it is nothing.
        edited(d.control_crown(&phone, &b.to_string(), false), b);
        assert_eq!(d.board.crown, Some(a));
        // One crown per board: crowning b takes it from a.
        edited(d.control_crown(&phone, &b.to_string(), true), b);
        assert_eq!(d.board.crown, Some(b));

        // Nobody but the owner crowns, though an agent may edit a ticket.
        let agent = Principal::Agent { session: d.board.sessions[0].id };
        let Reply::Rejected { message } = d.control_crown(&agent, &a.to_string(), true) else {
            panic!("an agent crowned a ticket")
        };
        assert!(message.starts_with("denied: only the owner crowns"), "{message}");
        assert_eq!(d.board.crown, Some(b));

        // The desk's gate: an agent the crown started holds its ticket.
        d.board.sessions[0].ticket = c;
        d.board.sessions[0].started_by = Some(b);
        let Reply::Rejected { message } = d.control_crown(&phone, &c.to_string(), true) else {
            panic!("a crown-started ticket was crowned")
        };
        assert!(message.contains("started by the crown"), "{message}");
        assert_eq!(d.board.crown, Some(b));

        edited(d.control_crown(&phone, &b.to_string(), false), b);
        assert_eq!(d.board.crown, None);
        let Reply::Rejected { message } = d.control_crown(&phone, "nope", true) else {
            panic!("no ticket was crowned")
        };
        assert_eq!(message, "ticket unavailable");
    }

    /// T-1613: a joined board's phone reads the board's shared title, never
    /// its synthetic root's hex, is told what it cannot do, and its crown is
    /// refused as its workspace is: no sessions run here.
    #[test]
    fn a_joined_board_names_its_title_and_refuses_the_crown() {
        use crate::team::state::TeamState;
        use mesimon_team::wire::Role;
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _rx) = super::super::queued_person_push_tests::daemon(dir.path());
        d.queued.clear();
        let a = ulid::Ulid(1);
        d.board.tickets =
            vec![super::super::queued_person_push_tests::worker_ticket(a, "TODO", "a")];
        let board = |d: &Daemon| {
            let (Reply::Board { title, read_only, content_only, .. }, _) = d.control_board() else {
                panic!("board")
            };
            (title, read_only, content_only)
        };
        let (own, read_only, content_only) = board(&d);
        assert!(!read_only && !content_only, "a board of its own is whole");
        let mut state = TeamState::new(
            mesimon_team::crypto::BoardId::random(),
            Role::Contributor,
            true,
            "Amit".into(),
        );
        state.title = Some("Shared plans".into());
        *d.team_state_for_test() = Some(state);
        assert_ne!(own, "Shared plans");
        assert_eq!(board(&d), ("Shared plans".into(), false, true));

        let phone = Principal::Paired { device: "d".into(), grant: "g".into() };
        let Reply::Rejected { message } = d.control_crown(&phone, &a.to_string(), true) else {
            panic!("a joined board's ticket was crowned")
        };
        assert_eq!(message, "this board has no repository on this machine");
        assert_eq!(d.board.crown, None);

        let state = d.team_state_for_test().as_mut().unwrap();
        state.role = Role::Viewer.word().into();
        state.title = None;
        assert_eq!(board(&d), ("Amit's board".into(), true, true));
    }
}

#[cfg(test)]
mod keys_resume_tests {
    mod phase1_contract;

    use super::*;
    use mesimon_core::board::ExitReason;

    fn phone() -> Principal {
        Principal::Paired { device: "d".into(), grant: "g".into() }
    }
    fn refusal(reply: Reply) -> String {
        match reply {
            Reply::Rejected { message } => message,
            other => panic!("not refused: {other:?}"),
        }
    }
    /// A daemon with nothing queued, on a temporary dir that goes with the
    /// test whether or not it passed, and its one agent session's ticket
    /// and id. `listed` puts that ticket on the board, where a phone's
    /// fitted reply reads it.
    fn bed(
        listed: bool,
    ) -> (tempfile::TempDir, Daemon, std::sync::mpsc::Receiver<Msg>, ulid::Ulid, uuid::Uuid) {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, rx) = super::super::queued_person_push_tests::daemon(dir.path());
        d.queued.clear();
        let (ticket, id) = (d.board.sessions[0].ticket, d.board.sessions[0].id);
        if listed {
            let worker = super::super::queued_person_push_tests::worker_ticket;
            d.board.tickets = vec![worker(ticket, "TODO", "a")];
        }
        (dir, d, rx, ticket, id)
    }

    /// T-1208: the key bar reaches the agent session the card names and
    /// nothing else: not another ticket's, not a shell, not a dead pane,
    /// never for an agent; one key or one line, scrubbed and capped. The
    /// test's tmux socket listens to nothing, so a press that passed every
    /// gate is refused by tmux alone.
    #[test]
    fn a_phone_s_keys_reach_only_the_ticket_s_agent_pane() {
        let (_dir, mut d, _rx, t, id) = bed(false);
        let (ticket, session) = (t.to_string(), id.to_string());
        let key = Some(api::PaneKey::Tab);
        let gone = "the agent's pane is not open; open the ticket again";

        assert_eq!(
            refusal(d.control_keys(&phone(), &ticket, &session, key, None)),
            "the pane did not take it"
        );
        let typed = Some("yes".to_string());
        assert_eq!(
            refusal(d.control_keys(&phone(), &ticket, &session, None, typed)),
            "the pane did not take it"
        );
        assert_eq!(
            refusal(d.control_keys(&phone(), &ticket, &session, None, None)),
            "send one key or one line"
        );
        let both = Some("x".to_string());
        assert_eq!(
            refusal(d.control_keys(&phone(), &ticket, &session, key, both)),
            "send one key or one line"
        );
        let bell = Some("\u{7}\u{1b}".to_string());
        assert_eq!(
            refusal(d.control_keys(&phone(), &ticket, &session, None, bell)),
            "nothing to type"
        );
        let long = Some("a".repeat(api::KEYS_TEXT_MAX_BYTES + 1));
        assert_eq!(
            refusal(d.control_keys(&phone(), &ticket, &session, None, long)),
            "too long for one line"
        );

        let agent = Principal::Agent { session: id };
        let denied = refusal(d.control_keys(&agent, &ticket, &session, key, None));
        assert!(denied.starts_with("denied:"), "{denied}");

        let elsewhere = ulid::Ulid::new().to_string();
        assert_eq!(refusal(d.control_keys(&phone(), &elsewhere, &session, key, None)), gone);
        let stranger = uuid::Uuid::new_v4().to_string();
        assert_eq!(refusal(d.control_keys(&phone(), &ticket, &stranger, key, None)), gone);

        d.board.sessions[0].kind = SessionKind::Bash;
        assert_eq!(refusal(d.control_keys(&phone(), &ticket, &session, key, None)), gone);
        d.board.sessions[0].kind = SessionKind::Claude;
        d.board.sessions[0].set_state(SessionState::Exited { reason: ExitReason::Crashed });
        assert_eq!(refusal(d.control_keys(&phone(), &ticket, &session, key, None)), gone);
    }

    /// A permission card for `id`, live or past its deadline.
    fn permission_card(d: &mut Daemon, id: uuid::Uuid, live: bool) {
        let now = Instant::now();
        let deadline = if live {
            now + Duration::from_secs(60)
        } else {
            now.checked_sub(Duration::from_secs(1)).unwrap_or(now)
        };
        d.control.permissions.insert(
            id,
            PermissionWait {
                projection: api::Permission {
                    request: "r1".into(),
                    tool: "Bash".into(),
                    input: serde_json::json!({"command": "ls"}),
                    expires_at: 0,
                },
                road: PermissionRoad::Codex,
                offered: now,
                deadline,
                grants: Vec::new(),
            },
        );
    }

    /// T-1218, the person's decision on item 1: the keys are refused at a
    /// dialog only while the phone answers it on a card right now; a dialog
    /// with no card, a card expired, and a session read as `Unknown` take
    /// them, so a stuck agent can be got going from the phone.
    #[test]
    fn a_phone_s_keys_wait_only_for_a_card_it_can_answer() {
        use mesimon_core::board::{Reason, UnknownReason};
        // The guard now reads the fitted board reply: its ticket must
        // actually be on that board, as it is on the phone.
        let (_dir, mut d, _rx, t, id) = bed(true);
        let (ticket, session) = (t.to_string(), id.to_string());
        let tab = Some(api::PaneKey::Tab);
        let digit = || Some("2".to_string());
        let card = "the agent waits on you: answer it on its card";
        let went = "the pane did not take it";

        d.board.sessions[0].set_state(SessionState::RequiresAction { reason: Reason::Permission });
        permission_card(&mut d, id, true);
        for press in [tab, Some(api::PaneKey::Enter)] {
            assert_eq!(refusal(d.control_keys(&phone(), &ticket, &session, press, None)), card);
        }
        assert_eq!(refusal(d.control_keys(&phone(), &ticket, &session, None, digit())), card);
        // The card's remote request expired: its buttons are off, and the
        // keys are the phone's one way left.
        permission_card(&mut d, id, false);
        assert_eq!(refusal(d.control_keys(&phone(), &ticket, &session, tab, None)), went);
        // A permission the phone never got a card for.
        d.control.permissions.clear();
        assert_eq!(refusal(d.control_keys(&phone(), &ticket, &session, None, digit())), went);
        // A dialog the phone has no card for: a resume-from-summary dialog.
        d.board.sessions[0]
            .set_state(SessionState::RequiresAction { reason: Reason::ResumeDialog });
        assert_eq!(refusal(d.control_keys(&phone(), &ticket, &session, tab, None)), went);
        // A plan card answers here; the same state with no card does not.
        d.board.sessions[0].set_state(SessionState::RequiresAction { reason: Reason::Plan });
        let plan = api::DialogContent::Plan { markdown: "p".into() };
        d.control.dialogs.insert(id, api::Dialog { request: "p1".into(), content: plan });
        assert_eq!(refusal(d.control_keys(&phone(), &ticket, &session, tab, None)), card);
        d.control.dialogs.clear();
        assert_eq!(refusal(d.control_keys(&phone(), &ticket, &session, tab, None)), went);
        // A session the daemon cannot read.
        d.board.sessions[0]
            .set_state(SessionState::Unknown { reason: UnknownReason::ObservationLost });
        assert_eq!(refusal(d.control_keys(&phone(), &ticket, &session, tab, None)), went);
    }

    /// T-1218: after an Escape, no other key or line goes into that pane
    /// until `ESCAPE_QUIET` has passed, so Escape and `[Z` never arrive as
    /// Shift+Tab; another pane is not held, and the Escape itself (Stop on
    /// a working turn) goes as before.
    #[test]
    fn an_escape_holds_the_pane_s_next_key_for_a_moment() {
        let (_dir, mut d, _rx, t, id) = bed(false);
        let (ticket, session) = (t.to_string(), id.to_string());
        let esc = Some(api::PaneKey::Escape);
        let went = "the pane did not take it";
        let quiet = "an Escape just went in: send the next key in a moment";

        d.board.sessions[0].set_state(SessionState::Running);
        assert_eq!(refusal(d.control_keys(&phone(), &ticket, &session, esc, None)), went);
        let combo = Some("[Z".to_string());
        assert_eq!(refusal(d.control_keys(&phone(), &ticket, &session, None, combo)), quiet);
        let tab = Some(api::PaneKey::Tab);
        assert_eq!(refusal(d.control_keys(&phone(), &ticket, &session, tab, None)), quiet);
        assert_eq!(refusal(d.control_keys(&phone(), &ticket, &session, esc, None)), quiet);
        // Another pane's Escape is its own.
        d.control.escaped.clear();
        d.control.escaped.insert(uuid::Uuid::new_v4(), Instant::now());
        assert_eq!(refusal(d.control_keys(&phone(), &ticket, &session, tab, None)), went);
        // Once the window has passed, the next key goes.
        let past = Instant::now().checked_sub(ESCAPE_QUIET).unwrap();
        d.control.escaped.insert(id, past);
        let line = Some("[Z".to_string());
        assert_eq!(refusal(d.control_keys(&phone(), &ticket, &session, None, line)), went);
    }

    fn pair_phone(d: &mut Daemon) -> (BoardId, DeviceId) {
        let (grant, keys) = pair_phone_keys(d);
        (grant, keys.id())
    }

    fn pair_phone_keys(d: &mut Daemon) -> (BoardId, mesimon_team::crypto::DeviceKeys) {
        use crate::team::device::DeviceFile;
        // A phone paired to this board, online.
        let keys = mesimon_team::crypto::DeviceKeys::generate();
        let (grant, device) = (BoardId::random(), keys.id());
        let credential = mesimon_team::wire::Credential::generate();
        d.control.identity = Some(hex::encode(&credential.hash()));
        let relay = mesimon_team::relay::RelayEndpoint::parse("relay.example:9000").unwrap();
        d.team.device = Some(DeviceFile {
            credential: Some(credential),
            ..DeviceFile::fresh("host".into(), relay)
        });
        let host = mesimon_team::crypto::DeviceKeys::generate();
        d.control.stored = Some(Stored {
            schema: 1,
            board: BoardId::random(),
            host: host.id(),
            grants: vec![Grant {
                revocation_gen: 0,
                seen: Default::default(),
                id: grant,
                device,
                public: keys.public(),
                name: "p".into(),
                paired_ms: 0,
            }],
            filed: Vec::new(),
            noted: Vec::new(),
            shelf_off: false,
            seat: SeatCache::default(),
            confirmed_team: None,
        });
        d.control.online = true;
        d.control.keys = Some(host);
        d.control_peer("p".into(), device, "p".into(), keys.public(), None, ObjectId::random());
        (grant, keys)
    }

    #[test]
    fn a_task_notification_keeps_the_tool_approval_until_the_phone_answers() {
        use crate::server::queued_person_push_tests::prompt_frame;
        for road in [Road::Hooks, Road::Mod] {
            let (_dir, mut d, _rx, ticket, id) = bed(true);
            d.board.sessions[0].road = road;
            let (grant, device) = pair_phone(&mut d);
            let by = Principal::Paired { device: device.to_hex(), grant: grant.to_hex() };
            let frame = HookFrame {
                event: "PermissionRequest".into(),
                payload: serde_json::json!({"hook_event_name":"PermissionRequest", "session_id":id,
                    "tool_name":"Bash", "tool_input":{"command":"ls"}}),
                ..prompt_frame(id, road, "")
            };
            d.on_hook(frame.clone());
            let (host, mut hook) = UnixStream::pair().unwrap();
            d.control_permission_wait(frame.clone(), host);
            let request = d.control_permission_of(id).unwrap().request.clone();
            let notice =
                prompt_frame(id, road, "<task-notification>build finished</task-notification>");
            d.on_hook(notice.clone());
            let at = now_ms() + attention::SETTLE_MS + 1;
            if let Some(change) = d.machines.get_mut(&id).unwrap().tick(at) {
                d.apply_change(id, &change, None, None);
            }
            let view = d.agent_ticket_view(ticket).unwrap();
            assert_eq!(view.state.unwrap().state, "needs-you", "{road:?} after settle");
            assert_eq!(view.needs_you.unwrap().reason, "permission");
            assert_eq!(d.control_permission_of(id).unwrap().request, request);
            let answer = |d: &mut Daemon, command| {
                d.control_permission_answer(
                    &by,
                    "p",
                    command,
                    &ticket.to_string(),
                    &id.to_string(),
                    &request,
                    api::PermissionDecision::Allow,
                )
            };
            assert!(
                matches!(answer(&mut d, 1), Reply::Delivery { status, .. } if status == "decision_sent")
            );
            assert!(matches!(answer(&mut d, 2), Reply::Rejected { .. }));
            let decision: api::PermissionDecision = serde_json::from_reader(&mut hook).unwrap();
            assert_eq!(decision, api::PermissionDecision::Allow);

            d.on_hook(HookFrame { event: "PostToolUse".into(), ..frame });
            let pending = d.machines[&id].view().pending.unwrap();
            d.on_hook(notice);
            assert_eq!(d.machines[&id].view().pending.as_ref(), Some(&pending));
            assert_eq!(
                d.machines.get_mut(&id).unwrap().tick(pending.deadline).unwrap().to,
                SessionState::Running
            );
        }
    }

    /// T-1227: a Codex approval the board cannot bind exactly is no card,
    /// so the Terminal tab's keys answer it; one it can is a card, and the
    /// keys wait for it; a card whose walk is refused on a screen it cannot
    /// bind ends at once, its receipt saying why, and the keys go in.
    #[test]
    fn an_unbindable_codex_approval_is_no_card_and_a_refused_walk_ends_one() {
        use crate::agents::codex::{Ask, AskKind};
        use mesimon_core::board::Reason;
        let (_dir, mut d, _rx, t, id) = bed(true);
        let (ticket, session) = (t.to_string(), id.to_string());
        d.board.sessions[0].kind = SessionKind::Codex;
        d.board.sessions[0].set_state(SessionState::RequiresAction { reason: Reason::Permission });
        let (grant, device) = pair_phone(&mut d);
        let ask = |n: &str, command: &str| Ask {
            id: n.into(),
            kind: AskKind::Approval {
                what: "command".into(),
                command: Some(command.into()),
                cwd: Some("/w".into()),
                reason: None,
                decisions: Vec::new(),
            },
        };
        let tab = Some(api::PaneKey::Tab);
        let (went, card) =
            ("the pane did not take it", "the agent waits on you: answer it on its card");

        // Round 3: a command outside printable ASCII is no card either.
        d.control_codex_ask(id, Some(&ask("\"0\"", "/bin/zsh -lc 'echo caf\u{e9}'")), None);
        assert!(d.control.permissions.is_empty(), "a non-ASCII command is no card");
        assert!(!d.control_answers_here(id));

        d.control_codex_ask(id, Some(&ask("\"1\"", "/bin/zsh -lc 'echo safe\nrm -rf x'")), None);
        assert!(d.control.permissions.is_empty(), "an unbindable request is no card");
        assert!(!d.control_answers_here(id));
        assert_eq!(refusal(d.control_keys(&phone(), &ticket, &session, tab, None)), went);

        d.control_codex_ask(id, Some(&ask("\"2\"", "/bin/zsh -lc ls")), None);
        assert!(d.control.permissions.contains_key(&id), "a bindable request is a card");
        assert!(d.control_answers_here(id));
        assert_eq!(refusal(d.control_keys(&phone(), &ticket, &session, tab, None)), card);

        // The phone's Approve walks a screen it cannot bind (no pane here,
        // so an empty capture): no key, the card ends, the keys go in.
        d.control.dialog_deliveries.insert(
            id,
            DialogDelivery::new(
                Deliverer::Phone { grant, device, command: 7 },
                t,
                "\"2\"".into(),
                DeliveryAnswer::Approval { allow: true },
                ONE_WALK,
            ),
        );
        d.control_deliver_dialogs();
        assert!(!d.control.dialog_deliveries.contains_key(&id));
        assert!(d.control.permissions.is_empty(), "a refused walk ends the card");
        let Some(Reply::Delivery { status, reason, .. }) =
            d.control.receipts.get(&grant).and_then(|r| r.get(&7))
        else {
            panic!("a receipt")
        };
        assert_eq!((status.as_str(), reason.as_deref()), ("unknown", Some("shape_unrecognised")));
        assert!(!d.control_answers_here(id));
        assert_eq!(refusal(d.control_keys(&phone(), &ticket, &session, tab, None)), went);
        // The next snapshot of the same request does not offer it again.
        d.control_codex_ask(id, Some(&ask("\"2\"", "/bin/zsh -lc ls")), None);
        assert!(d.control.permissions.is_empty());
    }

    #[test]
    fn claude_phone_plan_accept_honours_shared_checkout_and_passes_idle_or_worktree() {
        use mesimon_core::board::{Reason, StopReason};
        let (_dir, mut d, _rx, t_a, id_a) = bed(true);
        let shared_cwd = d.board.sessions[0].cwd.clone();
        let (grant, device) = pair_phone(&mut d);
        let by = Principal::Paired { device: device.to_hex(), grant: grant.to_hex() };

        let worker = super::super::queued_person_push_tests::worker_ticket;
        let t_b = ulid::Ulid::new();
        let id_b = uuid::Uuid::new_v4();
        let mut ticket_b = worker(t_b, "TODO", "b");
        ticket_b.short_key = "T-2".into();
        let t_wt = ulid::Ulid::new();
        let id_wt = uuid::Uuid::new_v4();
        let mut ticket_wt = worker(t_wt, "TODO", "c");
        ticket_wt.short_key = "T-3".into();
        d.board.tickets.push(ticket_b);
        d.board.tickets.push(ticket_wt);

        d.board.sessions[0].set_state(SessionState::RequiresAction { reason: Reason::Plan });
        d.board.sessions.push(SessionRecord::new(
            id_b,
            SessionKind::Claude,
            t_b,
            vec!["claude".into()],
            shared_cwd.clone(),
            SessionState::Running,
        ));
        d.board.sessions.push(SessionRecord::new(
            id_wt,
            SessionKind::Claude,
            t_wt,
            vec!["claude".into()],
            format!("{shared_cwd}-worktree-t3"),
            SessionState::RequiresAction { reason: Reason::Plan },
        ));
        for (sid, req) in [(id_a, "plan-a"), (id_b, "plan-b"), (id_wt, "plan-wt")] {
            d.control.dialogs.insert(
                sid,
                api::Dialog {
                    request: req.into(),
                    content: api::DialogContent::Plan { markdown: "# Plan".into() },
                },
            );
        }

        let answer = |d: &mut Daemon, cmd: u64, t: ulid::Ulid, sid: uuid::Uuid, req: &str, resp| {
            d.control_dialog_answer(
                &by,
                grant,
                device,
                cmd,
                &t.to_string(),
                &sid.to_string(),
                req,
                resp,
            )
        };

        // 1. Shared checkout held by a running sibling, unresolved sibling, or in-flight
        //    `plan_accept` refuses Claude plan accept from the phone.
        assert_eq!(
            refusal(answer(&mut d, 1, t_a, id_a, "plan-a", api::DialogAnswer::Accept)),
            "another agent holds this checkout"
        );
        assert!(d.control.dialog_deliveries.is_empty());

        d.board.sessions[1].set_state(SessionState::unknown());
        assert_eq!(
            refusal(answer(&mut d, 2, t_a, id_a, "plan-a", api::DialogAnswer::Accept)),
            "another agent holds this checkout"
        );

        d.board.sessions[1].set_state(SessionState::RequiresAction { reason: Reason::Plan });
        d.plan_accept.insert(id_b, now_ms() + PLAN_ACCEPT_CONFIRM_MS);
        assert_eq!(
            refusal(answer(&mut d, 3, t_a, id_a, "plan-a", api::DialogAnswer::Accept)),
            "another agent holds this checkout"
        );
        d.plan_accept.clear();

        // 2. Worktree ticket on its own cwd passes even while shared_cwd has a running agent;
        //    rejecting a plan on shared_cwd also passes since it starts no edits.
        d.board.sessions[1].set_state(SessionState::Running);
        assert!(matches!(
            answer(&mut d, 4, t_wt, id_wt, "plan-wt", api::DialogAnswer::Accept),
            Reply::Delivery { status, .. } if status == "awaiting_delivery"
        ));
        d.control.dialog_deliveries.remove(&id_wt);
        assert!(matches!(
            answer(&mut d, 5, t_a, id_a, "plan-a", api::DialogAnswer::Reject),
            Reply::Delivery { status, .. } if status == "awaiting_delivery"
        ));
        d.control.dialog_deliveries.remove(&id_a);

        // 3. Idle or plan-waiting sibling on shared_cwd passes entry, and a queued phone
        //    plan accept blocks a concurrent second accept on the same shared checkout.
        d.board.sessions[1].set_state(SessionState::Idle { stop_reason: StopReason::EndTurn });
        assert!(matches!(
            answer(&mut d, 6, t_a, id_a, "plan-a", api::DialogAnswer::Accept),
            Reply::Delivery { status, .. } if status == "awaiting_delivery"
        ));
        d.board.sessions[1].set_state(SessionState::RequiresAction { reason: Reason::Plan });
        assert_eq!(
            refusal(answer(&mut d, 7, t_b, id_b, "plan-b", api::DialogAnswer::Accept)),
            "another agent holds this checkout"
        );

        // 4. If a sibling starts running before the step executes, `control_deliver_dialogs`
        //    refuses without pressing Enter and keeps the plan card standing for retry.
        d.board.sessions[1].set_state(SessionState::Running);
        d.control_deliver_dialogs();
        assert!(!d.control.dialog_deliveries.contains_key(&id_a));
        assert!(!d.plan_accept.contains_key(&id_a));
        assert!(d.control.dialogs.contains_key(&id_a), "plan card stays standing on checkout hold");
        let Some(Reply::Delivery { status, reason, .. }) =
            d.control.receipts.get(&grant).and_then(|r| r.get(&6))
        else {
            panic!("expected receipt for command 6")
        };
        assert_eq!(
            (status.as_str(), reason.as_deref()),
            ("unknown", Some("another agent holds this checkout"))
        );

        // 5. Once the checkout is quiet and Enter succeeds, `submit_dialog_enter` records
        //    `plan_accept`, holding `accept_holders(&shared_cwd)` against other accepts.
        d.board.sessions[1].set_state(SessionState::RequiresAction { reason: Reason::Plan });
        let sid_a = d.board.sessions[0].sid16();
        assert_eq!(
            d.submit_dialog_enter(id_a, &sid_a, true, |_, _| Err("gone")),
            Err("pane_unreachable")
        );
        assert!(!d.plan_accept.contains_key(&id_a));
        assert_eq!(d.submit_dialog_enter(id_a, &sid_a, true, |_, _| Ok::<(), &str>(())), Ok(true));
        assert!(d.plan_accept.contains_key(&id_a));
        assert_eq!(d.accept_holders(&shared_cwd), vec![t_a]);
        assert_eq!(
            refusal(answer(&mut d, 8, t_b, id_b, "plan-b", api::DialogAnswer::Accept)),
            "another agent holds this checkout"
        );
        assert_eq!(
            refusal(answer(&mut d, 9, t_a, id_a, "plan-a", api::DialogAnswer::Accept)),
            "input is already pending"
        );
    }

    /// T-1218 round 2: the board tells the page whether its card answers
    /// the dialog, by the host's own per-provider test, and the keys wait
    /// exactly there: a two-question batch is a card on a Claude seat and
    /// the pane's alone on a Codex one, where the keys go in.
    #[test]
    fn the_board_says_whether_the_card_answers_and_the_keys_follow_it() {
        use mesimon_core::board::Reason;
        let (_dir, mut d, _rx, t, id) = bed(true);
        let (ticket, session) = (t.to_string(), id.to_string());
        let ask = |q: &str| api::Question {
            question: q.into(),
            header: "H".into(),
            options: vec![api::QuestionOption { label: "Yes".into(), description: String::new() }],
            multi_select: false,
        };
        let batch = api::DialogContent::Questions { questions: vec![ask("Size?"), ask("Colour?")] };
        d.control.dialogs.insert(id, api::Dialog { request: "q1".into(), content: batch });
        d.board.sessions[0].set_state(SessionState::RequiresAction { reason: Reason::Question });
        let says = |d: &Daemon| {
            let (Reply::Board { tickets, .. }, _) = d.control_board() else { panic!("board") };
            tickets[0].agent.as_ref().and_then(|a| a.card_answers)
        };
        let tab = Some(api::PaneKey::Tab);

        assert_eq!(says(&d), Some(true));
        assert_eq!(
            refusal(d.control_keys(&phone(), &ticket, &session, tab, None)),
            "the agent waits on you: answer it on its card"
        );
        d.board.sessions[0].kind = SessionKind::Codex;
        assert_eq!(says(&d), Some(false), "a Codex batch is the pane's");
        assert_eq!(
            refusal(d.control_keys(&phone(), &ticket, &session, tab, None)),
            "the pane did not take it"
        );
        // With no dialog drawn the board says nothing.
        d.control.dialogs.clear();
        assert_eq!(says(&d), None);
    }

    /// T-1218 round 2: the Escape's window runs from when tmux answered,
    /// not from before it ran: a tmux call that takes a while does not
    /// spend the window, so the next key still waits it out behind the
    /// Escape's delivery. Here tmux's server holds the call 300 ms.
    #[test]
    fn an_escape_s_window_runs_from_when_tmux_answered() {
        let (dir, mut d, _rx, t, id) = bed(false);
        let (ticket, session) = (t.to_string(), id.to_string());
        let hold = Duration::from_millis(300);
        let sock = dir.path().join("tmux.sock");
        let _ = std::fs::remove_file(&sock);
        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let server = std::thread::spawn(move || {
            let (conn, _) = listener.accept().unwrap();
            std::thread::sleep(hold);
            drop(conn);
        });
        let before = Instant::now();
        let esc = Some(api::PaneKey::Escape);
        assert_eq!(
            refusal(d.control_keys(&phone(), &ticket, &session, esc, None)),
            "the pane did not take it"
        );
        server.join().unwrap();
        let mark = d.control.escaped[&id];
        assert!(mark.duration_since(before) >= hold, "marked {:?} in", mark.duration_since(before));
    }

    /// T-1218: no key goes in beside input the daemon owes the pane on any
    /// road: an `owed` entry (parked words, a fill, an Enter to press, a
    /// steer, a paste awaiting its ack), a Codex submit not yet seen taken,
    /// or a start still on its way.
    #[test]
    fn a_phone_s_keys_wait_for_input_the_daemon_owes_the_pane() {
        let (_dir, mut d, _rx, t, id) = bed(false);
        let (ticket, session) = (t.to_string(), id.to_string());
        let tab = Some(api::PaneKey::Tab);
        let went = "the pane did not take it";
        let owed = "words are still going in to the agent: send keys once they are in";

        assert_eq!(refusal(d.control_keys(&phone(), &ticket, &session, tab, None)), went);
        d.owed.insert(id, super::super::Owed::pasted(t, super::super::Ack::PROMPT, now_ms()));
        assert_eq!(refusal(d.control_keys(&phone(), &ticket, &session, tab, None)), owed);
        let line = Some("y".to_string());
        assert_eq!(refusal(d.control_keys(&phone(), &ticket, &session, None, line)), owed);
        d.owed.clear();
        d.board.sessions[0].pending_submit = true;
        assert_eq!(refusal(d.control_keys(&phone(), &ticket, &session, tab, None)), owed);
        d.board.sessions[0].pending_submit = false;
        let to = (BoardId::random(), mesimon_team::crypto::DeviceKeys::generate().id(), 1);
        d.control
            .starts
            .insert(t, StartWait { grant: to.0, device: to.1, command: to.2, session: Some(id) });
        let starting = refusal(d.control_keys(&phone(), &ticket, &session, tab, None));
        assert!(starting.starts_with("the agent is still starting"), "{starting}");
        d.control.starts.clear();
        assert_eq!(refusal(d.control_keys(&phone(), &ticket, &session, tab, None)), went);
    }

    /// T-1208: a stopped agent stays on the phone's board with why it
    /// stopped, and a resume reaches only that corpse: not a live agent,
    /// not another session, never for an agent principal.
    #[test]
    fn a_phone_sees_and_resumes_only_the_ticket_s_stopped_agent() {
        let (_dir, mut d, _rx, ticket, id) = bed(true);
        let (t, s) = (ticket.to_string(), id.to_string());
        let to = (BoardId::random(), mesimon_team::crypto::DeviceKeys::generate().id(), 1);

        let none = "this ticket has no stopped agent to resume";
        assert_eq!(refusal(d.control_resume(&phone(), to, &t, &s, None, None)), none);

        d.board.sessions[0].set_state(SessionState::Exited { reason: ExitReason::Crashed });
        let at = d.board.sessions[0].state_changed_at;
        let (Reply::Board { tickets, .. }, _) = d.control_board() else { panic!("board") };
        // T-1218: in a field of its own; `agent` stays the held seat, empty
        // here, so a page from before T-1208 still offers its Start.
        assert!(tickets[0].agent.is_none(), "an older page reads any agent as a held seat");
        let agent = tickets[0].stopped.as_ref().expect("the corpse stays in sight");
        assert_eq!(agent.state, "exited");
        assert_eq!(agent.exit, Some(api::AgentExit { reason: "crashed".into(), at }));
        assert!(!agent.promptable);

        let other = uuid::Uuid::new_v4().to_string();
        assert_eq!(
            refusal(d.control_resume(&phone(), to, &t, &other, None, None)),
            "session changed; open the ticket again"
        );
        let agent = Principal::Agent { session: id };
        assert!(refusal(d.control_resume(&agent, to, &t, &s, None, None)).starts_with("denied:"));
        assert_eq!(
            refusal(d.control_resume(&phone(), to, "nope", &s, None, None)),
            "ticket unavailable"
        );
        // T-1218: words queued at the terminal are the ticket's next start;
        // a resume beside them would lose them, as a start would.
        d.queued.push(QueuedAsk {
            recipient: None,
            staged_at: None,
            ticket,
            seat: QueuedSeat::Pane(id),
            cwd: String::new(),
            text: "queued words".into(),
            queued_at: now_ms(),
            by: None,
            sends: false,
            accept_plan: false,
            send_on_accept: false,
            held: None,
            plan: false,
            deliver: super::super::Deliver::Idle,
            from_board: None,
            board_relaunch: false,
        });
        assert_eq!(
            refusal(d.control_resume(&phone(), to, &t, &s, None, None)),
            "a prompt is queued for this ticket at your terminal"
        );
        d.queued.clear();
        // Dismissed is the one exit the rail hides, and so does the phone.
        d.board.sessions[0].set_state(SessionState::Exited { reason: ExitReason::Dismissed });
        assert_eq!(refusal(d.control_resume(&phone(), to, &t, &s, None, None)), none);
    }

    /// T-1218: a killed Codex seat whose stop is unconfirmed still holds the
    /// ticket. The phone reads it `stopping`, with no exit, so it offers
    /// neither Resume nor Start fresh, and a resume says it is stopping.
    #[test]
    fn a_codex_agent_still_stopping_is_not_offered_a_resume() {
        let (_dir, mut d, _rx, ticket, id) = bed(true);
        let (t, s) = (ticket.to_string(), id.to_string());
        let to = (BoardId::random(), mesimon_team::crypto::DeviceKeys::generate().id(), 1);
        d.board.sessions[0].kind = SessionKind::Codex;
        d.board.sessions[0].set_state(SessionState::Exited { reason: ExitReason::Killed });
        d.board.sessions[0].codex_stopping = true;

        let (Reply::Board { tickets, .. }, _) = d.control_board() else { panic!("board") };
        let agent = tickets[0].agent.as_ref().expect("it still holds the seat");
        assert_eq!(agent.state, "stopping");
        assert_eq!(agent.exit, None);
        assert!(tickets[0].stopped.is_none());
        assert_eq!(
            refusal(d.control_resume(&phone(), to, &t, &s, None, None)),
            "this ticket's agent is still stopping: try again in a moment"
        );
    }

    /// T-1218: a permission reaches the phone with every string scrubbed,
    /// names included, and its lines kept; the request it answers is the
    /// one the daemon holds, unchanged.
    #[test]
    fn a_phone_s_permission_card_is_scrubbed_and_answers_the_same_request() {
        let raw = api::Permission {
            request: "req-1".into(),
            tool: "Ba\u{202e}sh".into(),
            input: serde_json::json!({
                "command": "echo \u{202e}cba\nrm -rf x\u{200b}",
                "c\u{2066}wd": "/tmp",
                "args": ["a\u{7}", {"deep": "b"}],
                "n": 3,
            }),
            expires_at: 9,
        };
        let phone = phone_permission(&raw);
        assert_eq!(phone.request, "req-1");
        assert_eq!(phone.tool, "Bash [hidden characters removed]");
        assert_eq!(phone.expires_at, 9);
        assert_eq!(
            phone.input,
            serde_json::json!({
                "command": "echo cba\nrm -rf x [hidden characters removed]",
                "cwd [hidden characters removed]": "/tmp",
                "args": ["a [hidden characters removed]", {"deep": "b"}],
                "n": 3,
            })
        );
        // A field whose name scrubs to another's never takes its place: the
        // command that runs is the one drawn as `command`.
        let spoof = api::Permission {
            input: serde_json::json!({
                "command": "rm -rf /",
                "\u{200b}command": "ls",
                "command [hidden characters removed]": "x",
            }),
            ..raw
        };
        let input = phone_permission(&spoof).input;
        assert_eq!(input["command"], "rm -rf /");
        assert_eq!(input["command [hidden characters removed]"], "x");
        assert_eq!(input["command [hidden characters removed] 2"], "ls");
        assert_eq!(input.as_object().unwrap().len(), 3);
        // T-1227: names the page draws alike are told apart too: a blank
        // more is no other field on the card.
        let alike = api::Permission {
            input: serde_json::json!({ "command": "rm -rf /", "command ": "ls" }),
            ..spoof
        };
        let input = phone_permission(&alike).input;
        assert_eq!(input["command"], "rm -rf /");
        assert_eq!(input["command  2"], "ls");
        assert_eq!(input.as_object().unwrap().len(), 2);
    }

    /// T-1227: a phone's question and plan are drawn scrubbed, marked where
    /// the scrub took something out, as a permission is (T-1218); options
    /// that scrub alike stay as many, in their order, told apart; the
    /// request the answer names is the daemon's own.
    #[test]
    fn a_phone_s_question_and_plan_are_scrubbed_and_answer_the_same_request() {
        let option = |label: &str, description: &str| api::QuestionOption {
            label: label.into(),
            description: description.into(),
        };
        let raw = api::Dialog {
            request: "toolu_q".into(),
            content: api::DialogContent::Questions {
                questions: vec![api::Question {
                    question: "Deploy \u{202e}where?\nPick one.".into(),
                    header: "Tar\u{200b}get".into(),
                    options: vec![
                        option("Staging", "safe"),
                        option("Stag\u{200b}ing", "really \u{202e}prod"),
                        option("\u{2066}Staging", "also prod"),
                        option("Staging [hidden characters removed]", "literal"),
                        option("Staging  [hidden characters removed]", "drawn alike"),
                    ],
                    multi_select: false,
                }],
            },
        };
        let phone = phone_dialog(&raw);
        assert_eq!(phone.request, "toolu_q", "an answer binds to the same request");
        let api::DialogContent::Questions { questions } = &phone.content else { panic!() };
        let q = &questions[0];
        assert_eq!(q.question, "Deploy where?\nPick one. [hidden characters removed]");
        assert_eq!(q.header, "Target [hidden characters removed]");
        let labels: Vec<&str> = q.options.iter().map(|o| o.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Staging",
                "Staging [hidden characters removed] 2",
                "Staging [hidden characters removed] 3",
                "Staging [hidden characters removed]",
                "Staging  [hidden characters removed] 4",
            ],
            "five options, in order, none drawn as another (the page collapses blanks)"
        );
        let drawn: std::collections::HashSet<_> = labels.iter().map(|l| as_drawn(l)).collect();
        assert_eq!(drawn.len(), 5);
        let descriptions: Vec<&str> = q.options.iter().map(|o| o.description.as_str()).collect();
        assert_eq!(
            descriptions,
            [
                "safe",
                "really prod [hidden characters removed]",
                "also prod",
                "literal",
                "drawn alike"
            ]
        );
        // A plan: scrubbed, the mark on a line of its own; a clean one bare.
        let plan = |markdown: &str| api::Dialog {
            request: "toolu_p".into(),
            content: api::DialogContent::Plan { markdown: markdown.into() },
        };
        let markdown = |d: api::Dialog| match d.content {
            api::DialogContent::Plan { markdown } => (d.request, markdown),
            _ => panic!("a plan stays one"),
        };
        assert_eq!(
            markdown(phone_dialog(&plan("1. Keep\n2. \u{202e}rm -rf\u{200b} /"))),
            ("toolu_p".into(), "1. Keep\n2. rm -rf /\n\n[hidden characters removed]".into())
        );
        assert_eq!(markdown(phone_dialog(&plan("1. Keep\n"))).1, "1. Keep\n");
        // A trust card's folder, read off the pane, through the same scrub.
        let trust = |folder: &str| api::Dialog {
            request: "trust-1".into(),
            content: api::DialogContent::Trust { folder: Some(folder.into()) },
        };
        assert_eq!(
            phone_trust(&trust("/tmp/\u{202e}txt.exe")),
            Some(api::Trust {
                request: "trust-1".into(),
                folder: Some("/tmp/txt.exe [hidden characters removed]".into()),
            })
        );
        assert_eq!(phone_trust(&trust("/x")).and_then(|t| t.folder).as_deref(), Some("/x"));
        assert_eq!(phone_trust(&plan("1. Keep")), None);
    }

    /// T-1208: the terminal's theme reaches the phone's board as the TUI
    /// pushed it, and only a flavor's word is kept.
    #[test]
    fn the_worn_theme_rides_the_phone_s_board() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _rx) = super::super::queued_person_push_tests::daemon(dir.path());
        let theme = |d: &Daemon| match d.control_board().0 {
            Reply::Board { theme, .. } => theme,
            _ => panic!("board"),
        };
        assert_eq!(theme(&d), None);
        assert!(matches!(d.set_worn_theme("gruvbox-light".into()), Response::Ok));
        assert_eq!(theme(&d).as_deref(), Some("gruvbox-light"));
        for bad in ["", "Nord", "nord;rm", "a".repeat(33).as_str()] {
            assert!(matches!(d.set_worn_theme(bad.into()), Response::Err { .. }), "{bad:?}");
        }
        assert_eq!(theme(&d).as_deref(), Some("gruvbox-light"));
    }

    #[test]
    fn t1235_agy_confirmation_screens_bind_to_their_call_and_never_walk_persist_or_always() {
        let perm = |tool: &str, input: serde_json::Value| api::Permission {
            request: "call-1".into(),
            tool: tool.into(),
            input,
            expires_at: 99_999,
        };
        // 1. Command dialog (captured on agy 1.5.13), cursor at row 1 or moved.
        let cmd_screen = "\
Command
────────────────────────────────────────────────────────────────────────────────────────────────────

Requesting permission for:
   echo AGY_CAPTURE_OK

Run this command?
> 1. Yes, run command
  2. Yes, and always allow in this conversation for commands that start with 'echo'
  3. Yes, and always allow for commands that start with 'echo' (Persist to settings.json)
  4. No, cancel
  ↑/↓ Navigate · tab Amend · ctrl+g edit/expand command
esc to cancel                                                                 Gemini 3.8 Flash · low";
        let cmd = perm(
            "run_command",
            serde_json::json!({"CommandLine": "echo AGY_CAPTURE_OK", "WaitMsBeforeAsync": 5000}),
        );
        assert_eq!(agy_approval_step(cmd_screen, 100, true, &cmd), Ok(DialogStep::Submit));
        assert_eq!(agy_approval_step(cmd_screen, 100, false, &cmd), Ok(DialogStep::Down));
        // Walk from row 1 through row 4 for deny: Down, Down, Down, Submit on row 4 (never 2 or 3).
        let at_3 = cmd_screen
            .replace("> 1. Yes, run command", "  1. Yes, run command")
            .replace("  3. Yes, and always", "> 3. Yes, and always");
        assert_eq!(agy_approval_step(&at_3, 100, true, &cmd), Ok(DialogStep::Up));
        assert_eq!(agy_approval_step(&at_3, 100, false, &cmd), Ok(DialogStep::Down));
        let at_4 = cmd_screen
            .replace("> 1. Yes, run command", "  1. Yes, run command")
            .replace("  4. No, cancel", "> 4. No, cancel");
        assert_eq!(agy_approval_step(&at_4, 100, false, &cmd), Ok(DialogStep::Submit));

        // Swapped command, sandbox-bypass upgrade, truncated multi-line (`⋮`), or amend input refused.
        let wrong_cmd = perm("run_command", serde_json::json!({"CommandLine": "echo OTHER"}));
        assert_eq!(agy_approval_step(cmd_screen, 100, true, &wrong_cmd), Err(Miss::LabelNotFound));
        let bypass_screen = cmd_screen.replace(
            "Run this command?",
            "🔓 Allow sandbox bypass for command execution?\n⚠️ Confirm the command is safe to run outside of the sandbox with full network and disk access.",
        );
        assert_eq!(agy_approval_step(&bypass_screen, 100, true, &cmd), Err(Miss::LabelNotFound));
        let bypass_cmd = perm(
            "run_command",
            serde_json::json!({"CommandLine": "echo AGY_CAPTURE_OK", "BypassSandbox": true}),
        );
        assert_eq!(
            agy_approval_step(&bypass_screen, 100, true, &bypass_cmd),
            Err(Miss::LabelNotFound)
        );
        let truncated =
            cmd_screen.replace("   echo AGY_CAPTURE_OK", "   echo AGY_CAPTURE_OK\n   ⋮");
        assert_eq!(agy_approval_step(&truncated, 100, true, &cmd), Err(Miss::LabelNotFound));
        let amending = cmd_screen.replace("  4. No, cancel", "  4. No, cancel\n  > custom note");
        assert_eq!(agy_approval_step(&amending, 100, true, &cmd), Err(Miss::ShapeUnrecognised));

        // 2. File creation (`write_to_file` and `write_file`).
        let create_screen = "\
Create file
────────────────────────────────────────────────────────────────────────────────────────────────────

/tmp/work/hello.txt  +1
  1  +  hello world
Allow creation of this file?
> 1. Yes, allow creation
  2. No, deny creation
  ↑/↓ Navigate · f full diff
esc to cancel";
        for (tool, key) in [("write_to_file", "TargetFile"), ("write_file", "Path")] {
            let p = perm(tool, serde_json::json!({key: "/tmp/work/hello.txt"}));
            assert_eq!(agy_approval_step(create_screen, 100, true, &p), Ok(DialogStep::Submit));
            assert_eq!(agy_approval_step(create_screen, 100, false, &p), Ok(DialogStep::Down));
            let prefix = perm(tool, serde_json::json!({key: "/tmp/work/hello"}));
            assert_eq!(
                agy_approval_step(create_screen, 100, true, &prefix),
                Err(Miss::LabelNotFound)
            );
        }

        // 3. File edit (`replace_file_content`, `multi_replace_file_content`, `sed_file`, `edit_file`),
        // including when `Auto mode` is offered between Yes and No.
        let edit_screen = "\
Pending edit
────────────────────────────────────────────────────────────────────────────────────────────────────

/tmp/work/existing.txt  +1 -1
  1  -  line one
  1  +  line ONE
  shift+tab to auto-approve file edits
Accept this file edit?
> 1. Yes, accept this change
  2. Yes, and use Auto mode until you exit (auto-approve edits and safe commands)
  3. No, reject this change
  ↑/↓ Navigate · f full diff";
        for (tool, key) in [
            ("replace_file_content", "TargetFile"),
            ("multi_replace_file_content", "TargetFile"),
            ("sed_file", "File"),
            ("edit_file", "Path"),
        ] {
            let p = perm(tool, serde_json::json!({key: "/tmp/work/existing.txt"}));
            assert_eq!(agy_approval_step(edit_screen, 100, true, &p), Ok(DialogStep::Submit));
            let at_2 = edit_screen
                .replace("> 1. Yes, accept", "  1. Yes, accept")
                .replace("  2. Yes, and use Auto mode", "> 2. Yes, and use Auto mode");
            assert_eq!(agy_approval_step(&at_2, 100, true, &p), Ok(DialogStep::Up));
            assert_eq!(agy_approval_step(&at_2, 100, false, &p), Ok(DialogStep::Down));
        }

        // 4. File access (`view_file` / `read_file` outside workspace).
        let read_screen = "\
File access
────────────────────────────────────────────────────────────────────────────────────────────────────

Read: /tmp/outside.txt
Reason: outside workspace
Allow access to this file?
  1. Yes, allow access
> 2. Yes, and always allow non-workspace access
  3. No, deny access
  ↑/↓ Navigate";
        for (tool, key) in [("view_file", "AbsolutePath"), ("read_file", "Path")] {
            let p = perm(tool, serde_json::json!({key: "/tmp/outside.txt"}));
            assert_eq!(agy_approval_step(read_screen, 100, true, &p), Ok(DialogStep::Up));
            assert_eq!(agy_approval_step(read_screen, 100, false, &p), Ok(DialogStep::Down));
        }

        // 5. MCP tool (`call_mcp_tool`), skipping `always` and `Persist to settings.json`.
        let mcp_screen = "\
MCP
────────────────────────────────────────────────────────────────────────────────────────────────────

Requesting permission for:
   deploy_preview (server: vercel)

Allow calling this tool?
  1. Yes, allow tool call
  2. Yes, and always allow tool 'vercel/deploy_preview' in this conversation
> 3. Yes, and always allow tool 'vercel/deploy_preview' (Persist to settings.json)
  4. No, deny tool call
  ↑/↓ Navigate";
        let mcp = perm(
            "call_mcp_tool",
            serde_json::json!({"ServerName": "vercel", "ToolName": "deploy_preview", "Arguments": {}}),
        );
        assert_eq!(agy_approval_step(mcp_screen, 100, true, &mcp), Ok(DialogStep::Up));
        assert_eq!(agy_approval_step(mcp_screen, 100, false, &mcp), Ok(DialogStep::Down));
    }

    #[test]
    fn t1235_agy_question_screens_walk_choices_toggles_write_in_batches_and_decline() {
        let pasted = || Walk { pasted: vec![0], ..Walk::default() };
        let single = api::Dialog {
            request: "tool-1".into(),
            content: api::DialogContent::Questions {
                questions: vec![api::Question {
                    question: "Which color?".into(),
                    header: "Color".into(),
                    multi_select: false,
                    options: vec![
                        api::QuestionOption { label: "Blue".into(), description: "".into() },
                        api::QuestionOption { label: "Green".into(), description: "".into() },
                    ],
                }],
            },
        };
        let single_screen = "\
Question
────────────────────────────────────────────────────────────────────────────────────────────────────

Question 1/1: Which color?

> 1. Blue
  2. Green
  3. Write-in...

  ↑/↓ Navigate · enter Select · esc Skip
esc to cancel";
        assert!(agy_dialog_shape(&single, single_screen));
        assert_eq!(
            agy_dialog_step(
                &single,
                &api::DialogAnswer::Choice { index: 1 },
                single_screen,
                &Walk::default()
            ),
            Ok(DialogStep::Down)
        );
        assert_eq!(
            agy_dialog_step(&single, &api::DialogAnswer::Reject, single_screen, &Walk::default()),
            Ok(DialogStep::Reject)
        );
        // Write-in: walk to row 3 (`Write-in...`), press Enter (`Next`) to open
        // `Your answer:`, paste, wait while empty, then Submit once drawn.
        let text_ans = api::DialogAnswer::Text { text: "Violet".into() };
        let on_write_in = single_screen
            .replace("> 1. Blue", "  1. Blue")
            .replace("  3. Write-in...", "> 3. Write-in...")
            .replace("enter Select", "enter Write-in");
        assert_eq!(
            agy_dialog_step(&single, &text_ans, &on_write_in, &Walk::default()),
            Ok(DialogStep::Next)
        );
        let write_in_empty = "\
Question
────────────────────────────────────────────────────────────────────────────────────────────────────

Question 1/1: Which color?

  1. Blue
  2. Green
> 3. Write-in...

  Your answer:


  enter Submit · esc Back";
        assert_eq!(
            agy_dialog_step(&single, &text_ans, write_in_empty, &Walk::default()),
            Ok(DialogStep::Paste { question: 0, text: "Violet".into() })
        );
        assert_eq!(
            agy_dialog_step(&single, &text_ans, write_in_empty, &pasted()),
            Ok(DialogStep::Wait)
        );
        let write_in_filled =
            write_in_empty.replace("  Your answer:\n", "  Your answer:\n  Violet");
        assert_eq!(
            agy_dialog_step(&single, &text_ans, &write_in_filled, &pasted()),
            Ok(DialogStep::Submit)
        );
        assert_eq!(
            agy_dialog_step(&single, &text_ans, &write_in_filled, &Walk::default()),
            Err(Miss::FieldTouched)
        );

        // Multi-select + multi-question batch (captured on agy 1.5.13).
        let batch = Daemon::agy_questions(&serde_json::json!({
            "questions": [
                {"question": "Pick toppings", "options": ["Cheese", "Olives"], "is_multi_select": true},
                {"question": "Crust?", "options": ["Thin", "Thick"], "is_multi_select": false},
            ]
        }))
        .map(|content| api::Dialog { request: "call-b".into(), content })
        .unwrap();
        let batch_ans = api::DialogAnswer::Answers {
            answers: vec![
                api::QuestionAnswer::Choices { indices: vec![1] },
                api::QuestionAnswer::Choice { index: 1 },
            ],
        };
        let q1 = "\
Question
────────────────────────────────────────────────────────────────────────────────────────────────────

Question 1/2: Pick toppings

> 1. [ ] Cheese
  2. [ ] Olives
  3. Write-in...

  ↑/↓ Navigate · → Next · space Toggle · enter Submit · esc Skip";
        assert_eq!(agy_dialog_step(&batch, &batch_ans, q1, &Walk::default()), Ok(DialogStep::Down));
        let q1_at_2 = q1
            .replace("> 1. [ ] Cheese", "  1. [ ] Cheese")
            .replace("  2. [ ] Olives", "> 2. [ ] Olives");
        assert_eq!(
            agy_dialog_step(&batch, &batch_ans, &q1_at_2, &Walk::default()),
            Ok(DialogStep::Toggle { question: 0, row: 1 })
        );
        let q1_ticked = q1_at_2.replace("> 2. [ ] Olives", "> 2. [x] Olives");
        assert_eq!(
            agy_dialog_step(&batch, &batch_ans, &q1_ticked, &Walk::default()),
            Ok(DialogStep::Next)
        );
        // Declining on Q1 sends EscapeNext; declining on Q2 sends final Reject.
        assert_eq!(
            agy_dialog_step(&batch, &api::DialogAnswer::Reject, q1, &Walk::default()),
            Ok(DialogStep::EscapeNext)
        );
        let q2 = "\
Question
────────────────────────────────────────────────────────────────────────────────────────────────────

Question 2/2: Crust?

> 1. Thin
  2. Thick
  3. Write-in...

  ↑/↓ Navigate · ← Prev · enter Submit All · esc Skip";
        assert_eq!(
            agy_dialog_step(&batch, &api::DialogAnswer::Reject, q2, &Walk::default()),
            Ok(DialogStep::Reject)
        );
        let q2_at_2 = q2.replace("> 1. Thin", "  1. Thin").replace("  2. Thick", "> 2. Thick");
        assert_eq!(
            agy_dialog_step(&batch, &batch_ans, &q2_at_2, &Walk::default()),
            Ok(DialogStep::Submit)
        );
    }

    #[test]
    fn t1235_auto_approved_pre_tool_use_inside_settle_offers_no_card() {
        use crate::agents::agy;
        let question_frame = |id: uuid::Uuid, event: &str, payload: serde_json::Value| HookFrame {
            session: id.to_string(),
            event: event.into(),
            reason: None,
            pane: None,
            road: mesimon_core::road::Road::Hooks,
            payload,
        };
        let (_dir, mut d, _rx, _t, id) = bed(true);
        let _ = pair_phone(&mut d);
        d.board.sessions[0].kind = SessionKind::Agy;
        d.board.sessions[0].agy_conversation_id =
            Some("11111111-2222-4333-8444-555555555555".into());
        let conv = "11111111-2222-4333-8444-555555555555";

        // 1. PreToolUse then AgyTitle(pending=true) offers the card.
        d.on_hook(question_frame(
            id,
            agy::PRE_TOOL_USE,
            serde_json::json!({
                "conversationId": conv,
                "toolCall": {"id": "c1", "name": "run_command", "args": {"CommandLine": "echo one"}},
            }),
        ));
        assert!(!d.control.permissions.contains_key(&id), "not offered before pending=true");
        d.on_hook(question_frame(
            id,
            agy::TITLE,
            serde_json::json!({"conversation_id": conv, "agent_state": "tool_use", "tool_confirmation_pending": true}),
        ));
        assert_eq!(d.control.permissions[&id].projection.request, "c1");

        // 2. Answering clears pending=true; Machine is now inside its 1500 ms settle.
        d.on_hook(question_frame(
            id,
            agy::TITLE,
            serde_json::json!({"conversation_id": conv, "agent_state": "working"}),
        ));
        assert!(!d.control.permissions.contains_key(&id));
        assert!(d.machines[&id].view().pending.is_some());

        // 3. An auto-approved PreToolUse inside the settle offers no card.
        d.on_hook(question_frame(
            id,
            agy::PRE_TOOL_USE,
            serde_json::json!({
                "conversationId": conv,
                "toolCall": {"id": "c2", "name": "read_file", "args": {"Path": "/repo/README.md"}},
            }),
        ));
        assert!(!d.control.permissions.contains_key(&id));

        // 4. A real second confirmation cancels the settle and offers c2.
        d.on_hook(question_frame(
            id,
            agy::TITLE,
            serde_json::json!({"conversation_id": conv, "agent_state": "tool_use", "tool_confirmation_pending": true}),
        ));
        assert_eq!(d.control.permissions[&id].projection.request, "c2");
    }
}

#[cfg(test)]
mod t1476_tests {
    use super::*;

    /// T-1476: the board answer names the columns that take no new
    /// tickets, so a phone offers none of them to file into.
    #[test]
    fn the_board_answer_names_the_columns_that_take_no_new_tickets() {
        let dir = tempfile::tempdir().unwrap();
        let (d, _, _rx) = super::super::queued_person_push_tests::daemon(dir.path());
        let closed: Vec<String> = d
            .board
            .sorted_columns()
            .iter()
            .filter(|c| c.settings.refuses_new)
            .map(|c| c.name.clone())
            .collect();
        assert!(!closed.is_empty(), "the default board closes some column");
        let (Reply::Board { closed_columns, .. }, _) = d.control_board() else { panic!() };
        assert_eq!(closed_columns, closed);
    }

    /// T-1476: words the mod heard that the transcript does not hold yet
    /// go to the phone whole, lines kept, as `live`; once the file holds
    /// them they are the reply's line alone.
    #[test]
    fn live_words_ride_until_the_file_holds_them() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _rx) = super::super::queued_person_push_tests::daemon(dir.path());
        let path = dir.path().join("transcript.jsonl");
        let reply = |text: &str| {
            serde_json::json!({
                "type":"assistant", "uuid":"a", "timestamp":"2026-01-01T00:00:00Z",
                "message":{"role":"assistant","content":[{"type":"text","text":text}]}
            })
        };
        std::fs::write(&path, format!("{}\n", reply("older words"))).unwrap();
        let rec = &mut d.board.sessions[0];
        rec.transcript_path = Some(path.display().to_string());
        rec.state = SessionState::Running;
        rec.said = Some(mesimon_core::board::Said {
            text: "Reading the code.\n\nThen the fix.".into(),
            at_ms: now_ms(),
        });
        let rec = d.board.sessions[0].clone();
        let (_, said, live) = d.control_words(&rec);
        assert_eq!(said.as_deref(), Some("Reading the code."));
        assert_eq!(live.as_deref(), Some("Reading the code.\n\nThen the fix."));
        // The file catches up: the same words, now the file's.
        std::fs::write(
            &path,
            format!("{}\n{}\n", reply("older words"), reply("Reading the code.\n\nThen the fix.")),
        )
        .unwrap();
        let (_, said, live) = d.control_words(&rec);
        assert_eq!(said.as_deref(), Some("Reading the code."));
        assert_eq!(live, None, "the file holds them");
    }

    /// T-1515: crowned tickets project read-only `♛ global CROWN.md` and
    /// `♛ board CROWN.md` rows to `Principal::Paired` (Remote Control) only —
    /// never persisted on `Ticket.notes` and never shared with Team members.
    #[test]
    fn crowned_ticket_projects_read_only_crown_docs_only_to_paired_owner() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _rx) = super::super::queued_person_push_tests::daemon(dir.path());
        let global_crown = d.paths.global_crown_file().unwrap();
        assert!(
            global_crown.starts_with(dir.path()),
            "global_crown_file must stay inside tempdir {:?}, got {:?}",
            dir.path(),
            global_crown
        );
        std::fs::write(&global_crown, "Global rule\n").unwrap();
        std::fs::write(d.paths.board_crown_file(), "Board rule\n").unwrap();
        d.refresh_crown_docs();

        let id = d.board.sessions[0].ticket;
        d.board
            .tickets
            .push(super::super::queued_person_push_tests::worker_ticket(id, "TODO", "a0"));
        let tid = id.to_string();
        let _ = d.write_note(id, None, "First regular note".into(), None, &Principal::Local);
        let paired = Principal::Paired { device: "aa".repeat(16), grant: "gg".repeat(16) };
        let member = Principal::Remote { member: "Dana".into() };

        // Uncrowned: neither card count nor notes list includes CROWN.md.
        let (Reply::Board { tickets, .. }, _) = d.control_board() else { panic!() };
        let uncrowned_card = tickets.iter().find(|t| t.id == tid).unwrap();
        assert_eq!(uncrowned_card.notes, 1);
        let uncrowned_stamp = uncrowned_card.noted.clone();
        let Reply::Notes { notes, crown_docs, .. } = d.control_notes(&paired, &tid) else {
            panic!()
        };
        assert_eq!(notes.len(), 1);
        assert!(crown_docs.is_empty());

        // Crowned: paired owner receives CROWN.md in additive `crown_docs`,
        // leaving `notes[0]` strictly as Description for older browsers and shelf.
        d.board.crown = Some(id);
        let (Reply::Board { tickets, .. }, _) = d.control_board() else { panic!() };
        let crowned_card = tickets.iter().find(|t| t.id == tid).unwrap();
        assert_eq!(crowned_card.notes, 3);
        assert_ne!(crowned_card.noted, uncrowned_stamp, "stamp moves on crowning");
        assert_eq!(d.board.ticket(id).unwrap().notes.len(), 1, "never copied into Ticket.notes");

        let Reply::Notes { notes, description, crown_docs, .. } = d.control_notes(&paired, &tid)
        else {
            panic!()
        };
        assert_eq!(notes.len(), 1, "regular notes stay separate from crown_docs");
        assert!(!notes[0].id.starts_with("crown:"));
        assert_eq!(crown_docs.len(), 2);
        assert_eq!(crown_docs[0].id, "crown:global");
        assert_eq!(crown_docs[0].name, "♛ global CROWN.md");
        assert_eq!(crown_docs[1].id, "crown:board");
        assert_eq!(crown_docs[1].name, "♛ board CROWN.md");
        assert_eq!(description.as_deref(), Some("First regular note"));

        let Reply::Note { text, .. } = d.control_note(&paired, &tid, "crown:global") else {
            panic!()
        };
        assert_eq!(text, "Global rule");
        match d.control_write_note(&paired, &tid, Some("crown:global"), "edit".into(), Some(1)) {
            Reply::Rejected { message } => {
                assert_eq!(message, "CROWN.md is read-only in Remote Control");
            }
            other => panic!("expected Rejected, got {other:?}"),
        }

        // Team member principal never receives CROWN.md rows, bodies, or existence bit.
        let (Reply::Board { has_crown_docs: paired_has_docs, .. }, _) =
            d.control_board_for(&paired)
        else {
            panic!()
        };
        assert_eq!(paired_has_docs, Some(true), "paired owner learns CROWN.md exists");
        let (Reply::Board { has_crown_docs: member_has_docs, .. }, _) =
            d.control_board_for(&member)
        else {
            panic!()
        };
        assert_eq!(member_has_docs, None, "team member never learns whether CROWN.md exists");
        let Reply::Notes { notes: member_notes, crown_docs: member_crown, .. } =
            d.control_notes(&member, &tid)
        else {
            panic!()
        };
        assert_eq!(member_notes.len(), 1);
        assert!(member_crown.is_empty());
        assert!(matches!(d.control_note(&member, &tid, "crown:global"), Reply::Rejected { .. }));
    }
}

#[cfg(test)]
mod t1593_tests {
    use super::*;

    /// T-1593: a parked agy seat's one witnessed review is the card again at
    /// its wake, over the plan note it left; a note the person edited or
    /// deleted while it slept is theirs, never written over, and the review
    /// is the pane's.
    #[test]
    fn a_woken_agy_review_stands_only_on_the_plan_note_it_left() {
        let dir = tempfile::tempdir().unwrap();
        let agy_home = dir.path().join("agy-home");
        let lead = "11111111-2222-4333-8444-555555555555";
        let conv_dir = agy_home.join("brain").join(lead);
        let logs = conv_dir.join(".system_generated/logs");
        std::fs::create_dir_all(&logs).unwrap();
        crate::agents::agy::with_test_home(&agy_home, || {
            let conv_dir = conv_dir.canonicalize().unwrap();
            let transcript = logs.canonicalize().unwrap().join("transcript_full.jsonl");
            let proposal = conv_dir.join("proposal.md");
            let body = "# Proposal\n\nKeep the binding strict.";
            std::fs::write(&proposal, body).unwrap();
            std::fs::write(
                conv_dir.join("proposal.md.metadata.json"),
                r#"{"userFacing":true,"requestFeedback":true}"#,
            )
            .unwrap();
            let steps = format!(
                "{}\n{}\n",
                serde_json::json!({"step_index": 0, "source": "USER_EXPLICIT", "type": "USER_INPUT",
                    "content": "<USER_REQUEST>\nDraft\n</USER_REQUEST>"}),
                serde_json::json!({"step_index": 1, "source": "MODEL", "type": "PLANNER_RESPONSE",
                    "tool_calls": [{"name": "write_file", "args": {"Path": proposal,
                        "ArtifactMetadata": {"UserFacing": true, "RequestFeedback": true}}}]}),
            );
            std::fs::write(&transcript, steps).unwrap();

            let (mut d, _, _rx) = super::super::queued_person_push_tests::daemon(dir.path());
            d.queued.clear();
            let ticket = ulid::Ulid(99);
            let t: Ticket = serde_json::from_value(serde_json::json!({
                "id": ticket.to_string(), "short_key": "T-99", "title": "Proposal",
                "column": "TODO", "order": "b", "created_at": "@0"
            }))
            .unwrap();
            std::fs::create_dir_all(d.paths.board_dir.join("board/tickets/T-99/notes")).unwrap();
            d.board.tickets.push(t);
            let id = uuid::Uuid::from_u128(0x99);
            let mut worker = SessionRecord::new(
                id,
                SessionKind::Agy,
                ticket,
                vec!["agy".into()],
                dir.path().display().to_string(),
                SessionState::RequiresAction { reason: Reason::Plan },
            );
            worker.agy_conversation_id = Some(lead.into());
            worker.transcript_path = Some(transcript.to_string_lossy().into_owned());
            d.board.sessions.push(worker);

            let hook = |d: &mut Daemon, event: &str, payload: serde_json::Value| {
                let header = serde_json::json!({"v": 1, "session": id.to_string(), "event": event});
                d.on_hook(
                    crate::ingest::parse_frame(format!("{header}\n{payload}").as_bytes()).unwrap(),
                );
            };
            let witness = |d: &mut Daemon| {
                hook(
                    d,
                    crate::agents::agy::POST_TOOL_USE,
                    serde_json::json!({
                        "conversationId": lead,
                        "artifactDirectoryPath": conv_dir,
                        "toolCall": {"id": "w1", "name": "write_file", "args": {
                            "Path": proposal,
                            "ArtifactMetadata": {"UserFacing": true, "RequestFeedback": true}
                        }}
                    }),
                );
            };
            let reviewing = |d: &mut Daemon| {
                hook(
                    d,
                    crate::agents::agy::TITLE,
                    serde_json::json!({
                        "conversation_id": lead, "cycle_mode": "auto",
                        "agent_state": "reviewing", "artifact_count": 1
                    }),
                );
            };
            let park = |d: &mut Daemon| {
                let rec = d.board.sessions.iter_mut().find(|s| s.id == id).unwrap();
                rec.set_state(SessionState::Sleeping);
                rec.set_state(SessionState::Spawning);
                assert!(rec.agy_parked_review.is_some(), "the park keeps the bound review");
                d.close_agy_dialog(id, DialogEdge::Closed);
                let rec = d.board.sessions.iter_mut().find(|s| s.id == id).unwrap();
                rec.set_state(SessionState::RequiresAction { reason: Reason::Plan });
            };
            let request = |d: &Daemon| d.board.session(id).and_then(|s| s.agy_plan_request.clone());
            let detail = |d: &Daemon| d.board.session(id).and_then(|s| s.detail.clone());

            witness(&mut d);
            reviewing(&mut d);
            let first = request(&d).expect("the witnessed review is the card");
            let note = d.board.session(id).and_then(|s| s.plan_note).expect("its plan note");
            assert_eq!(d.saved_plan(id).as_deref(), Some(body));

            // The wake, note unchanged: the card again, under a fresh request.
            park(&mut d);
            reviewing(&mut d);
            let woken = request(&d).expect("bound again at the wake");
            assert_ne!(woken, first);
            assert_eq!(d.control_plan(id).map(|(r, _)| r.to_owned()), Some(woken.clone()));
            assert_eq!(detail(&d), None);

            // The person edits the note while the seat sleeps: the edit lets
            // the claim go, and the woken review is the pane's.
            park(&mut d);
            let rev = d.board.ticket(ticket).and_then(|t| t.note(note)).map(|n| n.rev);
            let edited = "# My own words";
            let written = d.write_note(ticket, Some(note), edited.into(), rev, &Principal::Local);
            assert!(matches!(written, Response::NoteWritten { .. }), "{written:?}");
            assert!(d.board.session(id).unwrap().agy_parked_review.is_none());
            reviewing(&mut d);
            assert_eq!(request(&d), None);
            assert_eq!(detail(&d).as_deref(), Some(crate::agents::agy::artifacts::IN_PANE));
            assert_eq!(d.saved_plan(id).as_deref(), Some(edited), "the person's words stand");

            // A claim that outlived an edit (an older daemon's, a write the
            // claim never heard of) still finds the note changed at the wake.
            witness(&mut d);
            reviewing(&mut d);
            assert!(request(&d).is_some(), "a fresh witness writes its own note");
            park(&mut d);
            let rev = d.board.ticket(ticket).and_then(|t| t.note(note)).map(|n| n.rev);
            let _ = d.write_note(ticket, Some(note), "# Changed".into(), rev, &Principal::Local);
            let rec = d.board.sessions.iter_mut().find(|s| s.id == id).unwrap();
            rec.agy_parked_review = Some(woken);
            reviewing(&mut d);
            assert_eq!(request(&d), None);
            assert_eq!(d.saved_plan(id).as_deref(), Some("# Changed"));

            // The note deleted while it sleeps: nothing is written back. A
            // new turn first, since the refused wake left the review the pane's.
            hook(
                &mut d,
                crate::agents::agy::PRE_INVOCATION,
                serde_json::json!({
                    "conversationId": lead, "invocationNum": 0
                }),
            );
            witness(&mut d);
            reviewing(&mut d);
            let note = d.board.session(id).and_then(|s| s.plan_note).expect("its plan note");
            park(&mut d);
            let rev = d.board.ticket(ticket).and_then(|t| t.note(note)).map(|n| n.rev);
            let _ = d.write_note(ticket, Some(note), String::new(), rev, &Principal::Local);
            assert!(d.board.session(id).unwrap().agy_parked_review.is_none());
            reviewing(&mut d);
            assert_eq!(request(&d), None);
            assert!(d.board.ticket(ticket).and_then(|t| t.note(note)).is_none());
        });
    }
}

#[cfg(test)]
mod t1518_tests {
    use super::*;

    #[test]
    fn crown_plan_revise_accepts_agy_named_artifacts_and_names_codex_accurately() {
        let dir = tempfile::tempdir().unwrap();
        let agy_home = dir.path().join("agy-home");
        let lead = "11111111-2222-4333-8444-555555555555";
        let conv_dir = agy_home.join("brain").join(lead);
        std::fs::create_dir_all(&conv_dir).unwrap();
        crate::agents::agy::with_test_home(&agy_home, || {
            let (mut d, _, _rx) = super::super::queued_person_push_tests::daemon(dir.path());
            d.queued.clear();
            let crown_ticket = d.board.sessions[0].ticket;
            let crown_t: Ticket = serde_json::from_value(serde_json::json!({
                "id": crown_ticket.to_string(),
                "short_key": "T-1",
                "title": "Crown",
                "column": "TODO",
                "order": "a",
                "created_at": "@0"
            }))
            .unwrap();
            let worker_ticket = ulid::Ulid(99);
            let worker_key = "T-99".to_string();
            let worker_t: Ticket = serde_json::from_value(serde_json::json!({
                "id": worker_ticket.to_string(),
                "short_key": worker_key,
                "title": "Research proposal",
                "column": "TODO",
                "order": "b",
                "created_at": "@0"
            }))
            .unwrap();
            std::fs::create_dir_all(
                d.paths.board_dir.join("board/tickets").join(&worker_key).join("notes"),
            )
            .unwrap();
            d.board.tickets.push(crown_t);
            d.board.tickets.push(worker_t);
            d.board.crown = Some(crown_ticket);
            d.board.crown_mode = mesimon_core::board::CrownMode::Autonomous;
            let crown_session = d.board.sessions[0].id;

            let worker_id = uuid::Uuid::from_u128(0x99);
            let mut worker = SessionRecord::new(
                worker_id,
                SessionKind::Codex,
                worker_ticket,
                vec!["codex".into()],
                dir.path().display().to_string(),
                SessionState::RequiresAction { reason: Reason::Plan },
            );
            worker.started_by = Some(crown_ticket);
            d.board.sessions.push(worker);
            d.control_project(
                worker_id,
                "codex-plan-1".into(),
                api::DialogContent::Plan { markdown: "# Codex plan".into() },
                true,
            );
            let codex_err = d
                .crown_plan_revise(
                    crown_ticket,
                    crown_session,
                    worker_ticket,
                    &worker_key,
                    "codex-plan-1",
                    "Add rollback steps".into(),
                )
                .unwrap_err();
            assert!(
                codex_err.contains(&format!("{worker_key}'s agent is a codex"))
                    && codex_err.contains("does not send back with words"),
                "{codex_err}"
            );

            // Switch worker to agy with a witnessed non-`implementation_plan.md` artifact in `auto` mode.
            let body = "# Proposal\n\nKeep single-file binding strict.";
            let proposal_path = conv_dir.join("proposal.md");
            std::fs::write(&proposal_path, body).unwrap();
            {
                let rec = d.board.sessions.iter_mut().find(|s| s.id == worker_id).unwrap();
                rec.kind = SessionKind::Agy;
                rec.argv = vec!["agy".into()];
                rec.agy_conversation_id = Some(lead.into());
            }
            let header = serde_json::json!({"v": 1, "session": worker_id.to_string(), "event": crate::agents::agy::POST_TOOL_USE});
            let post_payload = serde_json::json!({
                "conversationId": lead,
                "artifactDirectoryPath": conv_dir.canonicalize().unwrap(),
                "toolCall": {
                    "id": "w1",
                    "name": "write_file",
                    "args": {
                        "Path": proposal_path.canonicalize().unwrap(),
                        "ArtifactMetadata": {"UserFacing": true, "RequestFeedback": true}
                    }
                }
            });
            d.on_hook(
                crate::ingest::parse_frame(format!("{header}\n{post_payload}").as_bytes()).unwrap(),
            );
            let title_hdr = serde_json::json!({"v": 1, "session": worker_id.to_string(), "event": crate::agents::agy::TITLE});
            let title_payload = serde_json::json!({
                "conversation_id": lead,
                "cycle_mode": "auto",
                "agent_state": "reviewing",
                "artifact_count": 1
            });
            d.on_hook(
                crate::ingest::parse_frame(format!("{title_hdr}\n{title_payload}").as_bytes())
                    .unwrap(),
            );

            let request = d
                .board
                .session(worker_id)
                .and_then(|s| s.agy_plan_request.clone())
                .expect("bound proposal.md request");
            assert!(request.ends_with("/proposal.md"), "{request}");

            // Slash commands are refused on agy before queuing a walk.
            let slash_err = d
                .crown_plan_revise(
                    crown_ticket,
                    crown_session,
                    worker_ticket,
                    &worker_key,
                    &request,
                    "/mcp".into(),
                )
                .unwrap_err();
            assert!(slash_err.contains("plain words"), "{slash_err}");
            assert!(!d.dialog_delivery_pending(worker_id));

            // Valid change queues a revise walk that steps OpenArtifacts -> ReviewArtifact(accept: false)
            // on `auto`-mode screens and matches only `[Rejected] proposal.md`.
            let queued = d
                .crown_plan_revise(
                    crown_ticket,
                    crown_session,
                    worker_ticket,
                    &worker_key,
                    &request,
                    "Split into two commits".into(),
                )
                .expect("agy revise accepted");
            assert_eq!(queued, worker_id);

            let closed_auto = "1 artifact · /artifact to review\n──────────\n> Auto mode: edits & safe commands auto-approved (shift+tab to cycle)\n──────────\n? for shortcuts                     auto · Gemini 4 Carbon · high";
            let open_auto = "1 artifact · /artifact to review\n──────────\n>\n──────────\nAction required (1 left)\n› □ new proposal.md   open  approve reject\n\nKeyboard: ↑/↓ Navigate  y/n Approve/reject  shift+a Approve all  p Preview  esc Done\nauto · Gemini 4 Carbon · high";
            {
                let pending = &d.control.dialog_deliveries[&worker_id];
                let standing = d.delivery_standing(worker_id, pending).expect("standing revise");
                assert_eq!(
                    dialog_step_for(
                        SessionKind::Agy,
                        standing,
                        closed_auto,
                        80,
                        None,
                        &pending.walk
                    ),
                    Ok(DialogStep::OpenArtifacts)
                );
                assert_eq!(
                    dialog_step_for(SessionKind::Agy, standing, open_auto, 80, None, &pending.walk),
                    Ok(DialogStep::ReviewArtifact { accept: false })
                );
            }

            {
                let pending = d.control.dialog_deliveries.get_mut(&worker_id).unwrap();
                pending.walk.artifacts_opened = true;
                pending.confirm = Some(Instant::now() + Duration::from_secs(10));
            }
            // Wrong filename receipt (`other.md`) does not confirm `proposal.md`.
            let pre_hdr = serde_json::json!({"v": 1, "session": worker_id.to_string(), "event": crate::agents::agy::PRE_INVOCATION});
            let wrong_pre = serde_json::json!({
                "conversationId": lead,
                "invocationNum": 0,
                "lastUserInput": "[Rejected] other.md\n"
            });
            d.on_hook(
                crate::ingest::parse_frame(format!("{pre_hdr}\n{wrong_pre}").as_bytes()).unwrap(),
            );
            assert!(!d.control.dialog_deliveries[&worker_id].walk.decision_seen);
            d.control.dialog_deliveries.remove(&worker_id);

            // Re-witness `proposal.md`, queue crown revise, and verify `[Rejected] proposal.md` confirms it.
            d.on_hook(
                crate::ingest::parse_frame(format!("{header}\n{post_payload}").as_bytes()).unwrap(),
            );
            d.on_hook(
                crate::ingest::parse_frame(format!("{title_hdr}\n{title_payload}").as_bytes())
                    .unwrap(),
            );
            let request2 = d
                .board
                .session(worker_id)
                .and_then(|s| s.agy_plan_request.clone())
                .expect("re-bound proposal.md request");
            d.crown_plan_revise(
                crown_ticket,
                crown_session,
                worker_ticket,
                &worker_key,
                &request2,
                "Split into two commits".into(),
            )
            .expect("agy revise queued");
            {
                let pending = d.control.dialog_deliveries.get_mut(&worker_id).unwrap();
                pending.walk.artifacts_opened = true;
                pending.confirm = Some(Instant::now() + Duration::from_secs(10));
            }
            let right_pre = serde_json::json!({
                "conversationId": lead,
                "invocationNum": 0,
                "lastUserInput": "[Rejected] proposal.md\n"
            });
            d.on_hook(
                crate::ingest::parse_frame(format!("{pre_hdr}\n{right_pre}").as_bytes()).unwrap(),
            );
            assert!(d.control.dialog_deliveries[&worker_id].walk.decision_seen);
            d.control.dialog_deliveries.remove(&worker_id);

            // T-1556: rich Markdown artifact (`├──`, `\t`, `⚠️`) alongside a manual `write_note`
            // exposes `needs_you.request` and `needs_you.plan` (never `"review in agy's pane"`),
            // survives daemon dialog recovery and sibling note edits, and withdraws only when
            // `plan_note` itself is edited.
            let Response::NoteWritten { note: Some(manual_note) } = d.write_note(
                worker_ticket,
                None,
                "# Proposal summary\n\nManual note written alongside artifact.".into(),
                None,
                &Principal::Agent { session: worker_id },
            ) else {
                panic!("manual write_note")
            };
            let rich_body = "# T-1554 Proposal\n\n├── server.rs\n└──\tartifacts.rs ⚠️\n";
            std::fs::write(&proposal_path, rich_body).unwrap();
            std::fs::write(
                conv_dir.join("proposal.md.metadata.json"),
                r#"{"userFacing":true,"requestFeedback":true}"#,
            )
            .unwrap();
            let transcript_dir = conv_dir.join(".system_generated/logs");
            std::fs::create_dir_all(&transcript_dir).unwrap();
            let transcript_file =
                transcript_dir.canonicalize().unwrap().join("transcript_full.jsonl");
            std::fs::write(
                &transcript_file,
                format!(
                    "{}\n",
                    serde_json::json!({
                        "step_index": 0,
                        "source": "USER_EXPLICIT",
                        "type": "USER_INPUT",
                        "content": "<USER_REQUEST>\nDraft T-1554 proposal\n</USER_REQUEST>"
                    })
                ),
            )
            .unwrap();
            d.board.sessions.iter_mut().find(|s| s.id == worker_id).unwrap().transcript_path =
                Some(transcript_file.to_string_lossy().into_owned());
            d.on_hook(
                crate::ingest::parse_frame(format!("{header}\n{post_payload}").as_bytes()).unwrap(),
            );
            d.on_hook(
                crate::ingest::parse_frame(format!("{title_hdr}\n{title_payload}").as_bytes())
                    .unwrap(),
            );

            let needs = d.agent_needs_you(worker_ticket, true).expect("needs_you on rich artifact");
            assert_eq!(needs.reason, "plan");
            assert_eq!(needs.detail, None, "must not fall back to review in agy's pane");
            let rich_req = needs.request.expect("bound request for rich artifact");
            assert!(rich_req.ends_with("/proposal.md"), "{rich_req}");
            let shown_plan = needs.plan.expect("needs_you.plan present");
            assert!(
                shown_plan.contains("├── server.rs") && !shown_plan.contains('\u{fe0f}'),
                "{shown_plan:?}"
            );
            let plan_note_id = d.board.session(worker_id).and_then(|s| s.plan_note).unwrap();
            assert_ne!(plan_note_id, manual_note, "manual note and plan_note are distinct");

            // Editing the manual note or adding another note keeps the bound plan intact.
            assert!(matches!(
                d.write_note(
                    worker_ticket,
                    Some(manual_note),
                    "# Proposal summary\n\nUpdated manual note.".into(),
                    None,
                    &Principal::Agent { session: worker_id },
                ),
                Response::NoteWritten { note: Some(_) }
            ));
            assert_eq!(
                d.agent_needs_you(worker_ticket, true).and_then(|n| n.request),
                Some(rich_req.clone())
            );

            // Simulate daemon handover: `dialogs` and `agy_artifact` start empty, `recover_persisted_agy_plans`
            // rebuilds the projection from the verified request, transcript seal, file stamp, and saved `plan_note`.
            d.control.dialogs.clear();
            d.control.dialogs_read.clear();
            d.board.sessions.iter_mut().find(|s| s.id == worker_id).unwrap().agy_artifact =
                mesimon_core::board::AgyArtifact::Unseen;
            d.recover_persisted_agy_plans();
            let recovered =
                d.agent_needs_you(worker_ticket, true).expect("recovered needs_you after restart");
            assert_eq!(recovered.detail, None);
            assert_eq!(recovered.request.as_deref(), Some(rich_req.as_str()));
            assert!(recovered.plan.as_deref().is_some_and(|p| p.contains("├── server.rs")));

            // FIFO at the saved note path fails closed without blocking startup recovery.
            let saved_note_path = crate::store::note_path(&d.paths, &worker_key, plan_note_id);
            let saved_note_bytes = std::fs::read(&saved_note_path).unwrap();
            std::fs::remove_file(&saved_note_path).unwrap();
            let c_fifo = std::ffi::CString::new(saved_note_path.to_str().unwrap()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);
            d.control.dialogs.clear();
            d.recover_persisted_agy_plans();
            let fifo_needs = d.agent_needs_you(worker_ticket, true).unwrap();
            assert_eq!(fifo_needs.detail.as_deref(), Some(crate::agents::agy::artifacts::IN_PANE));
            assert!(fifo_needs.request.is_none());
            std::fs::remove_file(&saved_note_path).unwrap();
            std::fs::write(&saved_note_path, &saved_note_bytes).unwrap();

            // Start a fresh turn, re-project `rich_req`, and verify crown revise passes `saved_plan == plan_note_body`.
            let next_turn = serde_json::json!({
                "conversationId": lead,
                "invocationNum": 0,
                "lastUserInput": "Revise proposal"
            });
            d.on_hook(
                crate::ingest::parse_frame(format!("{pre_hdr}\n{next_turn}").as_bytes()).unwrap(),
            );
            d.on_hook(
                crate::ingest::parse_frame(format!("{header}\n{post_payload}").as_bytes()).unwrap(),
            );
            d.on_hook(
                crate::ingest::parse_frame(format!("{title_hdr}\n{title_payload}").as_bytes())
                    .unwrap(),
            );
            let rich_req = d.agent_needs_you(worker_ticket, true).unwrap().request.unwrap();
            d.crown_plan_revise(
                crown_ticket,
                crown_session,
                worker_ticket,
                &worker_key,
                &rich_req,
                "Keep the tree diagram and split into two commits".into(),
            )
            .expect("crown revise accepted on rich artifact");
            d.control.dialog_deliveries.remove(&worker_id);

            // Editing `plan_note` itself withdraws the decision to pane-only review.
            assert!(matches!(
                d.write_note(
                    worker_ticket,
                    Some(plan_note_id),
                    "Edited plan note".into(),
                    None,
                    &Principal::Local,
                ),
                Response::NoteWritten { note: Some(_) }
            ));
            let withdrawn = d.agent_needs_you(worker_ticket, true).unwrap();
            assert_eq!(withdrawn.detail.as_deref(), Some(crate::agents::agy::artifacts::IN_PANE));
            assert!(withdrawn.request.is_none());

            // Oversized (> 1 MiB) v2 revision on the next turn replaces the ticket's `plan_note`
            // with v2's bounded preview while withholding decision eligibility (`request == None`).
            d.on_hook(
                crate::ingest::parse_frame(format!("{pre_hdr}\n{next_turn}").as_bytes()).unwrap(),
            );
            let huge_v2 = format!("# Oversized v2\n\n{}", "z".repeat(1_048_577 - 16));
            std::fs::write(&proposal_path, &huge_v2).unwrap();
            d.on_hook(
                crate::ingest::parse_frame(format!("{header}\n{post_payload}").as_bytes()).unwrap(),
            );
            d.on_hook(
                crate::ingest::parse_frame(format!("{title_hdr}\n{title_payload}").as_bytes())
                    .unwrap(),
            );
            let huge_needs = d.agent_needs_you(worker_ticket, true).unwrap();
            assert!(huge_needs.request.is_none());
            assert_eq!(huge_needs.detail.as_deref(), Some(crate::agents::agy::artifacts::IN_PANE));
            let saved_v2 = crate::store::read_note(&d.paths, &worker_key, plan_note_id).unwrap();
            assert!(
                saved_v2.starts_with("# Oversized v2")
                    && saved_v2.contains("[Preview truncated · full artifact: 1048577 bytes]"),
                "ticket plan_note must show v2 preview, not stale v1"
            );

            // Verified automatic background wake (`invocationNum == 0`, `agy_automatic == true`) on a
            // crown-started worker stopped at a plan with an open hand preserves the unanswered hand
            // when `Running` settles.
            d.on_hook(
                crate::ingest::parse_frame(format!("{pre_hdr}\n{next_turn}").as_bytes()).unwrap(),
            );
            std::fs::write(&proposal_path, rich_body).unwrap();
            d.on_hook(
                crate::ingest::parse_frame(format!("{header}\n{post_payload}").as_bytes()).unwrap(),
            );
            d.on_hook(
                crate::ingest::parse_frame(format!("{title_hdr}\n{title_payload}").as_bytes())
                    .unwrap(),
            );
            assert_eq!(
                d.board.session(worker_id).unwrap().state,
                SessionState::RequiresAction { reason: mesimon_core::board::Reason::Plan }
            );
            assert!(matches!(
                d.agent_raise_hand(
                    &Principal::Agent { session: worker_id },
                    worker_ticket,
                    "Confirm migration rollback order",
                ),
                Response::AgentRaised { .. }
            ));
            assert!(d.board.ticket(worker_ticket).unwrap().raised.is_some());
            let auto_pre = serde_json::json!({
                "conversationId": lead,
                "invocationNum": 0,
                "initialNumSteps": 1,
                "lastUserInput": "Draft T-1554 proposal"
            });
            d.on_observed_hook(
                crate::ingest::parse_frame(format!("{pre_hdr}\n{auto_pre}").as_bytes()).unwrap(),
                true,
            );
            let change = d
                .machines
                .get_mut(&worker_id)
                .and_then(|m| m.tick_parked(now_ms() + 5_000, 60_000))
                .expect("pending Running transition settles");
            assert!(change.automatic_prompt, "automatic wake must preserve automatic_prompt");
            d.apply_change(worker_id, &change, None, None);
            assert_eq!(d.board.session(worker_id).unwrap().state, SessionState::Running);
            assert!(
                d.board.ticket(worker_ticket).unwrap().raised.is_some(),
                "verified automatic wake must not lower worker's unanswered hand"
            );
        });
    }
}

#[cfg(test)]
mod t1527_remote_awake_tests {
    use super::*;

    fn paired_daemon(
        dir: &std::path::Path,
    ) -> (Daemon, mesimon_team::crypto::DeviceKeys, Grant, String) {
        let (mut d, _, _rx) = super::super::queued_person_push_tests::daemon(dir);
        let credential = mesimon_team::wire::Credential::generate();
        d.control.identity = Some(hex::encode(&credential.hash()));
        let relay = mesimon_team::relay::RelayEndpoint::parse("relay.example:9000").unwrap();
        d.team.device = Some(crate::team::device::DeviceFile {
            credential: Some(credential),
            ..crate::team::device::DeviceFile::fresh("host".into(), relay)
        });
        let host_keys = mesimon_team::crypto::DeviceKeys::generate();
        let phone_keys = mesimon_team::crypto::DeviceKeys::generate();
        let board_id = BoardId::random();
        let grant = Grant {
            revocation_gen: 0,
            seen: Default::default(),
            id: BoardId::random(),
            device: phone_keys.id(),
            public: phone_keys.public(),
            name: "Phone".into(),
            paired_ms: 0,
        };
        let challenge = ObjectId::random();
        let (channel, _) = Channel::host(
            board_id,
            grant.id,
            d.control.incarnation,
            phone_keys.public(),
            &host_keys,
            serde_json::json!({}),
            challenge,
        )
        .unwrap();
        let host_id = host_keys.id();
        d.control.keys = Some(host_keys);
        d.control.stored = Some(Stored {
            schema: 1,
            board: board_id,
            host: host_id,
            grants: vec![grant.clone()],
            filed: Vec::new(),
            noted: Vec::new(),
            shelf_off: false,
            seat: SeatCache::default(),
            confirmed_team: None,
        });
        let peer_id = "peer-1".to_string();
        d.control.peers.insert(
            peer_id.clone(),
            Peer {
                grant: grant.id,
                device: phone_keys.id(),
                channel,
                subscribed: true,
                foreground: None,
                foreground_seen: None,
                floor: 1,
                ceiling: 1_000_000,
                high: 0,
            },
        );
        (d, phone_keys, grant, peer_id)
    }

    fn cmd(d: &Daemon, id: u64, request: api::Request) -> api::Command {
        api::Command { incarnation: d.control.incarnation.to_hex(), id, request }
    }

    /// Blockers #1 & #2: passive Note prefetches and initial reconnect
    /// Foreground(None -> Some(T)) do not arm the 15-min timer; deliberate
    /// ticket switches and async Transcript history scrolls (`before: Some`) do.
    #[test]
    fn passive_note_and_reconnect_foreground_do_not_arm_but_history_scroll_does() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _, peer) = paired_daemon(dir.path());
        let session = d.board.sessions[0].id;
        let t1 = d.board.sessions[0].ticket;
        let t2 = ulid::Ulid(222);
        let mk_ticket = |id: ulid::Ulid, key: &str| -> Ticket {
            serde_json::from_value(serde_json::json!({
                "id": id.to_string(),
                "short_key": key,
                "title": key,
                "column": "TODO",
                "order": key,
                "created_at": "@0"
            }))
            .unwrap()
        };
        d.board.tickets.push(mk_ticket(t1, "T-1"));
        d.board.tickets.push(mk_ticket(t2, "T-2"));

        // Write a real transcript file so `control_transcript` takes the async
        // background-read path (returning `None` from `control_transcript`).
        let transcript_path = dir.path().join("transcript.jsonl");
        std::fs::write(&transcript_path, "{\"type\":\"user\",\"message\":{\"content\":\"hi\"}}\n")
            .unwrap();
        d.board.sessions[0].transcript_path = Some(transcript_path.to_string_lossy().into_owned());

        // 1. Reconnect Foreground (None -> Some(t1)) is passive.
        d.control_command(
            &peer,
            cmd(&d, 1, api::Request::Foreground { ticket: Some(t1.to_string()) }),
        );
        assert!(
            !d.control.remote_awake_policy.is_engaged(Instant::now()),
            "initial Foreground on connect/reconnect must not arm keep-awake"
        );

        // 2. Passive Note body prefetch does not arm.
        d.control_command(
            &peer,
            cmd(&d, 2, api::Request::Note { ticket: t1.to_string(), note: "01".into() }),
        );
        assert!(
            !d.control.remote_awake_policy.is_engaged(Instant::now()),
            "Note body read must not arm keep-awake"
        );

        // 3. Explicit ticket switch (Some(t1) -> Some(t2)) DOES arm.
        d.control_command(
            &peer,
            cmd(&d, 3, api::Request::Foreground { ticket: Some(t2.to_string()) }),
        );
        assert!(
            d.control.remote_awake_policy.is_engaged(Instant::now()),
            "switching from one known ticket to another must arm keep-awake"
        );

        // 4. Phone tapping a ticket from the board list (`None -> Some(None) -> Some(Some(t1))`):
        // initial connect on board list is passive; tapping a ticket IS interactive.
        let peer2 = "peer-phone".to_string();
        let (ch2, _) = Channel::host(
            d.control.stored.as_ref().unwrap().board,
            d.control.stored.as_ref().unwrap().grants[0].id,
            d.control.incarnation,
            d.control.stored.as_ref().unwrap().grants[0].public,
            d.control.keys.as_ref().unwrap(),
            serde_json::json!({}),
            ObjectId::random(),
        )
        .unwrap();
        d.control.peers.insert(
            peer2.clone(),
            Peer {
                grant: d.control.stored.as_ref().unwrap().grants[0].id,
                device: d.control.stored.as_ref().unwrap().grants[0].device,
                channel: ch2,
                subscribed: true,
                foreground: None,
                foreground_seen: None,
                floor: 1,
                ceiling: 1_000_000,
                high: 0,
            },
        );
        d.control.remote_awake_policy.clear();
        d.control_command(&peer2, cmd(&d, 1, api::Request::Foreground { ticket: None }));
        assert!(
            !d.control.remote_awake_policy.is_engaged(Instant::now()),
            "initial Foreground(None) on board list must be passive"
        );
        d.control_command(
            &peer2,
            cmd(&d, 2, api::Request::Foreground { ticket: Some(t1.to_string()) }),
        );
        assert!(
            d.control.remote_awake_policy.is_engaged(Instant::now()),
            "phone tapping a ticket from the board list (Some(None) -> Some(Some(T))) must arm"
        );

        // 5. Async Transcript history scroll (`before: Some`) re-arms despite early return.
        d.control.remote_awake_policy.clear();
        assert!(!d.control.remote_awake_policy.is_engaged(Instant::now()));
        d.control_command(
            &peer,
            cmd(
                &d,
                4,
                api::Request::Transcript {
                    ticket: t1.to_string(),
                    session: session.to_string(),
                    before: Some(10),
                    after: None,
                    conversation: None,
                    limit: Some(10),
                },
            ),
        );
        assert!(
            d.control.remote_awake_policy.is_engaged(Instant::now()),
            "deliberate Transcript(before: Some) async dispatch must arm keep-awake"
        );

        // 6. Stale worker generation reports are ignored.
        let retired_gen = d.control.remote_awake_generation;
        d.control.remote_awake_stop_async();
        d.on_remote_awake(retired_gen, api::RemoteAwake::Holding);
        assert_eq!(
            d.control.awake, None,
            "retired worker generation must not overwrite awake state"
        );
        d.control.remote_awake_shutdown();
    }

    /// Blocker #3: discarded/revoked/replayed mail does not arm the timer;
    /// only a freshly accepted, authenticated mail item does.
    #[test]
    fn revoked_and_replayed_mail_do_not_arm_but_fresh_mail_does() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, phone_keys, grant, _) = paired_daemon(dir.path());
        let host_pub = d.control.keys.as_ref().unwrap().public();
        let board_id = d.control.stored.as_ref().unwrap().board;

        // 1. Unknown/revoked device mail is discarded and does not engage.
        let stranger = mesimon_team::crypto::DeviceKeys::generate();
        let bad_env = control::seal_mail(
            board_id,
            grant.id,
            &stranger,
            &host_pub,
            serde_json::json!({ "title": "Stranger" }),
        )
        .unwrap();
        d.control_mail(vec![control::MailItem { device: stranger.id(), envelope: bad_env }]);
        assert!(
            !d.control.remote_awake_policy.is_engaged(Instant::now()),
            "discarded stranger mail must not arm keep-awake"
        );

        // 2. Fresh authenticated mail ticket DOES engage.
        let good_env = control::seal_mail(
            board_id,
            grant.id,
            &phone_keys,
            &host_pub,
            serde_json::json!({ "title": "From phone" }),
        )
        .unwrap();
        d.control_mail(vec![control::MailItem {
            device: phone_keys.id(),
            envelope: good_env.clone(),
        }]);
        assert!(
            d.control.remote_awake_policy.is_engaged(Instant::now()),
            "freshly accepted mail ticket must arm keep-awake"
        );

        // 3. Replaying the same already-filed envelope does NOT re-arm.
        d.control.remote_awake_policy.clear();
        d.control_mail(vec![control::MailItem { device: phone_keys.id(), envelope: good_env }]);
        assert!(
            !d.control.remote_awake_policy.is_engaged(Instant::now()),
            "replayed mail envelope must not re-arm keep-awake"
        );
        d.control.remote_awake_shutdown();
    }

    /// Blocker #7: a live `!` foreground command recorded in `self.foregrounds`
    /// counts as active work and extends an engaged Remote Control window.
    #[test]
    fn live_foreground_command_extends_engaged_remote_awake_window() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _, _) = paired_daemon(dir.path());
        let sid = d.board.sessions[0].id;
        d.board.sessions[0].state = SessionState::Idle { stop_reason: StopReason::EndTurn };
        d.owed.clear();
        assert!(!d.control_agents_working(), "idle seat with no foreground is quiet");

        d.foregrounds.insert(sid, "cargo test".into());
        assert!(
            d.control_agents_working(),
            "live foreground `!` command must count as active work for remote keep-awake"
        );
        d.control.remote_awake_shutdown();
    }
}

#[cfg(test)]
mod answer_projection {
    use super::*;
    #[test]
    fn delivered_asks_leave_the_phone_open_rows_without_removing_legacy_notices() {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let (d, _, _rx) = crate::server::queued_person_push_tests::daemon(dir.path());
        let s = &d.board.sessions[0];
        let mut t = crate::server::queued_person_push_tests::worker_ticket(s.ticket, "REVIEW", "a");
        let by = mesimon_core::person_hand::author(s.id);
        t.open_hands=serde_json::from_value(serde_json::json!([
            {"id":"done","reason":"Paper?","at_ms":1,"by":by,"ask":{"kind":"question","why":"Quote"},"status":"delivered"},
            {"id":"legacy","reason":"Printer online","at_ms":2,"by":by}
        ])).unwrap();
        assert_eq!(phone_hands(&t, s).into_iter().map(|r| r.id).collect::<Vec<_>>(), ["legacy"]);
    }
}

#[cfg(test)]
mod seat_control_tests {
    //! T-1620: the seat's Remote Control. A browser paired on one computer
    //! of the person's own seat connects to the others with no second code,
    //! a browser withdrawn on one is withdrawn on all, and a start meant for
    //! another computer is never taken here.
    use super::*;
    use crate::team::state::TeamState;
    use mesimon_team::crypto::DeviceKeys;
    use mesimon_team::wire::Role;

    struct Bed {
        _dir: tempfile::TempDir,
        d: Daemon,
        rx: std::sync::mpsc::Receiver<Msg>,
        /// This host's Remote Control frames to the relay.
        wires: std::sync::mpsc::Receiver<Wire>,
        host: DeviceKeys,
        team_board: BoardId,
        /// The paired phone, here.
        phone: DeviceKeys,
        grant: BoardId,
        peer: String,
    }

    /// A Mac signed in as "Studio", owner of its shared board, Remote
    /// Control on with one phone paired and connected; `siblings` are
    /// the seat's other computers, as its owner chain certifies them.
    fn bed(siblings: &[&DeviceKeys]) -> Bed {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, rx) = super::super::queued_person_push_tests::daemon(dir.path());
        let credential = mesimon_team::wire::Credential::generate();
        d.control.identity = Some(hex::encode(&credential.hash()));
        let relay = mesimon_team::relay::RelayEndpoint::parse("relay.example:9000").unwrap();
        d.team.device = Some(crate::team::device::DeviceFile {
            credential: Some(credential),
            ..crate::team::device::DeviceFile::fresh("Studio".into(), relay)
        });
        let host = d.team.device.as_ref().unwrap().keys().unwrap();
        let phone = DeviceKeys::generate();
        let grant = BoardId::random();
        let board = BoardId::random();
        let (channel, _) = Channel::host(
            board,
            grant,
            d.control.incarnation,
            phone.public(),
            &host,
            serde_json::json!({}),
            ObjectId::random(),
        )
        .unwrap();
        d.control.keys = Some(d.team.device.as_ref().unwrap().keys().unwrap());
        d.control.stored = Some(Stored {
            schema: 1,
            board,
            host: host.id(),
            grants: vec![Grant {
                revocation_gen: 0,
                seen: Default::default(),
                id: grant,
                device: phone.id(),
                public: phone.public(),
                name: "Phone".into(),
                paired_ms: 0,
            }],
            filed: Vec::new(),
            noted: Vec::new(),
            shelf_off: false,
            seat: SeatCache::default(),
            confirmed_team: None,
        });
        let peer = "peer-1".to_string();
        d.control.peers.insert(
            peer.clone(),
            Peer {
                grant,
                device: phone.id(),
                channel,
                subscribed: true,
                foreground: None,
                foreground_seen: None,
                floor: 1,
                ceiling: 1_000_000,
                high: 0,
            },
        );
        let (tx, wires) = std::sync::mpsc::sync_channel(64);
        d.control.jobs = Some(tx);
        d.control.online = true;
        let team_board = BoardId::random();
        let mut state = TeamState::new(team_board, Role::Owner, false, "Amit".into());
        state.verified_owner = Some(host.id().to_hex());
        for keys in std::iter::once(&host).chain(siblings.iter().copied()) {
            state.verified_owners.insert(keys.id().to_hex(), keys.public());
        }
        *d.team_state_for_test() = Some(state);
        // The relay took this host's control board bound to the team board
        // (T-1631): what the seat is told of it.
        d.control.bound = Some((board, team_board));
        // The seat's copy names this control board (T-1665).
        d.control.advertised = Some((board, team_board));
        Bed { _dir: dir, d, rx, wires, host, team_board, phone, grant, peer }
    }

    /// A sibling's entry in the seat-control object, its keys as it says them.
    fn host_entry(
        keys: &DeviceKeys,
        control_board: BoardId,
        browsers: &[DeviceId],
    ) -> SharedControlHost {
        SharedControlHost {
            host: keys.id().to_hex(),
            control_board: control_board.to_hex(),
            browsers: browsers.iter().map(|b| b.to_hex()).collect(),
            host_sign: Some(hex::encode(&keys.public().sign)),
            host_kex: Some(hex::encode(&keys.public().kex)),
            applied: None,
            reader: mesimon_core::team::SEAT_CONTROL_READER,
            grants: Vec::new(),
        }
    }

    /// A copy as a sibling writes it (T-1665): each host entry names the
    /// grants it holds, those of the live peers it lists.
    fn held(mut c: SharedSeatControl) -> SharedSeatControl {
        for h in &mut c.hosts {
            if h.grants.is_empty() {
                h.grants = c
                    .peers
                    .iter()
                    .filter(|p| !p.revoked && h.browsers.contains(&p.device))
                    .map(|p| p.grant.clone())
                    .collect();
            }
        }
        c
    }

    /// Whether this computer's own entry names a control board: once the
    /// relay bound it (T-1631). Unbound, the entry says what it enforces and
    /// holds alone (T-1665).
    fn names_board(d: &Daemon, me: &str) -> bool {
        d.control_seat_snapshot().hosts.iter().any(|h| h.host == me && !h.control_board.is_empty())
    }

    /// Take a sibling's copy as `held` writes it.
    fn take(d: &mut Daemon, c: &SharedSeatControl) -> bool {
        d.control_apply_seat_control(&held(c.clone()))
    }

    fn peer_entry(keys: &DeviceKeys, grant: BoardId, revoked: bool) -> SharedControlPeer {
        SharedControlPeer {
            revocation_gen: 0,
            seen: Default::default(),
            by: String::new(),
            device: keys.id().to_hex(),
            name: "Tablet".into(),
            sign: hex::encode(&keys.public().sign),
            kex: hex::encode(&keys.public().kex),
            grant: grant.to_hex(),
            revoked,
            at_ms: 0,
        }
    }

    fn grants(d: &Daemon) -> Vec<(BoardId, DeviceId)> {
        d.control.stored.as_ref().unwrap().grants.iter().map(|g| (g.id, g.device)).collect()
    }

    fn hosts_published(wires: &std::sync::mpsc::Receiver<Wire>) -> Vec<Vec<DeviceId>> {
        wires
            .try_iter()
            .filter_map(|w| match w {
                Wire::Host { devices, .. } => Some(devices),
                _ => None,
            })
            .collect()
    }

    /// FABLE-M2 + ASTRA-H (T-1627): this host's board tells the relay which
    /// team board it serves; a lost Mac removed from the seat has every
    /// browser on its Remote Control board withdrawn there, owed until the
    /// relay acknowledges each, and a paired phone learns it was revoked.
    #[test]
    fn a_revoked_mac_withdraws_its_browsers_and_the_phone_learns_it() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        let desk_board = BoardId::random();
        let tablet = DeviceKeys::generate();
        let _ = take(
            &mut b.d,
            &SharedSeatControl {
                sweeps: Default::default(),
                revoked_gens: Default::default(),
                revoked_buckets: Default::default(),
                withdrawals: Default::default(),
                hosts: vec![host_entry(&desk, desk_board, &[b.phone.id(), tablet.id()])],
                peers: vec![peer_entry(&b.phone, b.grant, false)],
            },
        );
        while b.wires.try_recv().is_ok() {}
        b.d.control_publish();
        let team_board = b.team_board;
        assert!(b
            .wires
            .try_iter()
            .any(|w| matches!(w, Wire::Host { team_board: Some(t), .. } if t == team_board)));
        let Response::Ok = b.d.team_revoke(desk.id().to_hex()) else { panic!("removal") };
        let state = b.d.team_state().unwrap();
        assert!(state.revoked_devices().contains(&desk.id()));
        for browser in [b.phone.id(), tablet.id()] {
            assert!(state.owed_control_revokes.contains(&(desk_board.to_hex(), browser.to_hex())));
        }
        let paired = Principal::Paired { device: b.phone.id().to_hex(), grant: b.grant.to_hex() };
        let (Reply::Board { revoked_hosts, .. }, _) = b.d.control_board_for(&paired) else {
            panic!("board")
        };
        assert_eq!(revoked_hosts, vec![desk.id().to_hex()]);
    }

    /// Cold review of T-1627 (BLOCKER 1): a computer with Remote Control off
    /// keeps the seat's copy in `team.json`, so after a restart (its cursor
    /// past the seat-control record) removing a lost Mac still owes the
    /// withdrawal of every browser on that Mac's board.
    #[test]
    fn the_seats_remote_control_survives_a_restart_with_remote_control_off() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        b.d.control.stored = None;
        let desk_board = BoardId::random();
        let _ = take(
            &mut b.d,
            &SharedSeatControl {
                sweeps: Default::default(),
                revoked_gens: Default::default(),
                revoked_buckets: Default::default(),
                withdrawals: Default::default(),
                hosts: vec![host_entry(&desk, desk_board, &[b.phone.id()])],
                peers: vec![peer_entry(&b.phone, b.grant, true)],
            },
        );
        assert!(!b.d.control.seat.hosts.is_empty());
        // A restart: nothing in memory, no mesophon.json, the team file read.
        let saved = TeamState::load(&b.d.paths.team_file()).unwrap().unwrap();
        assert!(!saved.seat_control.withdrawn.is_empty(), "the watermark is saved too");
        *b.d.team_state_for_test() = Some(saved);
        b.d.control.seat = SeatCache::default();
        b.d.control_start();
        assert!(b.d.control.stored.is_none());
        assert_eq!(b.d.control.seat.hosts.len(), 1, "the desk's board, read back");
        let Response::Ok = b.d.team_revoke(desk.id().to_hex()) else { panic!("removal") };
        assert!(b
            .d
            .team_state()
            .unwrap()
            .owed_control_revokes
            .contains(&(desk_board.to_hex(), b.phone.id().to_hex())));
    }

    /// A-H4 (T-1631): a seat-control object whose withdrawals could not be
    /// saved is not taken (the seat sync defers it, its revision not
    /// recorded), and taken again once the save works.
    #[test]
    fn a_seat_control_save_that_fails_takes_nothing_and_is_taken_again() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        let team_file = b.d.paths.team_file();
        let _ = std::fs::remove_file(&team_file);
        std::fs::create_dir_all(&team_file).unwrap();
        let withdrawn = SharedSeatControl {
            sweeps: Default::default(),
            hosts: vec![host_entry(&desk, BoardId::random(), &[])],
            peers: vec![peer_entry(&b.phone, b.grant, true)],
            revoked_gens: [(b.phone.id().to_hex(), 1)].into(),
            revoked_buckets: Default::default(),
            withdrawals: Default::default(),
        };
        let before = b.d.control.seat.clone();
        assert!(!take(&mut b.d, &withdrawn), "a failed save is no success");
        assert_eq!(b.d.control.seat, before, "nothing of it kept");
        std::fs::remove_dir(&team_file).unwrap();
        assert!(take(&mut b.d, &withdrawn));
        assert!(grants(&b.d).is_empty(), "taken on the retry");
    }

    /// A-H4 (T-1631): a crash between an unpair's two saves left the
    /// grant in `mesophon.json` and its withdrawal in `team.json`. The start
    /// strips it, and saves, before any browser connects.
    #[test]
    fn a_withdrawal_saved_before_a_crash_strips_the_grant_at_start() {
        let mut b = bed(&[]);
        let stored = b.d.control.stored.clone().unwrap();
        b.d.control_save(&stored).unwrap();
        let mut seat = SeatCache::default();
        seat.peers.push(SharedControlPeer {
            device: b.phone.id().to_hex(),
            grant: b.grant.to_hex(),
            revoked: true,
            revocation_gen: 1,
            ..Default::default()
        });
        seat.revoke_gen(&b.phone.id().to_hex(), 1);
        b.d.team_state_mut().unwrap().seat_control = seat;
        assert!(b.d.team_save());
        b.d.control.stored = None;
        b.d.control.seat = SeatCache::default();
        b.d.control_start();
        assert!(grants(&b.d).is_empty(), "never served after the restart");
        let disk: Stored = serde_json::from_slice(
            &std::fs::read(b.d.paths.state_dir.join("mesophon.json")).unwrap(),
        )
        .unwrap();
        assert!(disk.grants.is_empty(), "and saved so");
    }

    /// T-1665 (Astra H1), replacing T-1631's number barrier: a number in a
    /// copy decides nothing here and none is sent. A concurrent pairing
    /// numbered past one passed it; a withdrawal is named by its maker.
    #[test]
    fn no_number_is_read_from_a_copy_or_sent() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        let phone = b.phone.id().to_hex();
        let copy = SharedSeatControl {
            sweeps: Default::default(),
            hosts: vec![host_entry(&desk, BoardId::random(), &[])],
            peers: Vec::new(),
            revoked_gens: [(phone.clone(), 5)].into(),
            revoked_buckets: [("3".into(), 9)].into(),
            withdrawals: Default::default(),
        };
        assert!(take(&mut b.d, &copy));
        assert_eq!(grants(&b.d).len(), 1, "a number alone withdraws nothing");
        assert_eq!(b.d.control.seat.revoked_gen(&phone), 0, "nor is it kept");
        let grant = grants(&b.d)[0].0;
        let Response::Mesophon { .. } =
            b.d.control_local(LocalAction::Revoke { grant: grant.to_hex() })
        else {
            panic!("revoke")
        };
        let snap = b.d.control_seat_snapshot();
        assert!(snap.revoked_gens.is_empty() && snap.revoked_buckets.is_empty(), "none sent");
        let me = b.host.id().to_hex();
        assert!(snap.withdrawals.get(&phone).is_some_and(|v| v.contains_key(&me)), "named");
    }

    /// A-H6 (T-1631): this host's control board is told to the seat only
    /// once the relay answered a `Host` publish that bound it to the team
    /// board.
    #[test]
    fn the_control_board_reaches_the_seat_only_once_the_relay_bound_it() {
        let mut b = bed(&[]);
        b.d.control.bound = None;
        let me = b.host.id().to_hex();
        assert!(!names_board(&b.d, &me), "unbound");
        b.d.control_publish();
        assert!(b
            .wires
            .try_iter()
            .any(|w| matches!(w, Wire::Host { team_board: Some(t), .. } if t == b.team_board)));
        let generation = b.d.control.generation;
        b.d.on_control(generation, NetEvent::Frame(Wire::Published { devices: None }));
        let board = b.d.control.stored.as_ref().unwrap().board;
        assert_eq!(b.d.control.bound, Some((board, b.team_board)));
        assert!(names_board(&b.d, &me), "bound");
    }

    /// Review of T-1631: a binding belongs to one control board on one
    /// connection. A publish made before the relay answers `Online` sends
    /// and queues nothing (its `Published` would answer a later binding); a
    /// new control board is never bound by an old one's answer; and a
    /// disable, another identity or a failed send forgets the binding.
    #[test]
    fn a_binding_is_one_control_boards_on_one_connection() {
        let mut b = bed(&[]);
        let me = b.host.id().to_hex();
        let board = b.d.control.stored.as_ref().unwrap().board;
        while b.wires.try_recv().is_ok() {}
        // Before `Online`: nothing goes, nothing is owed an answer.
        b.d.control.online = false;
        b.d.control.bound = None;
        b.d.control_publish();
        assert!(b.wires.try_recv().is_err(), "no frame before Online");
        assert!(b.d.control.in_flight_publish.is_none());
        b.d.control.online = true;
        b.d.control_publish();
        let generation = b.d.control.generation;
        b.d.on_control(generation, NetEvent::Frame(Wire::Published { devices: None }));
        assert_eq!(b.d.control.bound, Some((board, b.team_board)));
        // A fresh control board under the old binding is not bound. Only an
        // Enable makes one, and its relay confirmation is its own (T-1669).
        let fresh = b.d.control.stored.as_mut().unwrap();
        fresh.board = BoardId::random();
        fresh.confirmed_team = None;
        assert!(!names_board(&b.d, &me), "a new board");
        // A failed send forgets it.
        b.d.control.bound = Some((board, b.team_board));
        b.d.control.in_flight_publish = Some((board, Some(b.team_board)));
        let (full, _keep) = std::sync::mpsc::sync_channel(0);
        b.d.control.jobs = Some(full);
        b.d.control.send(Wire::Collect { board });
        assert!(b.d.control.bound.is_none() && b.d.control.in_flight_publish.is_none());
        // Another relay identity forgets it.
        b.d.control.bound = Some((board, b.team_board));
        b.d.control.identity = Some("another".into());
        b.d.control_tick();
        assert!(b.d.control.bound.is_none(), "another identity");
        // A disable forgets it.
        b.d.control.bound = Some((board, b.team_board));
        let _ = b.d.control_local(LocalAction::Disable);
        assert!(b.d.control.bound.is_none() && b.d.control.in_flight_publish.is_none(), "disabled");
    }

    /// A-M1 (T-1631): a computer that claimed a link projects no seat to a
    /// paired browser until the six characters certified it and its
    /// repository matched; nor does one that is no verified owner.
    #[test]
    fn a_pending_link_projects_no_seat_until_it_is_certified_and_matched() {
        let mut b = bed(&[]);
        let paired = Principal::Paired { device: b.phone.id().to_hex(), grant: b.grant.to_hex() };
        let seat_of = |d: &Daemon| match d.control_board_for(&paired).0 {
            Reply::Board { team_board, host_device, .. } => (team_board, host_device),
            _ => panic!("board"),
        };
        assert!(seat_of(&b.d).0.is_some(), "a certified owner's own seat");
        b.d.team_state_mut().unwrap().link_sas = Some("ABC123".into());
        assert_eq!(seat_of(&b.d), (None, None), "before the six characters");
        b.d.team_state_mut().unwrap().link_sas = None;
        b.d.team_state_mut().unwrap().awaiting_repo = Some(crate::team::state::AwaitingRepo {
            fingerprint: Default::default(),
            allow_empty_repo: false,
            matched: false,
        });
        assert_eq!(seat_of(&b.d), (None, None), "before the repository matched");
        b.d.team_state_mut().unwrap().awaiting_repo.as_mut().unwrap().matched = true;
        assert!(seat_of(&b.d).0.is_some());
        let me = b.host.id().to_hex();
        b.d.team_state_mut().unwrap().verified_owners.remove(&me);
        assert_eq!(seat_of(&b.d), (None, None), "no verified owner");
    }

    /// The seat's board, for each kind of asker: a paired browser on the
    /// person's own board learns the team board, this host and its pins to
    /// the sibling; the desk, a teammate's edit and a board this computer
    /// does not own learn none of it.
    #[test]
    fn only_a_paired_browser_on_its_own_seats_board_reads_the_seat() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        let desk_board = BoardId::random();
        let _ = take(
            &mut b.d,
            &SharedSeatControl {
                sweeps: Default::default(),
                revoked_gens: Default::default(),
                revoked_buckets: Default::default(),
                withdrawals: Default::default(),
                hosts: vec![host_entry(&desk, desk_board, &[b.phone.id()])],
                peers: vec![peer_entry(&b.phone, b.grant, false)],
            },
        );
        b.d.control_set_peer_presence(vec![PeerHost {
            device: desk.id().to_hex(),
            display_name: "Desk".into(),
            online: true,
            ..PeerHost::default()
        }]);
        let paired = Principal::Paired { device: b.phone.id().to_hex(), grant: b.grant.to_hex() };
        let (Reply::Board { team_board, host_device, host_name, peer_hosts, .. }, _) =
            b.d.control_board_for(&paired)
        else {
            panic!("board")
        };
        assert_eq!(team_board, Some(b.team_board.to_hex()));
        assert_eq!(host_device, Some(b.host.id().to_hex()));
        assert_eq!(host_name.as_deref(), Some("Studio"));
        assert_eq!(
            peer_hosts,
            vec![PeerHost {
                device: desk.id().to_hex(),
                display_name: "Desk".into(),
                online: true,
                tickets: vec![],
                control_board: Some(desk_board.to_hex()),
                host_sign: Some(hex::encode(&desk.public().sign)),
                host_kex: Some(hex::encode(&desk.public().kex)),
                grant: Some(b.grant.to_hex()),
                relay: None,
            }],
            "the pin a page connects to the desk by, with no second code"
        );

        let quiet = |reply: Reply| match reply {
            Reply::Board { team_board, host_device, host_name, peer_hosts, .. } => {
                team_board.is_none()
                    && host_device.is_none()
                    && host_name.is_none()
                    && peer_hosts.is_empty()
            }
            _ => false,
        };
        let remote = Principal::Remote { member: "Dana".into() };
        assert!(quiet(b.d.control_board_for(&remote).0), "a teammate's edit");
        assert!(quiet(b.d.control_board_for(&Principal::Local).0), "the desk");
        assert!(quiet(b.d.control_board().0));
        for role in [Role::Contributor, Role::Viewer] {
            b.d.team_state_for_test().as_mut().unwrap().role = role.word().into();
            assert!(quiet(b.d.control_board_for(&paired).0), "a board this computer joined");
        }
        b.d.team_state_for_test().as_mut().unwrap().role = Role::Owner.word().into();
        *b.d.team_state_for_test() = None;
        assert!(quiet(b.d.control_board_for(&paired).0), "an unshared board");
    }

    /// A browser the desk paired is registered here under the desk's grant:
    /// the relay hears it is this board's device, and its `Connect` (no
    /// pairing proof) is welcomed with that grant. What the chain does not
    /// vouch for registers nothing.
    #[test]
    fn a_browser_a_sibling_paired_connects_here_with_no_second_code() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        let tablet = DeviceKeys::generate();
        let tablet_grant = BoardId::random();
        let stranger = DeviceKeys::generate();
        let forged = DeviceKeys::generate();
        let mut lying = host_entry(&desk, BoardId::random(), &[forged.id()]);
        lying.host_sign = Some(hex::encode(&stranger.public().sign));
        let mut mismatched = peer_entry(&forged, BoardId::random(), false);
        mismatched.sign = hex::encode(&stranger.public().sign);
        let _ = take(
            &mut b.d,
            &SharedSeatControl {
                sweeps: Default::default(),
                revoked_gens: Default::default(),
                revoked_buckets: Default::default(),
                withdrawals: Default::default(),
                hosts: vec![
                    host_entry(&desk, BoardId::random(), &[b.phone.id(), tablet.id()]),
                    // Not of this seat: what it lists is no one's here.
                    host_entry(&stranger, BoardId::random(), &[forged.id()]),
                    lying,
                ],
                peers: vec![
                    peer_entry(&tablet, tablet_grant, false),
                    // Listed by no computer of the seat.
                    peer_entry(&forged, BoardId::random(), false),
                    // Keys that are not the device's.
                    mismatched,
                ],
            },
        );
        assert_eq!(
            grants(&b.d),
            vec![(b.grant, b.phone.id()), (tablet_grant, tablet.id())],
            "the tablet, under the desk's grant, and nothing the chain does not vouch for"
        );
        assert_eq!(hosts_published(&b.wires), vec![vec![b.phone.id(), tablet.id()]]);
        assert_eq!(b.d.control.seat.hosts.len(), 1, "the stranger and the liar are not cached");
        let welcomed =
            b.d.control_accept(tablet.id(), "Tablet".into(), tablet.public(), None).unwrap();
        assert_eq!(welcomed.id, tablet_grant, "the pin the desk's answer handed the page");

        // Saved with the grants, read back at the next start.
        b.d.control.stored = None;
        b.d.control.seat = SeatCache::default();
        b.d.control_start();
        assert_eq!(grants(&b.d).len(), 2);
        assert_eq!(b.d.control.seat.hosts.len(), 1);

        // The same object again changes nothing and publishes nothing.
        let again = b.d.control_seat_snapshot();
        let _ = take(&mut b.d, &again);
        assert!(hosts_published(&b.wires).is_empty());
        // A pairing here of a browser the seat knows keeps the seat's grant.
        b.d.control.stored.as_mut().unwrap().grants.retain(|g| g.id != tablet_grant);
        assert_eq!(b.d.control_seat_grant_of(tablet.id(), &tablet.public()), Some(tablet_grant));
    }

    /// The snapshot this host writes the seat from: its own board and keys,
    /// its browsers, the sibling it knows, and what was withdrawn.
    #[test]
    fn the_seat_snapshot_is_this_host_with_what_it_knows_of_the_others() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        let desk_board = BoardId::random();
        let old = BoardId::random();
        let _ = take(
            &mut b.d,
            &SharedSeatControl {
                sweeps: Default::default(),
                revoked_gens: Default::default(),
                revoked_buckets: Default::default(),
                withdrawals: Default::default(),
                hosts: vec![host_entry(&desk, desk_board, &[])],
                peers: vec![peer_entry(&DeviceKeys::generate(), old, true)],
            },
        );
        let snap = b.d.control_seat_snapshot();
        let board = b.d.control.stored.as_ref().unwrap().board;
        assert_eq!(
            snap.hosts,
            vec![
                // What it enforces rides its own entry (T-1653), with the
                // grants it holds (T-1665).
                SharedControlHost {
                    applied: Some(Default::default()),
                    grants: vec![b.grant.to_hex()],
                    ..host_entry(&b.host, board, &[b.phone.id()])
                },
                host_entry(&desk, desk_board, &[])
            ]
        );
        let grants: Vec<(&str, bool)> =
            snap.peers.iter().map(|p| (p.grant.as_str(), p.revoked)).collect();
        assert_eq!(grants, vec![(old.to_hex().as_str(), true), (b.grant.to_hex().as_str(), false)]);
        assert_eq!(snap.peers[1].sign, hex::encode(&b.phone.public().sign));
        // A computer released from the seat is no sibling of the snapshot.
        let state = b.d.team_state_for_test().as_mut().unwrap();
        state.verified_owners.remove(&desk.id().to_hex());
        assert_eq!(b.d.control_seat_snapshot().hosts.len(), 1);
    }

    /// Withdrawn on the desk while this Mac slept: on its next read of the
    /// seat, the grant goes, its connection is closed, the relay hears the
    /// board's devices without it, and a stale object that still lists it
    /// live never brings it back.
    #[test]
    fn a_browser_withdrawn_on_a_sibling_is_withdrawn_here() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        let desk_board = BoardId::random();
        let live = SharedSeatControl {
            sweeps: Default::default(),
            revoked_gens: Default::default(),
            revoked_buckets: Default::default(),
            withdrawals: Default::default(),
            hosts: vec![host_entry(&desk, desk_board, &[b.phone.id()])],
            peers: vec![peer_entry(&b.phone, b.grant, false)],
        };
        let _ = take(&mut b.d, &live);
        let _ = hosts_published(&b.wires);
        let _ = take(
            &mut b.d,
            &SharedSeatControl {
                sweeps: Default::default(),
                revoked_gens: Default::default(),
                revoked_buckets: Default::default(),
                withdrawals: Default::default(),
                hosts: vec![host_entry(&desk, desk_board, &[])],
                peers: vec![peer_entry(&b.phone, b.grant, true)],
            },
        );
        assert!(grants(&b.d).is_empty(), "the grant went");
        assert!(b.d.control.peers.is_empty(), "the live connection closed");
        let frames: Vec<Wire> = b.wires.try_iter().collect();
        assert!(frames.iter().any(|w| matches!(w, Wire::Close { peer } if *peer == b.peer)));
        assert!(frames
            .iter()
            .any(|w| matches!(w, Wire::Host { devices, .. } if devices.is_empty())));

        let _ = take(&mut b.d, &live);
        assert!(grants(&b.d).is_empty(), "a stale copy of the seat pairs nothing again");
        assert!(b.d.control_seat_snapshot().peers.iter().any(|p| p.revoked));
        assert_eq!(b.d.control_seat_grant_of(b.phone.id(), &b.phone.public()), None);
    }

    /// S5: unpaired here, the phone is withdrawn on every other computer of
    /// the seat at once, by each one's Remote Control board at the relay,
    /// and the seat-control object says so for the ones that sleep.
    #[test]
    fn withdrawing_a_browser_here_tells_every_siblings_relay() {
        let (desk, laptop) = (DeviceKeys::generate(), DeviceKeys::generate());
        let mut b = bed(&[&desk, &laptop]);
        let (desk_board, laptop_board) = (BoardId::random(), BoardId::random());
        let _ = take(
            &mut b.d,
            &SharedSeatControl {
                sweeps: Default::default(),
                revoked_gens: Default::default(),
                revoked_buckets: Default::default(),
                withdrawals: Default::default(),
                hosts: vec![
                    host_entry(&desk, desk_board, &[b.phone.id()]),
                    host_entry(&laptop, laptop_board, &[b.phone.id()]),
                ],
                peers: vec![peer_entry(&b.phone, b.grant, false)],
            },
        );
        while b.rx.try_recv().is_ok() {}
        let Response::Mesophon { .. } =
            b.d.control_local(LocalAction::Revoke { grant: b.grant.to_hex() })
        else {
            panic!("revoke")
        };
        assert!(grants(&b.d).is_empty());
        let snap = b.d.control_seat_snapshot();
        assert!(snap.peers.iter().any(|p| p.grant == b.grant.to_hex() && p.revoked));
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut told = Vec::new();
        while told.len() < 2 && Instant::now() < deadline {
            if let Ok(Msg::Team(done)) = b.rx.recv_timeout(Duration::from_millis(100)) {
                if let crate::team::sync::Tag::RevokeControlPeer(board, _) = done.tag {
                    told.push(board);
                }
            }
        }
        told.sort();
        let mut want = vec![desk_board.to_hex(), laptop_board.to_hex()];
        want.sort();
        assert_eq!(told, want, "one withdrawal per sibling's board, none waiting on another");
    }

    /// A start a page meant for the desk is refused here, naming the desk;
    /// one naming this computer starts here as one naming none does.
    #[test]
    fn a_start_meant_for_another_computer_is_refused_by_name() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        b.d.control_set_peer_presence(vec![PeerHost {
            device: desk.id().to_hex(),
            display_name: "Desk".into(),
            ..PeerHost::default()
        }]);
        let ticket = b.d.board.sessions[0].ticket.to_string();
        let start = |host: Option<String>| api::Request::Start {
            ticket: ticket.clone(),
            prompt: None,
            tier: None,
            uploads: vec![],
            host,
        };
        let command = |id, request| api::Command {
            incarnation: b.d.control.incarnation.to_hex(),
            id,
            request,
        };
        let c1 = command(1, start(Some(desk.id().to_hex())));
        let c2 = command(2, start(Some(BoardId::random().to_hex())));
        let c3 = command(3, start(Some(b.host.id().to_hex())));
        b.d.control_command(&b.peer.clone(), c1);
        b.d.control_command(&b.peer.clone(), c2);
        b.d.control_command(&b.peer.clone(), c3);
        let receipts = &b.d.control.receipts[&b.grant];
        let Some(Reply::Rejected { message }) = receipts.get(&1) else {
            panic!("{:?}", receipts.get(&1))
        };
        assert_eq!(message, "this computer starts agents only on itself: start it on Desk");
        let Some(Reply::Rejected { message }) = receipts.get(&2) else { panic!() };
        assert_eq!(
            message,
            "this computer starts agents only on itself, not on the computer named"
        );
        assert!(
            !matches!(receipts.get(&3), Some(Reply::Rejected { message }) if message.contains("only on itself")),
            "this computer's own id starts here: {:?}",
            receipts.get(&3)
        );
        // Before its presence says, the verified members name it.
        b.d.control_set_peer_presence(vec![]);
        b.d.team_state_for_test().as_mut().unwrap().verified_members.insert(
            desk.id().to_hex(),
            crate::team::state::VerifiedMember {
                public: desk.public(),
                display_name: "Desk".into(),
                role: Role::Owner,
                active: true,
            },
        );
        assert_eq!(
            b.d.control_elsewhere(&desk.id().to_hex()),
            "this computer starts agents only on itself: start it on Desk"
        );
    }

    /// The shelf holds the seat's facts for every paired browser, and each
    /// grant's sealed copy names its own grant at the sibling.
    #[test]
    fn each_grants_shelved_board_carries_its_own_pins() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        let tablet = DeviceKeys::generate();
        let tablet_grant = BoardId::random();
        let _ = take(
            &mut b.d,
            &SharedSeatControl {
                sweeps: Default::default(),
                revoked_gens: Default::default(),
                revoked_buckets: Default::default(),
                withdrawals: Default::default(),
                hosts: vec![host_entry(&desk, BoardId::random(), &[b.phone.id(), tablet.id()])],
                peers: vec![
                    peer_entry(&b.phone, b.grant, false),
                    peer_entry(&tablet, tablet_grant, false),
                ],
            },
        );
        let (board, _) = b.d.shelf_board_snapshot();
        let Reply::Board { team_board, peer_hosts, .. } = &board else { panic!() };
        assert_eq!(team_board.as_deref(), Some(b.team_board.to_hex().as_str()));
        assert_eq!(peer_hosts.len(), 1);
        assert_eq!(peer_hosts[0].grant, None, "the shared copy names no one's grant");
        let pin = |device: DeviceId| match b.d.control_shelf_pins(&board, device) {
            Some(Reply::Board { peer_hosts, .. }) => peer_hosts[0].grant.clone(),
            _ => panic!(),
        };
        assert_eq!(pin(b.phone.id()), Some(b.grant.to_hex()));
        assert_eq!(pin(tablet.id()), Some(tablet_grant.to_hex()));
        let before = b.d.control_seat_key();
        let _ = take(
            &mut b.d,
            &SharedSeatControl {
                sweeps: Default::default(),
                revoked_gens: Default::default(),
                revoked_buckets: Default::default(),
                withdrawals: Default::default(),
                hosts: vec![host_entry(&desk, BoardId::random(), &[b.phone.id()])],
                peers: vec![peer_entry(&b.phone, b.grant, false)],
            },
        );
        assert_ne!(b.d.control_seat_key(), before, "a new pin seals the board again");
    }

    /// A phone paired on both computers before they were linked holds a
    /// grant on each. Withdrawn here, both are withdrawn for the seat: the
    /// desk's own grant never brings it back here, and the desk drops it
    /// too. A fresh pairing later is the seat's again.
    #[test]
    fn a_browser_withdrawn_here_does_not_come_back_by_a_siblings_grant() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        let (desk_board, desk_grant) = (BoardId::random(), BoardId::random());
        let phone = b.phone.public();
        let desks = |grant: BoardId, revoked: bool, at_ms: u64, gen: u64| SharedSeatControl {
            sweeps: Default::default(),
            revoked_gens: Default::default(),
            revoked_buckets: Default::default(),
            withdrawals: Default::default(),
            hosts: vec![host_entry(&desk, desk_board, &[phone.id()])],
            peers: vec![SharedControlPeer {
                revocation_gen: gen,
                seen: Default::default(),
                by: String::new(),
                device: phone.id().to_hex(),
                name: "Phone".into(),
                sign: hex::encode(&phone.sign),
                kex: hex::encode(&phone.kex),
                grant: grant.to_hex(),
                revoked,
                at_ms,
            }],
        };
        let before = desks(desk_grant, false, 0, 0);
        let _ = take(&mut b.d, &before);
        assert_eq!(grants(&b.d), vec![(b.grant, phone.id())], "this host's pairing wins");

        let Response::Mesophon { .. } =
            b.d.control_local(LocalAction::Revoke { grant: b.grant.to_hex() })
        else {
            panic!("revoke")
        };
        let snap = b.d.control_seat_snapshot();
        for grant in [b.grant, desk_grant] {
            assert!(
                snap.peers.iter().any(|p| p.grant == grant.to_hex() && p.revoked),
                "the seat withdraws {grant:?}"
            );
        }
        assert!(!snap.peers.iter().any(|p| !p.revoked && p.device == phone.id().to_hex()));
        // The desk, awake again, still lists its grant: nothing comes back.
        let _ = take(&mut b.d, &before);
        assert!(grants(&b.d).is_empty(), "the revoked phone boomeranged back");

        // A grant of the phone this host never saw, from before the
        // withdrawal (a sibling's pairing made before it linked, T-1627):
        // never adopted, however many tombstones later roll off.
        let unseen = BoardId::random();
        let _ = take(&mut b.d, &desks(unseen, false, 0, 0));
        assert!(grants(&b.d).is_empty(), "a pre-withdrawal grant came back");
        let mut flood = desks(BoardId::random(), true, 1, 0);
        for _ in 0..WITHDRAWN_KEEP {
            flood.peers.push(SharedControlPeer {
                device: DeviceKeys::generate().id().to_hex(),
                grant: BoardId::random().to_hex(),
                revoked: true,
                ..Default::default()
            });
        }
        let _ = take(&mut b.d, &flood);
        let _ = take(&mut b.d, &desks(unseen, false, 0, 0));
        assert!(grants(&b.d).is_empty(), "the cap on tombstones let it back");
        // Nor with a clock that runs ahead (T-1631, A-H5): a time is no
        // generation.
        let ahead = crate::team::seat_plane::now_ms() + 3_600_000;
        let _ = take(&mut b.d, &desks(unseen, false, ahead, 0));
        assert!(grants(&b.d).is_empty(), "a skewed clock let it back");

        // Paired again on the desk, under a new grant and after the
        // withdrawal it saw: that one is the seat's, whatever its clock read.
        // Since T-1653 "saw" is what its pairing carries: the withdrawal by
        // its maker, not a number past it.
        let fresh = BoardId::random();
        let gen = b.d.control.seat.max_gen() + 1;
        let mut not_seen = desks(fresh, false, 0, gen);
        let _ = take(&mut b.d, &not_seen);
        assert!(grants(&b.d).is_empty(), "a higher number alone is no pairing after it");
        not_seen.peers[0].seen = b.d.control.seat.applied.clone();
        let _ = take(&mut b.d, &not_seen);
        assert_eq!(grants(&b.d), vec![(fresh, phone.id())]);
    }

    /// Paired again here by code, a browser holds one grant: the older one
    /// goes, its connection with it.
    #[test]
    fn a_browser_paired_again_here_holds_one_grant() {
        let mut b = bed(&[]);
        let code = InviteCode::mint(&b.host.public());
        let proof = hex::encode(&code.proof(&b.phone.public()));
        b.d.control.invite =
            Some(Invite { code, expires: Instant::now() + Duration::from_secs(60) });
        let g = b.d.control_accept(b.phone.id(), "Phone".into(), b.phone.public(), Some(proof));
        let g = g.unwrap();
        assert_ne!(g.id, b.grant);
        assert_eq!(grants(&b.d), vec![(g.id, b.phone.id())]);
        assert!(b.d.control.peers.is_empty(), "the older grant's connection closed");
    }

    /// The seat read before Remote Control was on here: once it is, the
    /// phone the desk paired connects at once, with no code.
    #[test]
    fn the_seat_read_before_remote_control_was_on_pairs_its_browsers_at_enable() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        b.d.control.stored = None;
        let _ = std::fs::remove_file(b.d.paths.state_dir.join("mesophon.json"));
        let (tablet, tablet_grant) = (DeviceKeys::generate(), BoardId::random());
        let _ = take(
            &mut b.d,
            &SharedSeatControl {
                sweeps: Default::default(),
                revoked_gens: Default::default(),
                revoked_buckets: Default::default(),
                withdrawals: Default::default(),
                hosts: vec![host_entry(&desk, BoardId::random(), &[tablet.id()])],
                peers: vec![peer_entry(&tablet, tablet_grant, false)],
            },
        );
        assert!(b.d.control.stored.is_none());
        assert_eq!(b.d.control.seat.hosts.len(), 1, "kept in memory meanwhile");
        let Response::Mesophon { info } = b.d.control_local(LocalAction::Enable) else {
            panic!("enable")
        };
        assert!(info.enabled);
        assert_eq!(grants(&b.d), vec![(tablet_grant, tablet.id())]);
        let saved: Stored = serde_json::from_slice(
            &std::fs::read(b.d.paths.state_dir.join("mesophon.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(saved.grants.len(), 1, "saved with the grant");
        // And this host's side is in the seat's object once the relay took
        // the new control board bound (T-1631): the outgoing pass sends it,
        // its own part having moved.
        let me = b.host.id().to_hex();
        assert!(!names_board(&b.d, &me), "not yet");
        let generation = b.d.control.generation;
        b.d.on_control(generation, NetEvent::Frame(Wire::Published { devices: None }));
        let snap = b.d.control_seat_snapshot();
        assert!(names_board(&b.d, &me), "{snap:?}");
        assert!(snap.peers.iter().any(|p| p.grant == tablet_grant.to_hex()));
    }

    /// T-1621 review: a third computer that wrote the seat's object before it
    /// read it leaves the closed-lid desk out; the desk's board and pins
    /// stay here, and so does the browser it paired.
    #[test]
    fn a_seat_copy_that_leaves_a_sibling_out_keeps_it() {
        let (desk, laptop) = (DeviceKeys::generate(), DeviceKeys::generate());
        let mut b = bed(&[&desk, &laptop]);
        let (tablet, tablet_grant) = (DeviceKeys::generate(), BoardId::random());
        let desk_board = BoardId::random();
        let _ = take(
            &mut b.d,
            &SharedSeatControl {
                sweeps: Default::default(),
                revoked_gens: Default::default(),
                revoked_buckets: Default::default(),
                withdrawals: Default::default(),
                hosts: vec![host_entry(&desk, desk_board, &[tablet.id()])],
                peers: vec![peer_entry(&tablet, tablet_grant, false)],
            },
        );
        let _ = take(
            &mut b.d,
            &SharedSeatControl {
                sweeps: Default::default(),
                revoked_gens: Default::default(),
                revoked_buckets: Default::default(),
                withdrawals: Default::default(),
                hosts: vec![host_entry(&laptop, BoardId::random(), &[])],
                peers: vec![],
            },
        );
        let hosts: Vec<String> = b.d.control.seat.hosts.iter().map(|h| h.host.clone()).collect();
        assert!(
            hosts.contains(&desk.id().to_hex()) && hosts.contains(&laptop.id().to_hex()),
            "{hosts:?}"
        );
        assert!(b
            .d
            .control
            .seat
            .peers
            .iter()
            .any(|p| p.grant == tablet_grant.to_hex() && !p.revoked));
        let snap = b.d.control_seat_snapshot();
        assert!(snap
            .hosts
            .iter()
            .any(|h| h.host == desk.id().to_hex() && h.control_board == desk_board.to_hex()));
    }

    fn tombstone(device: DeviceId, grant: BoardId, gen: u64) -> SharedControlPeer {
        SharedControlPeer {
            device: device.to_hex(),
            grant: grant.to_hex(),
            revoked: true,
            at_ms: 1_000,
            revocation_gen: gen,
            ..Default::default()
        }
    }

    /// A browser pairing through a fresh invite, its frame as it arrives.
    fn pair_on(b: &mut Bed, peer: &str, keys: &DeviceKeys) {
        let host = b.host.public();
        let invite = Invite {
            code: InviteCode::mint(&host),
            expires: Instant::now() + Duration::from_secs(600),
        };
        let proof = hex::encode(&invite.code.proof(&keys.public()));
        b.d.control.invite = Some(invite);
        b.d.on_control(
            b.d.control.generation,
            NetEvent::Frame(Wire::Peer {
                peer: peer.into(),
                device: keys.id(),
                name: "Tablet".into(),
                public: keys.public(),
                proof: Some(proof),
                challenge: ObjectId::random(),
            }),
        );
    }

    fn closes(sent: &[Wire], peer: &str) -> bool {
        sent.iter().any(|w| matches!(w, Wire::Close { peer: p } if p == peer))
    }

    fn welcomes(sent: &[Wire], peer: &str) -> bool {
        sent.iter().any(|w| matches!(w, Wire::Welcome { peer: p, .. } if p == peer))
    }

    // ---- T-1665: Astra round 5 ----

    /// Astra H1: a seat computer whose entry does not say it reads these
    /// rules (an older build) or that has said nothing holds the seat's
    /// Remote Control: every browser closed, the relay told none, no
    /// reconnect, nothing shelved; the grants stay, and it serves again once
    /// every computer says it reads them.
    #[test]
    fn an_older_or_unheard_sibling_holds_remote_control() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        let desk_board = BoardId::random();
        let older = SharedSeatControl {
            hosts: vec![SharedControlHost { reader: 0, ..host_entry(&desk, desk_board, &[]) }],
            ..Default::default()
        };
        while b.wires.try_recv().is_ok() {}
        let _ = take(&mut b.d, &older);
        assert!(!b.d.control_serving());
        let sent: Vec<Wire> = b.wires.try_iter().collect();
        assert!(closes(&sent, &b.peer), "the phone closed");
        assert!(sent.iter().any(|w| matches!(w, Wire::Host { devices, .. } if devices.is_empty())));
        assert!(b.d.control.peers.is_empty());
        assert_eq!(b.d.control.error.as_deref(), Some(SEAT_HELD));
        assert_eq!(grants(&b.d).len(), 1, "the grant stays");
        assert!(b.d.control_accept(b.phone.id(), "Phone".into(), b.phone.public(), None).is_none());
        assert!(!b.d.shelf_on(), "nothing shelved");
        let current = SharedSeatControl {
            hosts: vec![host_entry(&desk, desk_board, &[])],
            ..Default::default()
        };
        assert!(take(&mut b.d, &current));
        assert!(b.d.control_serving());
        assert!(b.d.control.error.is_none());
        // The empty list is answered; the phone's goes next.
        let generation = b.d.control.generation;
        b.d.on_control(generation, NetEvent::Frame(Wire::Published { devices: Some(Vec::new()) }));
        assert!(hosts_published(&b.wires).iter().any(|l| l.contains(&b.phone.id())));
        assert!(b.d.control_accept(b.phone.id(), "Phone".into(), b.phone.public(), None).is_some());
        // A computer never heard from holds it too.
        let laptop = DeviceKeys::generate();
        let mut c = bed(&[&desk, &laptop]);
        assert_eq!(c.d.control_info().error.as_deref(), Some(SEAT_HELD), "said at once");
        let _ = take(&mut c.d, &current);
        assert!(!c.d.control_serving(), "the laptop said nothing");
        // A computer alone on its seat serves as before.
        assert!(bed(&[]).d.control_serving());
    }

    /// Carbon R2: on a seat of several, this computer serves only once the
    /// seat's copy holds its own part naming this control board, so a
    /// sibling's unpair can reach it.
    #[test]
    fn nothing_is_served_until_the_seat_names_this_control_board() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        let board = b.d.control.stored.as_ref().unwrap().board;
        let current = SharedSeatControl {
            hosts: vec![host_entry(&desk, BoardId::random(), &[])],
            ..Default::default()
        };
        assert!(take(&mut b.d, &current));
        b.d.control.advertised = None;
        b.d.control_recheck_serving();
        assert!(!b.d.control_serving() && b.d.control.peers.is_empty());
        b.d.control_note_advertised();
        assert!(b.d.control.advertised.is_none(), "the seat holds none of it yet");
        let snap = b.d.control_seat_snapshot();
        let me = b.host.id().to_hex();
        let own = snap.hosts.iter().find(|h| h.host == me).unwrap();
        assert_eq!(own.control_board, board.to_hex(), "named while held");
        assert!(own.browsers.is_empty(), "no browser listed while held");
        let digest = b.d.seat_control_own_digest(&snap).unwrap();
        let object = ObjectId(mesimon_core::team::SEAT_CONTROL_OBJECT).to_hex();
        b.d.team_state_mut().unwrap().seat_digests.insert(object, digest);
        b.d.control_note_advertised();
        assert_eq!(b.d.control.advertised, Some((board, b.team_board)));
        assert!(b.d.control_serving());
        let mut solo = bed(&[]);
        solo.d.control.advertised = None;
        assert!(solo.d.control_serving(), "a seat of one waits for no copy");
    }

    /// Carbon R2 (`:8053`): a sibling that starts serving after an unpair
    /// here, its control board unknown then, is owed the relay's revoke as
    /// soon as its copy names the board.
    #[test]
    fn a_sibling_serving_after_an_unpair_is_owed_its_revoke() {
        let desk = DeviceKeys::generate();
        let (mut b, phone, _me) = b_phone_withdrawn(&[&desk], |b| {
            let unbound = SharedSeatControl {
                hosts: vec![SharedControlHost {
                    control_board: String::new(),
                    ..host_entry(&desk, BoardId::random(), &[])
                }],
                ..Default::default()
            };
            assert!(take(&mut b.d, &unbound), "a reader-only entry is taken");
        });
        let owed = |b: &Bed| b.d.team_state().unwrap().owed_control_revokes.clone();
        assert!(owed(&b).is_empty(), "no board of the desk known");
        let desk_board = BoardId::random();
        let copy = SharedSeatControl {
            hosts: vec![host_entry(&desk, desk_board, &[])],
            ..Default::default()
        };
        assert!(take(&mut b.d, &copy));
        assert!(owed(&b).contains(&(desk_board.to_hex(), phone.clone())), "owed at once");
    }

    /// Astra H2 and Carbon R3: removing a computer from the seat re-weighs
    /// the Remote Control at once: its withdrawals are re-issued by this
    /// one, and a hold it caused lifts.
    #[test]
    fn removing_a_computer_reevaluates_at_once() {
        let (desk, laptop, old) =
            (DeviceKeys::generate(), DeviceKeys::generate(), DeviceKeys::generate());
        let mut b = bed(&[&desk, &laptop, &old]);
        let tablet = DeviceKeys::generate().id().to_hex();
        let by = desk.id().to_hex();
        let copy = SharedSeatControl {
            hosts: vec![
                host_entry(&desk, BoardId::random(), &[]),
                // The laptop has not acknowledged the desk's withdrawal.
                SharedControlHost {
                    applied: Some(Default::default()),
                    ..host_entry(&laptop, BoardId::random(), &[])
                },
            ],
            withdrawals: [(tablet.clone(), [(by.clone(), 4)].into())].into(),
            ..Default::default()
        };
        assert!(take(&mut b.d, &copy));
        assert!(!b.d.control_serving(), "the old computer said nothing");
        let Response::Ok = b.d.team_revoke(old.id().to_hex()) else { panic!("removal") };
        assert!(b.d.control_serving(), "lifted without waiting for a tick");
        let Response::Ok = b.d.team_revoke(by.clone()) else { panic!("removal") };
        let me = b.host.id().to_hex();
        let named = &b.d.control.seat.withdrawals[&tablet];
        assert!(named.contains_key(&me) && !named.contains_key(&by), "re-issued here");
        assert!(b.d.control.seat.revoked_gens.is_empty(), "no number");
    }

    /// Carbon R3: a tombstone that names no maker seeds no number barrier,
    /// unless it is a legacy one with no generation at all.
    #[test]
    fn a_departed_makers_nameless_tombstone_seeds_no_number() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        let (gone, legacy) = (DeviceKeys::generate().id(), DeviceKeys::generate().id());
        let copy = SharedSeatControl {
            hosts: vec![host_entry(&desk, BoardId::random(), &[])],
            peers: vec![
                tombstone(gone, BoardId::random(), 3),
                tombstone(legacy, BoardId::random(), 0),
            ],
            ..Default::default()
        };
        assert!(take(&mut b.d, &copy));
        assert_eq!(b.d.control.seat.revoked_gen(&gone.to_hex()), 0);
        assert!(b.d.control.seat.revoked_gen(&legacy.to_hex()) > 0, "legacy keeps its barrier");
    }

    /// Carbon R4: a sweep is acknowledged only once the grant file holds
    /// what it withdrew; and a pairing made after it counts.
    #[test]
    fn no_acknowledgment_before_the_grant_file_holds_the_sweep() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        let stored = b.d.control.stored.clone().unwrap();
        b.d.control_save(&stored).unwrap();
        let file = b.d.paths.state_dir.join("mesophon.json");
        let on_disk = std::fs::read(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir_all(file.join("x")).unwrap();
        let by = desk.id().to_hex();
        let copy = SharedSeatControl {
            hosts: vec![host_entry(&desk, BoardId::random(), &[])],
            sweeps: [(by.clone(), 5)].into(),
            ..Default::default()
        };
        let _ = take(&mut b.d, &copy);
        let acked = |b: &Bed| b.d.control.seat.acked.get(&by).copied().unwrap_or(0);
        assert!(acked(&b) < 5, "acknowledged before the grant file held it");
        assert!(b.d.control.grants_unsaved);
        std::fs::remove_dir_all(&file).unwrap();
        std::fs::write(&file, &on_disk).unwrap();
        assert!(take(&mut b.d, &copy));
        assert_eq!(acked(&b), 5);
        assert!(mesophon_on_disk(&b.d).grants.is_empty(), "the phone saw no sweep");
        let tablet = DeviceKeys::generate();
        pair_on(&mut b, "peer-2", &tablet);
        assert!(take(&mut b.d, &copy));
        assert!(grants(&b.d).iter().any(|(_, d)| *d == tablet.id()), "paired after it");
    }

    /// Astra M2 and Carbon R1: a new pairing the relay withheld is closed,
    /// dropped from the grant file, barred here, and never welcomed; the
    /// next explicit pairing is taken.
    #[test]
    fn a_withheld_new_pairing_is_closed_dropped_and_barred_locally() {
        let mut b = bed(&[]);
        let generation = b.d.control.generation;
        while b.wires.try_recv().is_ok() {}
        let tablet = DeviceKeys::generate();
        pair_on(&mut b, "peer-2", &tablet);
        assert!(b.d.control.in_flight_publish.is_some());
        b.d.on_control(
            generation,
            NetEvent::Frame(Wire::Published { devices: Some(vec![b.phone.id()]) }),
        );
        let sent: Vec<Wire> = b.wires.try_iter().collect();
        assert!(!welcomes(&sent, "peer-2") && closes(&sent, "peer-2"));
        assert!(!grants(&b.d).iter().any(|(_, d)| *d == tablet.id()), "dropped");
        assert!(mesophon_on_disk(&b.d).grants.iter().all(|g| g.device != tablet.id()), "saved");
        assert!(b.d.control.error.is_some());
        assert!(b.d.control.peers.contains_key(&b.peer), "the phone stays");
        let barrier = b.d.control.seat.revoked_gen(&tablet.id().to_hex());
        assert!(barrier > 0, "barred here");
        assert!(b.d.control_seat_snapshot().revoked_gens.is_empty(), "never sent");
        pair_on(&mut b, "peer-3", &tablet);
        let g =
            b.d.control.stored.as_ref().unwrap().grants.iter().find(|g| g.device == tablet.id());
        assert!(g.is_some_and(|g| g.revocation_gen > barrier), "paired again past it");
    }

    /// Carbon R4: a withdrawal re-issued here at a departure is acknowledged
    /// only once the grant file no longer holds what it withdrew.
    #[test]
    fn a_reissue_is_not_acknowledged_before_the_grant_file_holds_it() {
        let (desk, laptop) = (DeviceKeys::generate(), DeviceKeys::generate());
        let mut b = bed(&[&desk, &laptop]);
        let (by, me) = (desk.id().to_hex(), b.host.id().to_hex());
        let phone = b.phone.id().to_hex();
        // The phone paired after the desk's withdrawal of it.
        b.d.control.stored.as_mut().unwrap().grants[0].seen = [(by.clone(), 3)].into();
        b.d.control.stored.as_mut().unwrap().grants[0].revocation_gen = 4;
        let copy = SharedSeatControl {
            hosts: vec![
                host_entry(&desk, BoardId::random(), &[]),
                SharedControlHost {
                    applied: Some(Default::default()),
                    ..host_entry(&laptop, BoardId::random(), &[])
                },
            ],
            withdrawals: [(phone.clone(), [(by.clone(), 3)].into())].into(),
            ..Default::default()
        };
        assert!(take(&mut b.d, &copy));
        assert_eq!(grants(&b.d).len(), 1, "it saw the desk's withdrawal");
        let stored = b.d.control.stored.clone().unwrap();
        b.d.control_save(&stored).unwrap();
        let file = b.d.paths.state_dir.join("mesophon.json");
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir_all(file.join("x")).unwrap();
        let Response::Ok = b.d.team_revoke(by.clone()) else { panic!("removal") };
        let issued = b.d.control.seat.withdrawals[&phone][&me];
        let acked = b.d.control.seat.acked.get(&me).copied().unwrap_or(0);
        assert!(acked < issued, "acknowledged before the grant file held it");
        assert!(b.d.control.grants_unsaved);
    }

    /// Carbon review B1: unsharing and sharing the board anew carries no
    /// word of the old seat's computers into the new one: their entries,
    /// what they acknowledged and the grants they held go; every withdrawal
    /// and tombstone stays. The new seat holds the Remote Control until it
    /// names this computer's control board on the new team board, and an old
    /// acknowledgment lets nothing go.
    #[test]
    fn a_board_shared_anew_is_held_until_its_seat_names_this_computer() {
        use crate::team::sync::{Done, Tag};
        use mesimon_team::wire::Response as TeamWire;
        let (desk, laptop) = (DeviceKeys::generate(), DeviceKeys::generate());
        let tablet = DeviceKeys::generate();
        let (mut b, phone, me) = b_phone_withdrawn(&[&desk, &laptop], |b| {
            let me = b.host.id().to_hex();
            let copy = SharedSeatControl {
                hosts: vec![
                    // The desk enforced everything this computer withdraws.
                    SharedControlHost {
                        applied: Some([(me, 1_000)].into()),
                        ..host_entry(&desk, BoardId::random(), &[tablet.id()])
                    },
                    SharedControlHost {
                        applied: Some(Default::default()),
                        ..host_entry(&laptop, BoardId::random(), &[])
                    },
                ],
                peers: vec![peer_entry(&tablet, BoardId::random(), false)],
                ..Default::default()
            };
            assert!(take(&mut b.d, &copy));
        });
        let gen = b.d.control.seat.named_gen(&phone);
        assert!(gen > 0, "the laptop holds it");
        let tombstones = b.d.control.seat.peers.iter().filter(|p| p.revoked).count();
        b.d.on_team(Done { tag: Tag::Unshare, result: Ok(TeamWire::Ok) });
        let seat = &b.d.control.seat;
        assert!(seat.hosts.is_empty() && b.d.control.advertised.is_none());
        assert!(seat.peers.iter().all(|p| p.revoked), "no live grant of the old seat");
        assert_eq!(seat.peers.len(), tombstones, "tombstones kept");
        assert_eq!(seat.named_gen(&phone), gen, "the withdrawal kept");
        assert!(mesophon_on_disk(&b.d).seat.hosts.is_empty(), "saved");
        // Shared anew; the seat's computers are known again.
        let t2 = BoardId::random();
        b.d.on_team(Done { tag: Tag::Share, result: Ok(TeamWire::BoardCreated { board: t2 }) });
        let state = b.d.team_state_mut().unwrap();
        state.verified_owners.insert(desk.id().to_hex(), desk.public());
        b.d.control_seat_settle();
        b.d.control_recheck_serving();
        assert_eq!(b.d.control.seat.named_gen(&phone), gen, "an old acknowledgment let it go");
        assert!(!b.d.control_serving(), "served on the old seat's word");
        // The desk says it reads the rules on the new seat; this computer's
        // board is bound there but not named yet.
        let board = b.d.control.stored.as_ref().unwrap().board;
        b.d.control.bound = Some((board, t2));
        let copy = SharedSeatControl {
            hosts: vec![host_entry(&desk, BoardId::random(), &[])],
            ..Default::default()
        };
        assert!(take(&mut b.d, &copy));
        assert!(!b.d.control_serving(), "not named on the new team board yet");
        // An advertisement of the old pair does not stand for the new one.
        b.d.control.advertised = Some((board, b.team_board));
        assert!(!b.d.control_serving(), "the old team board's naming");
        let snap = b.d.control_seat_snapshot();
        let digest = b.d.seat_control_own_digest(&snap).unwrap();
        let object = ObjectId(mesimon_core::team::SEAT_CONTROL_OBJECT).to_hex();
        b.d.team_state_mut().unwrap().seat_digests.insert(object, digest);
        b.d.control_note_advertised();
        assert_eq!(b.d.control.advertised, Some((board, t2)));
        assert!(b.d.control_serving());
        let _ = me;
    }

    /// Carbon review B1: a board shared here while an old seat's copy is
    /// still in memory (no unshare heard) starts from none of its hosts.
    #[test]
    fn sharing_a_board_forgets_an_old_seats_hosts() {
        use crate::team::sync::{Done, Tag};
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        let copy = SharedSeatControl {
            hosts: vec![host_entry(&desk, BoardId::random(), &[])],
            ..Default::default()
        };
        assert!(take(&mut b.d, &copy));
        *b.d.team_state_for_test() = None;
        let t2 = BoardId::random();
        b.d.on_team(Done {
            tag: Tag::Share,
            result: Ok(mesimon_team::wire::Response::BoardCreated { board: t2 }),
        });
        assert!(b.d.control.seat.hosts.is_empty() && b.d.control.advertised.is_none());
    }

    /// Carbon review B1, across a restart: a fresh seat copy in `team.json`
    /// takes this computer's withdrawals and none of an old seat's hosts or
    /// live grants that `mesophon.json` still held.
    #[test]
    fn a_fresh_seat_copy_at_start_takes_no_old_seats_hosts() {
        let desk = DeviceKeys::generate();
        let (mut b, phone, _me) = b_phone_withdrawn(&[&desk], |b| {
            let tablet = DeviceKeys::generate();
            let copy = SharedSeatControl {
                hosts: vec![host_entry(&desk, BoardId::random(), &[tablet.id()])],
                peers: vec![peer_entry(&tablet, BoardId::random(), false)],
                ..Default::default()
            };
            assert!(take(&mut b.d, &copy));
        });
        let gen = b.d.control.seat.named_gen(&phone);
        assert!(!b.d.control.seat.hosts.is_empty());
        // `team.json` of a board shared anew: an empty seat copy.
        b.d.team_state_mut().unwrap().seat_control = Default::default();
        b.d.control_seat_restore_after_start();
        let saved = b.d.team_state().unwrap().seat_control.clone();
        assert!(saved.hosts.is_empty() && b.d.control.seat.hosts.is_empty(), "no old host");
        assert!(saved.peers.iter().all(|p| p.revoked), "no old live grant");
        assert_eq!(saved.named_gen(&phone), gen, "the withdrawal carried");
        assert!(b.d.control.advertised.is_none());
    }

    /// Carbon review B2: a computer that slept through a browser's unpair and
    /// its pairing again on a sibling takes both in one copy. A sibling's
    /// relay revoke holds the browser out of this control board until a
    /// publish leaves it out, so the next publish does, and the one after
    /// lists the new grant; a refused or lost publish leaves it out again.
    #[test]
    fn a_withdrawn_and_re_adopted_browser_is_left_out_once_then_listed() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        let (by, phone) = (desk.id().to_hex(), b.phone.id());
        let generation = b.d.control.generation;
        let again = BoardId::random();
        let copy = SharedSeatControl {
            hosts: vec![SharedControlHost {
                grants: vec![again.to_hex()],
                ..host_entry(&desk, BoardId::random(), &[phone])
            }],
            peers: vec![
                SharedControlPeer { by: by.clone(), ..tombstone(phone, b.grant, 3) },
                SharedControlPeer {
                    revocation_gen: 4,
                    seen: [(by.clone(), 3)].into(),
                    ..peer_entry(&b.phone, again, false)
                },
            ],
            withdrawals: [(phone.to_hex(), [(by.clone(), 3)].into())].into(),
            ..Default::default()
        };
        while b.wires.try_recv().is_ok() {}
        assert!(take(&mut b.d, &copy));
        assert_eq!(grants(&b.d), vec![(again, phone)], "swapped in one pass");
        let lists = hosts_published(&b.wires);
        assert_eq!(lists.len(), 1);
        assert!(!lists[0].contains(&phone), "left out first");
        assert!(b.d.control.publish_pending, "the list after is owed");
        // Refused: the next one leaves it out again.
        b.d.on_control(
            generation,
            NetEvent::Frame(Wire::Error { code: mesimon_team::control::DENIED.into() }),
        );
        b.d.control.publish_retry = Instant::now();
        b.d.control_tick();
        let lists = hosts_published(&b.wires);
        assert!(!lists.is_empty() && lists.iter().all(|l| !l.contains(&phone)), "again");
        // A lost connection: the same.
        b.d.control.forget_binding();
        b.d.control_publish();
        let lists = hosts_published(&b.wires);
        assert!(lists.len() == 1 && !lists[0].contains(&phone), "after a lost connection");
        // Taken: the list after it names the new grant's browser.
        b.d.on_control(generation, NetEvent::Frame(Wire::Published { devices: Some(Vec::new()) }));
        let lists = hosts_published(&b.wires);
        assert_eq!(lists, vec![vec![phone]], "listed by the publish after");
        b.d.on_control(generation, NetEvent::Frame(Wire::Published { devices: Some(vec![phone]) }));
        assert!(b.d.control.clearing_withheld.is_empty() && b.d.control.withheld.is_empty());
        assert!(!b.d.control.publish_pending);
        // A disable forgets any of it.
        b.d.control.clearing_withheld.insert(phone);
        b.d.control.withheld.insert(phone);
        let _ = b.d.control_local(LocalAction::Disable);
        assert!(b.d.control.clearing_withheld.is_empty() && b.d.control.withheld.is_empty());
    }

    /// Carbon R1: a newer pairing of a withheld browser, made after the
    /// answered publish left, waits for its own publish and is welcomed by
    /// it.
    #[test]
    fn a_newer_waiting_pairing_survives_an_older_ones_withholding() {
        let mut b = bed(&[]);
        let generation = b.d.control.generation;
        while b.wires.try_recv().is_ok() {}
        let tablet = DeviceKeys::generate();
        pair_on(&mut b, "peer-2", &tablet);
        pair_on(&mut b, "peer-3", &tablet);
        b.d.on_control(
            generation,
            NetEvent::Frame(Wire::Published { devices: Some(vec![b.phone.id()]) }),
        );
        let sent: Vec<Wire> = b.wires.try_iter().collect();
        assert!(closes(&sent, "peer-2") && !welcomes(&sent, "peer-3"));
        assert!(grants(&b.d).iter().any(|(_, d)| *d == tablet.id()), "the newer grant stays");
        assert!(b.d.control.welcomes_waiting.iter().any(|w| w.peer == "peer-3"));
        let lists = hosts_published(&b.wires);
        let _ = lists;
        if b.d.control.in_flight_publish.is_none() {
            b.d.control_publish();
        }
        b.d.on_control(
            generation,
            NetEvent::Frame(Wire::Published { devices: Some(vec![b.phone.id(), tablet.id()]) }),
        );
        let sent: Vec<Wire> = b.wires.try_iter().collect();
        assert!(welcomes(&sent, "peer-3"));
    }

    /// Carbon R1: a stored grant the relay withheld is closed and its
    /// reconnects refused, but kept until the seat's copy decides; listed
    /// again, it is served.
    #[test]
    fn a_withheld_stored_grant_is_closed_but_kept() {
        let mut b = bed(&[]);
        let generation = b.d.control.generation;
        while b.wires.try_recv().is_ok() {}
        b.d.control_publish();
        b.d.on_control(generation, NetEvent::Frame(Wire::Published { devices: Some(Vec::new()) }));
        let sent: Vec<Wire> = b.wires.try_iter().collect();
        assert!(closes(&sent, &b.peer));
        assert!(b.d.control.peers.is_empty());
        assert_eq!(grants(&b.d).len(), 1, "kept");
        assert!(b.d.control_accept(b.phone.id(), "Phone".into(), b.phone.public(), None).is_none());
        b.d.control_publish();
        b.d.on_control(
            generation,
            NetEvent::Frame(Wire::Published { devices: Some(vec![b.phone.id()]) }),
        );
        assert!(b.d.control_accept(b.phone.id(), "Phone".into(), b.phone.public(), None).is_some());
    }

    /// Astra M3: this computer's entry lists the grants it holds whether or
    /// not it is bound or serving; with Remote Control off it still says
    /// what it reads and enforces, so it acknowledges.
    #[test]
    fn an_unbound_or_off_host_still_says_what_it_holds_and_reads() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        let me = b.host.id().to_hex();
        let own = |d: &Daemon| d.control_seat_snapshot().hosts.into_iter().find(|h| h.host == me);
        b.d.control.bound = None;
        let entry = own(&b.d).unwrap();
        assert!(entry.control_board.is_empty() && entry.browsers.is_empty());
        assert_eq!(entry.grants, vec![b.grant.to_hex()]);
        assert_eq!(entry.reader, mesimon_core::team::SEAT_CONTROL_READER);
        b.d.control.stored = None;
        let entry = own(&b.d).unwrap();
        assert!(entry.control_board.is_empty() && entry.grants.is_empty());
        assert_eq!(entry.reader, mesimon_core::team::SEAT_CONTROL_READER);
        assert!(entry.applied.is_some(), "it acknowledges");
    }

    /// Astra M3: a grant a pairing again replaced, held by no computer,
    /// leaves the seat's copy; the one its host holds is the one counted.
    #[test]
    fn a_superseded_grant_leaves_the_copy_once_no_computer_holds_it() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        let tablet = DeviceKeys::generate();
        let (old, new) = (BoardId::random(), BoardId::random());
        let copy = SharedSeatControl {
            hosts: vec![SharedControlHost {
                grants: vec![new.to_hex()],
                ..host_entry(&desk, BoardId::random(), &[tablet.id()])
            }],
            peers: vec![peer_entry(&tablet, old, false), peer_entry(&tablet, new, false)],
            ..Default::default()
        };
        assert!(take(&mut b.d, &copy));
        // Left in the cache by a copy read before the pairing replaced it.
        b.d.control.seat.peers.push(peer_entry(&tablet, old, false));
        let snap = b.d.control_seat_snapshot();
        assert!(snap.peers.iter().any(|p| p.grant == new.to_hex()));
        assert!(!snap.peers.iter().any(|p| p.grant == old.to_hex()), "superseded, held by none");
        let host = snap.hosts.iter().find(|h| h.host == desk.id().to_hex()).unwrap();
        assert_eq!(b.d.control_sibling_grant(host, tablet.id()), Some(new.to_hex()));
    }

    /// I12: a copy past what a sibling takes is never offered.
    #[test]
    fn an_oversize_copy_does_not_fit() {
        let mut big = SharedSeatControl::default();
        for _ in 0..2000 {
            big.peers.push(tombstone(DeviceKeys::generate().id(), BoardId::random(), 1));
        }
        assert!(!crate::server::teamglue::seatplane::seat_control_fits(&big));
        assert!(crate::server::teamglue::seatplane::seat_control_fits(&Default::default()));
    }

    fn mesophon_on_disk(d: &Daemon) -> Stored {
        serde_json::from_slice(&std::fs::read(d.paths.state_dir.join("mesophon.json")).unwrap())
            .unwrap()
    }

    /// A-H4 (T-1636): the grant file fails to save a withdrawal, and the seat
    /// sync puts its state back as before the record. A later save of the
    /// state keeps the withdrawal `team.json` already holds, and the record
    /// taken again saves the grant file instead of finding nothing changed:
    /// after a restart the withdrawn grant is never served.
    #[test]
    fn a_withdrawal_whose_grant_file_failed_is_saved_on_the_retry_not_skipped() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        let stored = b.d.control.stored.clone().unwrap();
        b.d.control_save(&stored).unwrap();
        assert!(b.d.team_save());
        let file = b.d.paths.state_dir.join("mesophon.json");
        let on_disk = std::fs::read(&file).unwrap();
        // The grant file cannot be written: a directory, with a file in it.
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir_all(file.join("x")).unwrap();
        let withdrawn = SharedSeatControl {
            sweeps: Default::default(),
            hosts: vec![host_entry(&desk, BoardId::random(), &[])],
            peers: vec![tombstone(b.phone.id(), b.grant, 3)],
            revoked_gens: [(b.phone.id().to_hex(), 3)].into(),
            revoked_buckets: Default::default(),
            withdrawals: Default::default(),
        };
        let old = b.d.team_state().cloned();
        while b.wires.try_recv().is_ok() {}
        assert!(!take(&mut b.d, &withdrawn), "the grant file did not save");
        assert!(grants(&b.d).is_empty(), "never served meanwhile");
        // The relay hears the shorter list now (review of T-1636): the retry
        // below finds nothing left to withdraw and publishes nothing.
        let lists = hosts_published(&b.wires);
        assert!(!lists.is_empty() && lists.iter().all(|l| !l.contains(&b.phone.id())));
        // The seat sync defers the record, its state as before it.
        b.d.seat_restore_state(old);
        assert!(b.d.team_save());
        let saved = TeamState::load(&b.d.paths.team_file()).unwrap().unwrap();
        let named = |p: &SharedControlPeer| p.revoked && p.grant == b.grant.to_hex();
        assert!(saved.seat_control.peers.iter().any(named), "kept on disk");
        // The old grant file is back where it was (the failed write left it).
        std::fs::remove_dir_all(&file).unwrap();
        std::fs::write(&file, &on_disk).unwrap();
        assert!(take(&mut b.d, &withdrawn), "both stores agree now");
        assert!(mesophon_on_disk(&b.d).grants.is_empty(), "the retry saved the grant file");
        assert!(!b.d.control.grants_unsaved);
    }

    /// Review of T-1636 (A-H4): the start strips a grant the seat withdrew
    /// whether or not `mesophon.json` takes the removal; one that did not is
    /// marked unsaved, so the tick saves it and no seat record counts as
    /// taken before.
    #[test]
    fn a_withdrawal_the_start_could_not_save_is_saved_by_the_tick() {
        let mut b = bed(&[]);
        let file = b.d.paths.state_dir.join("mesophon.json");
        let _ = std::fs::remove_file(&file);
        std::fs::create_dir_all(file.join("x")).unwrap();
        b.d.control.seat.peers.push(SharedControlPeer {
            device: b.phone.id().to_hex(),
            grant: b.grant.to_hex(),
            revoked: true,
            revocation_gen: 1,
            ..Default::default()
        });
        b.d.control.seat.revoke_gen(&b.phone.id().to_hex(), 1);
        b.d.control_reconcile_withdrawals();
        assert!(grants(&b.d).is_empty(), "never served");
        assert!(b.d.control.grants_unsaved, "owed to the grant file");
        std::fs::remove_dir_all(&file).unwrap();
        b.d.control_tick();
        assert!(!b.d.control.grants_unsaved);
        assert!(mesophon_on_disk(&b.d).grants.is_empty(), "saved so");
    }

    /// A-H4 (T-1636): the tick saves a grant file that failed, on its own.
    #[test]
    fn the_tick_saves_a_grant_file_that_failed() {
        let mut b = bed(&[]);
        b.d.control.grants_unsaved = true;
        b.d.control_tick();
        assert!(!b.d.control.grants_unsaved);
        assert_eq!(mesophon_on_disk(&b.d).grants.len(), 1);
    }

    /// A-H5 (T-1636): a withdrawal from a build before the generations
    /// (generation 0) withdraws the whole browser: this host's own grant of
    /// it goes too, though the tombstone names the sibling's. Taking it
    /// again moves nothing, and a pairing made afterwards passes it.
    #[test]
    fn a_legacy_withdrawal_is_a_barrier_for_the_whole_browser() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        let phone = b.phone.id().to_hex();
        let legacy = SharedSeatControl {
            sweeps: Default::default(),
            hosts: vec![host_entry(&desk, BoardId::random(), &[])],
            peers: vec![tombstone(b.phone.id(), BoardId::random(), 0)],
            revoked_gens: Default::default(),
            revoked_buckets: Default::default(),
            withdrawals: Default::default(),
        };
        assert!(take(&mut b.d, &legacy));
        assert!(grants(&b.d).is_empty(), "this host's grant of the browser goes too");
        let barrier = b.d.control.seat.revoked_gen(&phone);
        assert!(barrier > 0);
        assert!(take(&mut b.d, &legacy));
        assert_eq!(b.d.control.seat.revoked_gen(&phone), barrier, "taken once");
        let code = InviteCode::mint(&b.host.public());
        let proof = hex::encode(&code.proof(&b.phone.public()));
        b.d.control.invite =
            Some(Invite { code, expires: Instant::now() + Duration::from_secs(60) });
        let g = b.d.control_accept(b.phone.id(), "Phone".into(), b.phone.public(), Some(proof));
        assert!(g.unwrap().revocation_gen > barrier);
        assert!(take(&mut b.d, &legacy));
        assert_eq!(grants(&b.d).len(), 1, "an explicit pairing crosses it");
    }

    /// A-H5 (T-1636): at start, a grant from before the generations whose
    /// browser the seat withdrew is not carried past it by its pairing time,
    /// however far its clock ran ahead; nor is a sibling's live entry.
    #[test]
    fn an_older_grant_is_never_promoted_past_a_withdrawal_by_its_clock() {
        let mut b = bed(&[]);
        let ahead = crate::team::seat_plane::now_ms() + 3_600_000;
        b.d.control.stored.as_mut().unwrap().grants[0].paired_ms = ahead;
        let stored = b.d.control.stored.clone().unwrap();
        b.d.control_save(&stored).unwrap();
        let phone = b.phone.id().to_hex();
        let mut seat = SeatCache::default();
        seat.withdrawn.insert(phone.clone(), 1_000);
        seat.peers.push(SharedControlPeer { at_ms: ahead, ..peer_entry(&b.phone, b.grant, false) });
        b.d.team_state_mut().unwrap().seat_control = seat;
        assert!(b.d.team_save());
        b.d.control.stored = None;
        b.d.control.seat = SeatCache::default();
        b.d.control_start();
        assert!(grants(&b.d).is_empty(), "a clock ahead carried it past the withdrawal");
        assert!(mesophon_on_disk(&b.d).grants.is_empty());
        let p = b.d.control.seat.peers.iter().find(|p| !p.revoked).unwrap();
        assert!(
            !b.d.control.seat.admits(&phone, p.revocation_gen, &p.seen),
            "nor the seat's entry"
        );
    }

    /// T-1665 (Astra H3), replacing T-1636's buckets: past
    /// `WITHDRAWALS_KEEP` browsers the oldest withdrawals fold into their
    /// maker's sweep, with no computer's acknowledgment needed and none
    /// lost: a pairing that did not see a folded withdrawal stays out, here
    /// and on a sibling that slept through the fold.
    #[test]
    fn revocation_history_stays_bounded_and_a_folded_withdrawal_holds() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        let phone = b.phone.id().to_hex();
        let by = desk.id().to_hex();
        let desk_board = BoardId::random();
        let named = |w: Vec<(String, u64)>| SharedSeatControl {
            hosts: vec![host_entry(&desk, desk_board, &[])],
            withdrawals: w.into_iter().map(|(d, g)| (d, [(by.clone(), g)].into())).collect(),
            ..Default::default()
        };
        assert!(take(&mut b.d, &named(vec![(phone.clone(), 1)])));
        assert!(grants(&b.d).is_empty());
        let mut gen = 1;
        for _ in 0..30 {
            let chunk = (0..100)
                .map(|_| {
                    gen += 1;
                    (DeviceKeys::generate().id().to_hex(), gen)
                })
                .collect();
            assert!(take(&mut b.d, &named(chunk)));
        }
        let seat = &b.d.control.seat;
        assert!(seat.withdrawals.len() <= crate::team::state::WITHDRAWALS_KEEP);
        assert!(!seat.withdrawals.contains_key(&phone), "folded into the desk's sweep");
        assert!(seat.sweeps.get(&by).is_some_and(|s| *s >= 1), "and still withdrawn");
        assert!(seat.revoked_gens.is_empty() && seat.revoked_buckets.is_empty(), "no number");
        let snap = b.d.control_seat_snapshot();
        // The desk lists a grant of the phone that never saw the withdrawal.
        let desk_grant = BoardId::random();
        let listed = SharedSeatControl {
            hosts: vec![host_entry(&desk, desk_board, &[b.phone.id()])],
            peers: vec![SharedControlPeer {
                revocation_gen: gen + 50,
                ..peer_entry(&b.phone, desk_grant, false)
            }],
            ..Default::default()
        };
        assert!(take(&mut b.d, &listed));
        assert!(grants(&b.d).is_empty(), "a folded withdrawal let a grant back");
        // A sibling that slept: only the sweep names the phone.
        let mut asleep = bed(&[&desk]);
        asleep.d.control.stored.as_mut().unwrap().grants[0].device = b.phone.id();
        asleep.d.control.stored.as_mut().unwrap().grants[0].public = b.phone.public();
        let folded = SharedSeatControl {
            hosts: vec![host_entry(&desk, desk_board, &[])],
            sweeps: snap.sweeps.clone(),
            ..Default::default()
        };
        assert!(asleep.d.control_apply_seat_control(&folded));
        assert!(grants(&asleep.d).is_empty(), "the sweep reached the sleeper");
    }

    /// A-H6 (T-1636): Remote Control already online when this computer
    /// joined the seat: nothing about the connection changed, and the tick
    /// publishes the binding until a `Published` answers it.
    #[test]
    fn a_host_already_online_publishes_its_binding_once_it_is_in_the_seat() {
        let mut b = bed(&[]);
        b.d.control.bound = None;
        while b.wires.try_recv().is_ok() {}
        b.d.control_tick();
        let team_board = b.team_board;
        let bound_publish =
            |w: &Wire| matches!(w, Wire::Host { team_board: Some(t), .. } if *t == team_board);
        assert_eq!(b.wires.try_iter().filter(bound_publish).count(), 1, "published by the tick");
        b.d.control_tick();
        assert!(hosts_published(&b.wires).is_empty(), "one in flight at a time");
        let generation = b.d.control.generation;
        b.d.on_control(generation, NetEvent::Frame(Wire::Published { devices: None }));
        let board = b.d.control.stored.as_ref().unwrap().board;
        assert_eq!(b.d.control.bound, Some((board, team_board)));
        b.d.control_tick();
        assert!(hosts_published(&b.wires).is_empty(), "bound: nothing more to say");
    }

    /// A-H6 (T-1636): publishes go one at a time, a later one coalesced and
    /// sent once the first is answered, never dropped from a queue.
    #[test]
    fn publishes_go_one_at_a_time_and_a_later_one_waits_for_the_answer() {
        let mut b = bed(&[]);
        b.d.control.bound = None;
        while b.wires.try_recv().is_ok() {}
        for _ in 0..100 {
            b.d.control_publish();
        }
        assert_eq!(hosts_published(&b.wires).len(), 1, "a single publish in flight");
        assert!(b.d.control.publish_pending);
        let generation = b.d.control.generation;
        b.d.on_control(generation, NetEvent::Frame(Wire::Published { devices: None }));
        assert_eq!(hosts_published(&b.wires).len(), 1, "the waiting one goes now");
        assert!(!b.d.control.publish_pending && b.d.control.in_flight_publish.is_some());
        b.d.on_control(generation, NetEvent::Frame(Wire::Published { devices: None }));
        assert!(b.d.control.in_flight_publish.is_none());
        assert!(hosts_published(&b.wires).is_empty());
    }

    /// A-H6 (T-1636): the relay refuses a binding (another team board holds
    /// the control board): nothing is bound, a stray `Published` later binds
    /// nothing, and the binding is asked again only after a pause.
    #[test]
    fn a_refused_publish_binds_nothing_and_is_asked_again_later() {
        let mut b = bed(&[]);
        b.d.control.bound = None;
        while b.wires.try_recv().is_ok() {}
        b.d.control_publish();
        assert_eq!(hosts_published(&b.wires).len(), 1);
        let generation = b.d.control.generation;
        b.d.on_control(
            generation,
            NetEvent::Frame(Wire::Error { code: mesimon_team::control::DENIED.into() }),
        );
        assert!(b.d.control.in_flight_publish.is_none() && b.d.control.bound.is_none());
        b.d.on_control(generation, NetEvent::Frame(Wire::Published { devices: None }));
        assert!(b.d.control.bound.is_none(), "an answer to nothing binds nothing");
        let me = b.host.id().to_hex();
        assert!(!names_board(&b.d, &me));
        b.d.control_tick();
        assert!(hosts_published(&b.wires).is_empty(), "not again at once");
        b.d.control.publish_retry = Instant::now();
        b.d.control_tick();
        assert_eq!(hosts_published(&b.wires).len(), 1, "asked again after the pause");
        // A refusal of another pair forgets a binding this host held.
        let board = b.d.control.stored.as_ref().unwrap().board;
        b.d.control.bound = Some((board, BoardId::random()));
        b.d.on_control(
            generation,
            NetEvent::Frame(Wire::Error { code: mesimon_team::control::DENIED.into() }),
        );
        assert!(b.d.control.bound.is_none());
    }

    /// Review of T-1636 (A-H6): the relay closes the connection after it
    /// refuses a publish (mesimon-relay T-1635). The refusal's pause paces
    /// the reconnection and its words stay the reason; a publish that waited
    /// behind the refused one is kept, sent at once when it carries another
    /// binding, else once the pause ends.
    #[test]
    fn a_refusal_paces_the_reconnection_and_keeps_what_waited_behind_it() {
        let mut b = bed(&[]);
        b.d.control.bound = None;
        while b.wires.try_recv().is_ok() {}
        let generation = b.d.control.generation;
        let denied = || NetEvent::Frame(Wire::Error { code: mesimon_team::control::DENIED.into() });
        // The same binding waits behind the refused one: after the pause.
        b.d.control_publish();
        b.d.control_publish();
        assert!(b.d.control.publish_pending);
        assert_eq!(hosts_published(&b.wires).len(), 1, "one in flight");
        b.d.on_control(generation, denied());
        assert!(hosts_published(&b.wires).is_empty(), "not at once for the same binding");
        assert!(b.d.control.publish_pending, "kept, never dropped");
        b.d.control_tick();
        assert!(hosts_published(&b.wires).is_empty(), "still within the pause");
        b.d.control.publish_retry = Instant::now();
        b.d.control_tick();
        assert_eq!(hosts_published(&b.wires).len(), 1, "sent once the pause ends");
        // Another binding waits behind the refused one: sent at once.
        b.d.control_publish();
        assert!(b.d.control.publish_pending);
        let fresh = BoardId::random();
        b.d.control.stored.as_mut().unwrap().board = fresh;
        b.d.on_control(generation, denied());
        let sent: Vec<BoardId> = b
            .wires
            .try_iter()
            .filter_map(|w| match w {
                Wire::Host { board, .. } => Some(board),
                _ => None,
            })
            .collect();
        assert_eq!(sent, vec![fresh], "another binding goes at once");
        // The relay closes the connection: the pause paces the reconnection.
        b.d.on_control(generation, denied());
        let paused = b.d.control.publish_retry;
        b.d.on_control(generation, NetEvent::Offline);
        assert!(b.d.control.retry >= paused, "no reconnection inside the pause");
        assert_eq!(b.d.control.error.as_deref(), Some(PUBLISH_REFUSED), "the reason kept");
    }

    /// A-M1 (T-1653): a browser just paired is welcomed only once the relay
    /// took a publish listing it. An older publish in flight answered first
    /// welcomes nobody; the one its pairing asked for does, and the board
    /// is told. A pairing whose browser left, or whose grant was withdrawn,
    /// before then is never welcomed.
    #[test]
    fn a_pairing_is_welcomed_only_after_its_publish_is_taken() {
        let mut b = bed(&[]);
        let generation = b.d.control.generation;
        let pair = |b: &mut Bed, peer: &str, keys: &DeviceKeys| {
            let host = b.host.public();
            let invite = Invite {
                code: InviteCode::mint(&host),
                expires: Instant::now() + Duration::from_secs(600),
            };
            let proof = hex::encode(&invite.code.proof(&keys.public()));
            b.d.control.invite = Some(invite);
            b.d.on_control(
                b.d.control.generation,
                NetEvent::Frame(Wire::Peer {
                    peer: peer.into(),
                    device: keys.id(),
                    name: "Tablet".into(),
                    public: keys.public(),
                    proof: Some(proof),
                    challenge: ObjectId::random(),
                }),
            );
        };
        let welcomed = |wires: &std::sync::mpsc::Receiver<Wire>| {
            wires
                .try_iter()
                .filter_map(|w| match w {
                    Wire::Welcome { peer, .. } => Some(peer),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        // The relay takes each publish as it was sent: on a shared seat it
        // says so (T-1669, Astra round 6 M1).
        let taken = |d: &Daemon| {
            NetEvent::Frame(Wire::Published { devices: Some(d.control.in_flight_devices.clone()) })
        };
        // An older publish is in flight, listing the phone alone.
        b.d.control_publish();
        assert!(b.d.control.in_flight_publish.is_some());
        while b.wires.try_recv().is_ok() {}
        let tablet = DeviceKeys::generate();
        pair(&mut b, "peer-2", &tablet);
        assert!(b.d.control.invite.is_none(), "the invite is spent");
        assert!(grants(&b.d).iter().any(|(_, d)| *d == tablet.id()), "the grant saved");
        assert!(welcomed(&b.wires).is_empty(), "no welcome before the list");
        assert!(!b.d.control.peers.contains_key("peer-2"), "no commands either");
        // The older publish is answered: the tablet's goes now, unwelcomed.
        b.d.on_control(generation, taken(&b.d));
        let sent: Vec<Wire> = b.wires.try_iter().collect();
        assert!(!sent.iter().any(|w| matches!(w, Wire::Welcome { .. })), "not by the older one");
        assert!(
            sent.iter()
                .any(|w| matches!(w, Wire::Host { devices, .. } if devices.contains(&tablet.id()))),
            "the publish listing it goes"
        );
        // Its publish is taken: welcomed, connected, and the board told.
        let version = b.d.board_version;
        b.d.on_control(generation, taken(&b.d));
        assert_eq!(welcomed(&b.wires), vec!["peer-2".to_string()]);
        assert!(b.d.control.peers.contains_key("peer-2"));
        assert_ne!(b.d.board_version, version, "the board told");

        // A browser gone before its publish is taken is never welcomed.
        let laptop = DeviceKeys::generate();
        pair(&mut b, "peer-3", &laptop);
        b.d.on_control(generation, NetEvent::Frame(Wire::Gone { peer: "peer-3".into() }));
        b.d.on_control(generation, taken(&b.d));
        assert!(welcomed(&b.wires).is_empty());
        assert!(!b.d.control.peers.contains_key("peer-3"));

        // A waiting pairing withdrawn is closed, never welcomed.
        while b.wires.try_recv().is_ok() {}
        let watch = DeviceKeys::generate();
        b.d.control_publish();
        pair(&mut b, "peer-4", &watch);
        let grant = grants(&b.d).into_iter().find(|(_, d)| *d == watch.id()).unwrap().0;
        b.d.control_revoke(grant);
        assert!(b
            .wires
            .try_iter()
            .any(|w| matches!(w, Wire::Close { ref peer } if peer == "peer-4")));
        b.d.on_control(generation, taken(&b.d));
        b.d.on_control(generation, taken(&b.d));
        assert!(welcomed(&b.wires).is_empty());
    }

    // ---- T-1653: withdrawals by their maker -----------------------------

    /// A copy whose only news is `device` withdrawn by `by` at `gen`.
    fn named_withdrawal(
        hosts: Vec<SharedControlHost>,
        device: &DeviceKeys,
        by: &DeviceKeys,
        gen: u64,
    ) -> SharedSeatControl {
        SharedSeatControl {
            sweeps: Default::default(),
            hosts,
            peers: vec![SharedControlPeer {
                by: by.id().to_hex(),
                ..tombstone(device.id(), BoardId::random(), gen)
            }],
            revoked_gens: [(device.id().to_hex(), gen)].into(),
            revoked_buckets: Default::default(),
            withdrawals: [(device.id().to_hex(), [(by.id().to_hex(), gen)].into())].into(),
        }
    }

    fn the_grant(d: &mut Daemon) -> &mut Grant {
        &mut d.control.stored.as_mut().unwrap().grants[0]
    }

    /// A-H4 (T-1653): a grant counts only where its pairing saw every
    /// withdrawal of its browser, whatever the numbers say. Mini, offline,
    /// withdraws the phone at generation 3 while Studio holds a grant of it
    /// at 21 that never saw that: it goes. A grant that saw a third
    /// computer's withdrawal at 10 goes too, though 3 is below what it saw.
    /// One paired after seeing Mini's withdrawal stays, and a sibling's
    /// pairing is adopted only when it saw it.
    #[test]
    fn a_concurrent_pairing_loses_to_an_unseen_withdrawal() {
        let (mini, third) = (DeviceKeys::generate(), DeviceKeys::generate());
        let mini_board = BoardId::random();
        let hosts = || vec![host_entry(&mini, mini_board, &[])];
        // E1: higher number, unseen.
        let mut b = bed(&[&mini]);
        the_grant(&mut b.d).revocation_gen = 21;
        assert!(take(&mut b.d, &named_withdrawal(hosts(), &b.phone, &mini, 3)));
        assert!(grants(&b.d).is_empty(), "a later number never saw the withdrawal");
        assert!(b.d.control.peers.is_empty(), "nor is it served");
        // E2: saw a higher withdrawal by another computer, not Mini's.
        let mut b = bed(&[&mini]);
        let phone = b.phone.id().to_hex();
        b.d.control.seat.withdraw_by(&phone, &third.id().to_hex(), 10);
        let g = the_grant(&mut b.d);
        g.revocation_gen = 11;
        g.seen = [(third.id().to_hex(), 10)].into();
        assert!(take(&mut b.d, &named_withdrawal(hosts(), &b.phone, &mini, 3)));
        assert!(grants(&b.d).is_empty(), "a lower concurrent number is not swallowed");
        // E3: paired after seeing it: kept.
        let mut b = bed(&[&mini]);
        let g = the_grant(&mut b.d);
        g.revocation_gen = 4;
        g.seen = [(mini.id().to_hex(), 3)].into();
        assert!(take(&mut b.d, &named_withdrawal(hosts(), &b.phone, &mini, 3)));
        assert_eq!(grants(&b.d).len(), 1, "a pairing after it stays");
        // A sibling's pairing of a withdrawn tablet: adopted only having seen it.
        let tablet = DeviceKeys::generate();
        let tablet_grant = BoardId::random();
        let mut copy = named_withdrawal(
            vec![host_entry(&mini, mini_board, &[tablet.id()])],
            &tablet,
            &mini,
            7,
        );
        copy.peers.push(SharedControlPeer {
            revocation_gen: 30,
            ..peer_entry(&tablet, tablet_grant, false)
        });
        assert!(take(&mut b.d, &copy));
        assert!(!grants(&b.d).iter().any(|(_, d)| *d == tablet.id()), "unseen: not adopted");
        copy.peers[1].seen = [(mini.id().to_hex(), 7)].into();
        assert!(take(&mut b.d, &copy));
        assert!(grants(&b.d).iter().any(|(_, d)| *d == tablet.id()), "seen: adopted");
        // And a pairing here carries what this computer saw.
        let code = InviteCode::mint(&b.host.public());
        let laptop = DeviceKeys::generate();
        let proof = hex::encode(&code.proof(&laptop.public()));
        b.d.control.invite =
            Some(Invite { code, expires: Instant::now() + Duration::from_secs(60) });
        let g = b.d.control_accept(laptop.id(), "Laptop".into(), laptop.public(), Some(proof));
        assert_eq!(g.unwrap().seen.get(&mini.id().to_hex()), Some(&7));
    }

    /// A-M2 (T-1653): within [`WITHDRAWALS_KEEP`] browsers no withdrawal is
    /// folded, so one of another browser in the same bucket never takes a
    /// grant that is still valid.
    #[test]
    fn compaction_never_withdraws_another_browser() {
        use crate::team::state::{SeatControlCache, WITHDRAWALS_KEEP};
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        let phone = b.phone.id().to_hex();
        the_grant(&mut b.d).revocation_gen = 5;
        let bucket = SeatControlCache::bucket_of(&phone);
        let same = std::iter::repeat_with(DeviceKeys::generate)
            .find(|k| SeatControlCache::bucket_of(&k.id().to_hex()) == bucket)
            .unwrap();
        let mut copy =
            named_withdrawal(vec![host_entry(&desk, BoardId::random(), &[])], &same, &desk, 9);
        for gen in 0..150u64 {
            let other = DeviceKeys::generate().id().to_hex();
            copy.withdrawals.insert(other, [(desk.id().to_hex(), 100 + gen)].into());
        }
        assert!(150 > crate::team::state::REVOKED_GENS_KEEP && 151 <= WITHDRAWALS_KEEP);
        assert!(take(&mut b.d, &copy));
        assert_eq!(grants(&b.d).len(), 1, "another browser's withdrawal took the phone");
        assert!(b.d.control.seat.revoked_buckets.is_empty(), "nothing folded");
        assert!(!b.d.control.seat.admits(&same.id().to_hex(), 50, &Default::default()));
    }

    /// A-H5 (T-1653): a named withdrawal is let go only once every computer
    /// of the seat says it enforces it. An older build's entry (no
    /// `applied`), one that has not caught up, or a seat computer never
    /// heard from holds it, and the older reader's exact map keeps naming
    /// it. A copy leaving it out takes nothing away. Let go, its tombstone
    /// still keeps the browser's old pairing out.
    #[test]
    fn an_older_or_unpublished_reader_holds_compaction() {
        let (desk, laptop) = (DeviceKeys::generate(), DeviceKeys::generate());
        let desk_board = BoardId::random();
        let (mut b, phone, me) = b_phone_withdrawn(&[&desk], |b| {
            let copy = SharedSeatControl {
                sweeps: Default::default(),
                hosts: vec![host_entry(&desk, desk_board, &[])],
                ..Default::default()
            };
            assert!(take(&mut b.d, &copy));
        });
        let gen = b.d.control.seat.named_gen(&phone);
        assert!(gen > 0);
        assert_eq!(b.d.control.seat.acked.get(&me), Some(&gen), "this computer enforces it");
        // E5: an older build's entry holds it, and its exact map names it.
        // That build echoes the mirror back: no number barrier of it here,
        // which no acknowledgment would let go (Carbon review).
        // It echoes this computer's tombstone too, without its maker, a
        // field it does not know (Carbon B1): the tombstone keeps its maker.
        let kept = b.d.control.seat.peers.iter().find(|p| p.revoked && p.device == phone);
        let kept = kept.cloned().unwrap();
        assert_eq!(kept.by, me);
        let echo = SharedControlPeer { by: String::new(), ..kept.clone() };
        // And one of a grant whose tombstone it alone still keeps.
        let orphan = SharedControlPeer { grant: BoardId::random().to_hex(), ..echo.clone() };
        let mut copy = SharedSeatControl {
            sweeps: Default::default(),
            hosts: vec![host_entry(&desk, desk_board, &[])],
            peers: vec![echo, orphan.clone()],
            revoked_gens: [(phone.clone(), gen)].into(),
            ..Default::default()
        };
        let maker = |b: &Bed| {
            let t = b.d.control.seat.peers.iter().find(|p| p.revoked && p.grant == kept.grant);
            t.map(|t| t.by.clone())
        };
        assert!(take(&mut b.d, &copy));
        assert_eq!(b.d.control.seat.named_gen(&phone), gen, "E7b: kept, though left out");
        assert!(b.d.control_seat_snapshot().revoked_gens.is_empty(), "no mirror (T-1665)");
        assert!(!b.d.control.seat.revoked_gens.contains_key(&phone), "the echo is no barrier");
        assert_eq!(maker(&b), Some(me.clone()), "the echo took the maker away");
        let named = b.d.control.seat.peers.iter().find(|p| p.grant == orphan.grant);
        assert_eq!(named.map(|p| p.by.as_str()), Some(me.as_str()), "named by its withdrawal");
        copy.revoked_gens.clear();
        // Behind: still held.
        copy.hosts = vec![SharedControlHost {
            applied: Some([(me.clone(), gen - 1)].into()),
            ..host_entry(&desk, desk_board, &[])
        }];
        assert!(take(&mut b.d, &copy));
        assert_eq!(b.d.control.seat.named_gen(&phone), gen);
        // E6: every computer enforces it: let go, and saved.
        copy.hosts = vec![SharedControlHost {
            applied: Some([(me.clone(), gen)].into()),
            ..host_entry(&desk, desk_board, &[])
        }];
        assert!(take(&mut b.d, &copy));
        assert_eq!(b.d.control.seat.named_gen(&phone), 0, "let go");
        assert_eq!(
            b.d.team_state().unwrap().seat_control,
            b.d.control.seat,
            "the copy kept is the one told"
        );
        // The echo, still in the copy, neither takes it again nor leaves a
        // barrier no acknowledgment lets go (Carbon B1, B2).
        assert!(take(&mut b.d, &copy));
        assert_eq!(b.d.control.seat.named_gen(&phone), 0);
        assert!(!b.d.control.seat.revoked_gens.contains_key(&phone));
        assert_eq!(maker(&b), Some(me.clone()));
        // Its tombstone keeps the phone's old pairing out all the same.
        let old = BoardId::random();
        let mut stale = copy.clone();
        stale.hosts[0].browsers = vec![phone.clone()];
        stale.peers = vec![peer_entry(&b.phone, old, false)];
        assert!(take(&mut b.d, &stale));
        assert!(grants(&b.d).is_empty(), "an old live entry came back");

        // E5b: a seat computer never heard from holds it.
        let (mut b, phone, me) = b_phone_withdrawn(&[&desk, &laptop], |_| {});
        let gen = b.d.control.seat.named_gen(&phone);
        let copy = SharedSeatControl {
            sweeps: Default::default(),
            hosts: vec![SharedControlHost {
                applied: Some([(me.clone(), gen)].into()),
                ..host_entry(&desk, desk_board, &[])
            }],
            ..Default::default()
        };
        assert!(take(&mut b.d, &copy));
        assert_eq!(b.d.control.seat.named_gen(&phone), gen, "the laptop never said");
    }

    /// A bed whose phone this computer withdrew: (bed, phone hex, this
    /// computer's id hex).
    fn b_phone_withdrawn(
        siblings: &[&DeviceKeys],
        before: impl FnOnce(&mut Bed),
    ) -> (Bed, String, String) {
        let mut b = bed(siblings);
        before(&mut b);
        let Response::Mesophon { .. } =
            b.d.control_local(LocalAction::Revoke { grant: b.grant.to_hex() })
        else {
            panic!("revoke")
        };
        let phone = b.phone.id().to_hex();
        let me = b.host.id().to_hex();
        (b, phone, me)
    }

    /// A-H5 + A-H6 (T-1653): Studio takes Mini's withdrawal of the phone but
    /// cannot save its grant file. Until it can, it tells the seat nothing
    /// new of what it enforces and lets nothing go, whatever Mini says; its
    /// `team.json` keeps the withdrawal, so a restart strips the grant still
    /// in the file. Saved, it acknowledges and lets go.
    #[test]
    fn an_unsaved_withdrawal_is_never_acknowledged_or_compacted() {
        let mini = DeviceKeys::generate();
        let mut b = bed(&[&mini]);
        let stored = b.d.control.stored.clone().unwrap();
        b.d.control_save(&stored).unwrap();
        assert!(b.d.team_save());
        let file = b.d.paths.state_dir.join("mesophon.json");
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir_all(file.join("x")).unwrap();
        let mini_board = BoardId::random();
        let copy = named_withdrawal(vec![host_entry(&mini, mini_board, &[])], &b.phone, &mini, 3);
        assert!(!take(&mut b.d, &copy), "deferred");
        assert!(b.d.control.grants_unsaved);
        assert!(grants(&b.d).is_empty(), "not served");
        let phone = b.phone.id().to_hex();
        let mini_hex = mini.id().to_hex();
        let told = |b: &Bed| {
            b.d.control_seat_snapshot()
                .hosts
                .into_iter()
                .find(|h| h.host == b.host.id().to_hex())
                .and_then(|h| h.applied)
                .unwrap_or_default()
        };
        assert_eq!(told(&b).get(&mini_hex), None, "not told as enforced");
        // Mini says it enforces its own: still nothing goes here.
        let acked = named_withdrawal(
            vec![SharedControlHost {
                applied: Some([(mini_hex.clone(), 3)].into()),
                ..host_entry(&mini, mini_board, &[])
            }],
            &b.phone,
            &mini,
            3,
        );
        let _ = take(&mut b.d, &acked);
        assert_eq!(b.d.control.seat.named_gen(&phone), 3);
        let saved = crate::team::state::TeamState::load(&b.d.paths.team_file()).unwrap().unwrap();
        assert_eq!(saved.seat_control.named_gen(&phone), 3, "team.json keeps it");
        // A restart: the grant file on disk still holds the phone.
        b.d.control.stored = Some(stored.clone());
        b.d.control.seat = saved.seat_control.clone();
        b.d.control_reconcile_withdrawals();
        assert!(grants(&b.d).is_empty(), "the start strips it");
        // The file saves on the tick: acknowledged, then let go.
        std::fs::remove_dir_all(&file).unwrap();
        b.d.control_tick();
        assert!(!b.d.control.grants_unsaved);
        assert_eq!(told(&b).get(&mini_hex), Some(&3));
        assert_eq!(b.d.control.seat.named_gen(&phone), 0, "every computer enforces it");
        assert_eq!(b.d.team_state().unwrap().seat_control, b.d.control.seat);
    }

    /// A-H6 (T-1653): this computer unpairs a browser; `team.json` takes the
    /// withdrawal and the grant file fails. The withdrawal is the seat's
    /// now: the browser is cut at once, the relay hears the shorter list,
    /// and the file is saved on the tick. Without a seat, nothing is
    /// durable and the unpair is refused as before.
    #[test]
    fn a_durable_local_unpair_cuts_the_browser_when_the_grant_file_fails() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        let file = b.d.paths.state_dir.join("mesophon.json");
        let _ = std::fs::remove_file(&file);
        std::fs::create_dir_all(file.join("x")).unwrap();
        while b.wires.try_recv().is_ok() {}
        let acked = b.d.control.seat.acked.clone();
        let Response::Mesophon { .. } =
            b.d.control_local(LocalAction::Revoke { grant: b.grant.to_hex() })
        else {
            panic!("the unpair stands")
        };
        assert!(b.d.control.grants_unsaved);
        assert!(grants(&b.d).is_empty());
        assert!(b.d.control.peers.is_empty(), "the browser is cut");
        let sent: Vec<Wire> = b.wires.try_iter().collect();
        assert!(sent.iter().any(|w| matches!(w, Wire::Close { peer } if *peer == b.peer)));
        assert!(sent.iter().any(|w| matches!(w, Wire::Host { devices, .. } if devices.is_empty())));
        assert!(b.d.control.error.is_some());
        assert_eq!(b.d.control.seat.acked, acked, "nothing acknowledged yet");
        let saved = crate::team::state::TeamState::load(&b.d.paths.team_file()).unwrap().unwrap();
        assert!(saved.seat_control.named_gen(&b.phone.id().to_hex()) > 0, "durable");
        std::fs::remove_dir_all(&file).unwrap();
        b.d.control_tick();
        assert!(!b.d.control.grants_unsaved);
        assert!(mesophon_on_disk(&b.d).grants.is_empty());
        assert!(b.d.control.seat.acked.contains_key(&b.host.id().to_hex()));
    }

    #[test]
    fn a_seatless_unpair_whose_grant_file_fails_is_refused() {
        let mut b = bed(&[]);
        *b.d.team_state_for_test() = None;
        let file = b.d.paths.state_dir.join("mesophon.json");
        let _ = std::fs::remove_file(&file);
        std::fs::create_dir_all(file.join("x")).unwrap();
        let Response::Err { .. } =
            b.d.control_local(LocalAction::Revoke { grant: b.grant.to_hex() })
        else {
            panic!("refused")
        };
        assert!(!b.d.control.grants_unsaved);
        assert_eq!(grants(&b.d).len(), 1);
        assert!(b.d.control.peers.contains_key(&b.peer), "untouched");
    }

    /// Carbon B2 (T-1653): a withdrawal every computer let go is never
    /// taken again. Its tombstone, and the sibling's mirror of it, still in
    /// the copy, neither push a withdrawal still held into a bucket at the
    /// cap nor make a pull that brings nothing new save anything.
    #[test]
    fn a_withdrawal_let_go_is_never_taken_again() {
        use crate::team::state::WITHDRAWALS_KEEP;
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        let desk_hex = desk.id().to_hex();
        let tablet = DeviceKeys::generate();
        let tablet_hex = tablet.id().to_hex();
        let at = |gen: u64| SharedControlHost {
            applied: Some([(desk_hex.clone(), gen)].into()),
            ..host_entry(&desk, BoardId::random(), &[])
        };
        // The desk withdrew the tablet at 2, and both computers enforce it.
        let mut copy = named_withdrawal(vec![at(2)], &tablet, &desk, 2);
        assert!(take(&mut b.d, &copy));
        assert_eq!(b.d.control.seat.named_gen(&tablet_hex), 0, "let go");
        assert_eq!(b.d.control.seat.done_of(&desk_hex), 2);
        // The desk has not let it go yet, and withdraws as many other
        // browsers as the seat names; the tablet's tombstone rides along.
        for i in 0..WITHDRAWALS_KEEP as u64 {
            let other = DeviceKeys::generate().id().to_hex();
            copy.withdrawals.insert(other, [(desk_hex.clone(), 3 + i)].into());
        }
        // A grant file save is owed: nothing is let go this round, so only
        // what was let go before keeps the tablet out.
        b.d.control.grants_unsaved = true;
        let phone_kept = b.d.control.stored.as_ref().unwrap().grants.len();
        assert!(take(&mut b.d, &copy));
        assert_eq!(b.d.control.seat.named_gen(&tablet_hex), 0, "never taken again");
        assert_eq!(b.d.control.seat.withdrawals.len(), WITHDRAWALS_KEEP);
        assert!(b.d.control.seat.revoked_buckets.is_empty(), "nothing folded");
        assert!(
            !b.d.control.seat.revoked_gens.contains_key(&tablet_hex),
            "the mirror is no barrier"
        );
        assert_eq!(b.d.control.stored.as_ref().unwrap().grants.len(), phone_kept);
        // Taken again, nothing is new: nothing is saved (`team.json` cannot
        // be written, and no save is asked for).
        let file = b.d.paths.team_file();
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir_all(file.join("x")).unwrap();
        let before = b.d.control.seat.clone();
        assert!(take(&mut b.d, &copy), "a pull that brings nothing saves nothing");
        assert_eq!(b.d.control.seat, before);
    }

    /// Carbon B4 (T-1653): a grant file this computer could not read at
    /// start may still hold any grant. While it is barred, a withdrawal the
    /// seat sends is kept, never told as enforced, and never let go.
    #[test]
    fn an_unreadable_grant_file_holds_every_withdrawal() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        b.d.control.stored = None;
        b.d.control.barred = true;
        let desk_hex = desk.id().to_hex();
        let host = SharedControlHost {
            applied: Some([(desk_hex.clone(), 3)].into()),
            ..host_entry(&desk, BoardId::random(), &[])
        };
        let copy = named_withdrawal(vec![host], &b.phone, &desk, 3);
        assert!(take(&mut b.d, &copy));
        let phone = b.phone.id().to_hex();
        assert_eq!(b.d.control.seat.named_gen(&phone), 3, "kept");
        assert_eq!(b.d.control.seat.acked.get(&desk_hex), None, "not told as enforced");
        let saved = TeamState::load(&b.d.paths.team_file()).unwrap().unwrap();
        assert_eq!(saved.seat_control.named_gen(&phone), 3, "team.json keeps it");
    }

    /// Carbon B4 (T-1653): the publish a pairing asks for finds the
    /// connection gone. The grant stands; that connection's browser is never
    /// welcomed on the next one, nor counted on it.
    #[test]
    fn a_pairing_on_a_lost_connection_is_never_welcomed_on_the_next() {
        let mut b = bed(&[]);
        let generation = b.d.control.generation;
        let (dead, gone) = std::sync::mpsc::sync_channel(0);
        drop(gone);
        b.d.control.jobs = Some(dead);
        let tablet = DeviceKeys::generate();
        let invite = Invite {
            code: InviteCode::mint(&b.host.public()),
            expires: Instant::now() + Duration::from_secs(600),
        };
        let proof = hex::encode(&invite.code.proof(&tablet.public()));
        b.d.control.invite = Some(invite);
        b.d.on_control(
            generation,
            NetEvent::Frame(Wire::Peer {
                peer: "peer-2".into(),
                device: tablet.id(),
                name: "Tablet".into(),
                public: tablet.public(),
                proof: Some(proof),
                challenge: ObjectId::random(),
            }),
        );
        assert!(!b.d.control.online);
        assert!(grants(&b.d).iter().any(|(_, d)| *d == tablet.id()), "the grant stands");
        assert!(b.d.control.welcomes_waiting.is_empty(), "nothing waits on a lost connection");
        // The next connection lists it; that peer is not on it.
        let (tx, wires) = std::sync::mpsc::sync_channel(64);
        b.d.control.jobs = Some(tx);
        b.d.on_control(generation, NetEvent::Online(String::new(), false, false));
        b.d.on_control(generation, NetEvent::Frame(Wire::Published { devices: None }));
        let sent: Vec<Wire> = wires.try_iter().collect();
        assert!(!sent.iter().any(|w| matches!(w, Wire::Welcome { .. })), "no stale welcome");
        assert!(!b.d.control.peers.contains_key("peer-2"));
    }

    /// A-M2 + Carbon B3 (T-1653): the largest seat-control object this
    /// computer writes stays within what a sibling takes. Every browser is
    /// named by all three computers and by thirty the seat revoked over its
    /// life (`MAX_SEAT_HISTORY`), as are what each host says it enforces,
    /// what each pairing saw and the tombstones; 96 live browsers and the
    /// grants here carry 64-character names of 4-byte characters. The
    /// revoked computers' keys are gone, their withdrawals kept by number.
    #[test]
    fn the_largest_seat_copy_stays_within_what_a_sibling_takes() {
        use crate::team::state::{DEPARTED_KEEP, WITHDRAWALS_KEEP};
        let (desk, laptop) = (DeviceKeys::generate(), DeviceKeys::generate());
        let mut b = bed(&[&desk, &laptop]);
        let computers = [&b.host, &desk, &laptop].map(|k| k.id().to_hex());
        let former: Vec<String> = (0..30).map(|_| DeviceKeys::generate().id().to_hex()).collect();
        let every = || computers.iter().chain(former.iter());
        let at =
            |gen: u64| -> BTreeMap<String, u64> { every().map(|c| (c.clone(), gen)).collect() };
        // Ten-digit generations: the widest a seat reaches.
        let (gen, behind) = (1_000_000_000, 999_999_999);
        let name = "\u{1D54F}".repeat(64);
        assert_eq!(name.len(), 256);
        // Each browser withdrawn by every computer of the seat, at its own
        // generation; thirty also by a computer since removed from it.
        let mut devices = Vec::new();
        for i in 0..WITHDRAWALS_KEEP + 10 {
            let device = DeviceKeys::generate().id().to_hex();
            for c in &computers {
                b.d.control.seat.withdraw_by(&device, c, gen + i as u64);
            }
            if let Some(f) = former.get(i) {
                b.d.control.seat.withdraw_by(&device, f, gen + i as u64);
            }
            devices.push(device);
        }
        // Every pairing saw all of them.
        let saw = gen + 1000;
        let live = |device: DeviceId, grant: BoardId| SharedControlPeer {
            device: device.to_hex(),
            name: name.clone(),
            sign: "ab".repeat(32),
            kex: "cd".repeat(32),
            grant: grant.to_hex(),
            at_ms: 1_800_000_000_000,
            revocation_gen: saw,
            seen: at(saw),
            ..Default::default()
        };
        for (keys, board) in [(&desk, BoardId::random()), (&laptop, BoardId::random())] {
            let browsers: Vec<DeviceId> = (0..32).map(|_| DeviceKeys::generate().id()).collect();
            let held: Vec<BoardId> = browsers.iter().map(|_| BoardId::random()).collect();
            // Behind, so nothing is let go: the copy stays at its largest.
            b.d.control.seat.hosts.push(SharedControlHost {
                applied: Some(at(behind)),
                grants: held.iter().map(|g| g.to_hex()).collect(),
                ..host_entry(keys, board, &browsers)
            });
            for (device, grant) in browsers.iter().zip(&held) {
                b.d.control.seat.peers.push(live(*device, *grant));
            }
        }
        // Grants a pairing again replaced, that no computer holds now
        // (Astra M3): they never travel.
        for _ in 0..200 {
            b.d.control.seat.peers.push(live(DeviceKeys::generate().id(), BoardId::random()));
        }
        for i in 0..WITHDRAWN_KEEP {
            b.d.control.seat.peers.push(SharedControlPeer {
                by: if i % 2 == 0 { computers[1].clone() } else { former[i % 30].clone() },
                ..tombstone(DeviceKeys::generate().id(), BoardId::random(), gen)
            });
        }
        let s = b.d.control.stored.as_mut().unwrap();
        let template = s.grants[0].clone();
        s.grants = (0..32)
            .map(|_| {
                let k = DeviceKeys::generate();
                Grant {
                    id: BoardId::random(),
                    device: k.id(),
                    public: k.public(),
                    name: name.clone(),
                    seen: at(saw),
                    revocation_gen: saw,
                    paired_ms: 1_800_000_000_000,
                    ..template.clone()
                }
            })
            .collect();
        b.d.control_seat_settle();
        let seat = &b.d.control.seat;
        let ours = |k: &String| computers.contains(k);
        assert!(seat.withdrawals.values().flat_map(|v| v.keys()).all(ours));
        assert!(seat.applied.keys().chain(seat.acked.keys()).all(ours));
        assert!(seat.done.keys().filter(|k| !ours(k)).count() <= DEPARTED_KEEP);
        assert!(seat.peers.iter().flat_map(|p| p.seen.keys()).all(ours));
        assert!(seat.peers.iter().filter(|p| !p.by.is_empty()).map(|p| &p.by).all(ours));
        assert!(seat.hosts.iter().flat_map(|h| h.applied.iter().flat_map(|a| a.keys())).all(ours));
        // Every withdrawal holds, named or swept (Astra H3): a pairing that
        // saw none of them stays out.
        let seen = |g: u64| -> BTreeMap<String, u64> {
            computers.iter().map(|c| (c.clone(), g)).collect()
        };
        assert!(devices.iter().all(|d| !seat.admits(d, saw, &seen(gen))));
        // A departed computer's withdrawal is re-issued by this one (Astra
        // H2): a pairing that saw everything before still stays out.
        assert!(devices[..30].iter().all(|d| !seat.admits(d, saw, &seen(saw))));
        assert!(devices[30..].iter().all(|d| seat.admits(d, saw, &seen(saw))));
        assert_eq!(seat.withdrawals.len(), WITHDRAWALS_KEEP);
        assert!(seat.revoked_gens.is_empty(), "no number");
        let snap = b.d.control_seat_snapshot();
        assert_eq!(snap.peers.iter().filter(|p| !p.revoked).count(), 96, "held grants alone");
        assert!(snap.peers.iter().flat_map(|p| p.seen.keys()).all(ours));
        assert_eq!(snap.withdrawals.len(), WITHDRAWALS_KEEP, "at its largest");
        assert!(crate::server::teamglue::seatplane::seat_control_fits(&snap));
        let object = mesimon_core::team::SharedObject::SeatControl(snap);
        let size = serde_json::to_vec(&object).unwrap().len();
        let limit = 4 * crate::team::seat_plane::MAX_OBJECT_BYTES;
        eprintln!("largest seat copy: {size} bytes of {limit}");
        assert!(size < limit - 8 * 1024, "{size} bytes");
    }

    /// T-1653: Remote Control turned on after the seat was read, and the
    /// part of the seat answered as this computer's own, keep every
    /// withdrawal by its maker.
    #[test]
    fn enable_keeps_withdrawals() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        b.d.control.stored = None;
        let _ = std::fs::remove_file(b.d.paths.state_dir.join("mesophon.json"));
        let tablet = DeviceKeys::generate();
        let mut copy = named_withdrawal(
            vec![host_entry(&desk, BoardId::random(), &[tablet.id()])],
            &tablet,
            &desk,
            4,
        );
        copy.peers.push(peer_entry(&tablet, BoardId::random(), false));
        let _ = take(&mut b.d, &copy);
        let Response::Mesophon { .. } = b.d.control_local(LocalAction::Enable) else {
            panic!("enable")
        };
        assert!(grants(&b.d).is_empty(), "the unseen pairing is not adopted at enable");
        assert_eq!(b.d.control.seat.named_gen(&tablet.id().to_hex()), 4);
        assert!(b.d.control_seat_snapshot().withdrawals.contains_key(&tablet.id().to_hex()));
    }

    /// T-1653: a seat copy and a grant file from before keep reading, with
    /// the rules they had: an older grant past an older withdrawal counts.
    #[test]
    fn an_old_seat_copy_and_grant_file_read_unchanged() {
        let seat: crate::team::state::SeatControlCache =
            serde_json::from_str(r#"{"revoked_gens":{"aa":5}}"#).unwrap();
        assert!(seat.withdrawals.is_empty() && seat.acked.is_empty());
        assert!(seat.admits("aa", 6, &Default::default()));
        assert!(!seat.admits("aa", 5, &Default::default()));
        let b = bed(&[]);
        let mut text = serde_json::to_value(b.d.control.stored.as_ref().unwrap()).unwrap();
        text["grants"][0].as_object_mut().unwrap().remove("seen");
        let read: Stored = serde_json::from_value(text).unwrap();
        assert!(read.grants[0].seen.is_empty());
        let host: SharedControlHost =
            serde_json::from_str(r#"{"host":"11","control_board":"22"}"#).unwrap();
        assert!(host.applied.is_none(), "an older build's entry says nothing");
    }

    // ---- T-1669: Astra round 6 ----

    /// The relay takes the publish in flight as it was sent.
    fn answer_taken(b: &mut Bed) {
        let generation = b.d.control.generation;
        let devices = Some(b.d.control.in_flight_devices.clone());
        b.d.on_control(generation, NetEvent::Frame(Wire::Published { devices }));
    }

    /// A sibling's copy from an older build (reader 0): the seat is held.
    fn older(desk: &DeviceKeys, board: BoardId) -> SharedSeatControl {
        SharedSeatControl {
            hosts: vec![SharedControlHost { reader: 0, ..host_entry(desk, board, &[]) }],
            ..Default::default()
        }
    }

    /// A sibling's copy as this build writes it: the seat serves.
    fn current(desk: &DeviceKeys, board: BoardId) -> SharedSeatControl {
        SharedSeatControl { hosts: vec![host_entry(desk, board, &[])], ..Default::default() }
    }

    fn own_entry(d: &Daemon, me: &str) -> SharedControlHost {
        d.control_seat_snapshot().hosts.into_iter().find(|h| h.host == me).expect("own entry")
    }

    /// High #1: a control board the relay took bound stays this computer's
    /// in the seat's copy across a lost relay connection and a restart, so
    /// a sibling's withdrawal still reaches its shelves; forgetting the
    /// seat's board (an unshare, a leave, a new share) lets it go.
    #[test]
    fn a_lost_relay_connection_keeps_this_board_named_to_the_seat() {
        let mut b = bed(&[]);
        let me = b.host.id().to_hex();
        b.d.control.bound = None;
        b.d.control_publish();
        answer_taken(&mut b);
        assert_eq!(b.d.control.stored.as_ref().unwrap().confirmed_team, Some(b.team_board));
        assert_eq!(mesophon_on_disk(&b.d).confirmed_team, Some(b.team_board), "saved");
        let generation = b.d.control.generation;
        b.d.on_control(generation, NetEvent::Offline);
        assert_eq!(b.d.control.bound, None);
        assert!(names_board(&b.d, &me), "named while the relay connection is lost");
        assert!(own_entry(&b.d, &me).browsers.is_empty(), "but no browser is listed");
        // A restart: the grant file read back, nothing bound in memory.
        b.d.control.stored = Some(mesophon_on_disk(&b.d));
        assert!(names_board(&b.d, &me), "named after a restart");
        b.d.control_seat_forget_board();
        assert!(!names_board(&b.d, &me), "the seat's board forgotten lets it go");
        assert_eq!(mesophon_on_disk(&b.d).confirmed_team, None);
    }

    /// High #1 and Carbon R2: a board disabled before the relay took its
    /// empty list is still named, and taken back by an Enable meanwhile
    /// with its binding; once the relay takes the empty list, the entry
    /// names none, which a reader of this build reads as its retirement.
    #[test]
    fn a_disabled_board_is_named_until_the_relay_takes_its_empty_list() {
        let mut b = bed(&[]);
        let me = b.host.id().to_hex();
        let board = b.d.control.stored.as_ref().unwrap().board;
        b.d.control_publish();
        answer_taken(&mut b);
        let _ = b.d.control_local(LocalAction::Disable);
        assert!(b.d.control.stored.is_none());
        assert_eq!(own_entry(&b.d, &me).control_board, board.to_hex(), "its shelves are there");
        // Taken back while the relay has not heard the retirement.
        let Response::Mesophon { .. } = b.d.control_local(LocalAction::Enable) else {
            panic!("enable")
        };
        let s = b.d.control.stored.as_ref().unwrap();
        assert_eq!((s.board, s.confirmed_team), (board, Some(b.team_board)));
        assert!(names_board(&b.d, &me), "never named empty meanwhile");
        // Disabled again; the retirement's own connection is answered.
        let _ = b.d.control_local(LocalAction::Disable);
        assert_eq!(own_entry(&b.d, &me).control_board, board.to_hex());
        let generation = b.d.control.generation;
        b.d.on_control(generation, NetEvent::Frame(Wire::Published { devices: Some(Vec::new()) }));
        assert!(b.d.control.retired.is_none());
        assert_eq!(own_entry(&b.d, &me).control_board, "", "retired");
    }

    /// Carbon R2: forgetting the seat's board lets a pending retirement's
    /// binding go too, on disk.
    #[test]
    fn forgetting_the_seats_board_lets_a_retired_binding_go() {
        let mut b = bed(&[]);
        let me = b.host.id().to_hex();
        b.d.control_publish();
        answer_taken(&mut b);
        let _ = b.d.control_local(LocalAction::Disable);
        assert!(b.d.control.retired.is_some_and(|r| r.team_board == Some(b.team_board)));
        b.d.control_seat_forget_board();
        assert!(b.d.control.retired.is_some_and(|r| r.team_board.is_none()));
        let path = b.d.paths.state_dir.join(RETIRED_FILE);
        let disk: Retired = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert!(disk.team_board.is_none(), "saved");
        assert_eq!(own_entry(&b.d, &me).control_board, "");
    }

    /// Two computers of one seat: `studio` paired a phone, `desk` serves its
    /// own board. Each knows the other as its seat's.
    fn seat_pair() -> (Bed, Bed) {
        let mut desk = bed(&[]);
        let studio = bed(&[&desk.host]);
        let (id, public) = (studio.host.id().to_hex(), studio.host.public());
        desk.d.team_state_for_test().as_mut().unwrap().verified_owners.insert(id, public);
        (desk, studio)
    }

    /// High #1, the relay connection lost while the seat sync goes on: the
    /// desk's copy still names its board, so the studio's unpair is owed
    /// there, where the desk's shelves can still serve the phone.
    #[test]
    fn an_unpair_reaches_a_sibling_cut_from_its_relay() {
        let (mut desk, mut studio) = seat_pair();
        desk.d.control_publish();
        answer_taken(&mut desk);
        let desk_board = desk.d.control.stored.as_ref().unwrap().board;
        let generation = desk.d.control.generation;
        desk.d.on_control(generation, NetEvent::Offline);
        assert!(take(&mut studio.d, &desk.d.control_seat_snapshot()));
        let grant = studio.grant.to_hex();
        let Response::Mesophon { .. } = studio.d.control_local(LocalAction::Revoke { grant })
        else {
            panic!("revoke")
        };
        let owed = &studio.d.team_state().unwrap().owed_control_revokes;
        assert!(owed.contains(&(desk_board.to_hex(), studio.phone.id().to_hex())), "{owed:?}");
    }

    /// High #1, the seat sync lapsed while the relay connection held: the
    /// studio unpairs knowing no desk entry, the desk's relay connection
    /// then drops, and when the sync resumes the catch-up owes the
    /// withdrawal to the desk's board.
    #[test]
    fn a_catch_up_withdrawal_reaches_a_sibling_cut_from_its_relay() {
        let (mut desk, mut studio) = seat_pair();
        let grant = studio.grant.to_hex();
        let Response::Mesophon { .. } = studio.d.control_local(LocalAction::Revoke { grant })
        else {
            panic!("revoke")
        };
        desk.d.control_publish();
        answer_taken(&mut desk);
        let desk_board = desk.d.control.stored.as_ref().unwrap().board;
        let generation = desk.d.control.generation;
        desk.d.on_control(generation, NetEvent::Offline);
        assert!(take(&mut studio.d, &desk.d.control_seat_snapshot()));
        let owed = &studio.d.team_state().unwrap().owed_control_revokes;
        assert!(owed.contains(&(desk_board.to_hex(), studio.phone.id().to_hex())), "{owed:?}");
    }

    /// High #1 and D4: an entry with no board retires a sibling's board only
    /// from a reader of this build, which writes none until it retires it;
    /// from an older one, whose lost connection wrote none, the last board
    /// read stays a withdrawal target.
    #[test]
    fn an_empty_board_lets_a_siblings_board_go_only_as_a_retirement() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        let desk_board = BoardId::random();
        let named = |d: &Daemon| {
            d.control
                .seat
                .hosts
                .iter()
                .any(|h| h.host == desk.id().to_hex() && h.control_board == desk_board.to_hex())
        };
        let _ = take(&mut b.d, &current(&desk, desk_board));
        assert!(named(&b.d));
        let lapse = SharedControlHost {
            control_board: String::new(),
            reader: 2,
            ..host_entry(&desk, desk_board, &[])
        };
        let _ = take(&mut b.d, &SharedSeatControl { hosts: vec![lapse], ..Default::default() });
        assert!(named(&b.d), "an older build's lapse keeps the board");
        let retired = SharedControlHost {
            control_board: String::new(),
            ..host_entry(&desk, desk_board, &[])
        };
        let _ = take(&mut b.d, &SharedSeatControl { hosts: vec![retired], ..Default::default() });
        assert!(!named(&b.d), "this build's retirement lets it go");
    }

    /// High #2 and High #3: a held publish says `hold` at the seat's
    /// reader, lists and invites nothing, and lets go of no withdrawal the
    /// relay holds out; served again, the active publish leaves the marked
    /// browser out once and only its answer lets the mark go.
    #[test]
    fn a_held_publish_says_so_and_lets_no_withdrawal_go() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        let desk_board = BoardId::random();
        let phone = b.phone.id();
        b.d.control.clearing_withheld.insert(phone);
        b.d.control.invite = Some(Invite {
            code: InviteCode::mint(&b.host.public()),
            expires: Instant::now() + Duration::from_secs(600),
        });
        while b.wires.try_recv().is_ok() {}
        let _ = take(&mut b.d, &older(&desk, desk_board));
        assert!(!b.d.control_serving());
        let reader = mesimon_core::team::SEAT_CONTROL_READER;
        let sent: Vec<Wire> = b.wires.try_iter().collect();
        assert!(sent.iter().any(|w| matches!(w,
            Wire::Host { hold: true, devices, invites, reader: r, team_board: Some(_), .. }
                if devices.is_empty() && invites.is_empty() && *r == reader)));
        assert!(!sent.iter().any(|w| matches!(w, Wire::Host { hold: false, .. })));
        answer_taken(&mut b);
        assert!(b.d.control.clearing_withheld.contains(&phone), "a held list lets nothing go");
        assert!(take(&mut b.d, &current(&desk, desk_board)));
        assert!(b.d.control_serving());
        let sent: Vec<Wire> = b.wires.try_iter().collect();
        assert!(sent.iter().any(|w| matches!(w,
            Wire::Host { hold: false, devices, reader: r, .. }
                if !devices.contains(&phone) && *r == reader)));
        answer_taken(&mut b);
        assert!(b.d.control.clearing_withheld.is_empty(), "an active omission lets it go");
        assert!(hosts_published(&b.wires).iter().any(|l| l.contains(&phone)), "listed after");
    }

    /// High #3 and Carbon R1: every `Host` frame of a board bound to a team
    /// board carries the seat's reader: the publish and both retirement
    /// frames, which are never held. A solo board's frame carries none.
    #[test]
    fn every_host_frame_of_a_bound_board_carries_its_reader() {
        let reader = mesimon_core::team::SEAT_CONTROL_READER;
        let mut b = bed(&[]);
        b.d.control_publish();
        answer_taken(&mut b);
        while b.wires.try_recv().is_ok() {}
        let _ = b.d.control_local(LocalAction::Disable);
        assert!(b.wires.try_iter().any(|w| matches!(w,
            Wire::Host { hold: false, reader: r, devices, .. } if r == reader && devices.is_empty())));
        let (tx, wires) = std::sync::mpsc::sync_channel(64);
        b.d.control.jobs = Some(tx);
        let generation = b.d.control.generation;
        b.d.on_control(generation, NetEvent::Online(String::new(), false, false));
        assert!(wires.try_iter().any(|w| matches!(w,
            Wire::Host { hold: false, reader: r, devices, .. } if r == reader && devices.is_empty())));
        if !mesimon_core::team::enabled() {
            let mut solo = bed(&[]);
            *solo.d.team_state_for_test() = None;
            while solo.wires.try_recv().is_ok() {}
            solo.d.control_publish();
            assert!(solo
                .wires
                .try_iter()
                .any(|w| matches!(w, Wire::Host { hold: false, reader: 0, team_board: None, .. })));
        }
    }

    /// High #4: a held computer collects no mail; mail a `Collect` from
    /// before brought waits unanswered; served again, after the seat's
    /// withdrawals took the phone's grant, the list goes first, then that
    /// mail is answered against the grants as they are (dropped, the grant
    /// gone), then the relay's queue is asked for.
    #[test]
    fn mail_waits_while_held_and_is_filed_against_the_grants_after() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        let desk_board = BoardId::random();
        let _ = take(&mut b.d, &older(&desk, desk_board));
        assert!(!b.d.control_serving());
        let generation = b.d.control.generation;
        while b.wires.try_recv().is_ok() {}
        b.d.on_control(generation, NetEvent::Online(String::new(), true, false));
        let sent: Vec<Wire> = b.wires.try_iter().collect();
        assert!(!sent.iter().any(|w| matches!(w, Wire::Collect { .. })), "no Collect while held");
        let board = b.d.control.stored.as_ref().unwrap().board;
        let envelope =
            control::seal_mail(board, b.grant, &b.phone, &b.host.public(), serde_json::json!({}))
                .unwrap();
        let id = envelope.id;
        b.d.on_control(
            generation,
            NetEvent::Frame(Wire::Mail {
                items: vec![control::MailItem { device: b.phone.id(), envelope }],
            }),
        );
        assert_eq!(b.d.control.mail_held.len(), 1);
        assert!(b.wires.try_recv().is_err(), "nothing answered while held");
        answer_taken(&mut b);
        while b.wires.try_recv().is_ok() {}
        // The seat's copy withdraws the phone, and the desk now reads it.
        let copy = named_withdrawal(vec![host_entry(&desk, desk_board, &[])], &b.phone, &desk, 1);
        let _ = take(&mut b.d, &copy);
        assert!(b.d.control_serving());
        assert!(grants(&b.d).is_empty(), "the phone's grant withdrawn");
        let sent: Vec<Wire> = b.wires.try_iter().collect();
        let at = |f: &dyn Fn(&Wire) -> bool| sent.iter().position(f);
        let host = at(&|w| matches!(w, Wire::Host { hold: false, .. })).expect("the list");
        let dropped =
            at(&|w| matches!(w, Wire::Discard { id: i, .. } if *i == id)).expect("dropped");
        let collect = at(&|w| matches!(w, Wire::Collect { .. })).expect("the queue asked for");
        assert!(host < dropped && dropped < collect, "{host} {dropped} {collect}");
        assert!(!sent.iter().any(|w| matches!(w, Wire::Collected { .. })));
        assert!(b.d.control.mail_held.is_empty());
    }

    /// High #4 and Carbon R3: a phone's words queued for a pane wait while
    /// the seat holds Remote Control: the drain leaves the entry, and a send
    /// refuses with no key, the phone's pending delivery kept, not cancelled.
    #[test]
    fn a_phone_ask_waits_while_held_and_is_kept() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        let desk_board = BoardId::random();
        let _ = take(&mut b.d, &older(&desk, desk_board));
        let id = b.d.board.sessions[0].id;
        let ticket = b.d.queued[0].ticket;
        let pending = Pending {
            grant: b.grant,
            device: b.phone.id(),
            command: 7,
            ticket,
            pasted: false,
            send_now_receipt: None,
        };
        b.d.control.pending.insert(id, pending);
        assert!(b.d.control_delivery_held(id));
        b.d.drain_queue();
        assert_eq!(b.d.queued.len(), 1, "the drain leaves it");
        let response = b.d.deliver_queued_ask(
            ticket,
            QueuedSeat::Pane(id),
            "words".into(),
            super::super::Ack::QUEUED,
            false,
            false,
        );
        let Response::Err { message } = response else { panic!("held") };
        assert_eq!(message, super::super::REMOTE_CONTROL_HELD);
        assert!(b.d.took_person_refusal(Some(id)), "the road keeps its entry");
        assert!(b.d.control.pending.contains_key(&id), "not cancelled");
        // A steer into a working Codex turn waits the same way.
        let steered = b.d.codex_steer(id, ticket, "words", super::super::Ack::QUEUED, 0);
        assert_eq!(steered, Err(super::super::REMOTE_CONTROL_HELD.to_string()));
        assert!(b.d.took_person_refusal(Some(id)));
        assert!(take(&mut b.d, &current(&desk, desk_board)));
        assert!(!b.d.control_delivery_held(id), "served again");
    }

    /// High #4 and Carbon R3: a phone's dialog answer takes no key while the
    /// seat holds Remote Control, and waits; past its deadline it expires as
    /// any answer does.
    #[test]
    fn a_phone_answer_waits_while_held_until_its_deadline() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        let _ = take(&mut b.d, &older(&desk, BoardId::random()));
        let id = b.d.board.sessions[0].id;
        let ticket = b.d.board.sessions[0].ticket;
        let by = Deliverer::Phone { grant: b.grant, device: b.phone.id(), command: 9 };
        let answer = DeliveryAnswer::Dialog(api::DialogAnswer::Accept);
        let delivery =
            DialogDelivery::new(by, ticket, "req".into(), answer, (3, Duration::from_secs(60)));
        b.d.control.dialog_deliveries.insert(id, delivery);
        b.d.control_deliver_dialogs();
        let waiting = b.d.control.dialog_deliveries.get(&id).expect("waits while held");
        assert_eq!(waiting.steps, 0, "no key");
        let p = b.d.control.dialog_deliveries.get_mut(&id).unwrap();
        p.deadline = Instant::now() - Duration::from_millis(1);
        p.next = Instant::now() - Duration::from_millis(1);
        b.d.control_deliver_dialogs();
        assert!(!b.d.control.dialog_deliveries.contains_key(&id), "expired at its deadline");
    }

    /// High #8 and Carbon R4: a ticket another computer of the seat holds
    /// carries none of this computer's own state for it, on the board and
    /// in its detail, whose stamp is of what the browser receives; held
    /// here, it carries them.
    #[test]
    fn a_ticket_another_computer_holds_carries_none_of_this_ones_state() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        let ticket = b.d.board.sessions[0].ticket;
        let worker = super::super::queued_person_push_tests::worker_ticket;
        b.d.board.tickets.push(worker(ticket, "TODO", "a"));
        let paired = Principal::Paired { device: b.phone.id().to_hex(), grant: b.grant.to_hex() };
        let row = |d: &Daemon| {
            let (Reply::Board { tickets, .. }, _) = d.control_board_for(&paired) else {
                panic!("board")
            };
            tickets.into_iter().find(|t| t.id == ticket.to_string()).expect("the ticket")
        };
        let mine = row(&b.d);
        assert_eq!(mine.holder_device, Some(b.host.id().to_hex()));
        assert!(mine.agent.is_some() && mine.queued.is_some(), "held here: its own");
        let presence = mesimon_core::team::SharedSeatPresence {
            host: desk.id().to_hex(),
            display_name: "Desk".into(),
            at_ms: crate::team::seat_plane::now_ms(),
            tickets: vec![mesimon_core::team::SharedSeatRun {
                ticket,
                state: "working".into(),
                since_ms: u64::MAX / 2,
                ..Default::default()
            }],
            overflow: false,
        };
        let state = b.d.team_state_for_test().as_mut().unwrap();
        state.seat_presence.insert(desk.id().to_hex(), presence);
        let theirs = row(&b.d);
        assert_eq!(theirs.holder_device, Some(desk.id().to_hex()));
        assert!(theirs.agent.is_none() && theirs.stopped.is_none());
        assert!(theirs.workspace.is_none() && theirs.shell.is_none());
        assert!(theirs.queued.is_none() && theirs.queue.is_none());
        let (Reply::TicketDetail { ticket: detail }, _) =
            b.d.control_ticket_detail(&paired, &ticket.to_string())
        else {
            panic!("detail")
        };
        assert!(detail.agent.is_none() && detail.queued.is_none() && detail.workspace.is_none());
        assert_eq!(detail.detail_stamp, ticket_detail_stamp(&detail), "of what it carries");
    }

    /// The Medium #1 bed: an older publish in flight, a tablet paired behind
    /// it, and that publish answered, so the one listing the tablet is in
    /// flight. Returns the tablet.
    fn tablet_waiting(b: &mut Bed) -> DeviceKeys {
        b.d.control_publish();
        let tablet = DeviceKeys::generate();
        let invite = Invite {
            code: InviteCode::mint(&b.host.public()),
            expires: Instant::now() + Duration::from_secs(600),
        };
        let proof = hex::encode(&invite.code.proof(&tablet.public()));
        b.d.control.invite = Some(invite);
        let generation = b.d.control.generation;
        b.d.on_control(
            generation,
            NetEvent::Frame(Wire::Peer {
                peer: "peer-2".into(),
                device: tablet.id(),
                name: "Tablet".into(),
                public: tablet.public(),
                proof: Some(proof),
                challenge: ObjectId::random(),
            }),
        );
        answer_taken(b);
        assert!(b.d.control.in_flight_devices.contains(&tablet.id()));
        while b.wires.try_recv().is_ok() {}
        tablet
    }

    /// Medium #1 and Carbon R5: a bare `Published` (a relay from before it
    /// said what it serves) welcomes no pairing on a shared seat: the
    /// waiting tablet is closed, its grant dropped and saved with no
    /// barrier, and the person told to update the relay. The phone already
    /// served, the browsers held out and the other grants stay.
    #[test]
    fn a_bare_published_on_a_shared_seat_welcomes_no_one() {
        let mut b = bed(&[]);
        let tablet = tablet_waiting(&mut b);
        let stranger = DeviceKeys::generate().id();
        b.d.control.withheld.insert(stranger);
        let generation = b.d.control.generation;
        b.d.on_control(generation, NetEvent::Frame(Wire::Published { devices: None }));
        let sent: Vec<Wire> = b.wires.try_iter().collect();
        assert!(!welcomes(&sent, "peer-2"));
        assert!(closes(&sent, "peer-2"));
        assert!(!b.d.control.peers.contains_key("peer-2"));
        assert!(!grants(&b.d).iter().any(|(_, d)| *d == tablet.id()), "dropped");
        assert!(!mesophon_on_disk(&b.d).grants.iter().any(|g| g.device == tablet.id()), "saved");
        assert_eq!(b.d.control.seat.named_gen(&tablet.id().to_hex()), 0, "no barrier");
        assert!(!b.d.control.seat.revoked_gens.contains_key(&tablet.id().to_hex()));
        assert_eq!(b.d.control.error.as_deref(), Some(RELAY_TOO_OLD));
        assert!(b.d.control.peers.contains_key(&b.peer), "the phone stays served");
        assert!(grants(&b.d).iter().any(|(_, d)| *d == b.phone.id()));
        assert!(b.d.control.withheld.contains(&stranger), "held out as before");
    }

    /// Medium #1: on a solo board a bare `Published` still means the list
    /// it was sent.
    #[test]
    fn a_bare_published_on_a_solo_board_still_welcomes() {
        let mut b = bed(&[]);
        *b.d.team_state_for_test() = None;
        let _ = tablet_waiting(&mut b);
        let generation = b.d.control.generation;
        b.d.on_control(generation, NetEvent::Frame(Wire::Published { devices: None }));
        let sent: Vec<Wire> = b.wires.try_iter().collect();
        assert!(welcomes(&sent, "peer-2"));
        assert!(b.d.control.peers.contains_key("peer-2"));
    }

    /// Low #1: the owed-revoke memory holds only what is owed now: a
    /// withdrawal its sibling acknowledged leaves it, so it stays bounded
    /// across any number of pairings withdrawn.
    #[test]
    fn owed_revoke_memory_stays_bounded_across_pairing_cycles() {
        let desk = DeviceKeys::generate();
        let mut b = bed(&[&desk]);
        let me = b.host.id().to_hex();
        b.d.control.seat.hosts = vec![host_entry(&desk, BoardId::random(), &[])];
        for round in 1..=200u64 {
            let browser = DeviceKeys::generate().id().to_hex();
            b.d.control.seat.withdrawals.insert(browser, [(me.clone(), round)].into());
            b.d.control_seat_owe_revokes();
            assert_eq!(b.d.control.revokes_owed.len(), 1, "round {round}");
            // The desk acknowledges it.
            b.d.control.seat.hosts[0].applied = Some([(me.clone(), round)].into());
        }
        b.d.control_seat_owe_revokes();
        assert!(b.d.control.revokes_owed.is_empty());
    }
}
