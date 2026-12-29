//! Board sharing on the writer (T-215 v1). Every decision about the relay
//! is made here, on the single writer, with the board in hand: what to send,
//! what a result means, how a record becomes a ticket. The executor thread in
//! `crate::team::sync` only carries frames.
//!
//! Outgoing changes are found by diffing, not by instrumenting every
//! mutation: `team_after_broadcast` runs at the end of `broadcast()`, projects
//! the board, and queues every object whose digest moved. Incoming records
//! retain a durable revision floor and encrypted intent before content writes.
//! Publication finishes only after the content and sharing-state writes succeed.
use super::*;
use crate::team::device::{DeviceFile, DeviceLock};
use crate::team::project;
use crate::team::state::{
    KeyReservation, LocalSnapshot, PendingInvite, PendingRecord, Published, TeamState,
    VerifiedMember, TEAM_SCHEMA,
};
use crate::team::sync::{Done, Job, Tag};
use crate::team::{attachment_sync, keys};
use mesimon_core::board::{
    note_name, sanitize_note, sanitize_title, Archived, ExecutionPolicy, NoteMeta, Ticket,
};
use mesimon_core::team::{
    parse_record, ParsedRecord, RecordBody, SharedAttachmentChunk, SharedAttachmentManifest,
    SharedBoard, SharedColumn, SharedColumns, SharedMembers, SharedObject, SharedTags, SyncState,
    TeamBoard, TeamBoardSummary, TeamDevice, TeamInfo, TeamMember, BOARD_OBJECT, COLUMNS_OBJECT,
    MEMBERS_OBJECT, RECORD_SCHEMA, SEAT_VAULT_OBJECT, TAGS_OBJECT,
};
use mesimon_team::crypto::{self, BoardId, BoardKey, DeviceId, ObjectId, OperationId, RecordScope};
use mesimon_team::invite::InviteCode;
use mesimon_team::relay::RelayEndpoint;
use mesimon_team::wire::{
    BoardSummary, ErrorCode, Member, MemberStatus, Request, Response as Wire, Role, StoredRecord,
    MAX_SYNC_RECORDS,
};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;

/// How many of a note's attachment chunks wait in the outbox at once: the
/// rest are read and queued as these are accepted, so `team.json` never
/// holds a whole file.
const CHUNK_WINDOW: usize = 4;
/// The most attachments one note's record names.
const MAX_NOTE_ATTACHMENTS: usize = 16;
/// How many assembled files' digests are remembered for reuse.
const MAX_ASSEMBLED: usize = 1024;
/// An attachment still short of a chunk once the read reached the relay's
/// head is read again from the board's first record (T-1631, A-M6): at most
/// this often, and this many times a daemon life.
const CHUNK_REFETCH_EVERY: Duration = Duration::from_secs(10 * 60);
const CHUNK_REFETCH_TRIES: u32 = 3;

/// Ticks between pulls (250 ms each): 3 s. `MESIMON_TEAM_SYNC_MS` overrides
/// for tests.
fn pull_every() -> u64 {
    std::env::var("MESIMON_TEAM_SYNC_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .map_or(12, |ms| (ms / TICK_MS).max(1))
}
const MEMBERS_EVERY: u64 = 120;
const MAX_PENDING_RECORDS: usize = 1024;
const MAX_PENDING_BYTES: usize = 16 * 1024 * 1024;
const MAX_RETRY_RECORDS: usize = 64;
/// What one author outside the seat may have held back here at once
/// (FABLE-M4, T-1627): past it, that author's records are dropped and named,
/// and the rest of the board keeps syncing.
const MAX_AUTHOR_RECORDS: usize = 128;
const MAX_AUTHOR_BYTES: usize = 2 * 1024 * 1024;
/// How long a record from outside the seat is held back before it is let go.
const DEFERRED_TTL_MS: u64 = 7 * 24 * 3_600_000;
const OFFLINE_BACKOFF: u64 = 20;
/// An unsigned board looks for a sign-in made by another daemon once a second.
const DEVICE_CHECK_EVERY: u64 = 1_000 / TICK_MS;
/// Ticks between asking the relay when this device's grant ends: an hour.
const GRANT_EVERY: u64 = 3_600_000 / TICK_MS;
/// A grant is renewed by itself inside its last day (T-522), in seconds.
/// A paid grant runs a little past the paid period, so by then the renewal
/// charge has landed and a `Redeem` grants the next period.
const RENEW_WINDOW: u64 = 86_400;
/// Renewals by itself go at least this far apart, in seconds, and under the
/// relay's one-day floor: a grant extended a day at a time is renewed before
/// it runs out, and a cancelled one is asked a bounded number of times before
/// its no.
const RENEW_AGAIN: u64 = 6 * 3_600;
const _: () = assert!(RENEW_AGAIN < RENEW_WINDOW);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ApplyOutcome {
    Applied,
    Deferred,
    Rejected,
    /// Verified, and written at a schema this build cannot read (T-1772):
    /// skipped, its schema remembered, nothing of it kept.
    Newer(u32),
}

/// Refusal when the build channel or environment disables sharing and linking.
const TEAMS_OFF: &str = "board sharing is off; start mesimon with MESIMON_TEAMS=1 to use it";

pub(super) struct TeamCtx {
    jobs: Sender<Job>,
    device: Option<DeviceFile>,
    device_id: Option<DeviceId>,
    sign_in: Option<PendingSignIn>,
    redeem: Option<(DeviceLock, String)>,
    state: Option<TeamState>,
    inflight: HashSet<Tag>,
    busy: Option<&'static str>,
    error: Option<String>,
    boards: Vec<BoardSummary>,
    sync_word: &'static str,
    synced_at_ms: Option<u64>,
    last_pull: u64,
    last_members: u64,
    backoff_until: u64,
    applying: bool,
    /// From `team_start` until Remote Control has read the seat's copy
    /// (`control_start`): a retained seat-control record waits meanwhile
    /// (T-1674), so it is never taken against a seat not yet loaded.
    seat_unread: bool,
    /// note id → (rev, ticket): what the relay has of each note body.
    note_revs: HashMap<ulid::Ulid, (u64, ulid::Ulid)>,
    /// Visible projections while an I/O-failed intent waits. An actual local
    /// change still queues; the unchanged snapshot must not echo as a new edit.
    blocked_digests: HashMap<String, Option<String>>,
    retention_full: bool,
    retry_at: usize,
    #[cfg(test)]
    before_record_finish: Option<fn(&mut Daemon)>,
    want_keys: bool,
    want_members: bool,
    /// The invite being minted, until the relay names it.
    minting: Option<(InviteCode, Role)>,
    /// The share in flight keeps its notes, or not — decided by the person
    /// and recorded on the state once the relay names the board.
    share_notes: bool,
    /// The code being redeemed, to check the owner the relay names.
    joining: Option<InviteCode>,
    /// What the relay serves of the seat's contract; `None` until asked.
    caps: Option<seat::Capabilities>,
    /// The `LINK-` code this computer minted, in memory only (T-1612).
    grant: Option<seat::LinkGrant>,
    /// A link this computer is claiming, until the relay names the board.
    claim: Option<seat::LinkClaim>,
    /// Claimers whose proof the grant's code verified, as the last member
    /// list showed them.
    pending_links: Vec<seat::PendingLinkSeen>,
    seat_devices: Vec<mesimon_team::wire::SeatDeviceEntry>,
    /// The seat vault's put in flight, with the keys it would commit.
    vault: Option<seat::VaultPut>,
    /// The seat's owners changed: a vault wrapping to the new set is owed.
    vault_owed: bool,
    /// The relay's head as last read: the vault heals only once the sync
    /// reached it, so a sibling's vault is never answered unseen.
    head_seq: Option<u64>,
    /// The board and cursor where the columns scan reached the end. A
    /// restart, a different board, or a rewound cursor needs fresh evidence.
    columns_head: Option<(BoardId, u64)>,
    /// A sync page is being applied.
    in_page: bool,
    /// A claimed link was promoted while a sync page was out or being
    /// applied: that page's cursor would skip what the relay withheld from a
    /// pending claimer, so the read starts again from the first record.
    resync: bool,
    /// Rotate once the next member list lands: a rotation must name exactly
    /// the members the relay still counts, so it never works from a cache.
    rotate_after_members: bool,
    state_dirty: bool,
    /// The primary marks read at the start whose save failed, until
    /// `team_read_state` puts them in the state of the run (T-2032).
    pub(super) unsaved_primary_marks: BTreeMap<String, String>,
    /// For a run that could not read `team.json`: each ticket's hands and
    /// primary mark, as digests, from before a hand first moved beside the mark,
    /// until the file has the mark apart (`seat_flush_pending_primary_marks`).
    pub(super) pending_primary_marks: BTreeMap<ulid::Ulid, (String, String)>,
    /// The relay wants an access code at sign-in (T-515).
    code_required: bool,
    /// A write was refused for a lapsed grant; cleared when a code lands.
    lapsed: bool,
    /// The last code was accepted.
    granted: bool,
    /// The one renewal tried by itself after a lapse, with the stored code;
    /// a second needs a person. Reset when a code is accepted.
    renewal_tried: bool,
    /// When this device's grant ends, as the relay last said (T-522): `None`
    /// until it answers `Grant`, and always on a relay from before, which
    /// cannot; `Some(None)` is a grant with no end.
    grant_until: Option<Option<u64>>,
    /// The tick `Grant` was last asked on.
    last_grant: u64,
    /// The earliest a renewal by itself may go again, in unix seconds.
    renew_after: u64,
    // ---- the shared plane (T-1619) --------------------------------------
    /// A canonical number became known or a ticket's key may move: the
    /// next tick renames what can be renamed.
    rekey_owed: bool,
    /// Starts asked on a provisional key by an owner computer online: each
    /// runs once its ticket holds a canonical number.
    key_spawns: Vec<KeySpawn>,
    /// Tickets renamed since the last tick: their waiting starts run then.
    promoted: Vec<ulid::Ulid>,
    /// Each attachment's manifest by id: the files are immutable, so the
    /// digest is computed once.
    manifests: HashMap<ulid::Ulid, mesimon_core::team::SharedAttachmentManifest>,
    /// The bytes of the attachment whose chunks are going out.
    upload: Option<(ulid::Ulid, std::sync::Arc<Vec<u8>>)>,
    /// Attachments (by digest) the relay refused: notes go without them.
    unsendable: HashSet<String>,
    // ---- the seat plane (T-1612 D2) --------------------------------------
    /// When this computer's presence last went out, epoch ms.
    presence_sent_ms: u64,
    /// How many siblings' presence read asleep at the last pass.
    seat_asleep: usize,
    /// The start a person confirmed taking over from another computer.
    takeover: Option<ulid::Ulid>,
    /// Co-owners the last seat listing left out: one the next listing leaves
    /// out too released its place (signed out) and is revoked here.
    seat_absent: BTreeSet<String>,
    /// Co-owners two seat listings running left out: noticed, never
    /// revoked by themselves (T-1627).
    seat_absent_twice: BTreeSet<String>,
    /// Co-owners the relay's word says are gone that the person was told
    /// of, for the notice.
    seat_suspects: BTreeSet<String>,
    /// A seat-plane pass is running: a broadcast inside it starts none.
    seat_passing: bool,
    /// The board was read again from its first record this daemon life to
    /// learn what the seat vault on the relay covers (T-1631, A-H2).
    pub(super) vault_recovery: bool,
    /// Tickets a failed rename left aside (`.rekey-<id>`, T-1631, A-M4):
    /// no write here reaches them until their directory lands.
    pub(super) stranded: BTreeSet<ulid::Ulid>,
    /// The last read again for missing attachment chunks (T-1631, A-M6).
    pub(super) chunk_refetch: Option<Instant>,
    /// Reads again each awaited attachment had this daemon life, by (note
    /// author, SHA-256) (T-1636, A-M6): one that never completes spends its
    /// own tries, never a later note's.
    pub(super) chunk_tries: HashMap<(String, String), u32>,
    /// Unit tests choose the sharing setting independently of their build and environment.
    #[cfg(test)]
    pub(super) sharing_on: bool,
}

/// A start that waits for its ticket's canonical key.
#[derive(Clone, Debug, PartialEq, Eq)]
struct KeySpawn {
    ticket: ulid::Ulid,
    helper: Option<HelperSlot>,
    kind: SessionKind,
    submit_prompt: bool,
    prompt: Option<String>,
    source: SpawnSource,
    plan: bool,
}

/// What a start on a provisional key answers where no owner computer can
/// assign the permanent one.
/// What a write to a ticket a failed rename left aside answers (T-1631).
pub(super) const STRANDED: &str =
    "this ticket's directory is being renamed and is not back yet; try again shortly";

pub(super) const KEY_GATE: &str = "Connect an owner computer to assign a permanent T-N key \
     before starting a session or worktree";

struct PendingSignIn {
    lock: DeviceLock,
    device: DeviceFile,
    code: Option<String>,
}

impl TeamCtx {
    pub(super) fn new(tx: Sender<Msg>) -> Self {
        Self::with_jobs(crate::team::sync::spawn(move |done| {
            let _ = tx.send(Msg::Team(done));
        }))
    }

    fn with_jobs(jobs: Sender<Job>) -> Self {
        Self {
            jobs,
            device: None,
            device_id: None,
            sign_in: None,
            redeem: None,
            state: None,
            inflight: HashSet::new(),
            busy: None,
            error: None,
            boards: Vec::new(),
            sync_word: "offline",
            synced_at_ms: None,
            last_pull: 0,
            last_members: 0,
            backoff_until: 0,
            applying: false,
            seat_unread: false,
            note_revs: HashMap::new(),
            blocked_digests: HashMap::new(),
            retention_full: false,
            retry_at: 0,
            #[cfg(test)]
            before_record_finish: None,
            want_keys: false,
            want_members: false,
            minting: None,
            share_notes: true,
            joining: None,
            caps: None,
            grant: None,
            claim: None,
            pending_links: Vec::new(),
            seat_devices: Vec::new(),
            vault: None,
            vault_owed: false,
            head_seq: None,
            columns_head: None,
            in_page: false,
            resync: false,
            rotate_after_members: false,
            state_dirty: false,
            unsaved_primary_marks: BTreeMap::new(),
            pending_primary_marks: BTreeMap::new(),
            code_required: false,
            lapsed: false,
            granted: false,
            renewal_tried: false,
            grant_until: None,
            last_grant: 0,
            renew_after: 0,
            rekey_owed: true,
            key_spawns: Vec::new(),
            promoted: Vec::new(),
            manifests: HashMap::new(),
            upload: None,
            unsendable: HashSet::new(),
            presence_sent_ms: 0,
            seat_asleep: 0,
            takeover: None,
            seat_absent: BTreeSet::new(),
            seat_absent_twice: BTreeSet::new(),
            seat_suspects: BTreeSet::new(),
            seat_passing: false,
            vault_recovery: false,
            stranded: BTreeSet::new(),
            chunk_refetch: None,
            chunk_tries: HashMap::new(),
            #[cfg(test)]
            sharing_on: false,
        }
    }

    pub(super) fn device(&self) -> Option<&DeviceFile> {
        self.device.as_ref()
    }

    pub(super) fn set_device(&mut self, device: Option<DeviceFile>) {
        self.device_id = device.as_ref().and_then(DeviceFile::keys).map(|keys| keys.id());
        self.device = device;
    }

    fn call(&mut self, tag: Tag, request: Request) {
        if self.inflight.contains(&tag) {
            return;
        }
        self.inflight.insert(tag.clone());
        let _ = self.jobs.send(Job::Call { tag, request });
    }

    fn connect(&mut self) {
        if let Some(d) = &self.device {
            let _ = self
                .jobs
                .send(Job::Connect { endpoint: d.relay.clone(), credential: d.credential.clone() });
        }
    }

    fn signed_in(&self) -> bool {
        self.device.as_ref().is_some_and(|d| d.credential.is_some())
    }

    fn board(&self) -> Option<BoardId> {
        self.state.as_ref().and_then(TeamState::board_id)
    }

    fn put_inflight(&self) -> Option<&str> {
        self.inflight.iter().find_map(|t| match t {
            Tag::Put(op) => Some(op.as_str()),
            _ => None,
        })
    }

    fn fail(&mut self, what: &str, code: ErrorCode) {
        self.busy = None;
        self.error = Some(format!("{what}: {code}"));
    }

    /// The code kept for renewing by itself (`device.toml`), if any.
    fn stored_code(&self) -> Option<String> {
        self.device.as_ref().and_then(|d| d.access_code.clone())
    }

    /// Ask when the grant ends. Only a device with a kept code asks: without
    /// one there is nothing to renew with.
    fn ask_grant(&mut self, ticks: u64) {
        if self.stored_code().is_some() {
            self.last_grant = ticks;
            self.call(Tag::Grant, Request::Grant);
        }
    }

    /// The grant's own wheel (T-522), shared board or not — Remote Control
    /// alone is reason enough: ask hourly when the grant ends, and renew by
    /// itself inside its last day, before the relay refuses the phone's mail.
    fn grant_tick(&mut self, ticks: u64, now: u64) {
        if ticks.saturating_sub(self.last_grant) >= GRANT_EVERY {
            self.ask_grant(ticks);
        }
        let ending = matches!(self.grant_until, Some(Some(until)) if now + RENEW_WINDOW >= until);
        if ending && now >= self.renew_after {
            self.renew(now);
        }
    }

    /// One renewal by itself with the kept code: a renewed subscription is
    /// the provider's word on the same key, and a friend's forever code never
    /// lapses. False when there is no code, a redeem is already out, or the
    /// last renewal failed and no code has been accepted since.
    fn renew(&mut self, now: u64) -> bool {
        let Some(code) = self.stored_code() else { return false };
        if self.renewal_tried || self.sign_in.is_some() || self.inflight.contains(&Tag::Redeem) {
            return false;
        }
        self.renewal_tried = true;
        self.renew_after = now + RENEW_AGAIN;
        self.call(Tag::Redeem, Request::Redeem { code });
        true
    }

    /// The relay refused for a lapsed grant — a write's `GrantLapsed`, or the
    /// phone's mail (`control::LAPSED`): say so, and renew once by itself.
    fn on_lapse(&mut self, now: u64) {
        self.lapsed = true;
        if !self.renew(now) {
            self.error = Some(format!("{}", ErrorCode::GrantLapsed));
        }
    }

    /// A code was accepted. The next renewal is judged by the grant's new
    /// end, so ask for it.
    fn redeemed(&mut self, ticks: u64) {
        self.busy = None;
        self.error = None;
        self.granted = true;
        self.lapsed = false;
        self.renewal_tried = false;
        self.ask_grant(ticks);
    }
}

fn err(message: impl Into<String>) -> Response {
    Response::Err { message: message.into() }
}

/// An access code as typed: trimmed, scrubbed, bounded like the relay
/// bounds it (`access::MAX_CODE_BYTES` there).
fn clean_code(code: &str) -> Result<String, &'static str> {
    let code = mesimon_core::text::scrub_text(code.trim());
    if code.is_empty() || code.len() > 128 {
        return Err("a license key is one to 128 characters");
    }
    Ok(code)
}

fn team_device_for_update() -> Result<(DeviceLock, Option<DeviceFile>)> {
    let lock = DeviceLock::acquire(Paths::team_device_file()?)?;
    let device = lock.load().context("read saved relay identity")?;
    Ok((lock, device))
}

fn shared_entry_blockers(
    column: &SharedColumn,
) -> impl Iterator<Item = mesimon_core::board::TagRef> + '_ {
    column
        .blocked_tags
        .iter()
        .take(project::MAX_BOARD_TAGS)
        .filter(|t| project::shared_blocker_group(t.group))
        .filter_map(|t| {
            Some(mesimon_core::board::TagRef {
                group: t.group,
                name: mesimon_core::board::sanitize_tag(&t.name)?,
            })
        })
}

impl Daemon {
    /// At startup: load the identity and this board's sharing state, start
    /// the executor, and queue whatever changed while the daemon was down.
    pub(super) fn team_start(&mut self) {
        self.team.seat_unread = true;
        match Paths::team_device_file().and_then(|p| DeviceFile::load(&p)) {
            Ok(device) => self.team.set_device(device),
            Err(e) => self.team.error = Some(format!("device file: {e}")),
        }
        self.team_read_state();
        self.team_resume();
    }

    /// The sharing state from disk, with the primary marks the start read and
    /// could not save: those go out with the next save.
    fn team_read_state(&mut self) {
        match TeamState::load(&self.paths.team_file()) {
            Ok(state) => self.team.state = state,
            Err(e) => {
                self.notices.push(
                    Notice::new("team_state", format!("board sharing is off: {e}"))
                        .with_path(self.paths.team_file().display()),
                );
            }
        }
        let unsaved = std::mem::take(&mut self.team.unsaved_primary_marks);
        if let Some(state) = self.team.state.as_mut().filter(|_| !unsaved.is_empty()) {
            state.seat_raised.extend(unsaved);
            self.team.state_dirty = true;
        }
    }

    /// Startup past reading the identity and the sharing state from disk:
    /// what a fresh daemon does with them before its first pull.
    fn team_resume(&mut self) {
        if let Some(state) = &mut self.team.state {
            if state.is_owner() && state.verified_owner.is_none() {
                state.verified_members.clear();
                if !state.members.is_empty() {
                    self.notices.push(Notice::new("team_identity", "board sharing needs fresh invitations: remove and reinvite existing members"));
                }
                if let Some(d) = &self.team.device {
                    if let Some(keys) = d.keys() {
                        state.pin_owner(keys.public(), d.display_name.clone());
                    }
                }
            }
            if state.needs_rejoin {
                self.notices.push(Notice::new(
                    "team_identity",
                    "board sharing needs a fresh invitation: leave this board and rejoin",
                ));
            }
        }
        self.team_backfill_note_tickets();
        self.team_reread_skipped();
        // What this build still cannot read asks again for the update: the
        // records themselves are not kept, so no retry raises it (T-1772).
        if self
            .team
            .state
            .as_ref()
            .is_some_and(|s| s.newer_skipped.iter().any(|schema| *schema > RECORD_SCHEMA))
        {
            self.team_schema_notice();
        }
        // The saved taint first (T-1636, A-M4): a ticket landed below, and
        // every start it replays, runs under the policy the state keeps.
        self.team_reconcile_taint();
        self.team_restore_stranded();
        self.team_save();
        if let Some(state) = &self.team.state {
            // What the relay already has of each note: every note whose
            // ticket object was published. Anything newer is queued below.
            for t in &self.board.tickets {
                for n in &t.notes {
                    if state.published.contains_key(&ObjectId::from(n.id).to_hex())
                        || state.pending_records.iter().any(|p| {
                            p.record.object == ObjectId::from(n.id) && p.publication.is_some()
                        })
                    {
                        self.team.note_revs.insert(n.id, (n.rev, t.id));
                    }
                }
            }
        }
        if self.team.state.as_ref().is_some_and(|s| s.pending_board_key.is_some()) {
            // A rotation staged before a restart: its PutKeys goes again
            // once the member list is in hand, or loses to a sibling's.
            self.team.rotate_after_members = true;
        }
        self.team_link_notice();
        self.team_capture_blocked_digests();
        self.team.connect();
        self.team.want_members = true;
        self.team_retry_pending();
        self.team_after_broadcast();
        if self.team.signed_in() {
            self.team.call(Tag::Boards, Request::Boards);
            self.team.call(Tag::Capabilities, Request::TeamCapabilities);
            self.team.ask_grant(self.ticks);
        }
    }

    fn team_attach_device(&mut self, device: DeviceFile, granted: bool) {
        self.team.set_device(Some(device));
        self.team.error = None;
        self.team.code_required = false;
        self.team.granted = granted;
        self.team.lapsed = false;
        self.team.renewal_tried = false;
        self.team.renew_after = 0;
        self.team.grant_until = None;
        self.team.backoff_until = 0;
        self.team.boards.clear();
        self.team.connect();
        self.team.call(Tag::Boards, Request::Boards);
        self.team.caps = None;
        self.team.call(Tag::Capabilities, Request::TeamCapabilities);
        self.team.ask_grant(self.ticks);
    }

    pub(super) fn team_save(&mut self) -> bool {
        let helpers = self.team_tickets_need_stamp();
        if let Some(state) = &mut self.team.state {
            let last = state.schema_version;
            state.stamp(helpers);
            if let Err(e) = state.save(&self.paths.team_file()) {
                state.schema_version = last;
                self.team.error = Some(format!("saving sharing state: {e}"));
                self.team.state_dirty = true;
                return false;
            }
        }
        self.team.state_dirty = false;
        true
    }

    /// A ticket file is stamped for a helper's mark or note, or `seat_raised`
    /// alone says what of one was synced; or may be again: one deleted has its
    /// undo, and one a rename left aside is read as it lands.
    fn team_tickets_need_stamp(&self) -> bool {
        self.seat_primary_mark_kept_apart()
            || self.tickets_and_undo().any(Ticket::names_helpers)
            || (self.team.state.as_ref().is_some_and(|s| s.schema_version > TEAM_SCHEMA)
                && store::asides(&self.paths).iter().any(|id| self.board.ticket(*id).is_none()))
    }

    /// `team.json` is stamped for the helpers' marks and notes before a ticket
    /// file is, so no older build finds the one without the other (T-2032). The stamp alone
    /// is written: what this run has not saved yet waits for its own save. Asked
    /// of the file where the start could not read it: only a board with none is
    /// unshared, and one still unreadable refuses the ticket. Answers the stamp
    /// the file had where this moved it, for a ticket that is then not saved
    /// (`seat_rollback_ticket_save`).
    pub(super) fn team_stamp_helper_ticket(&mut self) -> Result<Option<u32>, String> {
        if self.team.state.as_ref().is_some_and(|s| s.schema_version > TEAM_SCHEMA) {
            return Ok(None);
        }
        let path = self.paths.team_file();
        let stamped = TeamState::load(&path).and_then(|disk| {
            let Some(mut disk) = disk else { return Ok(None) };
            let last = disk.schema_version;
            if !disk.stamp(true) {
                return Ok(None);
            }
            disk.save(&path)?;
            Ok(Some(last))
        });
        let from = stamped.map_err(|e| format!("the sharing state could not be saved: {e}"))?;
        if let Some(state) = self.team.state.as_mut() {
            state.stamp(true);
        }
        Ok(from)
    }

    /// Save `t`, not on the board as it now is, whose notes may name a helper
    /// (T-2033): `team.json` is stamped first, and has its stamp back where the
    /// ticket is then not saved.
    pub(super) fn save_noted_ticket(&mut self, t: &Ticket) -> Result<(), String> {
        let from = if t.names_helpers() { self.team_stamp_helper_ticket()? } else { None };
        store::save_ticket(&self.paths, t).map_err(|e| {
            self.seat_rollback_ticket_save(Default::default(), from);
            format!("{e:#}")
        })
    }

    /// The stamp `team.json` has is not the one it should: the last mark came
    /// down, the last helper's note is gone, or the last ticket with a
    /// statement is. A file the start could not read is only ever stamped up: this run knows no more of it.
    fn team_restamp(&mut self) {
        if self.team.state.is_none() {
            self.seat_flush_pending_primary_marks(None);
            if self.seat_primary_mark_kept_apart() {
                let _ = self.team_stamp_helper_ticket();
            }
            return;
        }
        let helpers = self.team_tickets_need_stamp();
        if self.team.state.as_ref().is_some_and(|s| s.schema_for(helpers) != s.schema_version) {
            self.team_save();
        }
    }

    /// Remote Control has read the seat's copy (`control_start`): a
    /// seat-control record retained before it is taken now, so a downgrade
    /// whose save failed before a restart holds from the start (T-1674).
    pub(super) fn team_seat_read(&mut self) {
        self.team.seat_unread = false;
        if self.team_sharing() {
            self.team_retry_seat_control();
        }
    }

    /// The retained records of the seat's Remote Control taken again
    /// (T-1674), oldest revision first (Carbon B2), as the relay served them.
    fn team_retry_seat_control(&mut self) {
        let control = ObjectId(mesimon_core::team::SEAT_CONTROL_OBJECT);
        let Some(state) = self.team.state.as_ref() else { return };
        let mut records: Vec<StoredRecord> = state
            .pending_records
            .iter()
            .filter(|p| p.record.object == control)
            .map(|p| p.record.clone())
            .collect();
        records.sort_by_key(|r| r.revision);
        for record in records {
            self.team_receive_record(record);
        }
    }

    pub(super) fn team_defers_ticket_write(&self) -> bool {
        self.team.applying
    }

    pub(super) fn team_content_only(&self) -> bool {
        self.team.state.as_ref().is_some_and(|s| s.content_only)
    }

    /// The sharing state, read: Remote Control's seat road (T-1620) asks
    /// whose seat this board is.
    pub(super) fn team_state(&self) -> Option<&TeamState> {
        self.team.state.as_ref()
    }

    /// This board's sharing state, to change (the seat's Remote Control
    /// copy, T-1627); the caller saves it.
    pub(super) fn team_state_mut(&mut self) -> Option<&mut TeamState> {
        self.team.state.as_mut()
    }

