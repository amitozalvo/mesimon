//! What a connected assistant does to the board (T-2050): it files a ticket
//! and, behind its starts switch, starts an agent. Each exactly once.
//!
//! **Operations.** A `file` and a `start` carry an operation id the
//! assistant mints. `assistant-ops.json` (0600) keeps it with the grant, the
//! Remote Control board and a fingerprint of the content, written before
//! anything is done, so it survives a daemon restart and is kept for ninety
//! days, longer than a letter waits at the relay. The same id with the same
//! content is answered with where that first request stands and does nothing
//! again; with other content it is refused. A filing under a new id that
//! repeats one this assistant filed within a day names that ticket and
//! files nothing. A filed ticket carries its operation itself, so it answers
//! for the filing after the ledger forgot it. A file this build cannot read
//! bars filing and starting and is never written over.
//!
//! **A filed ticket waits for its owner.** It carries the assistant's id and
//! name and a start hold (`AssistantMark`): the crown and every rule of the
//! board are refused a start or a wake there until the owner starts an agent
//! on it. An assistant allowed to start agents passes the hold and leaves
//! it standing.
//!
//! **A start.** A fresh seat only: no agent on the ticket in any state, no
//! crown, the ticket's own worktree. The words and the tier are the
//! ticket's; there is no prompt to send. At most three agents started by
//! assistants hold a seat on one board: a slot is reserved in the ledger
//! before the launch and counts while the agent starts or runs, every
//! condition is read again as the launch is made (`assistant_launch_refusal`),
//! and the slot comes back when the launch fails or the agent exits or
//! sleeps. After a restart a reservation is matched to the session that
//! carries its operation, and one that never launched is not tried again.
//! Revoking cancels what has not launched; a running agent keeps going and
//! keeps its slot.
//!
//! **Its work is the person's to merge.** Before the launch the ticket takes
//! an owner's merge hold, apart from `manual_merge`: `merge_refused` turns
//! away the train and the crown alike, and only the person at this Mac
//! merges the branch or returns it to them (`t`).
use super::*;
use mesimon_core::assistant::{Asked, OpStatus, Operation};
use mesimon_core::board::{AssistantMark, AssistantStart};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const FILE: &str = "assistant-ops.json";
const SCHEMA: u32 = 1;
/// How long an operation is remembered: longer than a letter waits at the
/// relay, so one delivered late still finds its record.
const KEPT_MS: u64 = 90 * 24 * 60 * 60 * 1000;
/// The most operations remembered. Past it the refused go first, then the
/// oldest finished; a ticket still answers for its own filing.
const KEPT: usize = 2048;

const BARRED: &str = "this Mac cannot read its record of earlier requests (assistant-ops.json), \
                      so it files and starts nothing for an assistant";
const UNSAVED: &str = "this Mac could not save the request, so nothing was done";
const INTERRUPTED_FILE: &str = "this Mac stopped before the ticket was filed, and nothing was \
                                filed; the same request under the same operation id files it once";
const INTERRUPTED_START: &str = "this Mac stopped or restarted before the agent launched; the \
                                 agent was not started and the start is not tried again";
/// A start that waited at the relay: the Mac was away, and it is not made.
pub(super) const START_WAITED: &str =
    "a start is asked while this Mac is connected and never waits; this one was not made";
/// A launch the Mac refused for a reason of its own, which stays on the Mac.
const NOT_LAUNCHED: &str = "the agent did not launch: this Mac could not start it";
/// A pane was asked for and this Mac stopped before it wrote which session
/// that was: nothing here says whether the agent ran.
const LAUNCH_UNSEEN: &str = "this Mac stopped as the agent was launching and holds no record of \
                             it; the ticket on the board says whether an agent ran, and it is \
                             not started again";
/// Every record is inside the time it is kept for, and none is dropped to
/// make room: a request that cannot be recorded is not done.
const FULL: &str = "this Mac keeps a record of an assistant's requests for ninety days and holds \
                    as many as it keeps; nothing was done, and a new request is taken as the \
                    oldest ages out";
const NO_RECORD: &str = "this Mac holds no record of that operation; the board says whether it \
                         happened, and sending it again could do it twice";

/// Where an operation stands in the ledger.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Stand {
    /// Recorded, and not yet done or refused.
    #[default]
    Pending,
    Applied,
    Refused,
    Expired,
    /// A start whose pane was asked for and whose session was never
    /// recorded, read after a restart with no such pane alive: launched or
    /// not, this Mac cannot say.
    Unsure,
}