    /// The sharing state, for another module's tests to stand a joined board.
    #[cfg(test)]
    pub(super) fn team_state_for_test(&mut self) -> &mut Option<TeamState> {
        &mut self.team.state
    }

    /// A joined board's name as a page shows it: the title its owner
    /// shares, else whose board it is, never its synthetic root's hex.
    pub(super) fn team_joined_title(&self) -> Option<String> {
        let state = self.team.state.as_ref().filter(|s| s.content_only)?;
        let title = state
            .title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map_or_else(|| format!("{}'s board", state.owner_name), str::to_owned);
        Some(mesimon_core::text::scrub_text(&title))
    }

    /// A viewer reads and cannot edit (T-335): a command that would change
    /// a ticket or a note on a board this device only views is refused
    /// here, before it touches the board, with the reason and the way
    /// forward. The relay would refuse the record anyway (`Denied`), but by
    /// then the edit would stand on this copy alone — and the keymap has
    /// already stood every such key down, so this is the gate a second
    /// client meets, not a person.
    pub(super) fn team_read_only(&self, command: &Command) -> Option<String> {
        if !viewer_edit(command) {
            return None;
        }
        self.team_viewer_refusal()
    }

    /// The refusal a viewer's copy gives any edit, whichever road asked:
    /// the socket's commands above, and a ticket filed from a paired phone.
    pub(super) fn team_viewer_refusal(&self) -> Option<String> {
        let state = self.team.state.as_ref()?;
        (state.role() == Role::Viewer).then(|| {
            format!(
                "you view this board and cannot edit it ∙ ask {} for a contributor invite",
                state.owner_name
            )
        })
    }

    /// The board's shared name: the title it was shared under (so every
    /// computer of the seat publishes the same bytes), else the folder's.
    fn team_board_title(&self) -> String {
        self.team
            .state
            .as_ref()
            .and_then(|s| s.title.clone())
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| self.board_title())
    }

    /// The name Remote Control shows for this board, on the page and in a
    /// phone notification.
    pub(super) fn control_board_title(&self) -> String {
        self.team_joined_title().unwrap_or_else(|| self.board_title())
    }

    fn board_title(&self) -> String {
        self.paths
            .repo_root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    // ---- what the snapshot says -------------------------------------------

    pub(super) fn team_info(&self) -> TeamInfo {
        let me = self.seat_me();
        let device = self.team.device.as_ref().map(|d| TeamDevice {
            display_name: d.display_name.clone(),
            relay: d.relay.display(),
            device: me.map(|id| id.to_hex()).unwrap_or_default(),
            registered: d.credential.is_some(),
        });
        let board = self.team.state.as_ref().map(|s| TeamBoard {
            board: s.board.clone(),
            role: s.role.clone(),
            repository: !s.content_only,
            members: s
                .members
                .iter()
                .map(|m| {
                    let pin = s.verified_members.get(&m.device.to_hex());
                    let verified = pin.is_some_and(|p| p.active && p.public == m.public);
                    TeamMember {
                        device: m.device.to_hex(),
                        display_name: m.display_name.clone(),
                        role: pin.map_or(m.role, |p| p.role).word().into(),
                        status: m.status.word().into(),
                        pending: m.status == MemberStatus::Active
                            && m.epochs.is_empty()
                            && m.role != Role::Owner,
                        unverified: m.status == MemberStatus::Active && !verified,
                        me: Some(m.device) == me,
                    }
                })
                .collect(),
            sync: SyncState {
                // A lapse outranks the sync word: nothing goes out until a
                // code lands (`team_pump`), whatever the last pull said.
                state: if self.team.lapsed { "lapsed" } else { self.team.sync_word }.into(),
                drafts: s.outbox.len(),
                synced_at_ms: self.team.synced_at_ms,
                detail: (self.team.sync_word == "error").then(|| self.team.error.clone()).flatten(),
            },
            invite: s.invites.last().map(|i| i.code.clone()),
            owner_name: s.owner_name.clone(),
            notes_withheld: s.notes_withheld,
            edited_elsewhere: s
                .published
                .iter()
                .filter(|(_, p)| p.kind == "ticket" || p.kind == "note")
                .filter_map(|(k, p)| {
                    let by = p.by.clone()?;
                    let id = ulid::Ulid::from(ObjectId::parse(k)?);
                    Some((id.to_string(), by))
                })
                .collect(),
            link_code: self.team_link_code(),
            pending_links: self.team_pending_link_rows(),
            link_sas: s.link_sas.clone(),
            seat_devices: self.team_seat_device_rows(),
            remote_runs: self.seat_remote_runs(),
            hands_elsewhere: self
                .board
                .tickets
                .iter()
                .filter(|t| !t.open_hands.is_empty() && !self.holds_hand_ticket(t.id))
                .map(|t| t.id.to_string())
                .collect(),
        });
        let boards = self
            .team
            .boards
            .iter()
            .map(|b| TeamBoardSummary {
                board: b.board.to_hex(),
                role: b.role.word().into(),
                owner_name: b.owner_name.clone(),
                root: Paths::board_root_for(&b.board.to_hex()).ok().filter(|r| r.is_dir()),
                title: self
                    .team
                    .state
                    .as_ref()
                    .filter(|s| s.board == b.board.to_hex())
                    .and_then(|s| s.title.clone()),
            })
            .collect();
        TeamInfo {
            device,
            board,
            boards,
            busy: if self.team.sign_in.is_some() { Some("signing in") } else { self.team.busy }
                .map(str::to_owned),
            error: self.team.error.clone(),
            code_required: self.team.code_required,
            lapsed: self.team.lapsed,
            granted: self.team.granted,
        }
    }

    // ---- the person's commands --------------------------------------------

    pub(super) fn team_sign_in(
        &mut self,
        relay: String,
        display_name: String,
        code: Option<String>,
    ) -> Response {
        if self.team.sign_in.is_some() || self.team.inflight.contains(&Tag::Redeem) {
            return err("a relay account change is in progress");
        }
        let Some(endpoint) = RelayEndpoint::parse(&relay) else {
            return err("relay is host[:port], then a space and the pin for a self-hosted relay");
        };
        let name = mesimon_core::text::scrub_text(display_name.trim());
        if name.is_empty() || name.chars().count() > 64 {
            return err("a display name is one to sixty-four characters");
        }
        let code = match code.as_deref().map(clean_code) {
            Some(Err(message)) => return err(message),
            Some(Ok(code)) => Some(code),
            None => None,
        };
        let (lock, saved) = match team_device_for_update() {
            Ok(update) => update,
            Err(e) => return err(e.to_string()),
        };
        let saved = saved.filter(|d| d.credential.is_some());
        // The command may arrive before this daemon's next device check.
        if !self.team.signed_in() {
            if let Some(device) = saved {
                self.team_attach_device(device, false);
                self.broadcast();
                return Response::Ok;
            }
        }
        // Keep the keys across sign-ins to the same relay: the boards this
        // device belongs to stay reachable. A new relay is a new identity.
        let device = match saved.filter(|d| d.relay == endpoint) {
            Some(d) => DeviceFile { display_name: name, ..d },
            None => DeviceFile::fresh(name, endpoint),
        };
        let Some(keys) = device.keys() else { return err("could not derive device keys") };
        let request = Request::Register {
            display_name: device.display_name.clone(),
            public: keys.public(),
            code: code.clone(),
        };
        let job = Job::SignIn {
            endpoint: device.relay.clone(),
            credential: device.credential.clone(),
            request,
        };
        if self.team.jobs.send(job).is_err() {
            return err("the relay worker is unavailable");
        }
        self.team.sign_in = Some(PendingSignIn { lock, device, code });
        self.team.error = None;
        self.team.code_required = false;
        Response::Ok
    }

    /// An access code on the signed-in device (T-515). The code is kept in
    /// the device file so a lapse can renew by itself once.
    pub(super) fn team_redeem(&mut self, code: String) -> Response {
        let Some(device) = self.team.device.as_ref().filter(|d| d.credential.is_some()) else {
            return err("sign in to the relay first");
        };
        if self.team.inflight.contains(&Tag::Redeem) {
            return err("a license key is already being redeemed");
        }
        let code = match clean_code(&code) {
            Ok(code) => code,
            Err(message) => return err(message),
        };
        let (lock, saved) = match team_device_for_update() {
            Ok(update) => update,
            Err(e) => return err(e.to_string()),
        };
        let Some(saved) = saved.filter(|d| d.same_identity(device)) else {
            return err("the saved relay identity changed");
        };
        self.team.set_device(Some(saved));
        self.team_begin_redeem(lock, code);
        Response::Ok
    }

    fn team_begin_redeem(&mut self, lock: DeviceLock, code: String) {
        self.team.redeem = Some((lock, code.clone()));
        self.team.error = None;
        self.team.granted = false;
        self.team.busy = Some("redeeming");
        self.team.call(Tag::Redeem, Request::Redeem { code });
    }

    /// A write came back `GrantLapsed`, or the relay refused the phone's
    /// mail for this Mac's lapse (`control::LAPSED`, T-522).
    pub(super) fn team_on_lapse(&mut self) {
        self.team.on_lapse(now_secs());
    }

    /// A person's request the relay refused, said; a lapsed grant also
    /// renews once by itself.
    fn team_refused(&mut self, what: &str, code: ErrorCode) {
        self.team.fail(what, code);
        if code == ErrorCode::GrantLapsed {
            self.team_on_lapse();
        }
    }

    pub(super) fn team_sign_out(&mut self) -> Response {
        let (lock, saved) = match team_device_for_update() {
            Ok(update) => update,
            Err(e) => return err(e.to_string()),
        };
        if let Some(saved) = saved {
            if self.team.device.as_ref().is_none_or(|d| !d.same_identity(&saved)) {
                return err("the saved relay identity changed");
            }
            if let Err(e) = lock.remove() {
                return err(format!("could not remove the identity: {e}"));
            }
        }
        // This computer's place in its seat goes with it (C2), once the local
        // sign-out can no longer be refused, and best effort: it completes
        // here whatever the relay answers, or if it answers nothing. The
        // executor still carries this credential.
        if let Some(device) = self.seat_me().filter(|_| self.team.signed_in()) {
            self.team.call(Tag::ReleaseSelf, Request::ReleaseSeatDevice { device });
        }
        self.team.set_device(None);
        self.team.boards.clear();
        self.team.error = None;
        self.team.busy = None;
        self.team.grant_until = None;
        self.broadcast();
        Response::Ok
    }

    pub(super) fn team_share(&mut self, notes: bool) -> Response {
        if !self.team_sharing() {
            return err(TEAMS_OFF);
        }
        if !self.team.signed_in() {
            return err("sign in to the relay first");
        }
        if self.team.state.is_some() {
            return err("this board is already shared");
        }
        if self.columns_barred {
            return err(self.barred_message("columns"));
        }
        self.team.share_notes = notes;
        self.team.error = None;
        self.team.busy = Some("sharing");
        self.team.call(Tag::Share, Request::CreateBoard);
        Response::Ok
    }

    pub(super) fn team_unshare(&mut self) -> Response {
        let Some(board) = self.team.board() else { return err("this board is not shared") };
        if !self.team.state.as_ref().is_some_and(TeamState::is_owner) {
            return err("only the owner can stop sharing; leave the board instead");
        }
        self.team.busy = Some("unsharing");
        self.team.call(Tag::Unshare, Request::Unshare { board });
        Response::Ok
    }

    pub(super) fn team_mint_invite(&mut self, role: String) -> Response {
        let Some(board) = self.team.board() else { return err("share the board first") };
        let Some(role) = Role::parse(&role).filter(|r| *r != Role::Owner) else {
            return err("an invite is for a contributor or a viewer");
        };
        if !self.team.state.as_ref().is_some_and(TeamState::is_owner) {
            return err("only the owner can invite");
        }
        let Some(keys) = self.team.device.as_ref().and_then(|d| d.keys()) else {
            return err("sign in first");
        };
        let code = InviteCode::mint(&keys.public());
        self.team.minting = Some((code.clone(), role));
        self.team.busy = Some("inviting");
        self.team.call(
            Tag::Invite,
            Request::MintInvite { board, role, secret_hash: code.secret_hash() },
        );
        Response::Ok
    }

    pub(super) fn team_revoke(&mut self, device: String) -> Response {
        let Some(board) = self.team.board() else { return err("this board is not shared") };
        let Some(device) = DeviceId::parse(&device) else { return err("no such member") };
        if !self.team.state.as_ref().is_some_and(TeamState::is_owner) {
            return err("only the owner can remove a member");
        }
        let me = self.team.device.as_ref().and_then(|d| d.keys());
        let state = self.team.state.as_mut().expect("checked board");
        if state.verified_owner.as_deref() == Some(device.to_hex().as_str())
            || me.as_ref().is_some_and(|k| k.id() == device)
        {
            return err("the owner cannot remove itself");
        }
        // Another of the person's computers (T-1612): a signed revocation
        // naming the epoch the rotation after it mints, so every member
        // can check the seat no longer holds it. A lost Mac's browsers are
        // withdrawn from its Remote Control board first (T-1627), owed
        // until the relay acknowledges each.
        if state.is_seat_owner(&device) {
            let Some(keys) = me else { return err("sign in first") };
            if !self.control_withdraw_host(device) {
                return err("could not save the browser withdrawals; retry removing the computer");
            }
            let state = self.team.state.as_mut().expect("checked board");
            if !seat::revoke_seat_owner(state, &keys, board, device) {
                return err("the owner cannot remove itself");
            }
            self.team.vault_owed = true;
        }
        let state = self.team.state.as_mut().expect("checked board");
        state.owed_revokes.insert(device.to_hex());
        if let Some(member) = state.verified_members.get_mut(&device.to_hex()) {
            member.active = false;
        }
        // Re-publish the current content under the owner's signature so a
        // later joiner can read work whose original author is now removed.
        // Keep revisions: only the projection digests need refreshing.
        for published in state.published.values_mut() {
            published.digest.clear();
        }
        self.team.note_revs.clear();
        if !self.team_save() {
            return err("could not save member removal; retry removing the member");
        }
        self.team_after_broadcast();
        self.team.busy = Some("removing");
        self.team_note_seat_suspects(BTreeSet::new());
        self.team_drain_revokes();
        // The seat's computers moved (T-1665, Carbon R3).
        self.control_seat_reevaluate();
        Response::Ok
    }

    pub(super) fn team_join(&mut self, code: String) -> Response {
        if !self.team_sharing() {
            return err(TEAMS_OFF);
        }
        if !self.team.signed_in() {
            return err("sign in to the relay first");
        }
        let Ok(code) = InviteCode::parse(&code) else {
            return err("an invite code is 32 letters and digits, in groups of four");
        };
        let Some(keys) = self.team.device.as_ref().and_then(|d| d.keys()) else {
            return err("sign in first");
        };
        let proof = code.proof(&keys.public());
        let secret = *code.secret();
        self.team.joining = Some(code);
        self.team.error = None;
        self.team.busy = Some("joining");
        self.team.call(Tag::Join, Request::Join { secret, proof });
        Response::Ok
    }

    pub(super) fn team_leave(&mut self) -> Response {
        let Some(board) = self.team.board() else { return err("this board is not shared") };
        // A claimed link no one confirmed (declined, mismatched, expired, or
        // lost to a restart) leaves as a member does.
        if self.team.state.as_ref().is_some_and(|s| s.is_owner() && s.link_sas.is_none()) {
            return err("the owner cannot leave; stop sharing instead");
        }
        self.team.busy = Some("leaving");
        self.team.call(Tag::Leave, Request::Leave { board });
        Response::Ok
    }

    pub(super) fn team_refresh(&mut self) -> Response {
        if !self.team.signed_in() {
            return err("sign in to the relay first");
        }
        self.team.call(Tag::Boards, Request::Boards);
        self.team.want_members = true;
        Response::Ok
    }

    // ---- the wheel ----------------------------------------------------------

    pub(super) fn team_tick(&mut self) {
        // First, whatever the seat's state (T-1631): signed out, unshared,
        // backing off or offline, a ticket a failed rename left aside lands
        // as soon as its key is free here.
        self.team_land_stranded();
        if self.ticks.is_multiple_of(DEVICE_CHECK_EVERY) {
            self.team_restamp();
        }
        if self.team.sign_in.is_some() {
            return;
        }
        if !self.team.signed_in() && self.ticks.is_multiple_of(DEVICE_CHECK_EVERY) {
            if let Ok(Some(device)) = Paths::team_device_file().and_then(|p| DeviceFile::load(&p)) {
                if device.credential.is_some() {
                    self.team_attach_device(device, false);
                    self.broadcast();
                }
            }
        }
        if !self.team.signed_in() || self.ticks < self.team.backoff_until {
            return;
        }
        self.team.grant_tick(self.ticks, now_secs());
        let Some(board) = self.team.board() else { return };
        // What the relay serves, asked again after a failed handshake
        // (T-1627): an attachment-bearing note waits on the answer.
        if self.team.caps.is_none() && self.ticks.is_multiple_of(pull_every()) {
            self.team.call(Tag::Capabilities, Request::TeamCapabilities);
        }
        // Board sharing off (`team::enabled`): a board shared or joined
        // earlier is not synced, so nothing is asked of the relay about it
        // and nothing it answers is applied. Unshare and leave still work.
        if !self.team_sharing() {
            self.team.sync_word = "offline";
            return;
        }
        if self.team.state.as_ref().is_some_and(|s| s.needs_rejoin) {
            self.team.sync_word = "error";
            self.team.error = Some("leave this board and rejoin with a fresh invitation".into());
            return;
        }
        let ticks = self.ticks;
        // A join in progress is a conversation, not a heartbeat: the joiner
        // has no key yet and asks after one at every pull, and an owner with
        // an invite out looks for the joiner just as often.
        let pull_due = ticks.saturating_sub(self.team.last_pull) >= pull_every();
        if pull_due {
            self.team_retry_pending();
            if let Some(state) = &self.team.state {
                if state.current_epoch().is_none() {
                    self.team.want_members = true;
                    self.team.want_keys = true;
                } else if state.is_owner()
                    && (!state.invites.is_empty() || self.team.grant.is_some())
                {
                    self.team.want_members = true;
                }
            }
            self.team_seat_tick();
            self.team_drain_revokes();
            self.team_drain_control_revokes();
        }
        if self.team.want_keys && !self.team.inflight.contains(&Tag::MyKeys) {
            self.team.want_keys = false;
            self.team.call(Tag::MyKeys, Request::MyKeys { board });
        }
        if (self.team.want_members || ticks.saturating_sub(self.team.last_members) >= MEMBERS_EVERY)
            && !self.team.inflight.contains(&Tag::Members)
        {
            self.team.want_members = false;
            self.team.last_members = ticks;
            self.team.call(Tag::Members, Request::Members { board });
        }
        // A claimed link reads nothing before its first key: the relay
        // withholds the seat plane from a pending claimer, and a cursor moved
        // past it would never serve it again.
        let unkeyed_claim = self
            .team
            .state
            .as_ref()
            .is_some_and(|s| s.link_sas.is_some() && s.current_epoch().is_none());
        if pull_due
            && !unkeyed_claim
            && !self.team.inflight.contains(&Tag::Head)
            && !self.team.inflight.contains(&Tag::Sync)
        {
            // A rewind whose save failed at startup is decided again on each
            // pull until it lands (T-1772): a no-op once nothing is due.
            self.team_reread_skipped();
            self.team.last_pull = ticks;
            self.team.call(Tag::Head, Request::Head { board });
        }
        self.team_keys_tick();
        if pull_due {
            self.team_seat_outgoing();
        }
        self.team_pump();
        if self.team.state_dirty {
            self.team_save();
        }
    }

    /// Send the next queued edit, if nothing is in flight and the key for
    /// the current epoch is in hand.
    fn team_pump(&mut self) {
        if self.team.sign_in.is_some()
            || self.team.put_inflight().is_some()
            || self.team.lapsed
            || self.team.sync_word == "frozen"
            || self.team.sync_word == "gone"
        {
            return;
        }
        if self.team.state_dirty && !self.team_save() {
            return;
        }
        let Some(keys) = self.team.device.as_ref().and_then(|d| d.keys()) else { return };
        let Some(state) = self.team.state.as_mut() else { return };
        let Some(board) = state.board_id() else { return };
        if state.needs_rejoin
            || !state
                .verified_members
                .get(&keys.id().to_hex())
                .is_some_and(|p| p.active && p.public == keys.public() && p.role.may_write())
        {
            return;
        }
        let Some(epoch) = state.current_epoch() else {
            self.team.want_keys = true;
            return;
        };
        let Some(board_key) = state.key(epoch) else { return };
        // A seat-plane edit waits in the outbox until this epoch's seat key
        // is in hand, and is sealed under it, never the board key (S4).
        let seat_key = state.seat_key(epoch);
        let Some(at) = state.outbox.iter().position(|o| {
            seat_key.is_some() || !ObjectId::parse(&o.object).is_some_and(|id| id.is_seat_plane())
        }) else {
            return;
        };
        let object = state.outbox[at].object.clone();
        let key = match (&seat_key, ObjectId::parse(&object)) {
            (Some(seat), Some(id)) if id.is_seat_plane() => seat.as_record_key(),
            _ => board_key,
        };
        let expected = state.cas_revision(&object);
        let entry = &mut state.outbox[at];
        // Expected is read now, not when queued: a pull in between may have
        // moved the object on, and the retry must name the revision it saw.
        entry.expected = expected;
        let Some(object) = ObjectId::parse(&entry.object) else {
            state.outbox.remove(at);
            return;
        };
        let Some(operation) = OperationId::parse(&entry.operation) else {
            state.outbox.remove(at);
            return;
        };
        let Some(revision) = entry.expected.unwrap_or(0).checked_add(1) else {
            self.team.error = Some("this object's revision cannot advance".into());
            return;
        };
        let scope = RecordScope { board, object, revision };
        let plaintext = serde_json::to_vec(&entry.body).unwrap_or_default();
        let record = match crypto::seal(&key, epoch, scope, &keys, &plaintext) {
            Ok(record) => record,
            Err(e) => {
                self.team.error = Some(format!("could not seal an edit: {e}"));
                state.outbox.remove(at);
                return;
            }
        };
        let expected = entry.expected;
        let tag = Tag::Put(entry.operation.clone());
        self.team.call(tag, Request::Put { board, operation, object, expected, record });
    }

    // ---- results ------------------------------------------------------------

    fn team_finish_sign_in(&mut self, result: Result<Wire, ErrorCode>) {
        let Some(PendingSignIn { lock, mut device, code }) = self.team.sign_in.take() else {
            return;
        };
        let registered = match result {
            Ok(Wire::Registered { credential, .. }) => {
                device.credential = Some(credential);
                device.access_code = code.clone().or(device.access_code);
                true
            }
            // The relay already knows this key. Keep its credential and
            // send any newly entered license key over the authenticated road.
            Err(ErrorCode::Denied) if device.credential.is_some() => false,
            Err(ErrorCode::Unavailable) => {
                self.team.error = Some("the relay did not answer".into());
                return;
            }
            Err(code) => {
                self.team.code_required = code == ErrorCode::CodeRequired;
                self.team.error = Some(format!("signing in: {code}"));
                return;
            }
            Ok(other) => {
                self.team.error =
                    Some(format!("unexpected relay answer to sign-in: {}", other.word()));
                return;
            }
        };
        if let Err(e) = lock.save(&device) {
            self.team.error = Some(format!("could not save the identity: {e}"));
            return;
        }
        if registered
            || self.team.device.as_ref().is_none_or(|current| !current.same_identity(&device))
        {
            self.team_attach_device(device, registered && code.is_some());
        } else {
            self.team.set_device(Some(device));
        }
        if !registered {
            if let Some(code) = code {
                self.team_begin_redeem(lock, code);
            }
        }
    }

    pub(super) fn on_team(&mut self, done: Done) {
        let Done { tag, result } = done;
        self.team.inflight.remove(&tag);
        if tag == Tag::ReleaseSelf {
            return;
        }
        let redeem = if tag == Tag::Redeem { self.team.redeem.take() } else { None };
        if tag != Tag::SignIn && matches!(&result, Err(ErrorCode::Unavailable)) {
            // A renewal by itself the relay did not answer (it, or the
            // provider behind it, stumbled) was not a try: the next one
            // waits out `RENEW_AGAIN`, not a person.
            if tag == Tag::Redeem && redeem.is_none() {
                self.team.renewal_tried = false;
            }
            // The seat vault's put did not land: its candidate is dropped
            // and the heal asks again on a later pull (S4). A claim goes
            // with it; a confirmation is saved and is asked again (A6).
            if matches!(tag, Tag::Vault(_)) {
                self.team.vault = None;
            }
            if matches!(tag, Tag::ClaimLink) {
                self.team.claim = None;
            }
            self.team.sync_word = "offline";
            self.team.backoff_until = self.ticks + OFFLINE_BACKOFF;
            if self.team.busy.is_some() {
                self.team.busy = None;
                self.team.error = Some("the relay did not answer".into());
            }
            self.broadcast();
            return;
        }
        // A board's own answer that lands after the board was left or
        // unshared here speaks of nothing this daemon holds any more.
        if self.team.state.is_none()
            && matches!(
                tag,
                Tag::Head
                    | Tag::Sync
                    | Tag::Members
                    | Tag::MyKeys
                    | Tag::Put(_)
                    | Tag::Vault(_)
                    | Tag::Rotate
                    | Tag::Keys
                    | Tag::ConfirmLink(_)
                    | Tag::MintLink
            )
        {
            self.broadcast();
            return;
        }
        match (tag, result) {
            (Tag::SignIn, result) => self.team_finish_sign_in(result),
            (Tag::Redeem, Ok(Wire::Ok)) => {
                let mut save = Ok(());
                if let (Some((lock, code)), Some(device)) = (redeem, self.team.device()) {
                    let updated = DeviceFile { access_code: Some(code), ..device.clone() };
                    save = lock.save(&updated).map(|()| self.team.set_device(Some(updated)));
                }
                self.team.redeemed(self.ticks);
                if let Err(e) = save {
                    self.team.error = Some(format!("could not save the license key: {e}"));
                }
                // The edits that waited go again.
                self.team_after_broadcast();
            }
            (Tag::Redeem, Err(code)) => {
                // A code a person typed reads as its own failure; a renewal
                // by itself as the lapse it was trying to end, or — tried in
                // the grant's last day, before any refusal — as a renewal.
                if redeem.is_some() {
                    self.team.fail("redeeming", code);
                } else if self.team.lapsed {
                    self.team.error = Some(format!("{}", ErrorCode::GrantLapsed));
                } else {
                    self.team.error = Some(format!("renewing: {code}"));
                }
            }
            (Tag::Grant, Ok(Wire::Grant { until })) => self.team.grant_until = Some(until),
            // A relay from before cannot say; a refusal still renews.
            (Tag::Grant, Err(_)) => {}
            (Tag::Share, Ok(Wire::BoardCreated { board })) => self.team_on_shared(board),
            (Tag::Share, Err(code)) => self.team_refused("sharing", code),
            (Tag::Keys, Ok(_)) => {
                self.team.sync_word = "synced";
                self.team.want_members = true;
            }
            // Another handout reached the member first (the relay never
            // overwrites a key): read the members again, nothing failed.
            (Tag::Keys, Err(ErrorCode::StaleRevision)) => self.team.want_members = true,
            (Tag::Keys, Err(code)) => {
                self.team.want_members = true;
                self.team.fail("handing out keys", code);
            }
            (Tag::Rotate, result) => self.team_on_rotated(result),
            (Tag::Capabilities, result) => self.team_on_capabilities(result),
            (Tag::MintLink, result) => self.team_on_link_minted(result),
            (Tag::ClaimLink, Ok(Wire::Linked { board, granter, granter_tag })) => {
                self.team_on_linked(board, granter, granter_tag)
            }
            (Tag::ClaimLink, Err(code)) => {
                self.team.claim = None;
                self.team.fail("linking", code);
            }
            (Tag::ConfirmLink(device), result) => self.team_on_link_confirmed(&device, result),
            (Tag::SeatDevices, Ok(Wire::SeatDevices { devices, .. })) => {
                self.team.seat_devices = devices;
                self.team_revoke_released_owners();
            }
            (Tag::SeatDevices, Err(_)) => {}
            (Tag::ReleaseSeatDevice, Ok(_)) => {
                self.team.busy = None;
                self.team.want_members = true;
                self.team.call(Tag::SeatDevices, Request::SeatDevices);
            }
            (Tag::ReleaseSeatDevice, Err(code)) => self.team.fail("releasing", code),
            // Answered above, before anything reads it.
            (Tag::ReleaseSelf, _) => {}
            (Tag::RevokeControlPeer(board, browser), result) => {
                self.team_on_control_revoke(board, browser, result)
            }
            (Tag::Vault(operation), result) => self.team_on_vault(&operation, result),
            (Tag::Invite, Ok(Wire::InviteMinted { invite, .. })) => {
                if let (Some((code, role)), Some(state)) =
                    (self.team.minting.take(), self.team.state.as_mut())
                {
                    state.invites.push(PendingInvite {
                        invite: invite.to_hex(),
                        secret: mesimon_team::hex::encode(code.secret()),
                        role: role.word().into(),
                        code: code.encode(),
                    });
                    self.team.state_dirty = true;
                }
                self.team.busy = None;
            }
            (Tag::Invite, Err(code)) => {
                self.team.minting = None;
                self.team_refused("inviting", code);
            }
            (Tag::Join, Ok(Wire::Joined { board, role, owner })) => {
                self.team_on_joined(board, role, owner)
            }
            (Tag::Join, Err(code)) => {
                self.team.joining = None;
                self.team_refused("joining", code);
            }
            (Tag::Revoke(id), result) => self.team_on_revoked(id, result),
            // A board the relay no longer holds this computer on is left all
            // the same: nothing keeps a wedged claim's state.
            (Tag::Unshare, Ok(_)) | (Tag::Leave, Ok(_) | Err(ErrorCode::NotFound)) => {
                let _ = std::fs::remove_file(self.paths.team_file());
                self.team.state = None;
                // The old seat's computers are not the next one's (T-1665,
                // Carbon review B1).
                self.control_seat_forget_board();
                self.team.upload = None;
                self.team.manifests.clear();
                self.team.unsendable.clear();
                self.team.key_spawns.clear();
                self.team.promoted.clear();
                self.team.pending_links.clear();
                self.team.grant = None;
                self.team.vault = None;
                self.team_link_notice();
                self.team.busy = None;
                self.team.sync_word = "offline";
                self.team.call(Tag::Boards, Request::Boards);
            }
            (Tag::Unshare, Err(code)) => self.team.fail("unsharing", code),
            (Tag::Leave, Err(code)) => self.team.fail("leaving", code),
            (Tag::Boards, Ok(Wire::Boards { boards })) => self.team.boards = boards,
            (Tag::Boards, Err(code)) => self.team.error = Some(format!("listing boards: {code}")),
            (Tag::Members, Ok(Wire::Members { members })) => self.team_on_members(members),
            (Tag::Members, Err(ErrorCode::NotFound)) => self.team_gone(),
            (Tag::Members, Err(_)) => {}
            (Tag::Head, Ok(Wire::Head { head })) => {
                self.team.head_seq = Some(head.seq);
                let Some(state) = self.team.state.as_ref() else { return };
                let board = state.board_id();
                self.team.synced_at_ms = Some(now_ms());
                if head.rotation_required && !state.is_owner() {
                    self.team.sync_word = "frozen";
                } else if self.team.sync_word != "syncing" {
                    self.team.sync_word = "synced";
                }
                // The owner heals a pending rotation whenever it sees one: a
                // removal whose rotation failed, or one asked from elsewhere.
                if head.rotation_required
                    && state.is_owner()
                    && !self.team.inflight.contains(&Tag::Rotate)
                {
                    self.team.rotate_after_members = true;
                    self.team.want_members = true;
                }
                if state.current_epoch().is_none_or(|e| head.epoch > e) {
                    self.team.want_keys = true;
                }
                self.team.columns_head = None;
                if let Some(board) = board.filter(|_| !self.team.inflight.contains(&Tag::Sync)) {
                    if head.seq <= state.cursor {
                        if head.seq == state.cursor && head.seq > 0 {
                            self.team.columns_head = Some((board, head.seq));
                        }
                        self.team_retry_pending();
                    }
                    // A retained directory can promote this computer and reset its
                    // cursor. Decide whether the read is complete after that retry.
                    let Some(state) = self.team.state.as_ref() else { return };
                    if head.seq > state.cursor {
                        self.team.columns_head = None;
                        self.team.sync_word = "syncing";
                        let after = state.cursor;
                        self.team.call(
                            Tag::Sync,
                            Request::Sync { board, after, limit: MAX_SYNC_RECORDS },
                        );
                    } else if head.seq == state.cursor {
                        self.team_finish_catch_up();
                    }
                }
            }
            (Tag::Head, Err(ErrorCode::NotFound)) => self.team_gone(),
            (Tag::Head, Err(code)) => {
                self.team.sync_word = "error";
                self.team.error = Some(format!("relay: {code}"));
            }
            (Tag::Sync, Ok(Wire::Records { records, next, more })) => {
                self.team.retention_full = false;
                self.team.in_page = true;
                self.team.columns_head = None;
                for record in records {
                    self.team_apply(record);
                }
                // Only the retry at the end of the last page may conclude
                // that a missing destination has gone from the shared board.
                if next > 0 && !more && !self.team.resync && !self.team.retention_full {
                    self.team.columns_head = self.team.board().map(|board| (board, next));
                }
                self.team_retry_pending();
                self.team.in_page = false;
                // A promotion in this page: the cursor stays at the first
                // record and the read starts again, never finishing here.
                let resync = std::mem::take(&mut self.team.resync);
                // Retained encrypted records and the cursor are one write.
                // Later pages can supply their keys, author directory or parent.
                let saved = if resync { self.team_save() } else { self.team_save_cursor(next) };
                if resync || !saved {
                    self.team.columns_head = None;
                }
                if saved && (more || resync) {
                    if let (Some(board), Some(after)) =
                        (self.team.board(), self.team.state.as_ref().map(|s| s.cursor))
                    {
                        self.team.call(
                            Tag::Sync,
                            Request::Sync { board, after, limit: MAX_SYNC_RECORDS },
                        );
                    }
                } else if saved {
                    self.team.sync_word = "synced";
                    // A linked computer's first full read: its board opens now.
                    self.team_finish_catch_up();
                }
                self.persist_and_notify();
            }
            (Tag::Sync, Err(ErrorCode::NotFound)) => self.team_gone(),
            (Tag::Sync, Err(code)) => {
                self.team.sync_word = "error";
                self.team.error = Some(format!("relay: {code}"));
            }
            (Tag::MyKeys, Ok(Wire::Keys { wrapped })) => self.team_on_keys(wrapped),
            (Tag::MyKeys, Err(_)) => {}
            (Tag::Put(operation), result) => self.team_on_put(&operation, result),
            (tag, Ok(other)) => {
                self.team.error =
                    Some(format!("unexpected relay answer to {tag:?}: {}", other.word()));
            }
        }
        if self.team.state_dirty {
            self.team_save();
        }
        self.broadcast();
    }

    fn team_gone(&mut self) {
        self.team.sync_word = "gone";
        self.team.error = Some("the owner stopped sharing this board".into());
    }

    fn team_on_shared(&mut self, board: BoardId) {
        let name = self.team.device.as_ref().map(|d| d.display_name.clone()).unwrap_or_default();
        let mut state = TeamState::new(board, Role::Owner, false, name);
        let Some(keys) = self.team.device.as_ref().and_then(|d| d.keys()) else { return };
        state.pin_owner(keys.public(), state.owner_name.clone());
        state.genesis_owner = Some(keys.id().to_hex());
        let key = BoardKey::generate();
        state.add_key(0, &key);
        state.title = Some(self.board_title());
        state.notes_withheld = !self.team.share_notes;
        self.team.state = Some(state);
        self.team.note_revs.clear();
        if !self.team_save() {
            return;
        }
        // A new seat copy: nothing an old one said of its computers holds.
        self.control_seat_forget_board();
        if let Some(keys) = self.team.device.as_ref().and_then(|d| d.keys()) {
            let wrapped = vec![crypto::wrap(&key, 0, board, &keys, &keys.public())];
            self.team.call(Tag::Keys, Request::PutKeys { board, epoch: 0, wrapped });
        }
        self.team.busy = None;
        self.team.sync_word = "syncing";
        self.team.want_members = true;
        // The board's tickets go out numbered, its counter with them (B5).
        self.team_number_solo();
        self.team_after_broadcast();
        self.team.call(Tag::Boards, Request::Boards);
    }

    fn team_on_joined(&mut self, board: BoardId, role: Role, owner: Member) {
        let Some(code) = self.team.joining.take() else { return };
        if role == Role::Owner
            || owner.device != owner.public.id()
            || !code.names_owner(&owner.public)
        {
            self.team.busy = None;
            self.team.error =
                Some("the relay named an owner the invite code does not vouch for".into());
            self.team.call(Tag::Leave, Request::Leave { board });
            return;
        }
        let result = (|| -> Result<PathBuf> {
            let root = Paths::board_root_for(&board.to_hex())?;
            crate::paths::own_private_dir(&root)?;
            let paths = Paths::for_repo(&root)?;
            paths.ensure_dirs()?;
            let mut state = TeamState::new(board, role, true, owner.display_name.clone());
            state.pin_owner(owner.public, owner.display_name.clone());
            state.members = vec![owner];
            state.save(&paths.team_file())?;
            Ok(root)
        })();
        match result {
            Ok(_) => {
                self.team.busy = None;
                self.team.call(Tag::Boards, Request::Boards);
            }
            Err(e) => {
                self.team.busy = None;
                self.team.error = Some(format!("joined, but could not create the board root: {e}"));
            }
        }
    }

    /// The owner chooses recipients from durable verified authority. The
    /// transport roster may only restrict where those keys can be delivered.
    ///
    /// A3: the next epoch's board key is staged in `pending_board_key`, never
    /// `keys`, until the relay accepts its `PutKeys`; a sibling owner that
    /// rotated first wins, and this one pulls its key instead. S4: the seat
    /// key of that epoch is staged beside it, a candidate for the vault.
    fn team_rotate(&mut self) {
        if !self.team_save() {
            return;
        }
        let Some(keys) = self.team.device.as_ref().and_then(|d| d.keys()) else { return };
        let Some(state) = self.team.state.as_mut() else { return };
        if !state.is_owner() || !state.is_seat_owner(&keys.id()) {
            return;
        }
        let Some(board) = state.board_id() else { return };
        let Some(next) = state.current_epoch().and_then(|e| e.checked_add(1)) else { return };
        let (epoch, key) = match state.pending_board_key().filter(|(e, _)| *e == next) {
            Some(staged) => staged,
            None => {
                let key = BoardKey::generate();
                state.pending_board_key = Some((next, mesimon_team::hex::encode(key.bytes())));
                let seat = crypto::SeatKey::generate();
                state.pending_seat_key = Some((next, mesimon_team::hex::encode(seat.bytes())));
                (next, key)
            }
        };
        if !self.team_save() {
            return;
        }
        let state = self.team.state.as_ref().expect("sharing state");
        let wrapped = state
            .verified_members
            .values()
            .filter(|p| {
                p.active
                    && (p.public == keys.public()
                        || state.members.iter().any(|m| {
                            m.device == p.public.id()
                                && m.public == p.public
                                && m.status == MemberStatus::Active
                        }))
            })
            .map(|p| crypto::wrap(&key, epoch, board, &keys, &p.public))
            .collect();
        self.team.want_members = true;
        self.team.call(Tag::Rotate, Request::PutKeys { board, epoch, wrapped });
    }

    /// The relay answered a rotation's `PutKeys`. Accepted: the staged key
    /// is the epoch's. Refused: a sibling owner rotated first (A3), so the
    /// staged keys are dropped and the winner's comes by `MyKeys`.
    fn team_on_rotated(&mut self, result: Result<Wire, ErrorCode>) {
        let Some(state) = self.team.state.as_mut() else { return };
        match result {
            Ok(_) => {
                if let Some((epoch, key)) = state.pending_board_key() {
                    state.add_key(epoch, &key);
                }
                state.pending_board_key = None;
                self.team.state_dirty = true;
                self.team.vault_owed = true;
                if self.team.busy == Some("removing") {
                    self.team.busy = None;
                }
                self.team.sync_word = "synced";
                // The directory and the content go again under the new epoch.
                self.team_after_broadcast();
            }
            Err(code) => {
                state.pending_board_key = None;
                state.pending_seat_key = None;
                self.team.state_dirty = true;
                self.team.want_keys = true;
                self.team.fail("rotating the board key", code);
            }
        }
        self.team.want_members = true;
    }

    fn team_on_members(&mut self, members: Vec<Member>) {
        if !self.team_sharing() {
            return;
        }
        self.team_accept_members(members);
    }

    /// The feature-gated receiver's state transition, also exercised without
    /// changing process-global environment in unit tests.
    fn team_accept_members(&mut self, members: Vec<Member>) {
        let Some(keys) = self.team.device.as_ref().and_then(|d| d.keys()) else { return };
        let Some(state) = self.team.state.as_mut() else { return };
        if state.needs_rejoin {
            return;
        }
        let Some(board) = state.board_id() else { return };
        let owner = state.is_owner() && state.is_seat_owner(&keys.id());
        let mut accepted = Vec::new();
        let mut seen = HashSet::new();
        for mut m in members {
            // A name the relay carries is a person's words (T-1627).
            let name = mesimon_core::text::scrub_cells(&m.display_name, false);
            m.display_name = mesimon_core::text::cap_bytes(&name, 64).to_owned();
            let id = m.device.to_hex();
            if m.device != m.public.id()
                || !seen.insert(m.device)
                || state.verified_members.get(&id).is_some_and(|p| p.public != m.public)
            {
                self.feed.board_outcome(
                    "relay",
                    "team_member_identity",
                    None,
                    &format!("ignored inconsistent identity {id}"),
                );
                continue;
            }
            if owner
                && m.status == MemberStatus::Active
                && !state.verified_members.get(&id).is_some_and(|p| p.active)
            {
                if let Some(at) = state.invites.iter().position(|i| {
                    InviteCode::parse(&i.code).is_ok_and(|c| {
                        m.proof.is_some_and(|proof| c.verifies_proof(&m.public, &proof))
                    })
                }) {
                    let invite = state.invites.remove(at);
                    if let Some(role @ (Role::Contributor | Role::Viewer)) =
                        Role::parse(&invite.role)
                    {
                        state.verified_members.insert(
                            id,
                            VerifiedMember {
                                public: m.public,
                                role,
                                active: true,
                                display_name: m.display_name.clone(),
                            },
                        );
                    }
                }
            }
            accepted.push(m);
        }
        state.members = accepted;
        self.team.state_dirty = true;
        if !self.team_save() {
            return;
        }
        self.team_retry_pending();
        if !owner {
            return;
        }
        self.team_see_pending_links();
        if self.team.caps.is_some_and(|c| c.seat_plane) {
            self.team.call(Tag::SeatDevices, Request::SeatDevices);
        }
        // A certified co-owner the relay lists as left or revoked (a claimer
        // that left on a wrong repository, one removed from another board's
        // seat) is the person's to remove (FABLE-M7, T-1627): noticed, never
        // revoked on the relay's word.
        self.team_see_phantom_owners(&keys);
        self.team_after_broadcast();
        if std::mem::take(&mut self.team.rotate_after_members) {
            self.team_rotate();
            return;
        }
        let state = self.team.state.as_ref().expect("sharing state");
        let Some(current) = state.current_epoch() else { return };
        let mut wrapped = Vec::new();
        for (id, p) in &state.verified_members {
            if !p.active || p.public.id() == keys.id() {
                continue;
            }
            let Some(m) = state.members.iter().find(|m| {
                m.device.to_hex() == *id && m.public == p.public && m.status == MemberStatus::Active
            }) else {
                continue;
            };
            for epoch in state.keys.keys().filter(|e| !m.epochs.contains(e)) {
                if let Some(key) = state.key(*epoch) {
                    wrapped.push(crypto::wrap(&key, *epoch, board, &keys, &p.public));
                }
            }
        }
        if !wrapped.is_empty() {
            self.team.call(Tag::Keys, Request::PutKeys { board, epoch: current, wrapped });
        }
    }

    fn team_on_keys(&mut self, mut wrapped: Vec<crypto::WrappedKey>) {
        let Some(keys) = self.team.device.as_ref().and_then(|d| d.keys()) else { return };
        let Some(board) = self.team.board() else { return };
        if self.team.state.as_ref().is_none_or(|s| s.needs_rejoin) {
            return;
        }
        // Newest first, each judged by the state as it stands then: the
        // latest directory commits the seat's history before an older
        // epoch's key is read, so a sender revoked since is judged by the
        // tenure that history gives it, not by an owner list from before.
        // A key that fails asks nothing by itself: the next pull's head asks
        // again (no spin).
        wrapped.sort_by_key(|w| std::cmp::Reverse(w.epoch));
        let mut added = false;
        for w in wrapped {
            let Some(state) = self.team.state.as_mut() else { return };
            if state.keys.contains_key(&w.epoch) {
                continue;
            }
            // Any verified owner of the seat may hand a key out; a revoked
            // one is no longer among them.
            if let Some(sender) = state.verified_owners.get(&w.sender.to_hex()).copied() {
                match crypto::unwrap(&w, board, &keys, &sender) {
                    Ok(key) => {
                        state.add_key(w.epoch, &key);
                        // A sibling's rotation to this epoch won over ours.
                        if state.pending_board_key.as_ref().is_some_and(|(e, _)| *e == w.epoch) {
                            state.pending_board_key = None;
                            state.pending_seat_key = None;
                        }
                        added = true;
                    }
                    Err(e) => {
                        self.team.error =
                            Some(format!("a key for epoch {} did not open: {e}", w.epoch))
                    }
                }
                continue;
            }
            if self.team_historical_unwrap(&w) || self.team_tentative_unwrap(&w) {
                added = true;
            }
        }
        if added {
            self.team.state_dirty = true;
            if self.team.sync_word == "frozen" {
                self.team.sync_word = "synced";
            }
            self.team_retry_pending();
        }
    }

    fn team_on_put(&mut self, operation: &str, result: Result<Wire, ErrorCode>) {
        let Some(state) = self.team.state.as_mut() else { return };
        let Some(at) = state.outbox.iter().position(|o| o.operation == operation) else { return };
        match result {
            Ok(Wire::Accepted { receipt }) => {
                let entry = &state.outbox[at];
                if receipt.object.to_hex() != entry.object
                    || entry.expected.unwrap_or(0).checked_add(1) != Some(receipt.revision)
                {
                    self.team.error = Some("the relay returned a mismatched edit receipt".into());
                    return;
                }
                let entry = state.outbox.remove(at);
                let kind = kind_of(&entry.body);
                if receipt.object == ObjectId(MEMBERS_OBJECT) {
                    state.membership_revision = state.membership_revision.max(receipt.revision);
                }
                // A pull may have advanced this object while the receipt
                // was in flight. Its older digest must not replace that one.
                // The seat's numbers (A4): an accepted board record makes
                // the reservations it carries this computer's, and an
                // accepted ticket record naming one makes it the ticket's.
                match &entry.body.object {
                    SharedObject::Board(b) => {
                        state.shared_next_key = state.shared_next_key.max(b.next_key);
                        for r in state.key_reservations.values_mut() {
                            r.confirmed |= r.n <= b.next_key;
                        }
                    }
                    SharedObject::Ticket(t) if !t.deleted => {
                        let id = ulid::Ulid::from(receipt.object);
                        if let Some(n) = t.canonical_key.filter(|n| {
                            state
                                .key_reservations
                                .get(&id)
                                .is_some_and(|r| r.confirmed && r.n == *n)
                        }) {
                            state.key_reservations.remove(&id);
                            state.canonical_keys.entry(id).or_insert(n);
                            self.team.rekey_owed = true;
                        }
                    }
                    _ => {}
                }
                let seat_object = seat_sealed(receipt.object);
                let newest = state.revision(&entry.object).is_none_or(|r| receipt.revision > r);
                if newest {
                    state.remember_revision(&entry.object, receipt.revision);
                    if let Some(a) = project::Authority::of(&entry.body) {
                        state
                            .published_authority
                            .insert(entry.object.clone(), (a.canonical, a.tainted));
                    }
                    if is_tombstone(&entry.body) {
                        state.forget_published(&entry.object);
                    } else {
                        state.published.insert(
                            entry.object.clone(),
                            Published {
                                revision: receipt.revision,
                                digest: project::digest(&entry.body),
                                ticket_scalars: project::ticket_scalars(&entry.body),
                                kind,
                                by: None,
                            },
                        );
                    }
                } else if !seat_object {
                    // The incoming record was held off for this local edit.
                    // Keep that edit queued against the newer floor, including
                    // notes whose cached local rev will not trigger a diff.
                    state.enqueue(receipt.object, entry.body.clone(), None);
                }
                self.team.state_dirty = true;
                self.team.synced_at_ms = Some(now_ms());
                if self.team.sync_word == "error" {
                    self.team.sync_word = "synced";
                }
                // The seat has this body now (T-1621 review): only an accepted
                // put moves what the seat plane compares against.
                if seat_object {
                    self.seat_accepted(&entry, newest);
                }
                // A confirmation waits for the board's own record to land.
                self.team_drive_confirm();
                let Some(state) = self.team.state.as_mut() else { return };
                // The next chunks of an attachment, or the note they wait for.
                if receipt.object.is_attachment_plane() && !entry.dirty {
                    self.team_after_broadcast();
                    return;
                }
                if entry.dirty {
                    if let SharedObject::Note(note) = &entry.body.object {
                        let id = ulid::Ulid::from(receipt.object);
                        self.team.note_revs.remove(&id);
                        if !self
                            .board
                            .ticket(note.ticket)
                            .is_some_and(|t| t.notes.iter().any(|n| n.id == id))
                        {
                            state.enqueue(
                                receipt.object,
                                project::note_tombstone(note.ticket),
                                None,
                            );
                            // The tombstone's ticket is the note's for good
                            // (T-1631, A-M5).
                            state.note_tickets.entry(id).or_insert(note.ticket);
                            self.team.state_dirty = true;
                        }
                    }
                    self.team_after_broadcast();
                }
            }
            Err(ErrorCode::StaleRevision) => {
                // Someone else got there first: pull, apply theirs, then this
                // entry goes again against the revision it now sees. A seat
                // object's is let go instead: projected again once theirs is
                // taken, it goes merged, never as it was before the pull.
                let id = ObjectId::parse(&state.outbox[at].object);
                if id.is_some_and(seat_sealed) {
                    state.outbox.remove(at);
                    self.team.state_dirty = true;
                }
                self.team.last_pull = 0;
            }
            Err(ErrorCode::StaleEpoch) => self.team.want_keys = true,
            Err(ErrorCode::RotationRequired) => {
                if state.is_owner() {
                    self.team.want_members = true;
                } else {
                    self.team.sync_word = "frozen";
                }
            }
            Err(ErrorCode::Denied) => {
                let entry = state.outbox.remove(at);
                self.team.state_dirty = true;
                // An attachment the relay will not take is not asked again:
                // its note goes without it, and that is said once.
                if let SharedObject::AttachmentChunk(chunk) = &entry.body.object {
                    let sha = chunk.manifest.clone();
                    state.outbox.retain(|o| {
                        !matches!(&o.body.object,
                            SharedObject::AttachmentChunk(c) if c.manifest == sha)
                    });
                    if self.team.unsendable.insert(sha) {
                        self.team.error = Some(
                            "the relay refused an attachment; its note is shared without it".into(),
                        );
                    }
                    self.team_after_broadcast();
                    return;
                }
                self.team.error =
                    Some("this board is read-only for you; the edit stays here".into());
            }
            // The edit stays in the outbox: a code makes it go.
            Err(ErrorCode::GrantLapsed) => self.team_on_lapse(),
            Err(ErrorCode::NotFound) => self.team_gone(),
            Err(ErrorCode::OperationMismatch) => {
                state.outbox[at].operation = OperationId::random().to_hex();
                self.team.state_dirty = true;
            }
            Err(code) => {
                self.team.sync_word = "error";
                self.team.error = Some(format!("relay refused an edit: {code}"));
            }
            Ok(other) => {
                self.team.error =
                    Some(format!("unexpected relay answer to a put: {}", other.word()))
            }
        }
    }

    // ---- outgoing: the diff -------------------------------------------------

    /// At the end of every `broadcast()`: queue whatever the relay does not
    /// have yet. Silent while a remote record is being applied, because that
    /// record's content/publication transaction has not finished yet.
    pub(super) fn team_after_broadcast(&mut self) {
        if self.team.applying || self.team.state.as_ref().is_some_and(|s| s.needs_rejoin) {
            return;
        }
        // A renamed owner signs its directory with its name of now: the
        // members verify the owner by its keys and role, not its name.
        if let (Some(state), Some(device)) = (self.team.state.as_mut(), self.team.device.as_ref()) {
            let owner = state.verified_owner.clone().filter(|_| state.is_owner());
            if let Some(pin) = owner.and_then(|id| state.verified_members.get_mut(&id)) {
                // The key derivation runs only on a rename, not per broadcast.
                if pin.display_name != device.display_name
                    && device.keys().is_some_and(|k| k.public() == pin.public)
                {
                    pin.display_name = device.display_name.clone();
                    self.team.state_dirty = true;
                }
            }
        }
        let Some(state) = self.team.state.as_ref() else { return };
        // A claimed link publishes nothing until its board is open here.
        if state.awaiting_repo.is_some() || state.link_sas.is_some() {
            return;
        }
        // An order key past what a teammate takes (T-1636, A-M7) is never
        // projected: its column takes fresh keys first, in the order it
        // shows, and each moved ticket is saved. This broadcast's
        // invalidation is already out, so the board reads the new keys.
        for id in self.board.rebalance_overlong_orders() {
            if let Some(t) = self.board.ticket(id) {
                if let Err(e) = store::save_ticket(&self.paths, t) {
                    self.team.error = Some(format!("re-keying a column's order: {e:#}"));
                }
            }
        }
        let Some(state) = self.team.state.as_ref() else { return };
        let owner = state.is_owner();
        let notes = !state.notes_withheld;
        let mut objects = self.team_projection();
        let Some(me) = self.seat_me() else { return };
        let seat_owner = state.is_seat_owner(&me);
        let leader = seat_owner && state.is_seat_leader(&me);
        if owner && seat_owner {
            objects.insert(ObjectId(MEMBERS_OBJECT), seat::directory_body(state));
        }
        let frame_safe = self.team.caps.is_some_and(|c| c.frame_safe_sync);
        let in_flight = self.team.put_inflight().map(str::to_owned);
        let mut changed = false;
        let Some(state) = self.team.state.as_mut() else { return };
        for (id, body) in &objects {
            let digest = project::digest(body);
            let hex = id.to_hex();
            if self.team.blocked_digests.get(&hex).is_some_and(|d| d.as_ref() == Some(&digest)) {
                continue;
            }
            // A singleton an outsider's head sits on (B3): the seat's lowest
            // owner puts its own over it, at the head, once.
            let healing = leader
                && id.is_reserved_namespace()
                && state.rejected_heads.get(&hex).is_some_and(|&h| Some(h) > state.revision(&hex))
                && !state.outbox.iter().any(|o| o.object == hex);
            if let (Some(p), Some(mine)) = (state.published.get(&hex), project::Authority::of(body))
            {
                // Only the seat's say differs from the record as published:
                // an owner fills in a number it holds, the seat's lowest owner
                // sets the taint an outsider left off, and no one else echoes.
                if p.digest != digest {
                    if let Some(theirs) = published_ticket_content(state, &hex, body) {
                        let heal = seat_owner
                            && ((mine.canonical.is_some() && theirs.canonical.is_none())
                                || (leader && mine.tainted && !theirs.tainted));
                        if !heal {
                            continue;
                        }
                    }
                }
            }
            if healing || state.published.get(&hex).is_none_or(|p| p.digest != digest) {
                state.enqueue(*id, body.clone(), in_flight.as_deref());
                // Changed here now, whoever changed it last: the card's
                // initials come off with the same broadcast.
                if let Some(p) = state.published.get_mut(&hex) {
                    p.by = None;
                }
                changed = true;
            }
        }
        // Tickets that are gone: a tombstone once; keep their revision floor.
        // A ticket a failed rename left aside is not gone (T-1636, A-M4): a
        // restart's load never read it, so it is off the board until it
        // lands, and no deletion of it is published meanwhile.
        let stranded = &self.team.stranded;
        let gone: Vec<String> = state
            .published
            .iter()
            .filter(|(k, p)| {
                p.kind == "ticket"
                    && self.team.blocked_digests.get(*k) != Some(&None)
                    && ObjectId::parse(k).is_some_and(|id| {
                        !objects.contains_key(&id) && !stranded.contains(&ulid::Ulid::from(id))
                    })
            })
            .map(|(k, _)| k.clone())
            .collect();
        for key in gone {
            if let Some(id) = ObjectId::parse(&key) {
                let ticket = ulid::Ulid::from(id);
                // Its number goes with it: a member's counter passes it, so
                // it is never minted again (B5).
                let stone = project::ticket_tombstone(&mesimon_core::team::SharedTicket {
                    canonical_key: state.canonical_keys.get(&ticket).copied(),
                    // The taint outlives the ticket (T-1627): a tombstone of a
                    // ticket an outsider touched says so for good.
                    tainted: state.tainted_tickets.contains(&ticket),
                    ..Default::default()
                });
                if !state.outbox.iter().any(|o| o.object == key) {
                    state.enqueue(id, stone, in_flight.as_deref());
                }
                state.forget_published(&key);
                changed = true;
            }
        }
        // Notes: bodies are files, read only when a rev moved — and never
        // when the owner kept them here. A note naming attachments goes once
        // every chunk of them is accepted (A4), a window of chunks at a time.
        let mut seen = HashSet::new();
        let mut uploading = false;
        let mut window = state
            .outbox
            .iter()
            .filter(|o| ObjectId::parse(&o.object).is_some_and(|id| id.is_attachment_plane()))
            .count();
        for t in &self.board.tickets {
            for n in &t.notes {
                // Withheld notes still exist when looking for local deletions.
                seen.insert(n.id);
                if !notes || self.team.note_revs.get(&n.id).map(|(rev, _)| *rev) == Some(n.rev) {
                    continue;
                }
                let Ok(body) = store::read_note(&self.paths, &t.short_key, n.id) else { continue };
                // A note naming attachments waits until the relay said what
                // it serves (T-1627): sent before, it would go without them
                // for good. Re-projected once the answer lands.
                if self.team.caps.is_none()
                    && !mesimon_core::attachment::references(&body).is_empty()
                {
                    continue;
                }
                let mut manifests = if frame_safe {
                    note_manifests(&self.paths, &t.short_key, &body, &mut self.team.manifests)
                } else {
                    Vec::new()
                };
                manifests.retain(|m| !self.team.unsendable.contains(&m.sha256));
                let mut waiting = false;
                for m in &manifests {
                    let Some(named) = attachment_sync::read_manifest(m) else { continue };
                    for index in 0..m.chunks {
                        let chunk = attachment_sync::chunk_object(me, &named.sha256, index);
                        let hex = chunk.to_hex();
                        if state.published.contains_key(&hex) {
                            continue;
                        }
                        waiting = true;
                        if window >= CHUNK_WINDOW || state.outbox.iter().any(|o| o.object == hex) {
                            continue;
                        }
                        let bytes = match &self.team.upload {
                            Some((id, bytes)) if *id == named.id => bytes.clone(),
                            _ => {
                                match crate::attachments::read(&self.paths, &t.short_key, named.id)
                                {
                                    Ok((_, bytes)) => {
                                        let bytes = std::sync::Arc::new(bytes);
                                        self.team.upload = Some((named.id, bytes.clone()));
                                        bytes
                                    }
                                    Err(_) => break,
                                }
                            }
                        };
                        state.enqueue(
                            chunk,
                            attachment_sync::chunk_body(m, &bytes, index),
                            in_flight.as_deref(),
                        );
                        window += 1;
                    }
                }
                if waiting {
                    uploading = true;
                    changed = true;
                    continue;
                }
                state.enqueue(
                    ObjectId::from(n.id),
                    project::note_record(t.id, n, body, manifests),
                    in_flight.as_deref(),
                );
                if let Some(p) = state.published.get_mut(&ObjectId::from(n.id).to_hex()) {
                    p.by = None;
                }
                self.team.note_revs.insert(n.id, (n.rev, t.id));
                state.note_tickets.entry(n.id).or_insert(t.id);
                changed = true;
            }
        }
        // No chunk waits: the file read for them is let go.
        if !uploading {
            self.team.upload = None;
        }
        let removed: Vec<(ulid::Ulid, ulid::Ulid)> = self
            .team
            .note_revs
            .iter()
            .filter(|(id, (_, ticket))| !seen.contains(*id) && !stranded.contains(ticket))
            .map(|(id, (_, ticket))| (*id, *ticket))
            .collect();
        for (note, ticket) in removed {
            self.team.note_revs.remove(&note);
            let key = ObjectId::from(note).to_hex();
            if state.published.contains_key(&key) {
                state.enqueue(
                    ObjectId::from(note),
                    project::note_tombstone(ticket),
                    in_flight.as_deref(),
                );
                // A note deleted here keeps the ticket its tombstone names
                // (T-1631, A-M5): a record moving it later is refused.
                state.note_tickets.entry(note).or_insert(ticket);
                state.forget_published(&key);
                changed = true;
            }
        }
        if changed {
            self.team.state_dirty = true;
        }
        // The seat plane's own diff, at once rather than on the next pull.
        self.team_seat_outgoing();
    }

    // ---- incoming: a record becomes board state ---------------------------

    fn team_save_cursor(&mut self, next: u64) -> bool {
        if self.team.retention_full {
            // The page will be fetched again; every previously retained input
            // stays intact. Other requests can still deliver missing keys.
            self.team_save();
            return false;
        }
        let Some(state) = self.team.state.as_mut() else { return false };
        let previous = state.cursor;
        state.cursor = previous.max(next);
        self.team.state_dirty = true;
        if self.team_save() {
            true
        } else {
            if let Some(state) = self.team.state.as_mut() {
                state.cursor = previous;
            }
            false
        }
    }

    fn team_retry_pending(&mut self) {
        if self.team_sharing() {
            self.team_retry_pending_records();
        }
    }

    /// A record author's name as the roster says it, scrubbed.
    fn team_author_name(&self, author: DeviceId) -> String {
        let state = self.team.state.as_ref();
        let name = state
            .and_then(|s| s.verified_members.get(&author.to_hex()).map(|m| m.display_name.clone()))
            .or_else(|| {
                state?.members.iter().find(|m| m.device == author).map(|m| m.display_name.clone())
            })
            .map(|n| mesimon_core::text::scrub_text(&n))
            .filter(|n| !n.trim().is_empty());
        name.unwrap_or_else(|| format!("member {}", &author.to_hex()[..8]))
    }

    /// Records from outside the seat held back past their week, let go and
    /// named (FABLE-M4, T-1627). One whose content is already applied
    /// (a publication) is never dropped here.
    fn team_expire_pending(&mut self) {
        let now = crate::team::seat_plane::now_ms();
        let Some(state) = self.team.state.as_ref() else { return };
        let expired: Vec<StoredRecord> = state
            .pending_records
            .iter()
            .filter(|p| {
                p.publication.is_none()
                    && p.deferred_ms > 0
                    && now.saturating_sub(p.deferred_ms) > DEFERRED_TTL_MS
                    && !state.is_seat_owner(&p.record.record.author)
            })
            .map(|p| p.record.clone())
            .collect();
        for record in expired {
            let name = self.team_author_name(record.record.author);
            self.feed.board_detail(
                "relay",
                "team_pending_expired",
                "dropped",
                &format!("{name}: object {}", record.object.to_hex()),
            );
            if let Some(state) = self.team.state.as_mut() {
                state.pending_records.retain(|p| !p.matches(&record));
                state.remember_rejected_head(&record.object.to_hex(), record.revision);
                self.team.state_dirty = true;
            }
        }
    }

    fn team_retry_pending_records(&mut self) {
        self.team_expire_pending();
        let mut budget = MAX_RETRY_RECORDS;
        let mut applied = false;
        while budget > 0 {
            let Some(state) = self.team.state.as_ref() else { break };
            let count = state.pending_records.len();
            if count == 0 {
                break;
            }
            // All of them within the budget: in the order they came, so a
            // later record never goes before an earlier one (T-1674, Carbon
            // B2); past it, the rotation shares the budget.
            let start = if count <= budget { 0 } else { self.team.retry_at % count };
            let take = budget.min(count);
            let pending: Vec<_> = state
                .pending_records
                .iter()
                .cycle()
                .skip(start)
                .take(take)
                .map(|p| p.record.clone())
                .collect();
            for record in pending {
                applied |= self.team_receive_record(record) == ApplyOutcome::Applied;
                budget -= 1;
            }
            let remaining = self.team.state.as_ref().map_or(0, |s| s.pending_records.len());
            self.team.retry_at = if remaining == 0 { 0 } else { (start + take) % remaining };
            if remaining == 0 || remaining >= count {
                break;
            }
        }
        // Applying a peer record may retire a local ticket draft. Pages
        // project on completion; a key, roster or tick retry must do it here.
        if applied && !self.team.in_page {
            self.team_after_broadcast();
        }
    }

    /// Whether `record` may wait here. `deferred`: it is held back (its key,
    /// its author or its parent missing), not an intent about to apply; only
    /// then does its author's share count (cold review of T-1627: a quota on
    /// an intent would drop the very parent that unblocks the rest).
    fn team_can_retain(&mut self, record: &StoredRecord, deferred: bool) -> bool {
        let Some(state) = self.team.state.as_ref() else { return false };
        if state.pending_records.iter().any(|p| p.matches(record)) {
            return true;
        }
        // One author outside the seat holds back only its own share: past
        // it, its record goes, named, and nobody else's sync pauses.
        let author = record.record.author;
        if deferred && !state.is_seat_owner(&author) {
            let theirs = state
                .pending_records
                .iter()
                .filter(|p| p.publication.is_none() && p.record.record.author == author);
            let (count, bytes) = theirs
                .fold((0usize, 0usize), |(n, b), p| (n + 1, b + p.record.record.ciphertext.len()));
            if count >= MAX_AUTHOR_RECORDS
                || bytes + record.record.ciphertext.len() > MAX_AUTHOR_BYTES
            {
                let name = self.team_author_name(author);
                self.feed.board_detail(
                    "relay",
                    "team_author_quota",
                    "dropped",
                    &format!("{name}: {count} records / {bytes} bytes held back"),
                );
                self.team.error = Some(format!(
                    "{name} sent more changes than this computer can hold back for one member \
                     ({MAX_AUTHOR_RECORDS} records / {} MiB); theirs past it were dropped, and the \
                     rest of the board keeps syncing",
                    MAX_AUTHOR_BYTES / (1024 * 1024)
                ));
                return false;
            }
        }
        let bytes: usize =
            state.pending_records.iter().map(|p| p.record.record.ciphertext.len()).sum();
        if state.pending_records.len() < MAX_PENDING_RECORDS
            && record.record.ciphertext.len() <= MAX_PENDING_BYTES.saturating_sub(bytes)
        {
            return true;
        }
        self.team.retention_full = true;
        self.team.sync_word = "error";
        self.team.error = Some(format!(
            "sharing paused: retained input limit ({MAX_PENDING_RECORDS} records / {} MiB); existing records and cursor kept. Recover pending records or use a build with a higher retained limit; this page will be retried",
            MAX_PENDING_BYTES / (1024 * 1024)
        ));
        false
    }

    fn team_apply(&mut self, record: StoredRecord) {
        if self.team_sharing() {
            self.team_receive_record(record);
        }
    }

    /// Shared ingress/finalization for content and the authenticated directory.
    /// Only this layer retains deferred input and finishes its publication.
    fn team_receive_record(&mut self, record: StoredRecord) -> ApplyOutcome {
        let mut outcome = self.team_apply_record(&record);
        if let ApplyOutcome::Newer(schema) = outcome {
            self.team_skip_newer(&record, schema);
            return outcome;
        }
        #[cfg(test)]
        if outcome == ApplyOutcome::Applied {
            if let Some(fail) = self.team.before_record_finish.take() {
                fail(self);
            }
        }
        let can_retain = outcome != ApplyOutcome::Deferred || self.team_can_retain(&record, true);
        let Some(state) = self.team.state.as_mut() else { return outcome };
        match outcome {
            ApplyOutcome::Deferred => {
                if can_retain && !state.pending_records.iter().any(|p| p.matches(&record)) {
                    state.pending_records.push(PendingRecord::deferred(record.clone()));
                } else if !can_retain && !self.team.retention_full {
                    // Dropped past its author's share: the cursor passes it,
                    // and the relay's head for the object is this revision,
                    // which an honest edit names as `expected`.
                    state.remember_rejected_head(&record.object.to_hex(), record.revision);
                }
                self.team.state_dirty = true;
            }
            ApplyOutcome::Applied => {
                // A directory applied directly may already have committed all
                // its state and have no retained entry to finalize.
                if let Some(entry) =
                    state.pending_records.iter().find(|p| p.matches(&record)).cloned()
                {
                    let before_finish = state.clone();
                    if let Some(publication) = entry.publication {
                        let object = record.object.to_hex();
                        if state
                            .rejected_heads
                            .get(&object)
                            .is_some_and(|&h| h <= publication.revision)
                        {
                            state.rejected_heads.remove(&object);
                        }
                        state.published.insert(object, publication);
                    }
                    state.pending_records.retain(|p| !p.matches(&record));
                    self.team.state_dirty = true;
                    if !self.team_save() {
                        self.team.state = Some(before_finish);
                        outcome = ApplyOutcome::Deferred;
                    }
                }
            }
            ApplyOutcome::Rejected => {
                let before = state.pending_records.len();
                state.pending_records.retain(|p| !p.matches(&record));
                // The relay holds this revision as the object's head, and no
                // later pull serves it again: an honest edit names it as
                // `expected` or is refused `StaleRevision` forever. Its
                // content and floor stay unaccepted.
                let raised = state.remember_rejected_head(&record.object.to_hex(), record.revision);
                self.team.state_dirty |= raised || before != state.pending_records.len();
            }
            // Handled before the match, by `team_skip_newer`.
            ApplyOutcome::Newer(_) => {}
        }
        if outcome == ApplyOutcome::Deferred {
            // Failed content work restored its visible snapshot in
            // `team_apply_record`. Successful content stays visible if only
            // finalization failed; the saved intent/floor already protects
            // it across a restart.
            self.team_capture_blocked_digests();
        } else if !self.team.state.as_ref().is_some_and(|s| {
            s.pending_records
                .iter()
                .any(|p| p.record.object == record.object && p.publication.is_some())
        }) {
            self.team.blocked_digests.remove(&record.object.to_hex());
        }
        outcome
    }

    /// A record a newer build wrote (T-1772): never held here, where enough
    /// of them would pause the whole board, nor retried; its schema is
    /// remembered so the build that reads it reads the board again. One
    /// held from before (an older build kept it, or its key came only now)
    /// leaves `pending_records` in the same save.
    fn team_skip_newer(&mut self, record: &StoredRecord, schema: u32) {
        let Some(state) = self.team.state.as_mut() else { return };
        state.newer_skipped.insert(schema);
        state.pending_records.retain(|p| !p.matches(record));
        self.team.state_dirty = true;
    }

    /// The board holds what a newer build wrote: the person is asked to
    /// update.
    fn team_schema_notice(&mut self) {
        self.notices.retain(|n| n.kind != "team_schema");
        self.notices.push(Notice::new(
            "team_schema",
            "a teammate runs a newer mesimon; update to see their changes",
        ));
    }

    /// At startup, once per skipped schema this build now reads (T-1772):
    /// the board is read again from the start, which serves each object's
    /// current head. The cursor and what is left to read again are saved
    /// together, so a restart mid-read resumes without a second rewind; a
    /// schema still too new stays for the build that reads it. A save that
    /// fails changes neither, and the next pull decides again.
    fn team_reread_skipped(&mut self) {
        let Some(state) = self.team.state.as_mut() else { return };
        let due: Vec<u32> =
            state.newer_skipped.iter().copied().filter(|s| *s <= RECORD_SCHEMA).collect();
        if due.is_empty() {
            return;
        }
        let before = (state.cursor, state.newer_skipped.clone());
        state.cursor = 0;
        for schema in &due {
            state.newer_skipped.remove(schema);
        }
        self.team.state_dirty = true;
        if !self.team_save() {
            if let Some(state) = self.team.state.as_mut() {
                (state.cursor, state.newer_skipped) = before;
            }
            return;
        }
        self.team.last_pull = 0;
        self.feed.board_detail(
            "mesimon",
            "team_newer_reread",
            "reading",
            &format!("this build reads schema {due:?}: reading the board again"),
        );
    }

    fn team_capture_blocked_digests(&mut self) {
        let Some(state) = self.team.state.as_ref() else { return };
        // The projection is a walk of the whole board: only for a retained
        // publication whose digest is not held yet.
        let wanted = state.pending_records.iter().any(|p| {
            p.publication.is_some()
                && !self.team.blocked_digests.contains_key(&p.record.object.to_hex())
        });
        if !wanted {
            return;
        }
        let objects = self.team_projection();
        let Some(state) = self.team.state.as_ref() else { return };
        for entry in state.pending_records.iter().filter(|p| p.publication.is_some()) {
            self.team
                .blocked_digests
                .entry(entry.record.object.to_hex())
                .or_insert_with(|| objects.get(&entry.record.object).map(project::digest));
        }
    }

    /// A ticket as this daemon shares it: its notes unless withheld, its
    /// author's name this device's.
    fn team_ticket_body(&self, t: &Ticket) -> RecordBody {
        let me = self.team.device.as_ref().map(|d| d.display_name.as_str()).unwrap_or_default();
        project::ticket_body(
            t,
            self.team.state.as_ref().is_none_or(|s| !s.notes_withheld),
            me,
            self.team_authority(t),
        )
    }

    fn team_local_body(&self, object: ObjectId, body: &RecordBody) -> Option<RecordBody> {
        match &body.object {
            SharedObject::Ticket(shared) => Some(
                self.board
                    .ticket(ulid::Ulid::from(object))
                    .map(|t| self.team_ticket_body(t))
                    .unwrap_or_else(|| project::ticket_tombstone(shared)),
            ),
            SharedObject::Note(note) => {
                let Some(t) = self.board.ticket(note.ticket) else {
                    return Some(project::note_tombstone(note.ticket));
                };
                let Some(meta) = t.note(ulid::Ulid::from(object)) else {
                    return Some(project::note_tombstone(note.ticket));
                };
                store::read_note(&self.paths, &t.short_key, meta.id)
                    .ok()
                    .map(|text| project::note_record(note.ticket, meta, text, Vec::new()))
            }
            _ => None,
        }
    }

    fn team_local_snapshot(&self, object: ObjectId, body: &RecordBody) -> Option<LocalSnapshot> {
        let id = ulid::Ulid::from(object);
        match &body.object {
            SharedObject::Ticket(_) => {
                let local = self.team_local_body(object, body)?;
                let path =
                    self.board.ticket(id).map(|t| store::ticket_path(&self.paths, &t.short_key));
                Some(LocalSnapshot {
                    digest: project::digest(&local),
                    stamp: file_stamp(path.as_deref()),
                })
            }
            SharedObject::Note(note) => {
                let Some(ticket) = self.board.ticket(note.ticket) else {
                    return Some(LocalSnapshot {
                        digest: project::digest(&(None::<String>, None::<NoteMeta>)),
                        stamp: "missing".into(),
                    });
                };
                let path = store::note_path(&self.paths, &ticket.short_key, id);
                let text = match store::read_note(&self.paths, &ticket.short_key, id) {
                    Ok(text) => Some(text),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                    Err(_) => return None,
                };
                let meta = ticket.notes.iter().find(|n| n.id == id);
                Some(LocalSnapshot {
                    digest: project::digest(&(text, meta)),
                    stamp: file_stamp(Some(&path)),
                })
            }
            _ => None,
        }
    }

    fn team_expected_local_digest(
        &self,
        object: ObjectId,
        body: &RecordBody,
        by: &Principal,
        note_rev: Option<u64>,
        at: &str,
    ) -> (Option<String>, Vec<String>) {
        let id = ulid::Ulid::from(object);
        match &body.object {
            SharedObject::Note(note) => {
                let old = self
                    .board
                    .ticket(note.ticket)
                    .and_then(|t| t.notes.iter().find(|n| n.id == id))
                    .cloned();
                let text = (!note.deleted).then(|| sanitize_note(&note.body));
                // What a write that stopped half way leaves, none of it a later
                // edit of this board's: the old body put back (its file is a
                // new one, so its stamp is no witness), the new body under the
                // old metadata, or a deleted note's body no ticket lists.
                let old_text = self
                    .board
                    .ticket(note.ticket)
                    .and_then(|t| store::read_note(&self.paths, &t.short_key, id).ok());
                let half = if note.deleted {
                    project::digest(&(old_text.clone(), None::<NoteMeta>))
                } else {
                    project::digest(&(text.clone(), old.clone()))
                };
                let intermediate = vec![half, project::digest(&(old_text, old.clone()))];
                let meta = if note.deleted {
                    None
                } else {
                    let author = by.note_author();
                    Some(NoteMeta {
                        id,
                        name: note_name(text.as_deref().unwrap_or_default()),
                        rev: note_rev.unwrap_or(1),
                        created_at: old
                            .as_ref()
                            .map(|n| n.created_at.clone())
                            .unwrap_or_else(|| at.into()),
                        created_by: old
                            .as_ref()
                            .map(|n| n.created_by.clone())
                            .unwrap_or_else(|| author.clone()),
                        edited_at: at.into(),
                        edited_by: author,
                        helper: project::note_helper(old.as_ref(), note),
                        artifact: None,
                    })
                };
                (Some(project::digest(&(text, meta))), intermediate)
            }
            SharedObject::Ticket(shared) => {
                let current = self.board.ticket(id);
                let mut next = if let Some(t) = current {
                    let SharedObject::Ticket(t) = self.team_ticket_body(t).object else {
                        unreachable!()
                    };
                    t
                } else {
                    let state = self.team.state.as_ref();
                    // As `team_apply_ticket` writes it (T-1627 review): the
                    // same scrubbing and the same fallbacks, so a retry after a
                    // crash matches the intent it saved.
                    mesimon_core::team::SharedTicket {
                        created_by: project::member_word(&shared.created_by)
                            .unwrap_or_else(|| by.note_author()),
                        created_at: if project::valid_stamp(&shared.created_at) {
                            shared.created_at.clone()
                        } else {
                            at.to_owned()
                        },
                        notes: Vec::new(),
                        deleted: false,
                        canonical_key: state.and_then(|s| s.canonical_of(id)),
                        tags: project::shared_tags(&shared.tags),
                        tainted: state.is_some_and(|s| s.tainted_tickets.contains(&id))
                            || !self.team_local_owner(),
                        ..shared.clone()
                    }
                };
                if shared.deleted {
                    if current.is_none() {
                        return (
                            Some(project::digest(&project::ticket_tombstone(shared))),
                            Vec::new(),
                        );
                    }
                    next.archived = true;
                    return (
                        Some(project::digest(&RecordBody::new(SharedObject::Ticket(next)))),
                        Vec::new(),
                    );
                }
                let column = if self.board.column(&shared.column).is_some() {
                    shared.column.clone()
                } else {
                    self.board.landing_column().unwrap_or_default()
                };
                if current.is_none()
                    || (!next.archived
                        && !shared.archived
                        && self.column_gate(id, &column).is_none())
                {
                    next.column = column;
                }
                next.title = sanitize_title(&shared.title);
                next.order = self.team_incoming_order(id, &shared.order);
                next.archived = shared.archived;
                next.tags = project::shared_tags(&shared.tags);
                if !shared.notes.is_empty() {
                    next.notes.sort_by_key(|id| {
                        shared.notes.iter().position(|n| n == id).unwrap_or(usize::MAX)
                    });
                    // As `lead_with_description` leaves them.
                    let own = |id: &ulid::Ulid| {
                        current.and_then(|t| t.note(*id)).is_some_and(|n| n.helper.is_none())
                    };
                    if let Some(at) = next.notes.iter().position(own) {
                        next.notes[..=at].rotate_right(1);
                    }
                }
                (Some(project::digest(&RecordBody::new(SharedObject::Ticket(next)))), Vec::new())
            }
            _ => (None, Vec::new()),
        }
    }

    fn team_columns_caught_up(&self, board: BoardId, state: &TeamState) -> bool {
        self.team
            .columns_head
            .is_some_and(|(id, seq)| id == board && (self.team.in_page || state.cursor >= seq))
            && !self.team.resync
            && !self.columns_barred
            && !state.pending_records.iter().any(|p| p.record.object == project::columns_id())
    }

    fn team_apply_record(&mut self, record: &StoredRecord) -> ApplyOutcome {
        let Some(keys) = self.team.device.as_ref().and_then(|d| d.keys()) else {
            return ApplyOutcome::Deferred;
        };
        let Some(state) = self.team.state.as_ref() else { return ApplyOutcome::Rejected };
        let Some(board) = state.board_id() else { return ApplyOutcome::Rejected };
        if state.needs_rejoin {
            return ApplyOutcome::Rejected;
        }
        // Own echoes are accounted for by the local receipt. A claimed
        // self author must not authorize a new inbound floor on its own.
        // The seat vault alone is read back (T-1627): a put the relay took
        // whose answer was lost holds this computer's own wrap of the keys
        // it minted, which are recovered from it, never minted again.
        if record.record.author == keys.id() && record.object != ObjectId(SEAT_VAULT_OBJECT) {
            return ApplyOutcome::Rejected;
        }
        // A directory signed by a co-owner this computer has not verified
        // yet (T-1617's edge): the relay serves only an object's newest
        // record, so a newly linked owner's directory over the genesis
        // owner's is all a teammate ever sees. It is opened with the relay
        // roster's key, trusted for nothing, and kept only if its chain from
        // this device's anchors certifies that very key (below).
        // The seat vault this computer accepted before it noted what it
        // covers, read again at that very revision (T-1636, A-H2): its
        // signer may have been revoked since (the sole owner left removed
        // the other), and it is still the authenticated record taken then,
        // opened with the keys the signer's tenure certified.
        // Only where the contents then accepted are retained (T-1653, A-H7):
        // the body is compared with that digest before anything of it is
        // taken. A revision kept without its digest is recovered from a
        // current owner alone.
        let author_hex = record.record.author.to_hex();
        let recovering_vault = record.object == ObjectId(SEAT_VAULT_OBJECT)
            && state.seat_vault_epoch.is_none()
            && state
                .revision(&ObjectId(SEAT_VAULT_OBJECT).to_hex())
                .is_some_and(|r| r > 0 && r == record.revision)
            && state.retained_vault_digest(record.revision).is_some();
        let historical = state
            .seat_tenure
            .get(&author_hex)
            .filter(|t| {
                recovering_vault
                    && t.public.id() == record.record.author
                    && t.covers(record.record.epoch)
            })
            .map(|t| t.public);
        let known = state.verified_members.get(&author_hex).cloned().or_else(|| {
            historical.map(|public| VerifiedMember {
                public,
                display_name: String::new(),
                role: Role::Owner,
                active: false,
            })
        });
        let tentative = known.is_none() && record.object == ObjectId(MEMBERS_OBJECT);
        let author = known.or_else(|| {
            let author = record.record.author;
            if !tentative || state.revoked_devices().contains(&author) {
                return None;
            }
            state
                .members
                .iter()
                .find(|m| {
                    m.device == author
                        && m.public.id() == author
                        && m.status == MemberStatus::Active
                        && m.role == Role::Owner
                })
                .map(|m| VerifiedMember {
                    public: m.public,
                    display_name: m.display_name.clone(),
                    role: Role::Owner,
                    active: true,
                })
        });
        let Some(author) = author else {
            self.team.want_members = true;
            return ApplyOutcome::Deferred;
        };
        // A missing directory may supply an unknown author's identity. A
        // known revoked or read-only identity has already been decided: its
        // rejected records must not become eligible after a later re-invite.
        let historical = historical.is_some_and(|p| p == author.public);
        if (!author.active && !historical) || !author.role.may_write() {
            return ApplyOutcome::Rejected;
        }
        // The seat plane less its vault (T-1612 D2) opens under the seat key
        // and only from a computer of this seat: a teammate's, or a record a
        // relay placed there, is never opened.
        let sealed_to_seat = seat_sealed(record.object);
        let key = if sealed_to_seat {
            if !state.is_attested_same_seat(&record.record.author) {
                return ApplyOutcome::Rejected;
            }
            match state.seat_key(record.record.epoch) {
                Some(seat) => seat.as_record_key(),
                None => {
                    if state.is_seat_owner(&keys.id()) {
                        self.team.vault_owed = true;
                    }
                    return ApplyOutcome::Deferred;
                }
            }
        } else {
            let Some(key) = state.key(record.record.epoch) else {
                self.team.want_keys = true;
                return ApplyOutcome::Deferred;
            };
            key
        };
        let scope = RecordScope { board, object: record.object, revision: record.revision };
        let plaintext = match crypto::open(&key, scope, &record.record, &author.public) {
            Ok(bytes) => bytes,
            Err(e) => {
                self.team.error =
                    Some(format!("a record from {} did not verify: {e}", author.display_name));
                return ApplyOutcome::Rejected;
            }
        };
        // Schema first (T-1612): a newer build's record may carry a kind this
        // build has never heard of, and is kept for the upgrade, never
        // refused as unreadable.
        let body = match parse_record(&plaintext) {
            Ok(ParsedRecord::Current(body)) => body,
            Ok(ParsedRecord::Newer { schema }) => {
                self.team_schema_notice();
                return ApplyOutcome::Newer(schema);
            }
            Err(_) => {
                self.team.error =
                    Some(format!("a record from {} is not readable", author.display_name));
                return ApplyOutcome::Rejected;
            }
        };
        // A seat kind lives under the seat key alone, and the seat key opens
        // nothing else (T-1612 D2).
        if sealed_to_seat != body.object.is_seat_sealed() {
            return ApplyOutcome::Rejected;
        }
        // A claimed link opens nothing until the board's repository is this
        // checkout's (T-1612), and nothing waits on disk for it either
        // (T-1627): before the match, only the directory, the seat vault and
        // the board's own record (for its fingerprint) are read; a seat
        // record or an attachment chunk waits encrypted.
        if state.awaiting_repo.as_ref().is_some_and(|a| !a.matched || state.link_sas.is_some())
            && !matches!(
                body.object,
                SharedObject::Members(_) | SharedObject::SeatVault(_) | SharedObject::Board(_)
            )
        {
            return ApplyOutcome::Deferred;
        }
        if body.object.is_seat_sealed() {
            return self.team_apply_seat(record, &body);
        }
        // Every kind lives at its own ids: a ticket or a note never in the
        // reserved planes, each singleton at its one id, a chunk in `0x01`.
        let fits = match &body.object {
            SharedObject::Ticket(_) | SharedObject::Note(_) => {
                !record.object.is_reserved_namespace()
            }
            SharedObject::Columns(_) => record.object == ObjectId(COLUMNS_OBJECT),
            SharedObject::Board(_) => record.object == ObjectId(BOARD_OBJECT),
            SharedObject::Tags(_) => record.object == ObjectId(TAGS_OBJECT),
            SharedObject::AttachmentChunk(_) => record.object.is_attachment_plane(),
            SharedObject::SeatVault(_) => record.object == ObjectId(SEAT_VAULT_OBJECT),
            _ => true,
        };
        if !fits {
            return ApplyOutcome::Rejected;
        }
        // A note is one ticket's for good: a record naming another ticket
        // for a note already on this board would carry it off. The first
        // ticket a note was seen on is kept past either's deletion (FABLE-M3,
        // T-1627), so a deleted note cannot be moved either.
        if let SharedObject::Note(note) = &body.object {
            let id = ulid::Ulid::from(record.object);
            let on_board = self
                .board
                .tickets
                .iter()
                .find(|t| t.notes.iter().any(|n| n.id == id))
                .map(|t| t.id);
            let first = state.note_tickets.get(&id).copied().or(on_board);
            if !state.note_tickets.contains_key(&id) {
                let owner = first.unwrap_or(note.ticket);
                let state = self.team.state.as_mut().expect("sharing state");
                state.note_tickets.insert(id, owner);
                self.team.state_dirty = true;
            }
            if let Some(owner) = first.filter(|o| *o != note.ticket) {
                let target = note.ticket;
                let detail = format!("note {id} is on {owner}, not {target}");
                self.feed.board_detail("mesimon", "team_note_refused", "refused", &detail);
                // The ticket it tried to carry the note to was touched from
                // outside the note's own; the seat's leader puts the note
                // back over the relay's head.
                self.team_taint_ticket(target);
                self.team_heal_note(id, owner, &keys);
                return ApplyOutcome::Rejected;
            }
        }
        let state = self.team.state.as_ref().expect("sharing state");
        // The board's singletons and the seat vault are an owner's: any
        // computer the seat's certificate chain names.
        let from_owner = state.is_seat_owner(&record.record.author);
        let own_seat = state.is_attested_same_seat(&record.record.author);
        if matches!(
            body.object,
            SharedObject::Members { .. }
                | SharedObject::Board { .. }
                | SharedObject::Columns { .. }
                | SharedObject::Tags(_)
                | SharedObject::SeatVault(_)
        ) && !from_owner
            // A roster-read directory author is judged by its chain below.
            && !(tentative && matches!(body.object, SharedObject::Members(_)))
            // The accepted vault read again for its coverage (T-1636, A-H2),
            // by the owner its tenure certified when it signed it.
            && !(historical && matches!(body.object, SharedObject::SeatVault(_)))
        {
            return ApplyOutcome::Rejected;
        }
        // The key counter moves forward in bounded steps (B5): an owner
        // computer, which mints from it, refuses a jump, and the seat's
        // lowest owner republishes its own.
        if let SharedObject::Board(shared) = &body.object {
            let me = keys.id();
            if state.is_seat_owner(&me)
                && !crate::team::keys::accepts_next_key(state.shared_next_key, shared.next_key)
            {
                self.feed.board_detail(
                    "mesimon",
                    "team_key_counter_refused",
                    "refused",
                    &format!("from {} to {}", state.shared_next_key, shared.next_key),
                );
                return ApplyOutcome::Rejected;
            }
        }
        if let SharedObject::Members(members) = &body.object {
            if record.object != ObjectId(MEMBERS_OBJECT)
                || record.revision <= state.membership_revision
            {
                return ApplyOutcome::Rejected;
            }
            let Some(checked) = seat::check_directory(state, board, members, record.record.author)
            else {
                // An author read off the roster that no chain vouches for is
                // no verdict on the record: a directory this computer can
                // verify may still name it.
                if tentative {
                    return ApplyOutcome::Deferred;
                }
                return ApplyOutcome::Rejected;
            };
            if tentative
                && checked.seat.owners.get(&record.record.author.to_hex()) != Some(&author.public)
            {
                return ApplyOutcome::Deferred;
            }
            let old = self.team.state.clone();
            let state = self.team.state.as_mut().expect("sharing state");
            if seat::commit_directory(state, &keys, checked, members, record.revision, &body)
                && (self.team.in_page || self.team.inflight.contains(&Tag::Sync))
            {
                self.team.resync = true;
            }
            if !self.team_save() {
                self.team.state = old;
                return ApplyOutcome::Deferred;
            }
            self.team_link_notice();
            // The seat's computers may have moved (T-1665, Carbon R3).
            self.control_seat_reevaluate();
            return ApplyOutcome::Applied;
        }
        if let SharedObject::SeatVault(vault) = &body.object {
            return self.team_apply_vault(record, vault, &body);
        }
        if let SharedObject::AttachmentChunk(chunk) = &body.object {
            return self.team_apply_chunk(record, chunk);
        }
        // A claimed link opens nothing until the board's repository is this
        // checkout's (T-1612): the board's own record is read for its
        // fingerprint, everything else waits encrypted.
        if let Some(awaiting) = state.awaiting_repo.clone() {
            match &body.object {
                SharedObject::Board(shared) if record.object == ObjectId(BOARD_OBJECT) => {
                    if !seat::repo_matches(&awaiting, shared.repo_fingerprint.as_ref()) {
                        self.team_repo_mismatch(board);
                        return ApplyOutcome::Deferred;
                    }
                    let state = self.team.state.as_mut().expect("sharing state");
                    state.repo_fingerprint =
                        Some(shared.repo_fingerprint.clone().unwrap_or_default());
                    if let Some(a) = state.awaiting_repo.as_mut() {
                        a.matched = true;
                    }
                    self.team.state_dirty = true;
                }
                // Content waits too until a directory names this computer
                // an owner: until then it is no one's seat here.
                _ if !awaiting.matched || state.link_sas.is_some() => {
                    return ApplyOutcome::Deferred
                }
                _ => {}
            }
        }
        let state = self.team.state.as_ref().expect("sharing state");
        if record.object == ObjectId(MEMBERS_OBJECT) {
            return ApplyOutcome::Rejected;
        }
        let object = record.object.to_hex();
        if let Some(published) = state.revision(&object) {
            let retained = record.revision == published
                && state
                    .pending_records
                    .iter()
                    .any(|p| p.matches(record) && p.publication.is_some());
            if record.revision <= published && !retained {
                self.feed.board_detail(
                    "mesimon",
                    "team_revision_refused",
                    "refused",
                    &format!(
                        "object {object}: received revision {}, published revision {published}",
                        record.revision
                    ),
                );
                return ApplyOutcome::Rejected;
            }
        }
        // The seat's say (T-1619), before anything below can hold the
        // content back: a record from outside the seat taints its ticket for
        // good (B4), arriving under a local edit or before its parent too; a
        // number an owner published is learned, and the owner's counter moves
        // this computer's reservations past it even while a board record of
        // its own waits to go (B5, A4).
        match &body.object {
            SharedObject::Board(shared) => self.team_take_next_key(shared.next_key),
            SharedObject::Ticket(shared) => {
                let id = ulid::Ulid::from(record.object);
                if shared.tainted || !own_seat {
                    self.team_taint_ticket(id);
                }
                // Only an owner's number, and only one in the board's range
                // near its counter (T-1627).
                match shared
                    .canonical_key
                    .filter(|_| from_owner)
                    .filter(|k| keys::accepts_canonical(*k))
                {
                    Some(k) if shared.deleted => self.team_take_next_key(k),
                    Some(k) => self.team_learn_canonical(id, k),
                    None => {}
                }
            }
            SharedObject::Note(note) if !own_seat => self.team_taint_ticket(note.ticket),
            _ => {}
        }
        let state = self.team.state.as_ref().expect("sharing state");
        let name = mesimon_core::text::scrub_text(&author.display_name);
        let member = Principal::Remote { member: name.clone() };
        // Defer dependencies before accepting a content intent. Broadcasts
        // during application are suppressed until publication is finalized.
        let key = record.object.to_hex();
        let queued = state.outbox.iter().find(|o| o.object == key);
        // An outbox entry may only assign a number, repair taint, or
        // reflect note bodies arriving separately. None edits the ticket's
        // placement, title or tags. Check the board as well as the queued
        // bytes: a real edit can follow a put already in flight.
        let retained = state.pending_records.iter().find(|p| p.matches(record)).cloned();
        let draft = queued.and_then(|entry| {
            // A later edit made during a retained apply keeps its own protection.
            if retained.as_ref().is_some_and(|p| p.publication.is_some()) {
                return None;
            }
            let SharedObject::Ticket(incoming) = &body.object else { return None };
            if incoming.deleted {
                return None;
            }
            let t = self.board.ticket(ulid::Ulid::from(record.object))?;
            let local = self.team_ticket_body(t);
            let published = state.published.get(&key)?;
            let same_scalars = |b: &RecordBody| match &published.ticket_scalars {
                Some(base) => project::ticket_scalars(b).as_ref() == Some(base),
                // Older publications have only the full digest.
                None => published_ticket_content(state, &key, b).is_some(),
            };
            (same_scalars(&entry.body) && same_scalars(&local)).then(|| {
                if published_ticket_content(state, &key, &local).is_some() {
                    TicketDraft::Authority
                } else {
                    TicketDraft::NoteOrder
                }
            })
        });
        let keep_note_order = matches!(draft, Some(TicketDraft::NoteOrder))
            || retained.as_ref().is_some_and(|p| p.keep_note_order);
        let mut pending = queued.is_some() && draft.is_none();
        // Columns and their tag vocabulary travel as separate records. Retry
        // through the durable dependency queue before publishing either the
        // new settings or their revision with an unresolved tag reference.
        if !pending
            && matches!(&body.object, SharedObject::Columns(cols)
            if cols.columns.iter().flat_map(shared_entry_blockers)
                .any(|tag| self.board.tag_def(tag.group, &tag.name).is_none()))
        {
            return ApplyOutcome::Deferred;
        }
        // A note can arrive before its parent. It has not been accepted
        // yet: publishing it here would make its own retry stale.
        if !pending
            && matches!(&body.object, SharedObject::Note(note)
                if !note.deleted && self.board.ticket(note.ticket).is_none())
        {
            return ApplyOutcome::Deferred;
        }
        // An archive or a tombstone waits for the ticket's `!` terminal here
        // (T-2030), as this computer's own archive does: off the board
        // nothing would list the shell. The retry takes it once it closed.
        if !pending
            && matches!(&body.object, SharedObject::Ticket(t) if t.deleted || t.archived)
            && self
                .board
                .ticket(ulid::Ulid::from(record.object))
                .is_some_and(|t| !t.is_archived() && self.terminal_holds(t.id))
        {
            return ApplyOutcome::Deferred;
        }
        if !pending
            && self.columns_barred
            && matches!(&body.object, SharedObject::Ticket(t)
                if !t.deleted && self.board.ticket(ulid::Ulid::from(record.object)).is_none())
        {
            return ApplyOutcome::Deferred;
        }
        // Ticket and Columns records travel independently. Publishing the
        // landing-column fallback here would turn a delivery order into a move.
        if !pending
            && matches!(&body.object, SharedObject::Ticket(t)
            if !t.deleted && !t.archived && self.board.column(&t.column).is_none()
                && mesimon_core::board::sanitize_column_name(&t.column).as_ref() == Some(&t.column))
            && !self.team_columns_caught_up(board, state)
        {
            return ApplyOutcome::Deferred;
        }
        let local_before = self.team_local_snapshot(record.object, &body);
        if matches!(body.object, SharedObject::Ticket(_) | SharedObject::Note(_))
            && local_before.is_none()
        {
            self.team.error = Some(format!(
                "local content for shared object {key} could not be inspected; record retained for retry"
            ));
            return ApplyOutcome::Deferred;
        }
        let already_applied = retained.as_ref().is_some_and(|p| {
            p.publication.is_some()
                && local_before.as_ref().is_some_and(|s| p.local_after.as_ref() == Some(&s.digest))
        });
        if let Some(intent) = retained.as_ref().filter(|p| p.publication.is_some() && !pending) {
            if let Some(current) = &local_before {
                if intent.local_before.as_ref() != Some(current)
                    && intent.local_after.as_ref() != Some(&current.digest)
                    && !intent.local_intermediate.contains(&current.digest)
                {
                    // A durable local write happened after this intent. It may
                    // have outlived an unsaved outbox: reconstruct that edit.
                    if let Some(local) = self.team_local_body(record.object, &body) {
                        let state = self.team.state.as_mut().expect("sharing state");
                        if !matches!(local.object, SharedObject::Note(_)) || !state.notes_withheld {
                            state.enqueue(record.object, local, None);
                        }
                        pending = true;
                    }
                }
            }
        }
        if !self.team_can_retain(record, false) {
            return ApplyOutcome::Deferred;
        }
        let publication = Published {
            revision: record.revision,
            digest: project::digest(&body),
            ticket_scalars: project::ticket_scalars(&body),
            kind: kind_of(&body),
            by: Some(name),
        };
        let note_rev = match &body.object {
            SharedObject::Note(note) if !note.deleted => Some(
                self.board
                    .ticket(note.ticket)
                    .and_then(|t| t.notes.iter().find(|n| n.id == ulid::Ulid::from(record.object)))
                    .map_or(1, |n| n.rev.saturating_add(1)),
            ),
            _ => None,
        };
        let applied_at =
            retained.as_ref().and_then(|p| p.applied_at.clone()).unwrap_or_else(now_iso);
        let target_rev = retained.as_ref().and_then(|p| p.note_rev).or(note_rev);
        // The publication describes the signed record. Its apply intent can
        // preserve a locally reordered note list while taking the peer's move.
        let mut body = body;
        if let SharedObject::Ticket(t) = &mut body.object {
            if keep_note_order {
                t.notes.clear(); // team_apply_ticket keeps the current order.
            }
        }
        let (local_after, local_intermediate) =
            self.team_expected_local_digest(record.object, &body, &member, target_rev, &applied_at);
        let state = self.team.state.as_mut().expect("sharing state");
        if draft.is_some() {
            // Retire its operation with the durable incoming intent. The next
            // diff projects our number and note order over the applied
            // content. A late receipt for the retired operation is harmless.
            state.outbox.retain(|o| o.object != key);
        }
        state.remember_revision(&key, record.revision);
        // Only an owner's number is the ticket's published one (FABLE-M8,
        // T-1627): a teammate's record naming any is the seat's to heal.
        if let Some(a) = project::Authority::of(&body) {
            let canonical = a.canonical.filter(|_| from_owner);
            state.published_authority.insert(key.clone(), (canonical, a.tainted));
        }
        if let Some(entry) = state.pending_records.iter_mut().find(|p| p.matches(record)) {
            if entry.publication.is_none() {
                entry.publication = Some(publication);
                entry.note_rev = target_rev;
                entry.keep_note_order = keep_note_order;
                entry.local_before = local_before;
                entry.local_after = local_after;
                entry.local_intermediate = local_intermediate;
                entry.applied_at = Some(applied_at.clone());
            }
        } else {
            state.pending_records.push(PendingRecord {
                record: record.clone(),
                publication: Some(publication),
                note_rev: target_rev,
                keep_note_order,
                local_before,
                local_after,
                local_intermediate,
                applied_at: Some(applied_at.clone()),
                deferred_ms: 0,
            });
        }
        self.team.state_dirty = true;
        // The floor and exact recoverable intent precede every content write.
        if !self.team_save() {
            return ApplyOutcome::Deferred;
        }
        if pending || already_applied {
            return ApplyOutcome::Applied;
        }
        // The content write alone touches the board and the note revisions:
        // every refusal above left both as they were, so the snapshot a
        // failed write restores is taken here, not per record received.
        let board_before = self.board.clone();
        let notes_before = self.team.note_revs.clone();
        self.team.applying = true;
        let schema = body.schema;
        let result = match body.object {
            SharedObject::Ticket(shared) => {
                let id = ulid::Ulid::from(record.object);
                self.team_apply_ticket(id, shared, &member, own_seat, &applied_at)
            }
            SharedObject::Note(note) => {
                let rev = self
                    .team
                    .state
                    .as_ref()
                    .and_then(|s| s.pending_records.iter().find(|p| p.matches(record)))
                    .and_then(|p| p.note_rev);
                self.team_apply_note(
                    ulid::Ulid::from(record.object),
                    note,
                    &member,
                    rev,
                    &applied_at,
                    record.record.author,
                )
            }
            SharedObject::Columns(SharedColumns { names, columns }) => {
                // From schema 3 the record lists every column's settings, so
                // a named column it leaves out has every default again.
                self.team_apply_columns(names.clone());
                self.team_apply_column_settings(&names, &columns, schema >= 3);
                store::save_columns(&self.paths, &self.board)
            }
            SharedObject::Tags(tags) => self.team_apply_tags(tags),
            SharedObject::Members { .. } => unreachable!("directory applied above"),
            // Applied above, or refused there before any write.
            SharedObject::AttachmentChunk(_)
            | SharedObject::SeatVault(_)
            | SharedObject::SeatCrownDoc(_)
            | SharedObject::SeatHands(_)
            | SharedObject::SeatPresence(_)
            | SharedObject::SeatControl(_) => Ok(()),
            // Its counter was taken above, a board record of ours pending or not.
            SharedObject::Board(SharedBoard { title, notes_withheld, .. }) => {
                if let Some(state) = self.team.state.as_mut() {
                    state.title = Some(sanitize_title(&title));
                    // The owner's titles-only choice holds on every computer
                    // of its seat (T-1627). A teammate's notes are its own.
                    if let Some(withheld) = notes_withheld.filter(|_| state.is_owner()) {
                        if state.notes_withheld != withheld {
                            state.notes_withheld = withheld;
                            for p in state.published.values_mut().filter(|p| p.kind == "note") {
                                p.digest.clear();
                            }
                            self.team.note_revs.clear();
                        }
                    }
                }
                Ok(())
            }
        };
        self.team.applying = false;
        match result {
            Ok(()) => ApplyOutcome::Applied,
            Err(error) => {
                self.board = board_before;
                self.team.note_revs = notes_before;
                self.team.error = Some(format!("applying shared object {key}: {error}"));
                ApplyOutcome::Deferred
            }
        }
    }

    /// The order a teammate's record gives ticket `id`, as this board stores
    /// it (T-1627): its own when it is a key this board could have made, else
    /// the ticket's current one, else the top of the board. One rule for the
    /// write and for the digest a saved intent expects.
    fn team_incoming_order(&self, id: ulid::Ulid, order: &str) -> String {
        if mesimon_core::fracindex::is_valid(order) {
            return order.to_owned();
        }
        if let Some(t) = self.board.ticket(id) {
            return t.order.clone();
        }
        let first = self
            .board
            .tickets
            .iter()
            .map(|t| t.order.as_str())
            .filter(|o| mesimon_core::fracindex::is_valid(o))
            .min()
            .unwrap_or("");
        mesimon_core::fracindex::between("", first)
    }

    fn team_apply_ticket(
        &mut self,
        id: ulid::Ulid,
        shared: mesimon_core::team::SharedTicket,
        by: &Principal,
        own_seat: bool,
        applied_at: &str,
    ) -> Result<()> {
        if self.ticket_stranded(id) {
            anyhow::bail!("{STRANDED}");
        }
        let now = now_iso();
        let exists = self.board.ticket(id).is_some();
        if shared.deleted {
            if exists && !self.board.ticket(id).is_some_and(Ticket::is_archived) {
                let by_word = by.note_author();
                if let Some(t) = self.board.ticket_mut(id) {
                    t.archived =
                        Some(Archived { at: now, by: by_word, until: None, needs_you: false });
                }
                self.feed.board(by.actor(), "team_archive", Some(id));
            }
            if let Some(ticket) = self.board.ticket(id) {
                store::save_ticket(&self.paths, ticket)?;
            }
            return Ok(());
        }
        let column = if self.board.column(&shared.column).is_some() {
            shared.column.clone()
        } else {
            self.board.landing_column().unwrap_or_default()
        };
        let tainted = self.team.state.as_ref().is_some_and(|s| s.tainted_tickets.contains(&id));
        if !exists {
            if self.columns_barred {
                anyhow::bail!("columns are unavailable");
            }
            // Its canonical key where one is known and free here, else its
            // provisional one (B5): never a number of this computer's own.
            let short_key = self
                .team
                .state
                .as_ref()
                .and_then(|s| s.canonical_keys.get(&id))
                .map(|n| keys::canonical_key(*n))
                .filter(|k| !self.board.tickets.iter().any(|t| t.short_key == *k))
                .unwrap_or_else(|| mesimon_core::team::provisional_key(id));
            // A key is one ticket's directory (FABLE-M6, T-1627): a ULID whose
            // tail another ticket's provisional key already names, or a
            // directory on disk no ticket here owns, waits rather than write
            // over another ticket's `ticket.toml`.
            if let Some(other) =
                self.board.tickets.iter().find(|t| t.short_key == short_key && t.id != id)
            {
                self.feed.board_detail(
                    "relay",
                    "team_key_collision",
                    "deferred",
                    &format!("{id} would take {short_key}, which is {}", other.id),
                );
                anyhow::bail!("the key {short_key} is another ticket's");
            }
            // The same ticket's own directory (T-1631, A-M3): a create that
            // wrote it before `save_columns` failed is finished on its retry,
            // never deferred for good.
            let held_elsewhere = match store::key_dir(&self.paths, &short_key) {
                store::KeyDir::Free => false,
                store::KeyDir::Holds(holder) => holder != id,
                store::KeyDir::Unreadable => true,
            };
            if held_elsewhere {
                self.feed.board_detail(
                    "relay",
                    "team_key_collision",
                    "deferred",
                    &format!("{id} would take {short_key}, whose directory is on disk"),
                );
                anyhow::bail!("the key {short_key} is held on disk");
            }
            let t = Ticket {
                id,
                short_key,
                title: sanitize_title(&shared.title),
                column,
                // An order or a stamp this board could not have made is
                // replaced, never stored (T-1627).
                order: self.team_incoming_order(id, &shared.order),
                created_at: if project::valid_stamp(&shared.created_at) {
                    shared.created_at.clone()
                } else {
                    applied_at.to_owned()
                },
                // The record's own author word — `member:<name>` since the
                // projection spells every maker that way (T-335) — so every
                // copy projects the same bytes and none echoes the ticket
                // back. A record from before that spelling names its
                // signer, as it did.
                created_by: project::member_word(&shared.created_by)
                    .unwrap_or_else(|| by.note_author()),
                created_from: None,
                entered_at: Some(now.clone()),
                previous_column: None,
                picked: None,
                last_agent_wake_at: None,
                woke_at: None,
                manual_merge: false,
                // Never the local composer's automation: a teammate's ticket
                // is data until the owner starts it. Another of the person's
                // own computers, attested by the seat's chain, is the person.
                execution_policy: if own_seat && !tainted {
                    ExecutionPolicy::LocalAutomation
                } else {
                    ExecutionPolicy::OwnerOnly
                },
                workspace_defaulted: false,
                asks_sent: 0,
                ask_baseline: 0,
                first_ask_ms: None,
                ask_landing_id: Some(String::new()),
                prs_aside: Vec::new(),
                work_counts: Default::default(),
                tier: None,
                import_origin: None,
                assistant: Default::default(),
                envelope: None,
                raised: None,
                helper_hands: Vec::new(),
                open_hands: Vec::new(),
                closed_hands: Vec::new(),
                workspace: None,
                tags: project::shared_tags(&shared.tags),
                notes: Vec::new(),
                archived: shared.archived.then(|| Archived {
                    at: now.clone(),
                    by: by.note_author(),
                    until: None,
                    needs_you: false,
                }),
            };
            store::save_ticket(&self.paths, &t)?;
            self.board.tickets.push(t);
            store::save_columns(&self.paths, &self.board)?;
            self.feed.board(by.actor(), "team_create", Some(id));
            self.broadcast();
            return Ok(());
        }
        let (from, was_archived) =
            self.board.ticket(id).map(|t| (t.column.clone(), t.is_archived())).unwrap_or_default();
        if from != column && !was_archived && !shared.archived {
            if let Err(why) = self.place_ticket(id, &column, Position::Top, by, None, "team") {
                // The board's own rules held (the DONE gate, say). The next
                // diff sends the local truth back.
                self.feed.board(by.actor(), &format!("team_move_refused:{why}"), Some(id));
            }
        }
        let by_word = by.note_author();
        let order = self.team_incoming_order(id, &shared.order);
        // A teammate's reorder is a move by hand (T-1035).
        if self.board.ticket(id).is_some_and(|t| t.order != order) {
            self.hand_moved(id, "a teammate");
        }
        let title = sanitize_title(&shared.title);
        let notes = shared.notes.clone();
        let archive = shared.archived;
        let tags = project::shared_tags(&shared.tags);
        let was_done = self.ticked_done(id);
        if let Some(t) = self.board.ticket_mut(id) {
            t.title = title;
            t.order = order;
            t.tags = tags;
            if archive && t.archived.is_none() {
                t.work_counts.turn = None;
                let closed_ms = now_ms();
                t.with_person_hands(|h| {
                    mesimon_core::person_hand::change(
                        h,
                        mesimon_core::person_hand::Change::Archive { by: &by_word },
                        closed_ms,
                    )
                })
                .ok();
                t.archived = Some(Archived { at: now, by: by_word, until: None, needs_you: false });
            } else if !archive && t.archived.is_some() {
                t.archived = None;
            }
            if !notes.is_empty() {
                t.notes
                    .sort_by_key(|n| notes.iter().position(|id| *id == n.id).unwrap_or(usize::MAX));
                t.lead_with_description();
            }
        }
        store::save_ticket(&self.paths, self.board.ticket(id).expect("existing ticket"))?;
        // A teammate's archive is done to the stories that name the ticket,
        // and its return an open box, as this board's own are (T-2065).
        self.ticked_child(id, was_done);
        self.feed.board(by.actor(), "team_update", Some(id));
        self.broadcast();
        Ok(())
    }

    fn team_apply_note(
        &mut self,
        note: ulid::Ulid,
        shared: mesimon_core::team::SharedNote,
        by: &Principal,
        target_rev: Option<u64>,
        applied_at: &str,
        note_author: DeviceId,
    ) -> Result<()> {
        let Some(t) = self.board.ticket(shared.ticket) else { return Ok(()) };
        if self.ticket_stranded(t.id) {
            anyhow::bail!("{STRANDED}");
        }
        let mut updated = t.clone();
        let key = t.short_key.clone();
        let ticket = t.id;
        let ticked_before = self.ticked_before(ticket);
        if shared.deleted {
            // The body last: a ticket not saved still lists the note.
            updated.notes.retain(|n| n.id != note);
            store::save_ticket(&self.paths, &updated)?;
            store::delete_note(&self.paths, &key, note)?;
            *self.board.ticket_mut(ticket).expect("existing ticket") = updated;
            self.subtasks.remove((ticket, note));
            self.team.note_revs.remove(&note);
            self.team_retire_note_attachments(note, |_| true);
            self.ticked_noted(ticket, ticked_before);
            self.broadcast();
            return Ok(());
        }
        let text = sanitize_note(&shared.body);
        // What a ticket that is then not saved puts back (T-2033): the note's
        // last body, or no file where it had none.
        let previous = match store::read_note(&self.paths, &key, note) {
            Ok(old) => Some(old),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => anyhow::bail!("could not read the note: {e}"),
        };
        store::save_note(&self.paths, &key, note, &text)?;
        let name = note_name(&text);
        let now = applied_at.to_owned();
        let author = by.note_author();
        let rev = target_rev.expect("note content intent carries its local revision");
        let helper = project::note_helper(updated.note(note), &shared);
        // The copy just taken lacks the helper's name this board gave it: the
        // next diff says it again, for the boards that read it from here.
        let mut unnamed = false;
        match updated.notes.iter_mut().find(|n| n.id == note) {
            Some(n) => {
                unnamed = helper.is_some()
                    && shared.helper.is_none()
                    && !n.created_by.starts_with("member:");
                n.helper = helper;
                n.name = name;
                n.rev = rev;
                n.edited_at = now;
                n.edited_by = author;
            }
            None => {
                updated.notes.push(NoteMeta {
                    id: note,
                    name,
                    rev,
                    created_at: now.clone(),
                    created_by: author.clone(),
                    edited_at: now,
                    edited_by: author,
                    helper,
                    artifact: None,
                });
            }
        }
        updated.lead_with_description();
        if let Err(e) = self.save_noted_ticket(&updated) {
            // The old metadata stands, so the new words must not stand under
            // it: a helper's would read as the ticket's own. The retry writes
            // both again.
            let restored = match previous {
                Some(old) => store::save_note(&self.paths, &key, note, &old),
                None => store::delete_note(&self.paths, &key, note),
            };
            if let Err(r) = restored {
                anyhow::bail!("{e}; the note's old text could not be put back: {r:#}");
            }
            anyhow::bail!(e);
        }
        self.subtasks.saved(&updated, note, &text);
        *self.board.ticket_mut(ticket).expect("existing ticket") = updated;
        self.ticked_noted(ticket, ticked_before);
        if unnamed {
            self.team.note_revs.remove(&note);
        } else {
            self.team.note_revs.insert(note, (rev, ticket));
        }
        self.feed.board(by.actor(), "team_note", Some(ticket));
        self.team_await_attachments(ticket, note, note_author, &shared.attachments);
        self.broadcast();
        Ok(())
    }

    /// An owner's columns are the columns (on a joined board, and on each
    /// computer of the seat): missing ones are added and the order is
    /// theirs. Extra local columns stay.
    fn team_apply_columns(&mut self, names: Vec<String>) {
        let mut changed = false;
        let mut previous: Option<String> = None;
        // A column's name as the board's own rule takes it (T-1627).
        let names: Vec<String> =
            names.iter().filter_map(|n| mesimon_core::board::sanitize_column_name(n)).collect();
        for name in names.iter().filter(|n| !n.trim().is_empty()) {
            if self.board.column(name).is_none()
                && self.board.add_column(name.clone(), previous.as_deref()).is_ok()
            {
                changed = true;
            }
            if let Some(prev) = &previous {
                let order: Vec<String> =
                    self.board.columns.iter().map(|c| c.name.clone()).collect();
                let (Some(p), Some(n)) =
                    (order.iter().position(|c| c == prev), order.iter().position(|c| c == name))
                else {
                    continue;
                };
                if n < p {
                    let after_prev = order.get(p + 1).cloned();
                    if self.board.reorder_column(name, after_prev.as_deref()).is_ok() {
                        changed = true;
                    }
                }
            }
            previous = Some(name.clone());
        }
        if changed {
            self.persist_columns();
            self.broadcast();
        }
    }
}