fn no_grant() -> BoardId {
    BoardId([0; 16])
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Op {
    #[serde(default)]
    id: Uuid,
    /// The grant it came under and the assistant that grant was.
    #[serde(default = "no_grant")]
    grant: BoardId,
    #[serde(default)]
    assistant: String,
    /// The Remote Control board the grant was made under.
    #[serde(default)]
    board: Option<BoardId>,
    #[serde(default)]
    asked: Asked,
    /// SHA-256 of the request's content, hex.
    #[serde(default)]
    print: String,
    #[serde(default)]
    at_ms: u64,
    #[serde(default)]
    stand: Stand,
    #[serde(default)]
    ticket: Option<ulid::Ulid>,
    /// The ticket's key and a filing's column as they stood.
    #[serde(default)]
    key: String,
    #[serde(default)]
    column: String,
    #[serde(default)]
    existing: bool,
    #[serde(default)]
    reason: Option<Refusal>,
    #[serde(default)]
    message: String,
}

/// One of the board's assistant-started seats: reserved before the launch,
/// held while the agent starts or runs.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Slot {
    #[serde(default)]
    ticket: ulid::Ulid,
    #[serde(default)]
    op: Uuid,
    #[serde(default = "no_grant")]
    grant: BoardId,
    #[serde(default)]
    assistant: String,
    #[serde(default)]
    name: String,
    /// The session id the launch will take, minted with the reservation:
    /// a pane spawns before its session is saved, so after a stop in
    /// between this is the one name the pane can be found by.
    #[serde(default)]
    planned: Uuid,
    /// Saved just before the pane is asked for. A reservation that never
    /// got here launched nothing; one that did may have.
    #[serde(default)]
    launching: bool,
    /// The session once the launch answered.
    #[serde(default)]
    session: Option<Uuid>,
    /// This start put the merge hold on the ticket: a start that never
    /// launches takes it off again.
    #[serde(default)]
    set_hold: bool,
    #[serde(default)]
    at_ms: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Ledger {
    #[serde(default)]
    schema: u32,
    #[serde(default)]
    ops: Vec<Op>,
    #[serde(default)]
    slots: Vec<Slot>,
}

#[derive(Default)]
pub(in crate::server) struct Operations {
    stored: Ledger,
    /// The file did not read: nothing is filed or started, nothing written.
    barred: bool,
    /// The file is behind memory: saved again on the tick.
    unsaved: bool,
    /// The starts whose slots the file already held at this daemon's start,
    /// each by its grant and its operation (an operation id is one grant's
    /// own): what became of their launches, the last daemon saw and this
    /// one did not.
    carried: HashSet<(BoardId, Uuid)>,
}

fn print_of(value: &impl Serialize) -> String {
    let mut hash = Sha256::new();
    serde_json::to_writer(&mut hash, value).expect("a typed request");
    hex::encode(&hash.finalize())
}

/// How a start that held a slot ended.
enum Ended {
    /// The Mac stopped or restarted before a pane was asked for: expired,
    /// never tried again.
    Cut,
    Refused(Refusal, String),
    /// A pane was asked for and none is alive, with no session recorded or
    /// a staged one the restart found without its pane: the seat comes
    /// back, and the merge hold stays with whatever it ran.
    Unseen,
}

/// Whether a new operation was written down.
enum Recorded {
    Yes,
    /// Every record is still inside the time it is kept for.
    Full,
    Unsaved,
}

impl Recorded {
    /// The answer where it was not: nothing is done for a request that
    /// left no record.
    fn refusal(self) -> Option<wire::Reply> {
        match self {
            Recorded::Yes => None,
            Recorded::Full => Some(wire::Reply::refused(Refusal::Limit, FULL)),
            Recorded::Unsaved => Some(unavailable(UNSAVED)),
        }
    }
}

/// The tmux session a session id launches as (`SessionRecord::sid16`).
fn pane_name(id: Uuid) -> String {
    id.simple().to_string()[..16].to_string()
}

/// A staged agy launch whose pane is not published: the record stands and
/// nothing runs in its name yet.
fn uncommitted(rec: &SessionRecord) -> bool {
    rec.kind == SessionKind::Agy && rec.pane_key.is_none()
}

/// A filing's content as it is compared: what the ticket would hold.
struct Filing {
    title: String,
    description: String,
    column: Option<String>,
    tags: Vec<String>,
    print: String,
}

impl Filing {
    /// The request as the board would store it. Nothing of an attachment
    /// rides in: a marker in the title or the description is taken out
    /// before a word is kept, so a filing links no upload, its own or
    /// another ticket's.
    fn read(title: &str, description: &str, column: Option<&str>, tags: &[String]) -> Self {
        let strip = mesimon_core::attachment::strip;
        let title = mesimon_core::board::sanitize_title(&strip(title)).trim().to_string();
        let description = mesimon_core::board::sanitize_note(&strip(description));
        let column = column.map(|c| c.trim().to_string()).filter(|c| !c.is_empty());
        let mut tags: Vec<String> =
            tags.iter().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect();
        tags.sort();
        tags.dedup();
        let print = print_of(&("file", &title, description.trim(), &column, &tags));
        Self { title, description, column, tags, print }
    }
}

fn unavailable(message: &str) -> wire::Reply {
    wire::Reply::Unavailable { message: message.into() }
}

impl Daemon {
    /// Read `assistant-ops.json` at start, put right what a stop left half
    /// said, then settle the reservations against the sessions and panes
    /// that are really there.
    pub(in crate::server) fn assistant_ops_start(&mut self) {
        let ops = &mut self.control.assistants.ops;
        match std::fs::read(self.paths.state_dir.join(FILE)) {
            Ok(bytes) => match serde_json::from_slice::<Ledger>(&bytes) {
                Ok(read) if read.schema <= SCHEMA => ops.stored = read,
                _ => ops.barred = true,
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => ops.barred = true,
        }
        let ops = &mut self.control.assistants.ops;
        ops.carried = ops.stored.slots.iter().map(|s| (s.grant, s.op)).collect();
        if self.assistant_ops_repair() {
            self.assistant_ops_save();
        }
        self.assistant_slots_settle(true);
    }

    /// A filing whose ticket was written and whose record never said so (a
    /// stop between the two): the ticket carries the operation, so the
    /// record is completed from it. `true` when one was.
    fn assistant_ops_repair(&mut self) -> bool {
        let found: Vec<(usize, ulid::Ulid, String, String)> = self
            .control
            .assistants
            .ops
            .stored
            .ops
            .iter()
            .enumerate()
            .filter(|(_, o)| o.asked == Asked::File && o.stand == Stand::Pending)
            .filter_map(|(at, o)| {
                let t = self.assistant_filed_ticket(&o.assistant, o.id)?;
                Some((at, t.id, t.short_key.clone(), outbound_line(&t.column)))
            })
            .collect();
        let ops = &mut self.control.assistants.ops.stored.ops;
        for (at, ticket, key, column) in &found {
            let op = &mut ops[*at];
            op.stand = Stand::Applied;
            (op.ticket, op.key, op.column) = (Some(*ticket), key.clone(), column.clone());
        }
        !found.is_empty()
    }

    fn assistant_ops_save(&mut self) -> bool {
        let ops = &mut self.control.assistants.ops;
        if ops.barred {
            return false;
        }
        ops.stored.schema = SCHEMA;
        let saved = serde_json::to_string(&ops.stored).ok().is_some_and(|text| {
            store::write_atomic(&self.paths.state_dir.join(FILE), &text, 0o600).is_ok()
        });
        ops.unsaved = !saved;
        saved
    }

    /// Every tick: a save that failed, and the slots of agents that exited
    /// or slept.
    pub(in crate::server) fn assistant_ops_tick(&mut self) {
        if self.control.assistants.ops.barred {
            return;
        }
        self.assistant_slots_settle(false);
        if self.control.assistants.ops.unsaved {
            self.assistant_ops_save();
        }
    }

    fn assistant_op(&self, grant: BoardId, id: Uuid) -> Option<&Op> {
        self.control.assistants.ops.stored.ops.iter().find(|o| o.grant == grant && o.id == id)
    }

    fn assistant_op_mut(&mut self, grant: BoardId, id: Uuid) -> Option<&mut Op> {
        self.control.assistants.ops.stored.ops.iter_mut().find(|o| o.grant == grant && o.id == id)
    }

    /// Record a new operation before anything is done for it. A record is
    /// kept for its ninety days whatever comes after it: past the cap only
    /// one of a grant that is gone, which nobody can ask about again, makes
    /// room, and with none of those the new request is the one turned away.
    fn assistant_op_record(
        &mut self,
        g: &AssistantGrant,
        id: Uuid,
        asked: Asked,
        print: &str,
        ticket: Option<ulid::Ulid>,
    ) -> Recorded {
        let now = mesimon_core::clock::now_ms();
        let board = self.control.stored.as_ref().map(|s| s.board);
        let key = ticket
            .and_then(|t| self.board.ticket(t))
            .map(|t| t.short_key.clone())
            .unwrap_or_default();
        let a = &mut self.control.assistants;
        let ledger = &mut a.ops.stored;
        let held: Vec<(BoardId, Uuid)> = ledger.slots.iter().map(|s| (s.grant, s.op)).collect();
        let held = |o: &Op| held.contains(&(o.grant, o.id));
        ledger.ops.retain(|o| now.saturating_sub(o.at_ms) <= KEPT_MS || held(o));
        if ledger.ops.len() >= KEPT {
            let granted: Vec<BoardId> = a.stored.grants.iter().map(|g| g.id).collect();
            ledger.ops.retain(|o| granted.contains(&o.grant) || held(o));
        }
        if ledger.ops.len() >= KEPT {
            return Recorded::Full;
        }
        ledger.ops.push(Op {
            id,
            grant: g.id,
            assistant: g.assistant.clone(),
            board,
            asked,
            print: print.into(),
            at_ms: now,
            stand: Stand::Pending,
            ticket,
            key,
            column: String::new(),
            existing: false,
            reason: None,
            message: String::new(),
        });
        if self.assistant_ops_save() {
            return Recorded::Yes;
        }
        self.control.assistants.ops.stored.ops.retain(|o| !(o.grant == g.id && o.id == id));
        Recorded::Unsaved
    }

    /// Where an operation stands, in the assistant's words.
    fn assistant_op_report(&self, op: &Op) -> Operation {
        let slot = self
            .control
            .assistants
            .ops
            .stored
            .slots
            .iter()
            .find(|s| s.op == op.id && s.grant == op.grant);
        let (status, message) = match (op.stand, op.asked) {
            (Stand::Applied, Asked::File) if op.existing => (
                OpStatus::Applied,
                "this assistant filed an identical ticket within a day: that ticket is named, \
                 and nothing new was filed",
            ),
            (Stand::Applied, Asked::File) => (OpStatus::Applied, "the ticket is on the board"),
            (Stand::Applied, Asked::Start) => (OpStatus::Applied, "the agent launched"),
            (Stand::Pending, Asked::Start) if slot.is_some_and(|s| s.session.is_some()) => {
                (OpStatus::Queued, "the agent is launching")
            }
            (Stand::Pending, Asked::Start) if slot.is_some() => {
                (OpStatus::Queued, "the ticket's worktree is being made; the agent launches next")
            }
            (Stand::Pending, Asked::Start) => (OpStatus::Expired, INTERRUPTED_START),
            (Stand::Pending, Asked::File) => (OpStatus::Expired, INTERRUPTED_FILE),
            (Stand::Expired, Asked::File) => (OpStatus::Expired, INTERRUPTED_FILE),
            (Stand::Expired, Asked::Start) => (OpStatus::Expired, INTERRUPTED_START),
            (Stand::Unsure, _) => (OpStatus::Unknown, LAUNCH_UNSEEN),
            (Stand::Refused, _) => (OpStatus::Refused, ""),
        };
        let key = op
            .ticket
            .and_then(|t| self.board.ticket(t))
            .map(|t| t.short_key.clone())
            .or_else(|| mesimon_core::text::nonblank(&op.key));
        Operation {
            operation: op.id,
            status,
            asked: Some(op.asked),
            ticket: key,
            column: mesimon_core::text::nonblank(&op.column),
            existing: op.existing,
            reason: op.reason.filter(|_| status == OpStatus::Refused),
            message: if status == OpStatus::Refused { op.message.clone() } else { message.into() },
        }
    }

    fn assistant_op_reply(&self, grant: BoardId, id: Uuid) -> wire::Reply {
        match self.assistant_op(grant, id) {
            Some(op) => wire::Reply::Operation(self.assistant_op_report(op)),
            None => wire::Reply::Operation(Operation {
                operation: id,
                status: OpStatus::Unknown,
                asked: None,
                ticket: None,
                column: None,
                existing: false,
                reason: None,
                message: NO_RECORD.into(),
            }),
        }
    }

    /// The operation is refused: recorded so, and answered so from then on.
    fn assistant_op_refuse(
        &mut self,
        grant: BoardId,
        id: Uuid,
        reason: Refusal,
        message: impl Into<String>,
    ) -> wire::Reply {
        let message = mesimon_core::text::scrub_text(&message.into());
        if let Some(op) = self.assistant_op_mut(grant, id) {
            (op.stand, op.reason, op.message) = (Stand::Refused, Some(reason), message);
        }
        self.assistant_ops_save();
        self.assistant_op_reply(grant, id)
    }

    /// An id this grant already used: the first request's standing where
    /// the content is the same, a refusal where it is not. `None` where
    /// the id is new, or is a filing this Mac stopped before making.
    fn assistant_op_replay(
        &mut self,
        grant: BoardId,
        id: Uuid,
        asked: Asked,
        print: &str,
    ) -> Option<wire::Reply> {
        let op = self.assistant_op(grant, id)?;
        if op.asked != asked || op.print != print {
            return Some(wire::Reply::Operation(Operation {
                operation: id,
                status: OpStatus::Refused,
                asked: Some(op.asked),
                ticket: None,
                column: None,
                existing: false,
                reason: Some(Refusal::Conflict),
                message: "this operation id was already used for a different request; that \
                          request stands as it was, and a new request takes a new id"
                    .into(),
            }));
        }
        if op.stand == Stand::Pending && asked == Asked::File {
            return None;
        }
        Some(self.assistant_op_reply(grant, id))
    }

    /// The ticket that carries `id` as its filing's operation, this
    /// assistant's: on the board or archived.
    fn assistant_filed_ticket(&self, assistant: &str, id: Uuid) -> Option<&Ticket> {
        self.board
            .tickets
            .iter()
            .find(|t| t.assistant.operation == Some(id) && t.assistant.filed_by == assistant)
    }

    /// `status`: where one operation stands. A ticket answers for its own
    /// filing where the ledger no longer does, or was cut off before it
    /// could say the ticket was written.
    pub(in crate::server) fn assistant_status(
        &mut self,
        g: &AssistantGrant,
        id: Uuid,
    ) -> wire::Reply {
        if self.control.assistants.ops.barred {
            return unavailable(BARRED);
        }
        if self.assistant_ops_repair() {
            self.assistant_ops_save();
        }
        if self.assistant_op(g.id, id).is_none() {
            if let Some(t) = self.assistant_filed_ticket(&g.assistant, id) {
                return wire::Reply::Operation(Operation {
                    operation: id,
                    status: OpStatus::Applied,
                    asked: Some(Asked::File),
                    ticket: Some(t.short_key.clone()),
                    column: Some(outbound_line(&t.column)),
                    existing: false,
                    reason: None,
                    message: "the ticket is on the board".into(),
                });
            }
        }
        self.assistant_op_reply(g.id, id)
    }

    // ---- filing ----------------------------------------------------------

    /// `file`: one new ticket, landing quietly with its start hold. Nothing
    /// here spawns, provisions, prompts or opens an upload.
    pub(in crate::server) fn assistant_file(
        &mut self,
        g: &AssistantGrant,
        by: &Principal,
        id: Uuid,
        (title, description): (&str, &str),
        column: Option<&str>,
        tags: &[String],
    ) -> wire::Reply {
        if self.control.assistants.ops.barred {
            return unavailable(BARRED);
        }
        // A filing a stop cut off after its ticket was written is finished
        // first, so this request finds it: under its own id, or as the same
        // ticket under a new one.
        if self.assistant_ops_repair() {
            self.assistant_ops_save();
        }
        let filing = Filing::read(title, description, column, tags);
        if let Some(reply) = self.assistant_op_replay(g.id, id, Asked::File, &filing.print) {
            return reply;
        }
        let applied = |d: &mut Self, ticket: ulid::Ulid, existing: bool| {
            let (key, column) = d
                .board
                .ticket(ticket)
                .map(|t| (t.short_key.clone(), outbound_line(&t.column)))
                .unwrap_or_default();
            if let Some(op) = d.assistant_op_mut(g.id, id) {
                op.stand = Stand::Applied;
                (op.ticket, op.key, op.column, op.existing) = (Some(ticket), key, column, existing);
            }
            d.assistant_ops_save();
            d.assistant_op_reply(g.id, id)
        };
        let recorded = self.assistant_op(g.id, id).is_some();
        // The ticket itself says it was filed under this id: the ledger
        // forgot, or this Mac stopped between the ticket and its record.
        if let Some(ticket) = self.assistant_filed_ticket(&g.assistant, id).map(|t| t.id) {
            if !recorded {
                let kept = self.assistant_op_record(g, id, Asked::File, &filing.print, None);
                if let Some(reply) = kept.refusal() {
                    return reply;
                }
            }
            return applied(self, ticket, false);
        }
        // The same ticket under a new id within a day: a model that timed
        // out and asked again. The first ticket is named, while it stands.
        let now = mesimon_core::clock::now_ms();
        let same = self
            .control
            .assistants
            .ops
            .stored
            .ops
            .iter()
            .filter(|o| {
                o.grant == g.id
                    && o.id != id
                    && o.asked == Asked::File
                    && o.stand == Stand::Applied
                    && !o.existing
                    && o.print == filing.print
                    && now.saturating_sub(o.at_ms) <= wire::SAME_TICKET_MS
            })
            .filter_map(|o| o.ticket)
            .rfind(|t| self.board.ticket(*t).is_some());
        if !recorded {
            let kept = self.assistant_op_record(g, id, Asked::File, &filing.print, None);
            if let Some(reply) = kept.refusal() {
                return reply;
            }
        }
        if let Some(ticket) = same {
            return applied(self, ticket, true);
        }
        match self.assistant_mint(g, by, id, filing) {
            Ok(ticket) => {
                self.feed.board(by.actor(), "assistant_file_ticket", Some(ticket));
                applied(self, ticket, false)
            }
            Err((reason, message)) => self.assistant_op_refuse(g.id, id, reason, message),
        }
    }

    /// The composer's mint for an assistant: the same gates a phone's
    /// filing meets, with no picture and no tier of its choosing.
    fn assistant_mint(
        &mut self,
        g: &AssistantGrant,
        by: &Principal,
        id: Uuid,
        filing: Filing,
    ) -> Result<ulid::Ulid, (Refusal, String)> {
        let Filing { title, description, column, tags, .. } = filing;
        let Some(column) = column.or_else(|| self.board.landing_column()) else {
            return Err((Refusal::NotFound, "no column on the board takes new tickets".into()));
        };
        let Some(column) = self
            .board
            .columns
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(&column))
            .map(|c| c.name.clone())
        else {
            return Err((Refusal::NotFound, "no such column on the board".into()));
        };
        if let Decision::Deny { reason } =
            authorize(by, &Action::FileTicket, &Resource::Column { name: column.clone() })
        {
            return Err((Refusal::Invalid, reason));
        }
        if let Some(message) = self.team_viewer_refusal() {
            return Err((Refusal::Invalid, message));
        }
        if title.is_empty() {
            return Err((Refusal::Invalid, "a ticket needs a title".into()));
        }
        // A tag by its name, from the board's own vocabulary: the lowest
        // group that has it.
        let mut refs: Vec<TagRef> = Vec::new();
        for name in &tags {
            let mut found: Vec<&mesimon_core::board::Tag> =
                self.board.tags.iter().filter(|t| t.name.eq_ignore_ascii_case(name)).collect();
            found.sort_by_key(|t| t.group);
            let Some(tag) = found.first() else {
                return Err((Refusal::NotFound, "a tag named is not on this board".into()));
            };
            if refs.iter().any(|r| r.group == tag.group) {
                return Err((Refusal::Invalid, "a ticket wears one tag of a group".into()));
            }
            refs.push(TagRef { group: tag.group, name: tag.name.clone() });
        }
        if let Some(message) = mesimon_core::board::note_size_error(&description) {
            return Err((Refusal::Invalid, message));
        }
        let mint = Mint {
            tags: refs,
            note: Some((description, Vec::new())),
            assistant: AssistantMark {
                filed_by: g.assistant.clone(),
                filed_name: g.name.clone(),
                operation: Some(id),
                start_hold: true,
                ..AssistantMark::default()
            },
            ..Mint::bare(column, title, None)
        };
        self.mint_full(by, mint).map_err(|message| (Refusal::Invalid, message))
    }

    // ---- the start hold --------------------------------------------------

    /// Why the crown, or a rule of the board, starts or wakes no agent on
    /// `ticket`: an assistant filed it and its owner has not started it.
    /// Nothing while the owner's own start of it is being handled
    /// (`owner_starting`): that start is what the hold waits for, and the
    /// hold comes off once it was taken (`owner_started`).
    pub(in crate::server) fn start_hold_refusal(&self, ticket: ulid::Ulid) -> Option<String> {
        if self.owner_starting == Some(ticket) {
            return None;
        }
        let t = self.board.ticket(ticket)?;
        let name = mesimon_core::text::scrub_text(t.start_held_by()?);
        Some(format!(
            "{} was filed by {name}, a connected assistant, and waits for the person: the board \
             starts or wakes no agent on it until the person starts one, at the Mac or on \
             their phone",
            t.short_key
        ))
    }

    /// The owner's own start of `ticket` was answered. Taken, it is their
    /// approval of a ticket an assistant filed, and the start hold comes
    /// off for good; refused, nothing was started and the hold stands as it
    /// was. A hold that could not be saved off stands too, and the board
    /// starts nothing more on the ticket until a start that can be.
    pub(in crate::server) fn owner_started(
        &mut self,
        ticket: ulid::Ulid,
        by: &Principal,
        taken: bool,
    ) {
        self.owner_starting = None;
        if taken && !self.owner_starts(ticket, by) {
            self.feed.board_outcome(
                by.actor(),
                "assistant_ticket_approved",
                Some(ticket),
                "failed",
            );
        }
    }

    /// The owner starts an agent on `ticket`, at the Mac or on their phone:
    /// that is their approval of a ticket an assistant filed, and the start
    /// hold comes off for good. `false` when the hold stood and could not
    /// be saved off, so the start that asked is refused.
    pub(in crate::server) fn owner_starts(&mut self, ticket: ulid::Ulid, by: &Principal) -> bool {
        if !self.board.ticket(ticket).is_some_and(|t| t.assistant.start_hold) {
            return true;
        }
        if self.save_ticket_change(ticket, |t| t.assistant.start_hold = false).is_err() {
            return false;
        }
        self.feed.board(by.actor(), "assistant_ticket_approved", Some(ticket));
        true
    }

    // ---- the merge hold --------------------------------------------------

    /// Why `by` does not merge `ticket`: an assistant started its agent and
    /// the person at this Mac has not released its work. That person's own
    /// merge passes.
    pub(in crate::server) fn merge_hold_refusal(
        &self,
        ticket: ulid::Ulid,
        by: &Principal,
    ) -> Option<String> {
        let t = self.board.ticket(ticket)?;
        let name = mesimon_core::text::scrub_text(t.merge_held_by()?);
        (*by != Principal::Local).then(|| {
            format!(
                "{name}, a connected assistant, started this ticket's agent: only the person at \
                 the Mac merges its branch, or returns it to the train and the crown"
            )
        })
    }

    /// The person at this Mac returns the branch to the train and the
    /// crown (`t`). An error where the hold stood and could not be saved
    /// off: it still stands, and the person is told so.
    pub(in crate::server) fn release_merge_hold(
        &mut self,
        ticket: ulid::Ulid,
    ) -> Result<(), String> {
        if !self.board.ticket(ticket).is_some_and(|t| t.assistant.merge_hold) {
            return Ok(());
        }
        self.save_ticket_change(ticket, |t| t.assistant.merge_hold = false).map_err(|e| {
            format!("could not save the ticket, so its merge is still held for you: {e}")
        })?;
        self.feed.board("local", "assistant_merge_released", Some(ticket));
        Ok(())
    }

    // ---- starting --------------------------------------------------------

    /// `start`: an agent in a ticket's empty seat, on the ticket's own
    /// words and tier. Answered `queued` while its worktree is made and
    /// `applied` once it launched.
    pub(in crate::server) fn assistant_start(
        &mut self,
        g: &AssistantGrant,
        by: &Principal,
        id: Uuid,
        ticket: &str,
    ) -> wire::Reply {
        if self.control.assistants.ops.barred {
            return unavailable(BARRED);
        }
        // The fingerprint is of the request as it was sent, never of what
        // it resolved to: a key no ticket had is the same request after a
        // ticket takes that key, and is answered as it first was.
        let print = print_of(&("start", ticket.trim().to_ascii_lowercase()));
        if let Some(reply) = self.assistant_op_replay(g.id, id, Asked::Start, &print) {
            return reply;
        }
        let target = self.assistant_ticket_of(ticket).map(|t| t.id);
        if let Some(reply) = self.assistant_op_record(g, id, Asked::Start, &print, target).refusal()
        {
            return reply;
        }
        let Some(target) = target else {
            return self.assistant_op_refuse(
                g.id,
                id,
                Refusal::NotFound,
                "no such ticket on the board",
            );
        };
        self.assistant_slots_settle(false);
        if let Some((reason, message)) = self.assistant_start_refusal(by, target) {
            return self.assistant_op_refuse(g.id, id, reason, message);
        }
        // The slot first, in the file, then the owner's merge hold, in the
        // ticket's: both stand before anything launches.
        let set_hold = !self.board.ticket(target).is_some_and(|t| t.assistant.merge_hold);
        self.control.assistants.ops.stored.slots.push(Slot {
            ticket: target,
            op: id,
            grant: g.id,
            assistant: g.assistant.clone(),
            name: g.name.clone(),
            planned: Uuid::new_v4(),
            launching: false,
            session: None,
            set_hold,
            at_ms: mesimon_core::clock::now_ms(),
        });
        if !self.assistant_ops_save() {
            self.control
                .assistants
                .ops
                .stored
                .slots
                .retain(|s| !(s.op == id && s.ticket == target));
            return self.assistant_op_refuse(g.id, id, Refusal::Failed, UNSAVED);
        }
        let (assistant, name) = (g.assistant.clone(), g.name.clone());
        let held = self.save_ticket_change(target, |t| {
            (t.assistant.started_by, t.assistant.started_name) = (assistant, name);
            t.assistant.merge_hold = true;
        });
        if held.is_err() {
            let unsaved = Ended::Refused(Refusal::Failed, UNSAVED.into());
            self.assistant_slot_return(target, id, Some(unsaved));
            return self.assistant_op_reply(g.id, id);
        }
        let kind = self.tier_book().start_provider(target).session_kind();
        // The outcome lands on the slot and the operation in `spawn_in_seat`
        // itself (`assistant_spawned`), now or when the worktree is ready.
        let _ = self.spawn_session(target, kind, true, None, SpawnSource::Assistant(id), false);
        if self.control.assistants.ops.stored.slots.iter().any(|s| s.op == id && s.ticket == target)
        {
            self.feed.board(by.actor(), "assistant_start_agent", Some(target));
        }
        self.assistant_op_reply(g.id, id)
    }

    /// Why an assistant does not start `ticket`'s agent, read as the start
    /// is asked.
    fn assistant_start_refusal(
        &self,
        by: &Principal,
        ticket: ulid::Ulid,
    ) -> Option<(Refusal, String)> {
        let resource = Resource::Ticket { id: ticket };
        if authorize(by, &Action::StartAgent, &resource).denied() {
            return Some((
                Refusal::SwitchOff,
                "the person has not let this assistant start agents".into(),
            ));
        }
        let Some(t) = self.board.ticket(ticket).filter(|t| !t.is_archived()) else {
            return Some((Refusal::NotFound, "no such ticket on the board".into()));
        };
        if mesimon_core::authorize::authorize_execution(by, t.effective_execution_policy()).denied()
        {
            return Some((
                Refusal::Seat,
                "this ticket's words came from outside the board: the person starts its agent \
                 at the Mac"
                    .into(),
            ));
        }
        if let Some(message) = self.assistant_seat_refusal(ticket) {
            return Some((Refusal::Seat, message.into()));
        }
        if self.control.assistants.ops.stored.slots.len() >= wire::STARTS_MAX {
            return Some((
                Refusal::Limit,
                format!(
                    "assistants already hold {} started agents on this board, which is as many \
                     as it allows; a seat frees when one of them exits or sleeps",
                    wire::STARTS_MAX
                ),
            ));
        }
        None
    }

    /// Why `ticket` is no fresh seat for an assistant: an agent of any kind
    /// in any state, a crown, a start already under way, or no worktree of
    /// its own. A phone's start wakes a sleeper and replaces an exited
    /// agent; an assistant's never does.
    fn assistant_seat_refusal(&self, ticket: ulid::Ulid) -> Option<&'static str> {
        let t = self.board.ticket(ticket)?;
        if self.board.is_crowned(ticket) {
            return Some("this ticket wears the crown, which only the person starts");
        }
        if self.board.sessions.iter().any(|s| s.ticket == ticket && s.kind.is_agent()) {
            return Some(
                "this ticket already has an agent, working, asleep or exited: an assistant \
                 starts only a ticket no agent has been on",
            );
        }
        if self.control_starting(ticket, false)
            || self.queued.iter().any(|q| q.key() == ticket)
            || self.control.assistants.ops.stored.slots.iter().any(|s| s.ticket == ticket)
        {
            return Some("an agent is already starting on this ticket");
        }
        if t.workspace_strategy() != WorkspaceStrategy::Worktree {
            return Some(
                "this ticket works in the shared checkout, where its commits have no merge for \
                 the person to hold: an assistant starts only a ticket with its own worktree",
            );
        }
        None
    }

    /// Read as the launch is made, the first time or after the worktree was
    /// cut: the reservation, the grant and its switch as they stand now,
    /// and every condition of the start again.
    pub(in crate::server) fn assistant_launch_refusal(
        &self,
        ticket: ulid::Ulid,
        op: Uuid,
    ) -> Option<String> {
        let a = &self.control.assistants;
        let Some(slot) = a.ops.stored.slots.iter().find(|s| {
            s.op == op
                && s.ticket == ticket
                && s.session.is_none_or(|id| self.board.session(id).is_some_and(uncommitted))
        }) else {
            return Some("this start holds no reserved seat".into());
        };
        let Some(g) = a
            .stored
            .grants
            .iter()
            .find(|g| g.id == slot.grant)
            .filter(|g| self.assistant_grant(g.id, g.device).is_some())
        else {
            return Some(
                "the assistant that asked was disconnected before the agent launched".into(),
            );
        };
        if g.stage != Stage::Active || !g.switches.starts {
            return Some(
                "the person turned off this assistant's starts before the agent launched".into(),
            );
        }
        let Some(t) = self.board.ticket(ticket).filter(|t| !t.is_archived()) else {
            return Some("the ticket left the board before the agent launched".into());
        };
        if !t.assistant.merge_hold {
            return Some("the ticket does not hold its merge for the person".into());
        }
        if !t.effective_execution_policy().allows_automation() {
            return Some("this ticket waits for the person at the keyboard".into());
        }
        if self.board.is_crowned(ticket) {
            return Some("this ticket wears the crown, which only the person starts".into());
        }
        let own = slot.session;
        if self
            .board
            .sessions
            .iter()
            .any(|s| s.ticket == ticket && s.kind.is_agent() && Some(s.id) != own)
        {
            return Some("this ticket already has an agent".into());
        }
        if t.workspace_strategy() != WorkspaceStrategy::Worktree {
            return Some("this ticket no longer has its own worktree".into());
        }
        None
    }

    /// The session id an assistant's start launches under: the one its
    /// reservation wrote down, so the pane can be found by it after a stop.
    pub(in crate::server) fn assistant_planned(
        &self,
        ticket: ulid::Ulid,
        op: Uuid,
    ) -> Option<Uuid> {
        let slots = &self.control.assistants.ops.stored.slots;
        slots.iter().find(|s| s.op == op && s.ticket == ticket).map(|s| s.planned)
    }

    /// The pane is about to be asked for: the reservation says so in the
    /// file first. `false` when that could not be saved, and then no pane
    /// is asked for.
    pub(in crate::server) fn assistant_launching(&mut self, ticket: ulid::Ulid, op: Uuid) -> bool {
        let slots = &mut self.control.assistants.ops.stored.slots;
        let Some(slot) = slots.iter_mut().find(|s| s.op == op && s.ticket == ticket) else {
            return false;
        };
        slot.launching = true;
        self.assistant_ops_save()
    }

    /// Who a session an assistant's start launches is marked as started by.
    pub(in crate::server) fn assistant_start_mark(
        &self,
        ticket: ulid::Ulid,
        op: Uuid,
    ) -> Option<AssistantStart> {
        let slots = &self.control.assistants.ops.stored.slots;
        let slot = slots.iter().find(|s| s.op == op && s.ticket == ticket)?;
        Some(AssistantStart {
            assistant: slot.assistant.clone(),
            name: slot.name.clone(),
            operation: Some(op),
        })
    }

    /// A staged launch (agy) saved its record and is about to ask for its
    /// pane. Read again here, after the save: the reservation, the grant
    /// and its switch as they stand now. `Some` cancels the launch, and the
    /// seat is already given back.
    pub(in crate::server) fn assistant_staged_refusal(&mut self, session: Uuid) -> Option<String> {
        let rec = self.board.session(session)?;
        let (ticket, op) = (rec.ticket, rec.assistant.as_ref()?.operation?);
        let why = self.assistant_launch_refusal(ticket, op)?;
        let gone = Ended::Refused(Refusal::Revoked, why.clone());
        self.assistant_slot_return(ticket, op, Some(gone));
        Some(why)
    }

    /// A staged launch was published or failed: its slot and operation say
    /// so now, not at the next tick.
    pub(in crate::server) fn assistant_staged_settled(&mut self, session: Uuid) {
        let slots = &self.control.assistants.ops.stored.slots;
        if slots.iter().any(|s| s.session == Some(session)) {
            self.assistant_slots_settle(false);
        }
    }

    /// What `spawn_in_seat` answered an assistant's start, the first time or
    /// on its replay: a session takes the slot, a refusal returns it. A
    /// staged launch has a session and no pane yet, and stays `queued`
    /// until its pane is published. The assistant reads the board's own
    /// reason for a launch it refused and one fixed line for any other,
    /// never a message written for the Mac.
    pub(in crate::server) fn assistant_spawned(
        &mut self,
        ticket: ulid::Ulid,
        op: Uuid,
        answer: &Response,
    ) {
        match answer {
            Response::Spawned { id, .. } => {
                let committed = self.board.session(*id).is_some_and(|r| !uncommitted(r));
                let ledger = &mut self.control.assistants.ops.stored;
                let Some(slot) = ledger.slots.iter_mut().find(|s| s.op == op && s.ticket == ticket)
                else {
                    return;
                };
                slot.session = Some(*id);
                let grant = slot.grant;
                if committed {
                    if let Some(o) = ledger.ops.iter_mut().find(|o| o.id == op && o.grant == grant)
                    {
                        o.stand = Stand::Applied;
                    }
                }
                self.assistant_ops_save();
            }
            Response::Err { .. } => {
                let why = self
                    .assistant_launch_refusal(ticket, op)
                    .unwrap_or_else(|| NOT_LAUNCHED.into());
                self.assistant_slot_return(ticket, op, Some(Ended::Refused(Refusal::Failed, why)));
            }
            _ => {}
        }
    }

    /// Give a slot back. With `ended` the start did not come to a running
    /// agent: its operation says how, and where nothing was launched the
    /// merge hold it put on comes off again. An `Unseen` end keeps the
    /// hold: a pane was asked for, and what it ran is the person's to merge.
    fn assistant_slot_return(&mut self, ticket: ulid::Ulid, op: Uuid, ended: Option<Ended>) {
        let ledger = &mut self.control.assistants.ops.stored;
        let Some(at) = ledger.slots.iter().position(|s| s.op == op && s.ticket == ticket) else {
            return;
        };
        let slot = ledger.slots.remove(at);
        if let Some(ended) = ended {
            self.pending_spawns
                .retain(|s| !(s.ticket == ticket && s.source == SpawnSource::Assistant(op)));
            let unhold = slot.set_hold && !matches!(ended, Ended::Unseen);
            let ledger = &mut self.control.assistants.ops.stored;
            if let Some(o) = ledger
                .ops
                .iter_mut()
                .find(|o| o.id == op && o.grant == slot.grant && o.stand == Stand::Pending)
            {
                match ended {
                    Ended::Cut => o.stand = Stand::Expired,
                    Ended::Unseen => o.stand = Stand::Unsure,
                    Ended::Refused(reason, message) => {
                        o.stand = Stand::Refused;
                        o.reason = Some(reason);
                        o.message = mesimon_core::text::scrub_text(&message);
                    }
                }
            }
            if unhold {
                let _ = self.save_ticket_change(slot.ticket, |t| {
                    t.assistant.merge_hold = false;
                    t.assistant.started_by.clear();
                    t.assistant.started_name.clear();
                });
            }
        }
        self.assistant_ops_save();
    }

    /// The slots as the board and its panes stand. A slot is matched to its
    /// session by the id its reservation planned, or by the operation the
    /// session carries: one that launched says `applied` whatever became of
    /// it since, and gives its seat back once it exited, slept or left. A
    /// pane spawns before its session is saved, so a reservation that asked
    /// for a pane and has no session is read against the live panes
    /// (`pane_pids`, seeded by the restart's own read): a pane alive under
    /// its planned name is a running agent, which keeps the seat and the
    /// merge hold; none alive gives the seat back and keeps the hold. Only
    /// a reservation that never asked for a pane is ended as never
    /// launched: cut off by the stop where `restarted`, else failed once
    /// nothing waits to launch it.
    ///
    /// A startup whose pane inspection failed read no pane (`panes_unproven`):
    /// until a pane sample answers, a reservation that asked for a pane is
    /// kept, and a session that inspection wrote off as exited keeps its
    /// seat while a pane is alive under its name. And a staged launch found
    /// ended is "never launched" only where this daemon watched it fail:
    /// one the ledger calls `applied`, or one whose slot the last daemon
    /// left (`carried`), may have run, so its merge hold and its starter
    /// stay.
    pub(in crate::server) fn assistant_slots_settle(&mut self, restarted: bool) {
        let slots = self.control.assistants.ops.stored.slots.clone();
        let unproven = self.panes_unproven;
        let mut changed = false;
        for slot in slots {
            let found = self
                .board
                .sessions
                .iter()
                .find(|s| {
                    s.ticket == slot.ticket
                        && (Some(s.id) == slot.session
                            || (!slot.planned.is_nil() && s.id == slot.planned)
                            || s.assistant.as_ref().is_some_and(|a| a.operation == Some(slot.op)))
                })
                .map(|s| {
                    let holds = (s.holds_agent_seat() && s.state != SessionState::Sleeping)
                        || self.pane_pids.contains_key(&s.sid16());
                    (s.id, uncommitted(s), holds)
                });
            match found {
                Some((id, staged, holds)) => {
                    changed |= self.assistant_slot_seated(&slot, id, !staged);
                    if !holds && !unproven {
                        // A staged launch this daemon saw end before its
                        // pane was published launched nothing.
                        let ran = self.assistant_may_have_run(&slot);
                        let ended = staged.then(|| {
                            if ran {
                                Ended::Unseen
                            } else {
                                Ended::Refused(Refusal::Failed, NOT_LAUNCHED.into())
                            }
                        });
                        self.assistant_slot_return(slot.ticket, slot.op, ended);
                    }
                }
                None if slot.launching || slot.session.is_some() => {
                    let id = slot.session.unwrap_or(slot.planned);
                    if self.pane_pids.contains_key(&pane_name(id)) {
                        changed |= self.assistant_slot_seated(&slot, id, true);
                    } else if !unproven {
                        self.assistant_slot_return(slot.ticket, slot.op, Some(Ended::Unseen));
                    }
                }
                None => {
                    let waits = !restarted
                        && self.pending_spawns.iter().any(|s| {
                            s.ticket == slot.ticket && s.source == SpawnSource::Assistant(slot.op)
                        });
                    if !waits {
                        let ended = if restarted {
                            Ended::Cut
                        } else {
                            Ended::Refused(Refusal::Failed, NOT_LAUNCHED.into())
                        };
                        self.assistant_slot_return(slot.ticket, slot.op, Some(ended));
                    }
                }
            }
        }
        if changed {
            self.assistant_ops_save();
        }
    }

    /// The start behind `slot` may have run an agent, for all this daemon
    /// saw of it: the ledger calls it `applied`, or the last daemon left its
    /// slot (`carried`). Its record without a pane is then no proof that
    /// nothing launched.
    fn assistant_may_have_run(&self, slot: &Slot) -> bool {
        self.control.assistants.ops.carried.contains(&(slot.grant, slot.op))
            || self.assistant_op(slot.grant, slot.op).is_some_and(|o| o.stand == Stand::Applied)
    }

    /// A reservation that asked for a pane and has no session record with a
    /// pane to answer for it: the pane sampler's read alone says whether it
    /// still holds its seat, so the board asks for that read while one
    /// stands (`want_panes`, `want_rss`), with no pane or terminal of its
    /// own to ask for.
    pub(in crate::server) fn assistant_slots_want_panes(&self) -> bool {
        self.control.assistants.ops.stored.slots.iter().any(|slot| {
            (slot.launching || slot.session.is_some())
                && !self.board.sessions.iter().any(|s| {
                    s.state.has_pane()
                        && s.ticket == slot.ticket
                        && (Some(s.id) == slot.session
                            || (!slot.planned.is_nil() && s.id == slot.planned)
                            || s.assistant.as_ref().is_some_and(|a| a.operation == Some(slot.op)))
                })
        })
    }

    /// The slot's session is `id`, and with `launched` its operation is
    /// `applied`. `true` when either was news to the ledger.
    fn assistant_slot_seated(&mut self, slot: &Slot, id: Uuid, launched: bool) -> bool {
        let ledger = &mut self.control.assistants.ops.stored;
        let mut changed = false;
        if let Some(kept) =
            ledger.slots.iter_mut().find(|s| s.op == slot.op && s.ticket == slot.ticket)
        {
            changed |= kept.session != Some(id);
            kept.session = Some(id);
        }
        if launched {
            if let Some(o) = ledger
                .ops
                .iter_mut()
                .find(|o| o.id == slot.op && o.grant == slot.grant && o.stand == Stand::Pending)
            {
                o.stand = Stand::Applied;
                changed = true;
            }
        }
        changed
    }

    /// A grant is revoked, or with `None` every grant is gone: its starts
    /// known not to have launched are cancelled, a staged one whose pane is
    /// not published included. An agent already running keeps going and
    /// keeps its slot; it is the person's to stop. A record without a pane
    /// whose start may have run (`assistant_may_have_run`) is no such
    /// start: its slot, the merge hold and the starter's name stay for
    /// `assistant_slots_settle`.
    pub(in crate::server) fn assistant_cancel_starts(&mut self, grant: Option<BoardId>) {
        let cancelled: Vec<(ulid::Ulid, Uuid, Option<Uuid>)> = self
            .control
            .assistants
            .ops
            .stored
            .slots
            .iter()
            .filter(|s| grant.is_none_or(|g| s.grant == g))
            .filter(|s| match s.session {
                None => !s.launching,
                Some(id) => {
                    self.board.session(id).is_some_and(uncommitted)
                        && !self.assistant_may_have_run(s)
                }
            })
            .map(|s| (s.ticket, s.op, s.session))
            .collect();
        for (ticket, op, staged) in cancelled {
            self.assistant_slot_return(
                ticket,
                op,
                Some(Ended::Refused(
                    Refusal::Revoked,
                    "the assistant was disconnected before the agent launched".into(),
                )),
            );
            // The staged record goes too: its pane is never asked for.
            if let Some(session) = staged {
                let _ = self.kill_session(session);
            }
        }
    }

    /// How many seats assistants hold started on this board now.
    #[cfg(test)]
    pub(in crate::server) fn assistant_slots_held(&self) -> usize {
        self.control.assistants.ops.stored.slots.len()
    }
}