// ---- the shared plane (T-1619): keys, taint, columns, tags, attachments ---

impl Daemon {
    /// This computer is one of the seat's verified owners: the person's own.
    fn team_local_owner(&self) -> bool {
        match (self.team.state.as_ref(), self.seat_me()) {
            (Some(state), Some(me)) => state.is_seat_owner(&me),
            _ => false,
        }
    }

    /// A crown's proposal and a board shared with others (T-1573): `Err`
    /// where this computer may not change the board's columns at all (a
    /// joined board it does not own, whose owner's next record would undo a
    /// local edit), else whether a column change here is shared.
    pub(super) fn team_setup_proposal(&self, noun: &str) -> Result<bool, String> {
        let Some(state) = self.team.state.as_ref() else { return Ok(false) };
        if self.team_local_owner() {
            return Ok(self.team_sharing());
        }
        Err(format!("this board's {noun} are {}'s", state.owner_name))
    }

    /// Whether board sharing is enabled for this daemon.
    fn team_sharing(&self) -> bool {
        #[cfg(test)]
        {
            self.team.sharing_on
        }
        #[cfg(not(test))]
        {
            mesimon_core::team::enabled()
        }
    }

    /// Signed in, sharing on, and the relay answering.
    fn team_online(&self) -> bool {
        self.team_sharing()
            && self.team.signed_in()
            && !matches!(self.team.sync_word, "offline" | "error" | "frozen" | "gone")
    }

    /// What a ticket's record says that only the seat decides (B4, B5). A
    /// ticket is tainted when its policy keeps automation off, when anything
    /// from outside the seat ever touched it, or when this computer is not
    /// the seat's at all (a teammate's edits are never the owner's).
    fn team_authority(&self, t: &Ticket) -> project::Authority {
        let Some(state) = self.team.state.as_ref() else { return Default::default() };
        project::Authority {
            canonical: state.canonical_of(t.id),
            tainted: !t.effective_execution_policy().allows_automation()
                || state.tainted_tickets.contains(&t.id)
                || !self.team_local_owner(),
        }
    }

    /// The board as this computer shares it.
    fn team_projection(&self) -> BTreeMap<ObjectId, RecordBody> {
        let Some(state) = self.team.state.as_ref() else { return BTreeMap::new() };
        let title = self.team_board_title();
        let me = self.team.device.as_ref().map(|d| d.display_name.clone()).unwrap_or_default();
        let authority = |t: &Ticket| self.team_authority(t);
        project::project(
            &self.board,
            &project::View {
                owner: state.is_owner(),
                title: &title,
                notes: !state.notes_withheld,
                me: &me,
                fingerprint: state.repo_fingerprint.as_ref(),
                next_key: state.board_next_key(),
                authority: &authority,
            },
        )
    }

    /// The numbers no new ticket may take: a key on this board, a number a
    /// ticket holds or one reserved.
    fn team_taken_numbers(&self) -> BTreeSet<u64> {
        let mut taken: BTreeSet<u64> = self
            .board
            .tickets
            .iter()
            .filter_map(|t| keys::canonical_number(&t.short_key))
            .collect();
        if let Some(state) = self.team.state.as_ref() {
            taken.extend(state.canonical_keys.values());
            taken.extend(state.key_reservations.values().map(|r| r.n));
        }
        taken
    }

    /// The next number this computer may take. Alone in the seat, its own
    /// counter counts too: a number it gave a ticket since deleted may name
    /// a branch still.
    fn team_pick_number(&self) -> Option<u64> {
        let Some(state) = self.team.state.as_ref() else {
            return self.board.next_key.checked_add(1);
        };
        let mut base = state.board_next_key();
        if !state.mints_by_reservation() {
            base = base.max(self.board.next_key);
        }
        let taken = self.team_taken_numbers();
        // A number whose directory is on disk is taken too (T-1631): its
        // ticket file, a write and a failed write's cleanup are another's.
        keys::pick_number(base, |n| {
            taken.contains(&n)
                || store::key_dir(&self.paths, &keys::canonical_key(n)) != store::KeyDir::Free
        })
    }

    /// The key a ticket made here is born with on a shared board (B5): its
    /// canonical `T-<n>` from the counter when this computer is the seat's
    /// only owner, else its provisional `P-<ulid8>`, promoted later. `None`
    /// off a shared board: the board's own counter, as ever.
    pub(super) fn team_mint_key(&mut self, id: ulid::Ulid) -> Option<String> {
        if !self.team_sharing() {
            return None;
        }
        let state = self.team.state.as_ref()?;
        state.board_id()?;
        if self.team_local_owner() && !state.mints_by_reservation() {
            // The board's numbers are spent: the ticket keeps its provisional
            // key rather than take a number twice.
            let Some(n) = self.team_pick_number() else {
                return Some(self.team_free_provisional_key(id));
            };
            let state = self.team.state.as_mut()?;
            state.shared_next_key = state.shared_next_key.max(n);
            state.canonical_keys.insert(id, n);
            self.board.next_key = self.board.next_key.max(n);
            self.team.state_dirty = true;
            return Some(keys::canonical_key(n));
        }
        Some(self.team_free_provisional_key(id))
    }

    /// The narrowest provisional key of `id` no other ticket holds, on the
    /// board or on disk (T-1631, A-M2): a directory naming another ULID, or
    /// none readable, widens the key before anything of the ticket or its
    /// copied notes is written, so neither its write nor a failed write's
    /// cleanup ever touches another ticket's directory. The whole ULID is
    /// the last width, which no other ticket names.
    pub(super) fn team_free_provisional_key(&self, id: ulid::Ulid) -> String {
        for width in [8, 10, 12, 16, 20, 26] {
            let key = mesimon_core::team::provisional_key_wide(id, width);
            let on_board = self
                .board
                .tickets
                .iter()
                .any(|t| t.id != id && t.short_key.eq_ignore_ascii_case(&key));
            let on_disk = match store::key_dir(&self.paths, &key) {
                store::KeyDir::Free => false,
                store::KeyDir::Holds(holder) => holder != id,
                store::KeyDir::Unreadable => true,
            };
            if !on_board && !on_disk {
                return key;
            }
        }
        mesimon_core::team::provisional_key_wide(id, 26)
    }

    /// An owner published `k` as `id`'s number: known here from now on. A
    /// number already known is never replaced (B5); a reservation of ours
    /// for the ticket is left as a gap (A4).
    fn team_learn_canonical(&mut self, id: ulid::Ulid, k: u64) {
        let Some(state) = self.team.state.as_mut() else { return };
        if k == 0 {
            return;
        }
        match state.canonical_keys.get(&id) {
            Some(&n) if n == k => {}
            Some(&n) => self.feed.board_detail(
                "mesimon",
                "team_key_conflict",
                "kept",
                &format!("{id}: kept T-{n}, an owner named T-{k}"),
            ),
            None => {
                state.canonical_keys.insert(id, k);
                state.key_reservations.remove(&id);
                self.team.rekey_owed = true;
                self.team.state_dirty = true;
                // A promotion of ours still queued names the number that lost.
                self.team_rewrite_queued(id, |t| {
                    let was = t.canonical_key;
                    t.canonical_key = Some(k);
                    was != Some(k)
                });
                self.team_take_next_key(k);
            }
        }
    }

    /// The seat's counter moved to `next` (a board record, or a number a
    /// ticket carries): reservations of ours at or under it are picked again.
    fn team_take_next_key(&mut self, next: u64) {
        let Some(state) = self.team.state.as_mut() else { return };
        // A counter past the board's range is no counter (T-1627).
        if next <= state.shared_next_key || next > keys::MAX_KEY_NUMBER {
            return;
        }
        state.shared_next_key = next;
        self.team.state_dirty = true;
        let stale: Vec<ulid::Ulid> = state
            .key_reservations
            .iter()
            .filter(|(_, r)| !r.confirmed && r.n <= next)
            .map(|(id, _)| *id)
            .collect();
        if self.board.next_key < next {
            self.board.next_key = next;
            self.persist_columns();
        }
        for id in stale {
            if let Some(state) = self.team.state.as_mut() {
                state.key_reservations.remove(&id);
            }
            let Some(n) = self.team_pick_number() else { continue };
            if let Some(state) = self.team.state.as_mut() {
                state.key_reservations.insert(id, KeyReservation { n, confirmed: false });
            }
        }
    }

    /// Each tick: number the tickets that have none (B5, A4), then rename
    /// what can be renamed. Alone in the seat, an owner numbers every ticket
    /// at once, keeping the number its key already names where that is
    /// free. With two or more, an owner online reserves numbers for its own
    /// provisional tickets, and the seat's lowest owner for a teammate's;
    /// a ticket whose key names no number of its own is left to the owner
    /// that made it.
    fn team_keys_tick(&mut self) {
        let Some(me) = self.seat_me() else { return };
        let Some(state) = self.team.state.as_ref() else { return };
        if state.awaiting_repo.is_some() || state.link_sas.is_some() || state.needs_rejoin {
            return;
        }
        let mut changed = false;
        if state.is_seat_owner(&me) && !state.mints_by_reservation() {
            changed = self.team_number_solo();
        } else if state.is_seat_owner(&me) && self.team_online() {
            let leader = state.is_seat_leader(&me);
            let wanting: Vec<ulid::Ulid> = self
                .board
                .tickets
                .iter()
                .filter(|t| {
                    state.canonical_of(t.id).is_none()
                        && !state.key_reservations.contains_key(&t.id)
                        && mesimon_core::team::is_provisional_key_of(&t.short_key, t.id)
                        && (leader || !t.created_by.starts_with("member:"))
                })
                .map(|t| t.id)
                .collect();
            for id in wanting {
                let Some(n) = self.team_pick_number() else { break };
                let state = self.team.state.as_mut().expect("sharing state");
                if n > state.shared_next_key.saturating_add(keys::MAX_KEY_BATCH) {
                    break;
                }
                state.key_reservations.insert(id, KeyReservation { n, confirmed: false });
                changed = true;
            }
        }
        if changed {
            self.team.state_dirty = true;
            self.broadcast();
        }
        if self.team.rekey_owed {
            self.team_rekey_pass();
        }
        self.team_replay_key_spawns();
    }

    /// A file from before `note_tickets` (T-1631, A-M5): every note on the
    /// board is its ticket's from the start, so a record moving one to
    /// another ticket is refused on an upgraded computer too.
    pub(super) fn team_backfill_note_tickets(&mut self) {
        let Some(state) = self.team.state.as_mut() else { return };
        for t in &self.board.tickets {
            for n in &t.notes {
                if let std::collections::btree_map::Entry::Vacant(entry) =
                    state.note_tickets.entry(n.id)
                {
                    entry.insert(t.id);
                    self.team.state_dirty = true;
                }
            }
        }
    }

    /// Whether a failed rename left `ticket`'s directory aside: every write
    /// to it waits (T-1631, A-M4).
    pub(super) fn ticket_stranded(&self, ticket: ulid::Ulid) -> bool {
        self.team.stranded.contains(&ticket)
    }

    /// At start: a rename left aside before it that the load could not land
    /// (T-1631): its writes wait here too, and it lands once it can. The
    /// sessions, the ledger and the sharing state are read by now, so a
    /// helper's mark left with no owner comes down too (T-2032).
    pub(super) fn team_restore_stranded(&mut self) {
        self.team.stranded.extend(store::asides(&self.paths));
        self.team_land_stranded();
        self.retire_unowned_marks();
        self.seat_forget_gone_marks();
    }

    /// Land each ticket a failed rename left aside, where the key its file
    /// names is free now: it takes that key, and its writes go again.
    pub(super) fn team_land_stranded(&mut self) {
        if self.team.stranded.is_empty() {
            return;
        }
        let mut landed = false;
        for id in self.team.stranded.clone() {
            match store::land_aside(&self.paths, id) {
                store::Aside::Stuck => continue,
                store::Aside::Landed(key) => {
                    // The taint the state keeps is the ticket's before it is
                    // on the board or any start waiting on it replays (T-1636,
                    // A-M4): its file may predate the taint.
                    let tainted =
                        self.team.state.as_ref().is_some_and(|s| s.tainted_tickets.contains(&id));
                    let policy = |t: &mut Ticket| {
                        let stale = tainted && t.execution_policy != ExecutionPolicy::OwnerOnly;
                        if stale {
                            t.execution_policy = ExecutionPolicy::OwnerOnly;
                        }
                        stale
                    };
                    let mut landed_ticket = None;
                    if let Some(live) = self.board.ticket_mut(id) {
                        live.short_key = key.clone();
                        policy(live);
                        landed_ticket = Some(live.clone());
                    } else if let Some(mut t) = store::load_ticket_by_key(&self.paths, &key) {
                        // Left aside before this start, so the load never
                        // read it: on the board now, from its own file.
                        if t.id == id {
                            policy(&mut t);
                            landed_ticket = Some(t.clone());
                            self.board.tickets.push(t);
                        }
                    }
                    // Saved whatever the file said: the landed directory's
                    // file is the one a restart reads.
                    if let Some(t) = &landed_ticket {
                        self.subtasks.load(t);
                    }
                    if let Some(t) = landed_ticket.filter(|_| tainted) {
                        if let Err(e) = store::save_ticket(&self.paths, &t) {
                            self.team.error = Some(format!("keeping a ticket owner-only: {e:#}"));
                        }
                    }
                    self.feed.board_detail(
                        "mesimon",
                        "team_rekey",
                        "landed",
                        &format!("a ticket left aside is {key} now"),
                    );
                    self.team.promoted.push(id);
                }
                store::Aside::Gone => {}
            }
            self.team.stranded.remove(&id);
            landed = true;
        }
        if !landed {
            return;
        }
        self.restore_landed_raises();
        // What waited on it goes now (T-1631): its notes' tickets, the
        // attachments whose chunks came while it was aside, the records
        // deferred meanwhile and the starts that waited on its key.
        self.team_backfill_note_tickets();
        self.team_assemble_attachments();
        self.team_retry_pending();
        self.team_replay_key_spawns();
        if self.team.state_dirty {
            self.team_save();
        }
        self.broadcast();
    }

    /// Alone in the seat, number every ticket that has no number yet,
    /// keeping the one its key names where no other ticket holds it; the
    /// counter starts from this board's own, so a number a deleted ticket
    /// had is never minted again. Whether any was numbered.
    fn team_number_solo(&mut self) -> bool {
        let Some(state) = self.team.state.as_mut() else { return false };
        // The local counter as far as the board's range goes (T-1627).
        let local = self.board.next_key.min(keys::MAX_KEY_NUMBER);
        if state.shared_next_key < local {
            state.shared_next_key = local;
            self.team.state_dirty = true;
        }
        let unnumbered: Vec<(ulid::Ulid, String)> = self
            .board
            .tickets
            .iter()
            .filter(|t| state.canonical_of(t.id).is_none())
            .map(|t| (t.id, t.short_key.clone()))
            .collect();
        let mut changed = false;
        for (id, key) in unnumbered {
            let state = self.team.state.as_ref().expect("sharing state");
            let claimed = |n: u64| {
                state.canonical_keys.iter().any(|(t, v)| *v == n && *t != id)
                    || state.key_reservations.iter().any(|(t, r)| r.n == n && *t != id)
            };
            let n = match keys::canonical_number(&key) {
                Some(m) if !claimed(m) => m,
                _ => match self.team_pick_number() {
                    Some(n) => n,
                    None => break,
                },
            };
            let state = self.team.state.as_mut().expect("sharing state");
            state.key_reservations.remove(&id);
            state.canonical_keys.insert(id, n);
            state.shared_next_key = state.shared_next_key.max(n);
            if self.board.next_key < n {
                self.board.next_key = n;
                self.persist_columns();
            }
            self.team.rekey_owed = true;
            self.team.state_dirty = true;
            changed = true;
        }
        changed
    }

    /// Rename every ticket whose canonical number is known and whose key is
    /// not it yet, where the rename is safe: no session ever ran on it and no
    /// worktree is bound to it (a key names a branch and a pane), and no
    /// ticket kept here holds the key. A chain (`T-3 → T-7` while `T-7 →
    /// T-9`) runs in two phases, every source moved aside first.
    fn team_rekey_pass(&mut self) {
        self.team.rekey_owed = false;
        let Some(state) = self.team.state.as_ref() else { return };
        let now: BTreeSet<String> =
            self.board.tickets.iter().map(|t| t.short_key.clone()).collect();
        let moves: Vec<keys::Rekey> = self
            .board
            .tickets
            .iter()
            .filter(|t| !self.team.stranded.contains(&t.id))
            .filter_map(|t| {
                let want = keys::canonical_key(*state.canonical_keys.get(&t.id)?);
                (t.short_key != want
                    && !self.board.sessions.iter().any(|s| s.ticket == t.id)
                    && !self.worktrees.contains_key(&t.id))
                .then(|| keys::Rekey { ticket: t.id, from: t.short_key.clone(), to: want })
            })
            .collect();
        let plan = keys::plan(moves, &now);
        if plan.is_empty() {
            return;
        }
        let renamed: Vec<(String, Ticket)> = plan
            .iter()
            .filter_map(|m| {
                let mut t = self.board.ticket(m.ticket)?.clone();
                t.short_key = m.to.clone();
                Some((m.from.clone(), t))
            })
            .collect();
        let result = store::rekey_tickets(&self.paths, &renamed);
        let moved: Vec<usize> = match &result {
            Ok(()) => (0..renamed.len()).collect(),
            Err((done, stranded, _)) => {
                self.team.stranded.extend(stranded.iter().copied());
                done.clone()
            }
        };
        for (from, t) in moved.iter().map(|i| &renamed[*i]) {
            if let Some(live) = self.board.ticket_mut(t.id) {
                live.short_key = t.short_key.clone();
                self.subtasks.load(live);
            }
            self.feed.board_detail(
                "mesimon",
                "team_rekey",
                "renamed",
                &format!("{from} is {} now", t.short_key),
            );
            self.team.promoted.push(t.id);
        }
        if let Err((_, _, e)) = result {
            self.team.error = Some(format!("renaming a ticket to its permanent key: {e:#}"));
        }
        self.broadcast();
    }

    /// The starts that waited for a ticket renamed since: run on the tick,
    /// never from inside a start's own gate.
    fn team_replay_key_spawns(&mut self) {
        let promoted = std::mem::take(&mut self.team.promoted);
        if promoted.is_empty() {
            return;
        }
        let (ready, waiting): (Vec<KeySpawn>, Vec<KeySpawn>) =
            std::mem::take(&mut self.team.key_spawns)
                .into_iter()
                .partition(|s| promoted.contains(&s.ticket));
        self.team.key_spawns = waiting;
        for s in ready {
            let seat = HelperSlot::key(s.ticket, s.helper.as_ref());
            let helper = s.helper.as_ref().map_or_else(String::new, |h| self.slot_words(h));
            let answer = self.spawn_in_seat(
                s.ticket,
                s.helper,
                s.kind,
                s.submit_prompt,
                s.prompt,
                s.source,
                s.plan,
            );
            if let (Response::Err { message }, Some(crown)) = (answer, s.source.started_by()) {
                self.feed.board("daemon", "spawn_replay_failed", Some(s.ticket));
                self.crown_start_failed(crown, seat, &helper, &message);
            }
        }
    }

    /// A start on a ticket whose key is still provisional (B5): a pane, a
    /// branch and a worktree are named by the key, so none is made before
    /// the permanent one. An owner computer online waits for its number
    /// (the start runs once the ticket is renamed); any other computer is
    /// refused. A ticket whose number is known but whose rename was held
    /// (its key taken here) starts as it is.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn team_start_gate(
        &mut self,
        ticket: ulid::Ulid,
        helper: &Option<HelperSlot>,
        kind: SessionKind,
        submit_prompt: bool,
        prompt: &Option<String>,
        source: SpawnSource,
        plan: bool,
    ) -> Option<Response> {
        // One seat's, whichever session each attempt would make.
        let same_start = |s: &KeySpawn| {
            let same_seat = match (&s.helper, helper) {
                (None, None) => true,
                (Some(o), Some(h)) => o.same_place(&h.role, &h.tier),
                _ => false,
            };
            s.ticket == ticket && same_seat && s.kind == kind
        };
        if !self.team_key_pending(ticket) {
            // Renamed just now, or numbered: this start is the one that
            // runs, and a queued one for the same seat would be a second.
            self.team.key_spawns.retain(|s| !same_start(s));
            return None;
        }
        if !(self.team_local_owner() && self.team_online()) {
            return Some(Response::Err { message: KEY_GATE.into() });
        }
        let spawn = KeySpawn {
            ticket,
            helper: helper.clone(),
            kind,
            submit_prompt,
            prompt: prompt.clone(),
            source,
            plan,
        };
        if !self.team.key_spawns.iter().any(same_start) {
            self.team.key_spawns.push(spawn);
        }
        // The leader numbers a teammate's ticket by itself; any owner
        // numbers one it was asked to start.
        let reserve =
            self.team.state.as_ref().is_some_and(|s| {
                !s.key_reservations.contains_key(&ticket) && s.mints_by_reservation()
            });
        if let Some(n) = self.team_pick_number().filter(|_| reserve) {
            if let Some(state) = self.team.state.as_mut() {
                state.key_reservations.insert(ticket, KeyReservation { n, confirmed: false });
                self.team.state_dirty = true;
            }
        }
        self.broadcast();
        Some(Response::Provisioning)
    }

    /// Whether `ticket` still wears a provisional key with no number known
    /// for it. A rename owed runs first, so a number learned a moment ago is
    /// the key a branch or a pane is named by.
    fn team_key_pending(&mut self, ticket: ulid::Ulid) -> bool {
        if self.team.rekey_owed {
            self.team_rekey_pass();
        }
        let Some(t) = self.board.ticket(ticket) else { return false };
        mesimon_core::team::is_provisional_key_of(&t.short_key, t.id)
            && self.team.state.as_ref().is_some_and(|s| !s.canonical_keys.contains_key(&ticket))
    }

    /// Why a session may not be recorded on `ticket` now (an adoption, an
    /// attach): a record pins the key it was made under, and a provisional
    /// one is never a session's (B5). `None` where nothing stands in the way.
    pub(super) fn team_key_refusal(&mut self, ticket: ulid::Ulid) -> Option<String> {
        if !self.team_key_pending(ticket) {
            return None;
        }
        Some(if self.team_local_owner() && self.team_online() {
            "this ticket's permanent T-N key is still being assigned; try again in a moment".into()
        } else {
            KEY_GATE.into()
        })
    }

    /// Whether a ticket filed here now would be born provisional.
    pub(super) fn team_mints_provisional(&self) -> bool {
        self.team_sharing()
            && self.team.state.as_ref().is_some_and(|s| {
                s.board_id().is_some() && !(self.team_local_owner() && !s.mints_by_reservation())
            })
    }

    /// The helpers whose starts wait for their ticket's number.
    pub(super) fn team_key_helpers(&self) -> impl Iterator<Item = &HelperSlot> {
        self.team.key_spawns.iter().filter_map(|s| s.helper.as_ref())
    }

    /// `team_key_helpers` of one ticket.
    pub(super) fn team_key_helpers_on(
        &self,
        ticket: ulid::Ulid,
    ) -> impl Iterator<Item = &HelperSlot> {
        let on = self.team.key_spawns.iter().filter(move |s| s.ticket == ticket);
        on.filter_map(|s| s.helper.as_ref())
    }

    /// A start waiting for `ticket`'s number (an agent's, with `agent`).
    pub(super) fn team_key_spawn_pending(&self, ticket: ulid::Ulid, agent: bool) -> bool {
        self.team.key_spawns.iter().any(|s| s.ticket == ticket && (!agent || s.kind.is_agent()))
    }

    /// Every ticket an agent start is waiting on, with who started it.
    pub(super) fn team_key_spawn_agents(&self) -> Vec<(SeatKey, Option<ulid::Ulid>)> {
        self.team
            .key_spawns
            .iter()
            .filter(|s| s.kind.is_agent())
            .map(|s| (HelperSlot::key(s.ticket, s.helper.as_ref()), s.source.started_by()))
            .collect()
    }

    /// A note another record tried to move to another ticket (FABLE-M3,
    /// T-1627): the seat's leader puts the owner's word back over the relay's
    /// head. A note still here goes again; one deleted here goes as its
    /// tombstone on its own ticket, so a later reader never sees the moved
    /// copy. Any other computer leaves it to the leader.
    fn team_heal_note(&mut self, note: ulid::Ulid, owner: ulid::Ulid, keys: &crypto::DeviceKeys) {
        let in_flight = self.team.put_inflight().map(str::to_owned);
        let here = self.board.ticket(owner).is_some_and(|t| t.notes.iter().any(|n| n.id == note));
        let Some(state) = self.team.state.as_mut() else { return };
        if !state.is_owner() || !state.is_seat_leader(&keys.id()) || state.notes_withheld {
            return;
        }
        if here {
            if let Some(p) = state.published.get_mut(&ObjectId::from(note).to_hex()) {
                p.digest.clear();
            }
        } else {
            state.enqueue(
                ObjectId::from(note),
                project::note_tombstone(owner),
                in_flight.as_deref(),
            );
            state.note_tickets.entry(note).or_insert(owner);
        }
        self.team.note_revs.remove(&note);
        self.team.state_dirty = true;
    }

    /// A record from outside this computer's seat touched `id` (B4): it is
    /// `OwnerOnly` here for good, and every edit of it this computer shares
    /// says so, including one already queued.
    fn team_taint_ticket(&mut self, id: ulid::Ulid) {
        let Some(state) = self.team.state.as_mut() else { return };
        let mut changed = state.tainted_tickets.insert(id);
        // A queued tombstone carries it too (T-1627): the rewrite below
        // passes tombstones over, and one in flight goes again.
        let in_flight = self.team.put_inflight().map(str::to_owned);
        let key = ObjectId::from(id).to_hex();
        if let Some(state) = self.team.state.as_mut() {
            for o in state.outbox.iter_mut().filter(|o| o.object == key) {
                if let SharedObject::Ticket(t) = &mut o.body.object {
                    if t.deleted && !t.tainted {
                        if in_flight.as_deref() == Some(o.operation.as_str()) {
                            o.dirty = true;
                        } else {
                            t.tainted = true;
                        }
                        changed = true;
                    }
                }
            }
        }
        changed |= self.team_rewrite_queued(id, |t| {
            let was = t.tainted;
            t.tainted = true;
            !was
        });
        self.team.state_dirty |= changed;
        let Some(t) = self.board.ticket_mut(id) else { return };
        if t.execution_policy == ExecutionPolicy::OwnerOnly {
            return;
        }
        t.execution_policy = ExecutionPolicy::OwnerOnly;
        if let Err(e) = store::save_ticket(&self.paths, t) {
            self.team.error = Some(format!("keeping a ticket owner-only: {e:#}"));
        }
        self.feed.board("mesimon", "team_taint", Some(id));
    }

    /// An edit of ticket `id` queued here says what the seat now says: one
    /// not sent yet is rewritten, one in flight goes again after its receipt.
    /// Whether anything changed.
    fn team_rewrite_queued(
        &mut self,
        id: ulid::Ulid,
        mut edit: impl FnMut(&mut mesimon_core::team::SharedTicket) -> bool,
    ) -> bool {
        let in_flight = self.team.put_inflight().map(str::to_owned);
        let Some(state) = self.team.state.as_mut() else { return false };
        let key = ObjectId::from(id).to_hex();
        let mut changed = false;
        for o in state.outbox.iter_mut().filter(|o| o.object == key) {
            let sent = in_flight.as_deref() == Some(o.operation.as_str());
            if let SharedObject::Ticket(t) = &mut o.body.object {
                if t.deleted {
                    continue;
                }
                if sent {
                    let mut copy = t.clone();
                    if edit(&mut copy) {
                        o.dirty = true;
                        changed = true;
                    }
                } else if edit(t) {
                    changed = true;
                }
            }
        }
        if changed {
            self.team.state_dirty = true;
        }
        changed
    }

    /// Every ticket the saved state says an outsider touched is `OwnerOnly`
    /// here, whatever its file says (a write lost to a crash, a file put
    /// back by hand): the ratchet is the state's.
    fn team_reconcile_taint(&mut self) {
        let tainted: Vec<ulid::Ulid> = self
            .team
            .state
            .as_ref()
            .map(|s| s.tainted_tickets.iter().copied().collect())
            .unwrap_or_default();
        for id in tainted {
            let Some(t) = self.board.ticket_mut(id) else { continue };
            if t.execution_policy == ExecutionPolicy::OwnerOnly {
                continue;
            }
            t.execution_policy = ExecutionPolicy::OwnerOnly;
            if let Err(e) = store::save_ticket(&self.paths, t) {
                self.team.error = Some(format!("keeping a ticket owner-only: {e:#}"));
            }
        }
    }

    /// The owner's vocabulary (§3.4): each tag it names takes its group and
    /// tint here; a tag only this computer has stays.
    fn team_apply_tags(&mut self, shared: SharedTags) -> Result<()> {
        let mut changed = false;
        for tag in shared.tags.into_iter().take(project::MAX_BOARD_TAGS) {
            let Some(name) = mesimon_core::board::sanitize_tag(&tag.name) else { continue };
            if tag.group > mesimon_core::team::MAX_SHARED_TAG_GROUP {
                continue;
            }
            let tag = mesimon_core::board::Tag { name, proposal: None, ..tag };
            match self.board.tags.iter_mut().find(|t| t.name == tag.name && t.group == tag.group) {
                Some(t) if t.color == tag.color => {}
                Some(t) => {
                    *t = tag;
                    changed = true;
                }
                None => {
                    self.board.tags.push(tag);
                    changed = true;
                }
            }
        }
        if changed {
            self.board.tags_seeded = true;
            self.write_columns()?;
            self.broadcast();
        }
        Ok(())
    }

    /// The owner's column settings (§3.4), each onto the column of its name
    /// here; an automove naming a column this board lacks is dropped. How
    /// agents run in a column stays this machine's.
    fn team_apply_column_settings(
        &mut self,
        named: &[String],
        columns: &[SharedColumn],
        reset_absent: bool,
    ) {
        use mesimon_core::board::{sanitize_column_description, sanitize_environment};
        let names: BTreeSet<String> = self.board.columns.iter().map(|c| c.name.clone()).collect();
        let to = |name: &Option<String>| name.clone().filter(|n| names.contains(n));
        let mut all = columns.to_vec();
        if reset_absent {
            all.extend(
                named
                    .iter()
                    .filter(|n| !columns.iter().any(|c| c.name == **n))
                    .map(|n| SharedColumn { name: n.clone(), ..Default::default() }),
            );
        }
        let mut changed = false;
        let mut offers = false;
        for shared in &all {
            let Some(c) = self.board.columns.iter_mut().find(|c| c.name == shared.name) else {
                continue;
            };
            let s = &mut c.settings;
            let before = s.clone();
            s.description = shared.description.as_deref().and_then(sanitize_column_description);
            s.refuses_new = shared.refuses_new;
            s.on_working = to(&shared.on_working);
            s.on_done = to(&shared.on_done);
            s.on_merged = to(&shared.on_merged);
            s.on_ticked = to(&shared.on_ticked);
            s.requires_merge = shared.requires_merge;
            s.requires_pipeline = shared.requires_pipeline;
            s.arrives_on = shared.arrives_on;
            s.arrives_env = shared.arrives_env.as_deref().and_then(sanitize_environment);
            s.requires_ticked = shared.requires_ticked;
            s.blocked_tags.retain(|tag| !project::shared_blocker_group(tag.group));
            for tag in shared_entry_blockers(shared) {
                if !s.blocked_tags.contains(&tag) {
                    s.blocked_tags.push(tag);
                }
            }
            s.reclaim = shared.reclaim;
            s.offers = shared.offers;
            offers |= s.offers() != before.offers();
            changed |= *s != before;
        }
        if offers {
            // The header's offer is priced from the columns that make it.
            self.reclaim_cache = self.reclaim_figures();
        }
        if changed {
            self.persist_columns();
            self.broadcast();
        }
    }

    /// One chunk of an attachment (B6): kept aside until its note's manifest
    /// assembles.
    fn team_apply_chunk(
        &mut self,
        record: &StoredRecord,
        chunk: &SharedAttachmentChunk,
    ) -> ApplyOutcome {
        let object = record.object.to_hex();
        let Some(state) = self.team.state.as_ref() else { return ApplyOutcome::Rejected };
        let dir = attachment_sync::stage_dir(&self.paths.state_dir);
        // A chunk read again for an attachment still waiting on it (T-1631,
        // A-M6): its bytes were let go here, so it is staged once more at
        // the revision already taken.
        let refill = state.revision(&object) == Some(record.revision)
            && self.team_awaits_chunk(record.object)
            && !attachment_sync::is_staged(&dir, record.object);
        if state.revision(&object).is_some_and(|r| record.revision <= r) && !refill {
            return ApplyOutcome::Rejected;
        }
        // An author outside the seat keeps at most its share waiting here
        // (FABLE-M5, T-1627); a chunk past it is refused, named.
        let author = record.record.author;
        if !state.is_attested_same_seat(&author) {
            let held = attachment_sync::staged_by(&dir, author);
            let incoming = (chunk.data.len() / 2) as u64 + 50;
            if held + incoming > attachment_sync::MAX_STAGED_PER_AUTHOR {
                let name = self.team_author_name(author);
                self.feed.board_detail(
                    "relay",
                    "team_chunk_quota",
                    "refused",
                    &format!("{name}: {held} bytes of attachments already waiting"),
                );
                return ApplyOutcome::Rejected;
            }
        }
        if let Err(e) = attachment_sync::stage(&dir, record.object, record.record.author, chunk) {
            self.team.error = Some(format!("an attachment chunk was refused: {e:#}"));
            return ApplyOutcome::Rejected;
        }
        let state = self.team.state.as_mut().expect("sharing state");
        state.remember_revision(&object, record.revision);
        self.team.state_dirty = true;
        if !self.team_save() {
            return ApplyOutcome::Deferred;
        }
        self.team_assemble_attachments();
        ApplyOutcome::Applied
    }

    /// Whether `object` is a chunk an awaited attachment still needs.
    fn team_awaits_chunk(&self, object: ObjectId) -> bool {
        let Some(state) = self.team.state.as_ref() else { return false };
        state.awaiting_attachments.iter().any(|a| {
            let (Some(author), Some(named)) =
                (DeviceId::parse(&a.author), attachment_sync::read_manifest(&a.manifest))
            else {
                return false;
            };
            (0..a.manifest.chunks)
                .any(|i| attachment_sync::chunk_object(author, &named.sha256, i) == object)
        })
    }

    /// An attachment still short of a chunk once the read reached the
    /// relay's head (a chunk refused past its author's share, or a kept copy
    /// since deleted whose chunks were let go): the board is read again from
    /// its first record so the relay serves the chunks once more (T-1631,
    /// A-M6). Bounded: [`CHUNK_REFETCH_EVERY`] apart, and
    /// [`CHUNK_REFETCH_TRIES`] a daemon life for each attachment still short
    /// (T-1636): a read again counts against every one it was for, so one
    /// whose bytes never come stops asking while a later one still asks.
    pub(super) fn team_refetch_chunks(&mut self) {
        // Whatever is complete, or whose ticket is gone, is settled first
        // (review of T-1636): the board is read again only for what still
        // waits on a ticket here.
        self.team_assemble_attachments();
        let Some(state) = self.team.state.as_ref() else { return };
        let waiting: HashSet<(String, String)> = state
            .awaiting_attachments
            .iter()
            .map(|a| (a.author.clone(), a.manifest.sha256.clone()))
            .collect();
        self.team.chunk_tries.retain(|k, _| waiting.contains(k));
        if waiting.is_empty() {
            self.team.chunk_refetch = None;
            return;
        }
        if self.team.head_seq.is_none_or(|head| state.cursor < head) {
            return;
        }
        let now = Instant::now();
        if self.team.chunk_refetch.is_some_and(|at| now < at + CHUNK_REFETCH_EVERY) {
            return;
        }
        let dir = attachment_sync::stage_dir(&self.paths.state_dir);
        let tries = &self.team.chunk_tries;
        let short: HashSet<(String, String)> = state
            .awaiting_attachments
            .iter()
            .filter(|a| {
                let key = (a.author.clone(), a.manifest.sha256.clone());
                if tries.get(&key).copied().unwrap_or(0) >= CHUNK_REFETCH_TRIES {
                    return false;
                }
                let (Some(author), Some(named)) =
                    (DeviceId::parse(&a.author), attachment_sync::read_manifest(&a.manifest))
                else {
                    return false;
                };
                (0..a.manifest.chunks).any(|i| {
                    !attachment_sync::is_staged(
                        &dir,
                        attachment_sync::chunk_object(author, &named.sha256, i),
                    )
                })
            })
            .map(|a| (a.author.clone(), a.manifest.sha256.clone()))
            .collect();
        if short.is_empty() {
            return;
        }
        for key in short {
            *self.team.chunk_tries.entry(key).or_default() += 1;
        }
        let Some(state) = self.team.state.as_mut() else { return };
        state.cursor = 0;
        self.team.state_dirty = true;
        self.team.last_pull = 0;
        self.team.chunk_refetch = Some(now);
        self.feed.board_detail(
            "mesimon",
            "team_attachment_refetch",
            "reading",
            "an attachment is short of its bytes: reading the board again",
        );
    }

    /// A note's record named attachments: each one not kept here yet waits
    /// for its chunks, under the note author's ids.
    fn team_await_attachments(
        &mut self,
        ticket: ulid::Ulid,
        note: ulid::Ulid,
        author: DeviceId,
        manifests: &[SharedAttachmentManifest],
    ) {
        // What this note's earlier body named and this one no longer does
        // is let go (review of T-1636, A-M6): an edit that drops a file
        // never leaves it waiting.
        let named: Vec<&SharedAttachmentManifest> = manifests
            .iter()
            .take(MAX_NOTE_ATTACHMENTS)
            .filter(|m| attachment_sync::read_manifest(m).is_some())
            .collect();
        let author_hex = author.to_hex();
        self.team_retire_note_attachments(note, |a| {
            !(a.author == author_hex && named.iter().any(|m| **m == a.manifest))
        });
        let Some(state) = self.team.state.as_mut() else { return };
        for m in named {
            let waiting = crate::team::state::AwaitingAttachment {
                ticket,
                note,
                author: author.to_hex(),
                manifest: m.clone(),
            };
            if !state.awaiting_attachments.contains(&waiting) {
                state.awaiting_attachments.push(waiting);
                self.team.state_dirty = true;
            }
        }
        self.team_assemble_attachments();
    }

    /// A note deleted or edited (T-1636, A-M6): what it awaited that `stale`
    /// picks is let go, its staged chunks with it unless another awaited
    /// attachment shares them.
    fn team_retire_note_attachments(
        &mut self,
        note: ulid::Ulid,
        stale: impl Fn(&crate::team::state::AwaitingAttachment) -> bool,
    ) {
        let Some(state) = self.team.state.as_mut() else { return };
        if !state.awaiting_attachments.iter().any(|a| a.note == note && stale(a)) {
            return;
        }
        let dir = attachment_sync::stage_dir(&self.paths.state_dir);
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut state.awaiting_attachments)
            .into_iter()
            .partition(|a| a.note == note && stale(a));
        for a in &gone {
            let shared =
                kept.iter().any(|b| b.author == a.author && b.manifest.sha256 == a.manifest.sha256);
            if let (false, Some(author)) = (shared, DeviceId::parse(&a.author)) {
                attachment_sync::discard(&dir, author, &a.manifest);
            }
        }
        state.awaiting_attachments = kept;
        self.team.state_dirty = true;
    }

    /// Every awaited attachment whose chunks are all here, verified and
    /// kept with its ticket; one that does not verify is dropped.
    fn team_assemble_attachments(&mut self) {
        let Some(state) = self.team.state.as_ref() else { return };
        if state.awaiting_attachments.is_empty() {
            return;
        }
        let dir = attachment_sync::stage_dir(&self.paths.state_dir);
        let mut done = Vec::new();
        let mut assembled = Vec::new();
        for (i, a) in state.awaiting_attachments.iter().enumerate() {
            // Kept under the ticket's key: it waits while a failed rename
            // has the directory aside (T-1631).
            if self.team.stranded.contains(&a.ticket) {
                continue;
            }
            let (Some(author), Some(named)) =
                (DeviceId::parse(&a.author), attachment_sync::read_manifest(&a.manifest))
            else {
                done.push(i);
                continue;
            };
            // Another attachment waiting on the same bytes from the same
            // author keeps the chunks (T-1627): they are its chunks too.
            let shared = |chunks_of: usize, done: &[usize]| {
                state.awaiting_attachments.iter().enumerate().any(|(j, b)| {
                    j != chunks_of
                        && !done.contains(&j)
                        && b.author == a.author
                        && b.manifest.sha256 == a.manifest.sha256
                })
            };
            // A ticket no longer here has nowhere to keep it (T-1636, A-M6):
            // retired, never left waiting for good.
            let Some(t) = self.board.ticket(a.ticket) else {
                if !shared(i, &done) {
                    attachment_sync::discard(&dir, author, &a.manifest);
                }
                done.push(i);
                continue;
            };
            let kept = crate::attachments::directory(&self.paths, &t.short_key)
                .join(format!("{}.json", named.id));
            if kept.exists() {
                if !shared(i, &done) {
                    attachment_sync::discard(&dir, author, &a.manifest);
                }
                done.push(i);
                continue;
            }
            // The same bytes already kept here, verified (FABLE-M5, T-1627):
            // a file sent again under a new id finds its chunks gone once the
            // first was assembled, and is made from the kept copy instead.
            // Only for an author who sent those bytes itself, or this seat
            // (T-1631, A-M6).
            let vouched = state.is_attested_same_seat(&author)
                || state
                    .assembled_by
                    .get(&a.manifest.sha256)
                    .is_some_and(|by| by.contains(&a.author));
            let cached = state.assembled.get(&a.manifest.sha256).filter(|_| vouched).and_then(
                |(ticket, id)| {
                    let key = self.board.ticket(*ticket)?.short_key.clone();
                    let (_, bytes) = crate::attachments::read(&self.paths, &key, *id).ok()?;
                    (bytes.len() as u64 == a.manifest.size
                        && <sha2::Sha256 as sha2::Digest>::digest(&bytes)[..] == named.sha256)
                        .then_some(bytes)
                },
            );
            let from_cache = cached.is_some();
            let staged = match cached {
                Some(bytes) => Ok(Some(bytes)),
                None => attachment_sync::assemble(&dir, author, &a.manifest, |d| {
                    state.is_attested_same_seat(d)
                }),
            };
            let result = staged.and_then(|bytes| {
                let Some(bytes) = bytes else { return Ok(false) };
                let meta = attachment_sync::attachment_of(&a.manifest, &bytes)?;
                crate::attachments::save(&self.paths, &t.short_key, &meta, &bytes)?;
                Ok(true)
            });
            match result {
                Ok(false) => continue,
                Ok(true) => {
                    // Its chunks' author is the file's provenance; a copy made
                    // from the cache adds none.
                    let by = (!from_cache).then(|| a.author.clone());
                    assembled.push((a.manifest.sha256.clone(), a.ticket, named.id, by));
                    self.feed.board("mesimon", "team_attachment", Some(a.ticket))
                }
                Err(e) => {
                    self.feed.board_detail(
                        "mesimon",
                        "team_attachment_refused",
                        "refused",
                        &format!("{}: {e:#}", named.id),
                    );
                }
            }
            if !shared(i, &done) {
                attachment_sync::discard(&dir, author, &a.manifest);
            }
            done.push(i);
        }
        if done.is_empty() {
            return;
        }
        let Some(state) = self.team.state.as_mut() else { return };
        for (sha, ticket, id, by) in assembled {
            if state.assembled.len() >= MAX_ASSEMBLED && !state.assembled.contains_key(&sha) {
                if let Some((gone, _)) = state.assembled.pop_first() {
                    state.assembled_by.remove(&gone);
                }
            }
            if let Some(by) = by {
                state.assembled_by.entry(sha.clone()).or_default().insert(by);
            }
            state.assembled.insert(sha, (ticket, id));
        }
        let mut i = 0;
        state.awaiting_attachments.retain(|_| {
            let keep = !done.contains(&i);
            i += 1;
            keep
        });
        self.team.state_dirty = true;
    }
}

/// The manifests of the attachments `text` names that the ticket keeps,
/// each computed once.
fn note_manifests(
    paths: &Paths,
    key: &str,
    text: &str,
    cache: &mut HashMap<ulid::Ulid, SharedAttachmentManifest>,
) -> Vec<SharedAttachmentManifest> {
    let mut ids = mesimon_core::attachment::references(text);
    ids.dedup();
    let mut out = Vec::new();
    for id in ids.into_iter().take(MAX_NOTE_ATTACHMENTS) {
        if let Some(m) = cache.get(&id) {
            out.push(m.clone());
            continue;
        }
        let Ok((meta, bytes)) = crate::attachments::read(paths, key, id) else { continue };
        let m = attachment_sync::manifest(&meta, &bytes);
        cache.insert(id, m.clone());
        out.push(m);
    }
    out
}

/// The commands a viewer may not send: everything that writes a ticket or a
/// note (`Command::meta` names the ticket) and the two that mint one. A
/// ticket's tags are shared since T-1619, so wearing one, and forgetting,
/// renaming or moving one (which carries every wearer), are edits too; the
/// vocabulary's own names and tints stay a viewer's, as do the columns, the
/// sessions the board cannot have anyway, and every preference.
fn viewer_edit(command: &Command) -> bool {
    if matches!(
        command,
        Command::CreateTicket { .. }
            | Command::CreateTicketWithNote { .. }
            | Command::ImportTicket { .. }
            | Command::MoveTicket { .. }
            | Command::ArchiveAll
            // Names no single ticket (T-378), so `meta` alone would let it by.
            | Command::PromptColumn { .. }
            | Command::SetTag { .. }
            | Command::ForgetTag { .. }
            | Command::RenameTag { .. }
            | Command::MoveTag { .. }
    ) {
        return true;
    }
    if matches!(
        command,
        Command::RegisterTag { .. }
            | Command::SetTagColor { .. }
            | Command::SeenTicket { .. }
            | Command::LowerHand { .. }
            | Command::OpenedTicket { .. }
    ) {
        return false;
    }
    let meta = command.meta();
    meta.subject.is_some() && !matches!(meta.action, mesimon_core::authorize::Action::Read)
}

fn file_stamp(path: Option<&std::path::Path>) -> String {
    use std::os::unix::fs::MetadataExt;
    path.and_then(|p| std::fs::metadata(p).ok())
        .and_then(|m| {
            m.modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|t| format!("{}:{}:{}:{}", m.dev(), m.ino(), t.as_nanos(), m.len()))
        })
        .unwrap_or_else(|| "missing".into())
}

/// A local ticket draft that can follow a peer's edit to its content.
enum TicketDraft {
    Authority,
    NoteOrder,
}

/// The authority of the published ticket if all its content matches `body`.
fn published_ticket_content(
    state: &TeamState,
    key: &str,
    body: &RecordBody,
) -> Option<project::Authority> {
    let &(canonical, tainted) = state.published_authority.get(key)?;
    let authority = project::Authority { canonical, tainted };
    let published = state.published.get(key)?;
    (project::digest(&project::with_authority(body, authority)) == published.digest)
        .then_some(authority)
}

/// The seat plane less its vault: sealed under the seat key, never the
/// board's.
fn seat_sealed(id: ObjectId) -> bool {
    id.is_seat_plane() && id != ObjectId(SEAT_VAULT_OBJECT)
}

fn is_tombstone(body: &RecordBody) -> bool {
    match &body.object {
        SharedObject::Ticket(ticket) => ticket.deleted,
        SharedObject::Note(note) => note.deleted,
        _ => false,
    }
}

fn kind_of(body: &RecordBody) -> String {
    match &body.object {
        SharedObject::Ticket(_) => "ticket",
        SharedObject::Note(_) => "note",
        SharedObject::Columns { .. } => "columns",
        SharedObject::Board { .. } => "board",
        SharedObject::Members { .. } => "members",
        SharedObject::Tags(_) => "tags",
        SharedObject::AttachmentChunk(_) => "attachment_chunk",
        SharedObject::SeatVault(_) => "seat_vault",
        SharedObject::SeatCrownDoc(_) => "seat_crown_doc",
        SharedObject::SeatHands(_) => "seat_hands",
        SharedObject::SeatPresence(_) => "seat_presence",
        SharedObject::SeatControl(_) => "seat_control",
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesimon_team::wire::Credential;
    use std::sync::mpsc::{channel, Receiver};

    fn owner_daemon(dir: &std::path::Path) -> (Daemon, Receiver<Job>) {
        let (mut d, _, _) = super::super::queued_person_push_tests::daemon(dir);
        let (team, rx) = signed_in(None);
        d.team = team;
        let keys = d.team.device.as_ref().unwrap().keys().unwrap();
        let mut state = TeamState::new(BoardId::random(), Role::Owner, false, "Owner".into());
        state.pin_owner(keys.public(), "Owner".into());
        state.add_key(0, &BoardKey::generate());
        d.team.state = Some(state);
        (d, rx)
    }

    #[test]
    fn setup_output_stays_off_phone_and_team_boards() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _rx) = owner_daemon(dir.path());
        let id = d.board.sessions[0].ticket;
        let mut ticket = super::super::queued_person_push_tests::worker_ticket(id, "TODO", "a");
        ticket.title = "Shared catalogue".into();
        d.board.tickets.push(ticket);
        let mut b = crate::worktree::Binding::new(
            dir.path().into(),
            "topic".into(),
            String::new(),
            String::new(),
            crate::worktree::BindingStatus::Attached,
        );
        b.setup = Some(mesimon_core::command::ProjectSetup {
            failed: vec![String::new()],
            output: vec!["private-2163".into()],
            ..Default::default()
        });
        d.worktrees.insert(id, b);
        assert!(format!("{:?}", d.snapshot()).contains("private-2163"));
        for reply in [format!("{:?}", d.control_board()), format!("{:?}", d.team_projection())] {
            assert!(
                reply.contains("Shared catalogue") && !reply.contains("private-2163"),
                "{reply}"
            );
        }
    }

    fn row(keys: &crypto::DeviceKeys, epochs: Vec<u32>) -> Member {
        Member {
            device: keys.id(),
            public: keys.public(),
            display_name: "Peer".into(),
            role: Role::Contributor,
            status: MemberStatus::Active,
            proof: None,
            epochs,
            standing: Default::default(),
            link_proof: None,
        }
    }

    fn invite_member(d: &mut Daemon, keys: &crypto::DeviceKeys, role: Role) -> Member {
        let owner = d.team.device.as_ref().unwrap().keys().unwrap();
        let code = InviteCode::mint(&owner.public());
        d.team.state.as_mut().unwrap().invites.push(PendingInvite {
            invite: "invite".into(),
            secret: String::new(),
            role: role.word().into(),
            code: code.encode(),
        });
        Member { proof: Some(code.proof(&keys.public())), ..row(keys, vec![u32::MAX]) }
    }

    fn key_requests(rx: &Receiver<Job>) -> Vec<Vec<crypto::WrappedKey>> {
        rx.try_iter()
            .filter_map(|job| match job {
                Job::Call { request: Request::PutKeys { wrapped, .. }, .. } => Some(wrapped),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn unknown_member_epochs_never_authorize_key_delivery() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, rx) = owner_daemon(dir.path());
        let unknown = crypto::DeviceKeys::generate();
        d.team_accept_members(vec![row(&unknown, vec![u32::MAX])]);
        assert!(key_requests(&rx).is_empty());
        assert!(!d
            .team
            .state
            .as_ref()
            .unwrap()
            .verified_members
            .contains_key(&unknown.id().to_hex()));
        assert!(d.team_info().board.unwrap().members[0].unverified);
    }

    #[test]
    fn rotation_required_wraps_only_persisted_verified_keys() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, rx) = owner_daemon(dir.path());
        let peer = crypto::DeviceKeys::generate();
        let member = invite_member(&mut d, &peer, Role::Contributor);
        d.team_accept_members(vec![member]);
        assert_eq!(key_requests(&rx)[0][0].recipient, peer.id());
        d.team.inflight.remove(&Tag::Keys);
        let unknown = crypto::DeviceKeys::generate();
        d.on_team(Done {
            tag: Tag::Head,
            result: Ok(Wire::Head {
                head: mesimon_team::wire::Head { seq: 0, epoch: 0, rotation_required: true },
            }),
        });
        d.team_accept_members(vec![row(&peer, vec![0]), row(&unknown, vec![u32::MAX])]);
        let sent = key_requests(&rx);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].len(), 2);
        assert!(sent[0].iter().all(|w| w.epoch == 1 && w.recipient != unknown.id()));
        let disk = TeamState::load(&d.paths.team_file()).unwrap().unwrap();
        assert!(sent[0].iter().all(|w| disk.verified_members.contains_key(&w.recipient.to_hex())));
    }

    #[test]
    fn proofs_pin_both_keys_and_local_role_before_wrapping() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, rx) = owner_daemon(dir.path());
        let peer = crypto::DeviceKeys::generate();
        let mut member = invite_member(&mut d, &peer, Role::Viewer);
        member.role = Role::Owner;
        d.team_accept_members(vec![member.clone(), member.clone()]);
        let disk = TeamState::load(&d.paths.team_file()).unwrap().unwrap();
        assert_eq!(disk.verified_members[&peer.id().to_hex()].role, Role::Viewer);
        assert!(disk.invites.is_empty());
        let sent = key_requests(&rx);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].len(), 1);
        assert!(crypto::unwrap(
            &sent[0][0],
            disk.board_id().unwrap(),
            &peer,
            &d.team.device.as_ref().unwrap().keys().unwrap().public()
        )
        .is_ok());
        d.team.inflight.clear();
        member.public.kex = crypto::DeviceKeys::generate().public().kex;
        d.team_accept_members(vec![member]);
        assert!(key_requests(&rx).is_empty());
        assert!(d.team.state.as_ref().unwrap().members.is_empty());
        assert_eq!(
            d.team.state.as_ref().unwrap().verified_members[&peer.id().to_hex()].public,
            peer.public()
        );
    }

    #[test]
    fn failed_trust_save_emits_no_wrap_or_rotation() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, rx) = owner_daemon(dir.path());
        let peer = crypto::DeviceKeys::generate();
        let member = invite_member(&mut d, &peer, Role::Contributor);
        std::fs::create_dir(d.paths.team_file()).unwrap();
        d.team_accept_members(vec![member]);
        d.team_rotate();
        assert!(key_requests(&rx).is_empty());
        assert!(d.team.state_dirty);
        assert!(d.team.error.is_some());
    }

    fn record(
        d: &Daemon,
        author: &crypto::DeviceKeys,
        object: ObjectId,
        revision: u64,
        body: RecordBody,
    ) -> StoredRecord {
        let state = d.team.state.as_ref().unwrap();
        let scope = RecordScope { board: state.board_id().unwrap(), object, revision };
        StoredRecord {
            object,
            revision,
            seq: revision,
            record: crypto::seal(
                &state.key(0).unwrap(),
                0,
                scope,
                author,
                &serde_json::to_vec(&body).unwrap(),
            )
            .unwrap(),
        }
    }

    fn peer_ticket() -> RecordBody {
        RecordBody::new(SharedObject::Ticket(mesimon_core::team::SharedTicket {
            title: "peer edit".into(),
            column: "TODO".into(),
            order: "a0".into(),
            created_at: "@1".into(),
            created_by: "peer".into(),
            archived: false,
            notes: vec![],
            deleted: false,
            ..Default::default()
        }))
    }

    #[test]
    fn joined_board_accepts_peer_authors_only_through_owner_directory() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _) = owner_daemon(dir.path());
        let owner = crypto::DeviceKeys::generate();
        let peer = crypto::DeviceKeys::generate();
        let state = d.team.state.as_mut().unwrap();
        state.role = Role::Contributor.word().into();
        state.content_only = true;
        state.forget_trust_for_test();
        state.pin_owner(owner.public(), "Owner".into());
        let peer_pin = VerifiedMember {
            public: peer.public(),
            display_name: "Peer".into(),
            role: Role::Contributor,
            active: true,
        };
        let owner_pin = state.verified_members[&owner.id().to_hex()].clone();
        let directory = |active, role| {
            RecordBody::new(SharedObject::Members(SharedMembers {
                members: vec![
                    owner_pin.shared(),
                    VerifiedMember { active, role, ..peer_pin.clone() }.shared(),
                ],
                ..Default::default()
            }))
        };
        d.team_accept_members(vec![row(&peer, vec![0])]);
        let object = ObjectId::random();
        d.team_apply_record(&record(&d, &peer, object, 1, peer_ticket()));
        assert!(d.board.ticket(ulid::Ulid::from(object)).is_none());
        // Even a correctly signed directory from a peer is not owner authority.
        d.team_apply_record(&record(
            &d,
            &peer,
            ObjectId(MEMBERS_OBJECT),
            1,
            directory(true, Role::Contributor),
        ));
        assert!(!d.team.state.as_ref().unwrap().verified_members.contains_key(&peer.id().to_hex()));
        d.team_apply_record(&record(
            &d,
            &owner,
            ObjectId::random(),
            1,
            directory(true, Role::Contributor),
        ));
        assert!(!d.team.state.as_ref().unwrap().verified_members.contains_key(&peer.id().to_hex()));
        d.team_apply_record(&record(
            &d,
            &owner,
            ObjectId(MEMBERS_OBJECT),
            1,
            directory(true, Role::Contributor),
        ));
        d.team_apply_record(&record(&d, &peer, object, 1, peer_ticket()));
        assert_eq!(d.board.ticket(ulid::Ulid::from(object)).unwrap().title, "peer edit");
        d.team_apply_record(&record(
            &d,
            &peer,
            ObjectId(mesimon_core::team::BOARD_OBJECT),
            1,
            RecordBody::new(SharedObject::Board(SharedBoard {
                title: "not the owner".into(),
                ..Default::default()
            })),
        ));
        assert_ne!(d.team.state.as_ref().unwrap().title.as_deref(), Some("not the owner"));
        // Downgrade, then revocation, are the signed owner's decisions.
        for (revision, active, role) in [(2, true, Role::Viewer), (3, false, Role::Contributor)] {
            d.team_apply_record(&record(
                &d,
                &owner,
                ObjectId(MEMBERS_OBJECT),
                revision,
                directory(active, role),
            ));
            d.team.state = TeamState::load(&d.paths.team_file()).unwrap();
            d.team_apply_record(&record(
                &d,
                &owner,
                ObjectId(MEMBERS_OBJECT),
                1,
                directory(true, Role::Contributor),
            ));
            let next = ObjectId::random();
            assert_eq!(
                d.team_apply_record(&record(&d, &peer, next, 1, peer_ticket())),
                ApplyOutcome::Rejected
            );
            assert!(d.board.ticket(ulid::Ulid::from(next)).is_none());
            assert_eq!(d.team.state.as_ref().unwrap().membership_revision, revision);
        }
    }

    #[test]
    fn local_revocation_survives_an_active_relay_row() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, rx) = owner_daemon(dir.path());
        let peer = crypto::DeviceKeys::generate();
        let member = invite_member(&mut d, &peer, Role::Contributor);
        d.team_accept_members(vec![member]);
        key_requests(&rx);
        d.team.inflight.clear();
        assert!(matches!(d.team_revoke(peer.id().to_hex()), Response::Ok));
        d.team_accept_members(vec![row(&peer, vec![u32::MAX])]);
        d.team_rotate();
        assert!(key_requests(&rx).iter().flatten().all(|w| w.recipient != peer.id()));
        let rejected = ObjectId::random();
        assert_eq!(
            d.team_apply_record(&record(&d, &peer, rejected, 1, peer_ticket())),
            ApplyOutcome::Rejected
        );
        assert!(!d
            .team
            .state
            .as_ref()
            .unwrap()
            .pending_records
            .iter()
            .any(|r| r.record.object == rejected));
        assert!(!d.team.state.as_ref().unwrap().verified_members[&peer.id().to_hex()].active);
        assert_eq!(
            d.team.state.as_ref().unwrap().verified_members,
            TeamState::load(&d.paths.team_file()).unwrap().unwrap().verified_members
        );
    }

    #[test]
    fn directory_save_outcomes_preserve_authority_and_leave_retry_to_the_caller() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _) = owner_daemon(dir.path());
        let owner = crypto::DeviceKeys::generate();
        let peer = crypto::DeviceKeys::generate();
        let state = d.team.state.as_mut().unwrap();
        state.role = "contributor".into();
        state.forget_trust_for_test();
        state.pin_owner(owner.public(), "Owner".into());
        let old = state.verified_members.clone();
        let body = RecordBody::new(SharedObject::Members(SharedMembers {
            members: vec![
                old[&owner.id().to_hex()].shared(),
                VerifiedMember {
                    public: peer.public(),
                    display_name: "Peer".into(),
                    role: Role::Contributor,
                    active: true,
                }
                .shared(),
            ],
            ..Default::default()
        }));
        let directory = record(&d, &owner, ObjectId(MEMBERS_OBJECT), 9, body);
        let peer_object = ObjectId::random();
        let peer_record = record(&d, &peer, peer_object, 1, peer_ticket());
        assert_eq!(d.team_apply_record(&peer_record), ApplyOutcome::Deferred);
        assert!(
            d.team.state.as_ref().unwrap().pending_records.is_empty(),
            "the receiver does not retain input itself"
        );
        assert_eq!(d.team_receive_record(peer_record), ApplyOutcome::Deferred);
        let old_state = d.team.state.clone();
        std::fs::create_dir(d.paths.team_file()).unwrap();
        assert_eq!(d.team_apply_record(&directory), ApplyOutcome::Deferred);
        assert_eq!(d.team.state, old_state, "authority, revision and cursor roll back together");
        assert_eq!(
            d.team.state.as_ref().unwrap().pending_records.len(),
            1,
            "directory retention belongs to the shared caller"
        );
        std::fs::remove_dir(d.paths.team_file()).unwrap();
        assert_eq!(d.team_apply_record(&directory), ApplyOutcome::Applied);
        let saved = TeamState::load(&d.paths.team_file()).unwrap().unwrap();
        assert_eq!(saved.membership_revision, 9);
        assert!(saved.verified_members.contains_key(&peer.id().to_hex()));
        assert_eq!(
            d.team.state.as_ref().unwrap().pending_records.len(),
            1,
            "no recursive retry from the directory receiver"
        );
        assert!(d.board.ticket(ulid::Ulid::from(peer_object)).is_none());
        d.team_retry_pending_records();
        assert!(d.team.state.as_ref().unwrap().pending_records.is_empty());
        assert!(d.board.ticket(ulid::Ulid::from(peer_object)).is_some());
        assert_eq!(d.team_apply_record(&directory), ApplyOutcome::Rejected);
        assert_eq!(d.team.state.as_ref().unwrap().membership_revision, 9);
    }

    #[test]
    fn a_claimed_self_author_does_not_authorize_an_inbound_floor() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _) = owner_daemon(dir.path());
        let other = crypto::DeviceKeys::generate();
        let mut incoming = record(&d, &other, ObjectId::random(), u64::MAX, peer_ticket());
        incoming.record.author = d.team.device.as_ref().unwrap().keys().unwrap().id();
        let before = d.team.state.clone();
        assert_eq!(d.team_apply_record(&incoming), ApplyOutcome::Rejected);
        assert_eq!(d.team.state, before);
        assert!(d.team.state.as_ref().unwrap().pending_records.is_empty());
    }

    #[test]
    fn key_receipts_require_the_pinned_owner_and_join_requires_matching_identity() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, rx) = owner_daemon(dir.path());
        let owner = crypto::DeviceKeys::generate();
        let stranger = crypto::DeviceKeys::generate();
        let me = d.team.device.as_ref().unwrap().keys().unwrap();
        let state = d.team.state.as_mut().unwrap();
        state.role = "contributor".into();
        state.forget_trust_for_test();
        state.pin_owner(owner.public(), "Owner".into());
        state.members = vec![Member { role: Role::Owner, ..row(&stranger, vec![0, 1]) }];
        let board = state.board_id().unwrap();
        let key = BoardKey::generate();
        d.team_on_keys(vec![crypto::wrap(&key, 1, board, &stranger, &me.public())]);
        assert!(d.team.state.as_ref().unwrap().key(1).is_none());
        d.team_on_keys(vec![crypto::wrap(&key, 1, board, &owner, &me.public())]);
        assert_eq!(d.team.state.as_ref().unwrap().key(1), Some(key));
        d.team.joining = Some(InviteCode::mint(&owner.public()));
        d.team_on_joined(
            board,
            Role::Contributor,
            Member { device: stranger.id(), ..row(&owner, vec![]) },
        );
        assert!(rx
            .try_iter()
            .any(|job| matches!(job, Job::Call { request: Request::Leave { .. }, .. })));
        assert!(d.team.error.is_some());
    }

    fn combined_joined_daemon(
        dir: &std::path::Path,
        owner: &crypto::DeviceKeys,
    ) -> (Daemon, Receiver<Job>) {
        let (mut d, jobs) = owner_daemon(dir);
        let state = d.team.state.as_mut().unwrap();
        state.role = Role::Contributor.word().into();
        state.content_only = true;
        state.forget_trust_for_test();
        state.pin_owner(owner.public(), "Owner".into());
        assert!(d.team_save());
        store::save_columns(&d.paths, &d.board).unwrap();
        (d, jobs)
    }

    fn combined_directory(
        d: &Daemon,
        owner: &crypto::DeviceKeys,
        peer: &crypto::DeviceKeys,
        active: bool,
    ) -> RecordBody {
        let owner_pin =
            d.team.state.as_ref().unwrap().verified_members[&owner.id().to_hex()].clone();
        let local = d.team.device.as_ref().unwrap().keys().unwrap();
        RecordBody::new(SharedObject::Members(SharedMembers {
            members: vec![
                owner_pin.shared(),
                VerifiedMember {
                    public: local.public(),
                    display_name: "Local".into(),
                    role: Role::Contributor,
                    active: true,
                }
                .shared(),
                VerifiedMember {
                    public: peer.public(),
                    display_name: "Peer".into(),
                    role: Role::Contributor,
                    active,
                }
                .shared(),
            ],
            ..Default::default()
        }))
    }

    // Reload only durable state; do not accidentally save the old process's RAM.
    // Reset the entire TeamCtx so volatile pending/cursor/cache state cannot make
    // these tests pass. The local device identity survives as it does on restart.
    // These cases do not need startup network traffic or note-projection caches.
    fn combined_reload(d: &mut Daemon) -> Receiver<Job> {
        let device = d.team.device.clone();
        let state = TeamState::load(&d.paths.team_file()).unwrap();
        let board = store::load(&d.paths).unwrap().board;
        let (mut team, jobs) = signed_in(None);
        team.set_device(device);
        team.state = state;
        d.team = team;
        d.board = board;
        jobs
    }

    #[test]
    fn combined_deferred_directory_survives_cursor_reload_and_applies_revocation() {
        let dir = tempfile::tempdir().unwrap();
        let owner = crypto::DeviceKeys::generate();
        let peer = crypto::DeviceKeys::generate();
        let (mut d, _jobs) = combined_joined_daemon(dir.path(), &owner);
        let active = record(
            &d,
            &owner,
            ObjectId(MEMBERS_OBJECT),
            1,
            combined_directory(&d, &owner, &peer, true),
        );
        assert_eq!(d.team_receive_record(active.clone()), ApplyOutcome::Applied);
        let mut revoked = record(
            &d,
            &owner,
            ObjectId(MEMBERS_OBJECT),
            2,
            combined_directory(&d, &owner, &peer, false),
        );
        revoked.seq = 40;
        let path = d.paths.team_file();
        let backup = path.with_extension("run2-backup");
        std::fs::rename(&path, &backup).unwrap();
        std::fs::create_dir(&path).unwrap();

        assert_eq!(d.team_receive_record(revoked.clone()), ApplyOutcome::Deferred);
        let state = d.team.state.as_ref().unwrap();
        assert_eq!(state.membership_revision, 1);
        assert!(state.verified_members[&peer.id().to_hex()].active);
        assert!(state.pending_records.iter().any(|p| p.matches(&revoked)));
        let prior_cursor = state.cursor;
        assert!(!d.team_save_cursor(40));
        assert_eq!(d.team.state.as_ref().unwrap().cursor, prior_cursor);

        std::fs::remove_dir(&path).unwrap();
        std::fs::rename(&backup, &path).unwrap();
        // Persist page progress and deferred input without applying it first.
        assert!(d.team_save_cursor(40));
        let _reloaded_jobs = combined_reload(&mut d);
        let state = d.team.state.as_ref().unwrap();
        assert_eq!(state.cursor, 40);
        assert_eq!(state.membership_revision, 1);
        assert!(state.pending_records.iter().any(|p| p.matches(&revoked)));
        d.team_retry_pending_records();
        let saved = TeamState::load(&path).unwrap().unwrap();
        assert_eq!(saved.cursor, 40);
        assert_eq!(saved.membership_revision, 2);
        assert!(!saved.verified_members[&peer.id().to_hex()].active);
        assert!(saved.pending_records.is_empty());

        let _reloaded_jobs = combined_reload(&mut d);
        let mut replay = active;
        replay.seq = 10_000;
        assert_eq!(d.team_receive_record(replay), ApplyOutcome::Rejected);
        let object = ObjectId::random();
        let edit = record(&d, &peer, object, 50, peer_ticket());
        assert_eq!(d.team_receive_record(edit), ApplyOutcome::Rejected);
        assert!(d.board.ticket(ulid::Ulid::from(object)).is_none());
        let state = d.team.state.as_ref().unwrap();
        assert_eq!(state.membership_revision, 2);
        assert!(!state.verified_members[&peer.id().to_hex()].active);
        assert_eq!(state.revision(&object.to_hex()), None);
    }

    #[test]
    fn combined_unknown_peer_note_waits_for_directory_and_parent_then_applies_once() {
        let dir = tempfile::tempdir().unwrap();
        let owner = crypto::DeviceKeys::generate();
        let peer = crypto::DeviceKeys::generate();
        let (mut d, _jobs) = combined_joined_daemon(dir.path(), &owner);
        let ticket = ulid::Ulid::new();
        let note = ulid::Ulid::new();
        let object = ObjectId::from(note);
        let mut incoming = record(
            &d,
            &peer,
            object,
            7,
            project::note_body(ticket, "peer note after catch-up".into()),
        );
        incoming.seq = 10;
        assert_eq!(d.team_receive_record(incoming.clone()), ApplyOutcome::Deferred);
        assert_eq!(d.team.state.as_ref().unwrap().revision(&object.to_hex()), None);
        assert!(d.team_save_cursor(10));
        let _reloaded_jobs = combined_reload(&mut d);
        assert_eq!(d.team.state.as_ref().unwrap().cursor, 10);
        assert!(d
            .team
            .state
            .as_ref()
            .unwrap()
            .pending_records
            .iter()
            .any(|p| p.matches(&incoming)));

        let mut directory = record(
            &d,
            &owner,
            ObjectId(MEMBERS_OBJECT),
            1,
            combined_directory(&d, &owner, &peer, true),
        );
        directory.seq = 20;
        assert_eq!(d.team_receive_record(directory), ApplyOutcome::Applied);
        d.team_retry_pending_records();
        assert!(d.board.ticket(ticket).is_none());
        assert_eq!(d.team.state.as_ref().unwrap().revision(&object.to_hex()), None);
        assert!(d
            .team
            .state
            .as_ref()
            .unwrap()
            .pending_records
            .iter()
            .any(|p| p.matches(&incoming)));
        assert!(d.team_save_cursor(20));
        let _reloaded_jobs = combined_reload(&mut d);

        let mut parent = record(&d, &peer, ObjectId::from(ticket), 3, peer_ticket());
        parent.seq = 30;
        assert_eq!(d.team_receive_record(parent), ApplyOutcome::Applied);
        d.team_retry_pending_records();
        let t = d.board.ticket(ticket).unwrap();
        assert_eq!(t.notes.len(), 1);
        assert_eq!(t.notes[0].id, note);
        assert_eq!(t.notes[0].rev, 1);
        assert_eq!(
            store::read_note(&d.paths, &t.short_key, note).unwrap(),
            "peer note after catch-up"
        );
        assert_eq!(d.team.state.as_ref().unwrap().revision(&object.to_hex()), Some(7));
        assert!(d.team.state.as_ref().unwrap().pending_records.is_empty());
        assert!(d.team_save_cursor(30));
        let _reloaded_jobs = combined_reload(&mut d);
        incoming.seq = 10_000;
        assert_eq!(d.team_receive_record(incoming), ApplyOutcome::Rejected);
        let mut older =
            record(&d, &peer, object, 6, project::note_body(ticket, "older body".into()));
        older.seq = 10_001;
        assert_eq!(d.team_receive_record(older), ApplyOutcome::Rejected);
        d.team_retry_pending_records();
        let t = d.board.ticket(ticket).unwrap();
        assert_eq!(t.notes.len(), 1);
        assert_eq!(t.notes[0].rev, 1);
        assert_eq!(
            store::read_note(&d.paths, &t.short_key, note).unwrap(),
            "peer note after catch-up"
        );
        assert_eq!(d.team.state.as_ref().unwrap().revision(&object.to_hex()), Some(7));
    }

    #[test]
    fn combined_older_directory_and_content_cannot_replace_reloaded_state_at_later_sequences() {
        let dir = tempfile::tempdir().unwrap();
        let owner = crypto::DeviceKeys::generate();
        let peer = crypto::DeviceKeys::generate();
        let (mut d, _jobs) = combined_joined_daemon(dir.path(), &owner);
        let old_directory = record(
            &d,
            &owner,
            ObjectId(MEMBERS_OBJECT),
            1,
            combined_directory(&d, &owner, &peer, true),
        );
        assert_eq!(d.team_receive_record(old_directory.clone()), ApplyOutcome::Applied);
        let current_directory = record(
            &d,
            &owner,
            ObjectId(MEMBERS_OBJECT),
            2,
            combined_directory(&d, &owner, &peer, true),
        );
        assert_eq!(d.team_receive_record(current_directory), ApplyOutcome::Applied);
        let object = ObjectId::random();
        let old_content = record(&d, &peer, object, 4, peer_ticket());
        assert_eq!(d.team_receive_record(old_content.clone()), ApplyOutcome::Applied);
        let mut latest = peer_ticket();
        if let SharedObject::Ticket(ticket) = &mut latest.object {
            ticket.title = "newer durable content".into();
        }
        let current = record(&d, &peer, object, 8, latest);
        assert_eq!(d.team_receive_record(current), ApplyOutcome::Applied);
        assert!(d.team_save_cursor(100));
        let _reloaded_jobs = combined_reload(&mut d);
        let verified_before = d.team.state.as_ref().unwrap().verified_members.clone();
        let published_before = d.team.state.as_ref().unwrap().published[&object.to_hex()].clone();

        let mut replay = old_directory;
        replay.seq = 1_000;
        assert_eq!(d.team_receive_record(replay), ApplyOutcome::Rejected);
        let mut replay = old_content;
        replay.seq = 1_001;
        assert_eq!(d.team_receive_record(replay), ApplyOutcome::Rejected);
        let state = d.team.state.as_ref().unwrap();
        assert_eq!(state.membership_revision, 2);
        assert_eq!(state.verified_members, verified_before);
        assert!(state.verified_members[&peer.id().to_hex()].active);
        assert_eq!(state.revision(&object.to_hex()), Some(8));
        assert_eq!(state.published[&object.to_hex()], published_before);
        assert_eq!(
            d.board.ticket(ulid::Ulid::from(object)).unwrap().title,
            "newer durable content"
        );
        assert!(state.pending_records.is_empty());
        // Rejected replay can still advance the transport cursor, never the facts.
        assert!(d.team_save_cursor(1_001));
        let _reloaded_jobs = combined_reload(&mut d);
        let state = d.team.state.as_ref().unwrap();
        assert_eq!(state.cursor, 1_001);
        assert_eq!(state.membership_revision, 2);
        assert_eq!(state.revision(&object.to_hex()), Some(8));
        assert_eq!(
            d.board.ticket(ulid::Ulid::from(object)).unwrap().title,
            "newer durable content"
        );
    }

    const NOW: u64 = 1_790_000_000;

    /// A signed-in context whose calls land on the returned receiver.
    fn signed_in(code: Option<&str>) -> (TeamCtx, Receiver<Job>) {
        let (jobs, rx) = channel();
        let mut team = TeamCtx::with_jobs(jobs);
        let relay = RelayEndpoint::parse("relay.example:9000").unwrap();
        team.set_device(Some(DeviceFile {
            credential: Some(Credential::generate()),
            access_code: code.map(Into::into),
            ..DeviceFile::fresh("Dana".into(), relay)
        }));
        (team, rx)
    }

    /// The calls sent since the last look, by tag.
    fn sent(rx: &Receiver<Job>) -> Vec<Tag> {
        rx.try_iter()
            .filter_map(|job| match job {
                Job::Call { tag, .. } => Some(tag),
                Job::Connect { .. } | Job::SignIn { .. } => None,
            })
            .collect()
    }

    /// The relay answered `tag`, and nothing on the context changed: how
    /// a failed renewal looks from here (the daemon's arm only words it).
    fn answered(team: &mut TeamCtx, tag: &Tag) {
        team.inflight.remove(tag);
    }

    /// T-522: inside the grant's last day the kept code goes by itself,
    /// once; outside it, or with nothing to go on, nothing does. A failed
    /// renewal is not retried by the clock.
    #[test]
    fn a_grant_in_its_last_day_is_renewed_once_on_the_tick() {
        let (mut team, rx) = signed_in(Some("MSMN-1"));
        team.grant_until = Some(Some(NOW + RENEW_WINDOW + 60));
        team.grant_tick(1, NOW);
        assert_eq!(sent(&rx), [], "a day and a minute left: not yet");

        team.grant_until = Some(Some(NOW + 3_600));
        team.grant_tick(2, NOW);
        assert_eq!(sent(&rx), [Tag::Redeem]);
        team.grant_tick(3, NOW + 1);
        assert_eq!(sent(&rx), [], "one in flight is enough");
        answered(&mut team, &Tag::Redeem);
        team.grant_tick(4, NOW + RENEW_AGAIN);
        assert_eq!(sent(&rx), [], "a failed renewal waits for a person");

        // A grant that has already run out, learned at connect, renews too.
        let (mut team, rx) = signed_in(Some("MSMN-1"));
        team.grant_until = Some(Some(NOW - 60));
        team.grant_tick(1, NOW);
        assert_eq!(sent(&rx), [Tag::Redeem]);

        for (code, until) in [
            (Some("MSMN-1"), Some(None)), // a grant with no end
            (Some("MSMN-1"), None),       // a relay from before: never said
            (None, Some(Some(NOW + 60))), // no code kept to renew with
        ] {
            let (mut team, rx) = signed_in(code);
            team.grant_until = until;
            team.grant_tick(1, NOW);
            assert_eq!(sent(&rx), [], "{code:?} {until:?}");
        }
    }

    /// A renewal that lands does not make the next one immediate: a grant
    /// the provider extends a day at a time (past due, cancelling) is asked
    /// again after `RENEW_AGAIN`, before it runs out, and not before.
    #[test]
    fn a_renewal_that_lands_is_followed_by_one_per_interval() {
        let (mut team, rx) = signed_in(Some("MSMN-1"));
        team.grant_until = Some(Some(NOW + 3_600));
        team.grant_tick(1, NOW);
        assert_eq!(sent(&rx), [Tag::Redeem]);
        answered(&mut team, &Tag::Redeem);
        team.redeemed(2);
        assert_eq!(sent(&rx), [Tag::Grant], "the new end is asked for");
        assert!(!team.lapsed && team.granted && !team.renewal_tried);

        // Past due: the relay's floor, a day from the redeem.
        answered(&mut team, &Tag::Grant);
        team.grant_until = Some(Some(NOW + RENEW_WINDOW));
        team.grant_tick(3, NOW + 1);
        team.grant_tick(4, NOW + RENEW_AGAIN - 1);
        assert_eq!(sent(&rx), []);
        team.grant_tick(5, NOW + RENEW_AGAIN);
        assert_eq!(sent(&rx), [Tag::Redeem]);
    }

    /// The phone's mail refused for this Mac's lapse is the same edge as a
    /// refused write: one renewal by itself, and after it fails a second
    /// refusal only says so. A code a person enters starts the count again.
    #[test]
    fn a_mail_refusal_renews_once_and_a_failed_renewal_is_not_retried() {
        let (mut team, rx) = signed_in(Some("MSMN-1"));
        team.on_lapse(NOW);
        assert!(team.lapsed);
        assert_eq!(sent(&rx), [Tag::Redeem]);
        assert_eq!(team.error, None, "the renewal speaks for itself");

        answered(&mut team, &Tag::Redeem);
        team.on_lapse(NOW + 5);
        assert_eq!(sent(&rx), [], "a second refusal after a failed renewal");
        assert_eq!(team.error.as_deref(), Some(ErrorCode::GrantLapsed.to_string().as_str()));

        team.redeemed(9);
        assert_eq!(sent(&rx), [Tag::Grant]);
        team.on_lapse(NOW + 10);
        assert_eq!(sent(&rx), [Tag::Redeem], "an accepted code resets the one try");

        let (mut team, rx) = signed_in(None);
        team.on_lapse(NOW);
        assert_eq!(sent(&rx), [], "nothing kept to renew with");
        assert!(team.lapsed && team.error.is_some());
    }

    /// The grant's end is asked hourly, and only by a device that kept a
    /// code: there is nothing to renew without one.
    #[test]
    fn the_grant_is_asked_hourly_with_a_kept_code() {
        let (mut team, rx) = signed_in(Some("MSMN-1"));
        team.grant_tick(GRANT_EVERY - 1, NOW);
        assert_eq!(sent(&rx), []);
        team.grant_tick(GRANT_EVERY, NOW);
        assert_eq!(sent(&rx), [Tag::Grant]);
        answered(&mut team, &Tag::Grant);
        team.grant_tick(2 * GRANT_EVERY - 1, NOW);
        assert_eq!(sent(&rx), []);

        let (mut team, rx) = signed_in(None);
        team.grant_tick(GRANT_EVERY, NOW);
        assert_eq!(sent(&rx), []);
    }

    /// A viewer may read, tag, and mark a card seen; every write to a
    /// ticket or a note is refused, and so is minting one.
    #[test]
    fn a_viewer_may_read_and_nothing_else() {
        let id = ulid::Ulid::new();
        let edits = [
            Command::CreateTicket {
                column: "TODO".into(),
                title: "x".into(),
                workspace: None,
                tier: None,
            },
            Command::CreateTicketWithNote {
                column: "TODO".into(),
                title: "x".into(),
                workspace: None,
                text: String::new(),
                uploads: Vec::new(),
                tags: Vec::new(),
                tier: None,
            },
            Command::RenameTicket { id, title: "y".into() },
            Command::MoveTicket { id, column: "DOING".into(), before: None },
            Command::ArchiveTicket { id },
            Command::UnarchiveTicket { id },
            Command::DeleteTicket { id, discard_worktree: false },
            Command::WriteNote { ticket: id, note: None, text: "n".into(), rev: None },
            Command::DuplicateTicket { id },
            Command::DuplicateTicketWithOptions {
                id,
                title: "copy".into(),
                notes: false,
                worktree: false,
            },
            Command::ArchiveAll,
            Command::SetTag { id, group: 1, name: Some("FEATURE".into()) },
            Command::RenameTag { group: 1, from: "A".into(), to: "B".into() },
        ];
        for c in &edits {
            assert!(viewer_edit(c), "{} should be refused for a viewer", c.wire_name());
        }
        let reads = [
            Command::Snapshot,
            Command::ReadNote { ticket: id, note: id },
            Command::RegisterTag { group: 1, name: "FEATURE".into() },
            Command::SeenTicket { id },
            Command::OpenedTicket { id },
            Command::TeamRefresh,
            Command::LeaveBoard,
            Command::SetStatusLine { top: true },
        ];
        for c in &reads {
            assert!(!viewer_edit(c), "{} is a viewer's own", c.wire_name());
        }
    }
}

#[path = "teamseat.rs"]
pub(super) mod seat;

#[path = "seatplane.rs"]
pub(super) mod seatplane;

#[cfg(test)]
#[path = "teamglue_tests.rs"]
mod record_tests;
