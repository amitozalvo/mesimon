//! `<state>/team.json`: this board's sharing state. Keys per epoch, the sync
//! cursor, what has been published (so the writer knows what changed), the
//! outbox of edits the relay has not accepted yet, the invites minted here
//! (their secrets, until the joiner is keyed), and the member list as last
//! seen. 0600 because of the keys.
use anyhow::{Context, Result};
use mesimon_core::team::{RecordBody, RepoFingerprint, SharedMember};
use mesimon_team::crypto::{
    BoardId, BoardKey, DeviceId, DevicePublic, ObjectId, OperationId, SeatCert, SeatKey,
    SeatRevocation,
};
use mesimon_team::hex;
use mesimon_team::wire::{Member, Role, StoredRecord};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// 4 (T-1612): the seat. Trust anchors, verified owners, seat certificates
/// and revocations, seat keys, and the staged keys of a rotation.
pub const TEAM_SCHEMA: u32 = 4;
/// The newest this build reads (T-2032). A build reading schema 4 drops what
/// each computer stated of its helpers' marks (`seat_marks`) at its next save,
/// and skips a ticket with a mark up (`store::TICKET_SCHEMA_HELPERS`), which it
/// then publishes as deleted. It drops `seat_raised` too. Stamped only while
/// one of them is needed ([`TeamState::schema_for`]); that build then leaves the file and shares nothing.
pub const TEAM_SCHEMA_HELPERS: u32 = 5;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Published {
    pub revision: u64,
    pub digest: String,
    /// Ticket content without its independently changing note list and seat authority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket_scalars: Option<String>,
    /// `ticket` | `note` | `columns` | `board`, so a published object that
    /// vanished from the board can be tombstoned as what it was.
    #[serde(default)]
    pub kind: String,
    /// The display name of the member whose record this is, when it was
    /// applied from the relay rather than sent from here (T-335). Cleared
    /// the moment this machine queues a change to the object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

/// Encrypted input retained across paging and restart. A publication marks
/// a verified content intent whose floor is saved before content is written.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingRecord {
    pub record: StoredRecord,
    #[serde(default)]
    pub publication: Option<Published>,
    #[serde(default)]
    pub note_rev: Option<u64>,
    /// This ticket intent keeps a pending local change to its note order.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_note_order: bool,
    #[serde(default)]
    pub local_before: Option<LocalSnapshot>,
    #[serde(default)]
    pub local_after: Option<String>,
    #[serde(default)]
    pub local_intermediate: Vec<String>,
    #[serde(default)]
    pub applied_at: Option<String>,
    /// When it was first held back, epoch ms (T-1627): one from outside the
    /// seat waits at most a week. 0 from an older build: kept as before.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub deferred_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalSnapshot {
    pub digest: String,
    pub stamp: String,
}

impl PendingRecord {
    /// A record held back for a later retry: nothing published, nothing applied.
    pub fn deferred(record: StoredRecord) -> PendingRecord {
        PendingRecord {
            record,
            publication: None,
            note_rev: None,
            keep_note_order: false,
            local_before: None,
            local_after: None,
            local_intermediate: Vec::new(),
            applied_at: None,
            deferred_ms: crate::team::seat_plane::now_ms(),
        }
    }

    pub fn matches(&self, record: &StoredRecord) -> bool {
        self.record.object == record.object
            && self.record.revision == record.revision
            && self.record.record == record.record
    }
}

/// One edit waiting for the relay. `body` is the plaintext as it stood when
/// the edit was made; `dirty` means the object changed again while this was
/// in flight, so it is re-projected and re-sent once this one lands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outbound {
    pub operation: String,
    pub object: String,
    pub expected: Option<u64>,
    pub body: RecordBody,
    #[serde(default)]
    pub dirty: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingInvite {
    pub invite: String,
    pub secret: String,
    pub role: String,
    /// The code as shown, so the dialog can show it again.
    pub code: String,
}

/// Identity and authority verified locally or by the invite-pinned owner.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifiedMember {
    pub public: DevicePublic,
    pub display_name: String,
    pub role: Role,
    pub active: bool,
}

impl VerifiedMember {
    pub fn shared(&self) -> SharedMember {
        SharedMember {
            device: self.public.id().to_hex(),
            sign: hex::encode(&self.public.sign),
            kex: hex::encode(&self.public.kex),
            display_name: self.display_name.clone(),
            role: self.role.word().into(),
            active: self.active,
        }
    }

    pub fn from_shared(m: &SharedMember) -> Option<Self> {
        let public = DevicePublic { sign: hex::decode(&m.sign)?, kex: hex::decode(&m.kex)? };
        let role = Role::parse(&m.role)?;
        (public.id().to_hex() == m.device).then(|| Self {
            public,
            role,
            display_name: m.display_name.clone(),
            active: m.active,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamState {
    pub schema_version: u32,
    pub board: String,
    pub role: String,
    /// A joined board on a synthetic root: no checkout, no sessions.
    #[serde(default)]
    pub content_only: bool,
    #[serde(default)]
    pub owner_name: String,
    #[serde(default)]
    pub title: Option<String>,
    /// The owner chose to keep the notes on their machine: tickets go out
    /// with an empty note list and no note body is ever sealed.
    #[serde(default)]
    pub notes_withheld: bool,
    /// epoch → key, hex.
    #[serde(default)]
    pub keys: BTreeMap<u32, String>,
    #[serde(default)]
    pub cursor: u64,
    #[serde(default)]
    pub published: BTreeMap<String, Published>,
    /// Highest accepted revision per object, retained after its local data
    /// and published digest are removed. Older files use `published` as
    /// their initial floor.
    #[serde(default)]
    pub revision_floors: BTreeMap<String, u64>,
    /// Highest revision the relay served per object whose record was
    /// rejected (bad signature, refused author, unreadable). Never a floor
    /// for incoming records and never content: only what an outgoing edit
    /// names as `expected`, so the relay's head past a refused record does
    /// not answer every honest edit `StaleRevision`. Dropped once an
    /// accepted revision reaches it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rejected_heads: BTreeMap<String, u64>,
    #[serde(default)]
    pub pending_records: Vec<PendingRecord>,
    /// The record schemas a newer build wrote that this one skipped
    /// (T-1772): nothing of them is kept, and the cursor passes them. A
    /// build that reads one reads the board again from the start, once,
    /// and takes each object's current head.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub newer_skipped: BTreeSet<u32>,
    #[serde(default)]
    pub outbox: Vec<Outbound>,
    #[serde(default)]
    pub invites: Vec<PendingInvite>,
    #[serde(default)]
    pub members: Vec<Member>,
    #[serde(default)]
    pub verified_members: BTreeMap<String, VerifiedMember>,
    /// Invite-pinned owner on joined boards; our own identity on owned boards.
    #[serde(default)]
    pub verified_owner: Option<String>,
    #[serde(default)]
    pub membership_revision: u64,
    /// Legacy joined boards have no independently persisted owner identity.
    #[serde(default)]
    pub needs_rejoin: bool,
    // ---- the seat (T-1612, schema 4) ------------------------------------
    /// Whom this device trusts without a certificate, by device id: itself
    /// on a board it shared, the computer whose link it claimed, the owner
    /// its invite named. Replaced by the verified owners once a directory
    /// chains to them, so a revoked anchor is never trusted again.
    ///
    /// Since T-1631 an older build's copy only: what is checked is
    /// [`Self::trust_pins`]. Read only for a file whose pins could not be
    /// seeded.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub trust_anchors: BTreeMap<String, DevicePublic>,
    /// The devices this computer pinned itself (T-1631, A-H1): the board's
    /// founder (itself on a board it shared, else the genesis owner its first
    /// verified directory named), the owner its invite named, the computer
    /// whose link it claimed and each computer the person confirmed by its
    /// six characters here. Never a device merely derived from a chain: every
    /// directory is checked from these against the cutoffs, so a certificate
    /// taken before its issuer's revocation arrived falls with its issuer.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub trust_pins: BTreeMap<String, DevicePublic>,
    /// The seat's co-owners as the last verified directory chains them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub verified_owners: BTreeMap<String, DevicePublic>,
    /// The device that shared the board, hex.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub genesis_owner: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seat_certs: Vec<SeatCert>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub revocations: Vec<SeatRevocation>,
    /// Device id (hex) → the epoch an accepted revocation cut it at
    /// (T-1627): the effective cutoffs, kept apart from the history above
    /// and applied on every directory this device checks, so a directory
    /// that leaves a revocation out brings nothing it cut back. Only an
    /// accepted revocation ever writes here, and an entry only moves earlier.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub revocation_cutoffs: BTreeMap<String, u32>,
    /// Every seat device a verified chain reached, and the epochs it held
    /// the seat's authority over (S1): a key it wrapped inside that span is
    /// still the epoch's after it was revoked.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub seat_tenure: BTreeMap<String, crate::team::verify::Tenure>,
    /// epoch → seat key, hex. A seat device's alone: a teammate never has one.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub seat_keys: BTreeMap<u32, String>,
    /// The highest epoch a seat vault the relay holds covers, as this
    /// computer read or put it (T-1627): a seat key at or below it is
    /// established, and is never minted again here, only recovered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seat_vault_epoch: Option<u32>,
    /// The seat keys a vault put carries, saved before the put goes
    /// (T-1627): a put the relay took whose answer was lost is retried with
    /// the same keys, never a second mint for the same epoch.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub staged_seat_keys: BTreeMap<u32, String>,
    /// A rotation's board key until the relay accepts its `PutKeys` (A3):
    /// never in `keys` before, so a sibling's concurrent rotation wins
    /// cleanly and this one is dropped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_board_key: Option<(u32, String)>,
    /// A rotation's seat key until the vault carrying it is accepted (S4):
    /// a candidate, retried after a restart, dropped when a sibling's vault
    /// for the same epoch lands first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_seat_key: Option<(u32, String)>,
    /// Computers the person confirmed into the seat whose certificate is not
    /// issued yet (A6): saved before the relay hears of it, so a restart
    /// finishes the confirmation without the link code.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub confirmed_links: BTreeMap<String, DevicePublic>,
    /// The repository this board belongs to, as the seat device that
    /// shared or linked it computed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_fingerprint: Option<RepoFingerprint>,
    /// On a computer that claimed a link: its own checkout's fingerprint,
    /// until the board's own arrives and matches. Nothing but the board's
    /// directory, its name and the seat vault is applied meanwhile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub awaiting_repo: Option<AwaitingRepo>,
    /// On a computer that claimed a link: the six characters both screens
    /// show, until a directory names this computer an owner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_sas: Option<String>,
    // ---- the shared plane (T-1619) --------------------------------------
    /// Tickets a record from outside this computer's seat touched (B4): each
    /// is `OwnerOnly` here and shares as tainted, for good. Only grows.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub tainted_tickets: BTreeSet<ulid::Ulid>,
    /// Each ticket's canonical number once one is known here (B5): minted
    /// by this computer, or published by a seat owner. Never changes.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub canonical_keys: BTreeMap<ulid::Ulid, u64>,
    /// The board's key counter as the seat last agreed it: the highest
    /// number an accepted board record named (or this computer minted
    /// alone). The next number is one past it.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub shared_next_key: u64,
    /// Numbers this computer is reserving for its tickets on a board with
    /// more than one owner computer (A4), until the ticket's own record
    /// naming the number is accepted.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub key_reservations: BTreeMap<ulid::Ulid, KeyReservation>,
    /// Notes whose attachments are still arriving: the manifest and the
    /// note's author, until every chunk is here and the file verifies.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub awaiting_attachments: Vec<AwaitingAttachment>,
    /// The canonical number and taint bit of each ticket record as last
    /// published (by whoever): a projection that differs from it in those
    /// alone is the seat's to heal, never every member's echo.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub published_authority: BTreeMap<String, (Option<u64>, bool)>,
    // ---- the seat plane (T-1612 D2) --------------------------------------
    /// Each sibling computer's latest presence, by device id hex: what it
    /// holds, kept across a restart and a lid closed on it, so a ticket it
    /// owns stays its own until a newer presence releases it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub seat_presence: BTreeMap<String, mesimon_core::team::SharedSeatPresence>,
    /// Per seat-plane object, hex: the digest of what this computer last
    /// sent or took for it, so its own state is sent only when it moved and
    /// a sibling's is never echoed back.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub seat_digests: BTreeMap<String, String>,
    /// Per ticket's hands object, hex: the digest of the primary agent's mark
    /// alone, moved with `seat_digests`. A helper's mark or a person's hand
    /// moved here is no edit of the primary's mark (T-2032).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub seat_raised: BTreeMap<String, String>,
    /// Per ticket, what each computer of the seat last stated of its helpers'
    /// marks, this one's own among them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub seat_marks: BTreeMap<ulid::Ulid, super::seat_plane::SeatMarks>,
    /// When this computer began holding each ticket it holds, epoch ms:
    /// what its presence says, and a takeover moves to now.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub seat_held_since: BTreeMap<ulid::Ulid, u64>,
    /// When the board `CROWN.md` here last changed, epoch ms, and the
    /// digest of the text that date is for: a sibling's doc taken keeps the
    /// sibling's date, an edit here the file's, a deletion the moment it was
    /// found. What last writer wins compares.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub seat_crown_ms: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub seat_crown_digest: String,
    // ---- owed to the relay (T-1627) ----------------------------------------
    /// Members and seat computers the person removed whose `Revoke` the
    /// relay has not acknowledged, by device id hex: retried every pull.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub owed_revokes: BTreeSet<String>,
    /// Browsers withdrawn from a seat sibling's Remote Control board whose
    /// `RevokeControlPeer` the relay has not acknowledged, as
    /// (control board, browser), hex: retried every pull.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub owed_control_revokes: BTreeSet<(String, String)>,
    /// Every note → the ticket it was first seen on (T-1627), kept after
    /// either is deleted: a record moving a note to another ticket is
    /// refused even once the note is gone from the board.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub note_tickets: BTreeMap<ulid::Ulid, ulid::Ulid>,
    /// Each attachment assembled here, by its bytes' SHA-256 hex → (ticket,
    /// attachment id) (FABLE-M5, T-1627): the same file sent again under a
    /// new id is made from this verified copy once its chunks are gone.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub assembled: BTreeMap<String, (ulid::Ulid, ulid::Ulid)>,
    /// Who delivered each assembled file's verified chunks, by its SHA-256
    /// hex → note authors, hex (T-1631, A-M6): a kept copy is reused only
    /// for an author who sent those bytes itself, or a computer of this
    /// seat, so naming a digest never draws a file out of this computer.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub assembled_by: BTreeMap<String, BTreeSet<String>>,
    /// The seat's Remote Control as this computer last read it (T-1620),
    /// kept here since T-1627 whether Remote Control is on here or not: a
    /// lost sibling's browsers and every browser's withdrawal survive a
    /// restart and a Remote Control turned off.
    #[serde(default, skip_serializing_if = "SeatControlCache::is_empty")]
    pub seat_control: SeatControlCache,
}

/// The seat's Remote Control as this host last read it (T-1620): the other
/// computers' boards, with the keys their owner chain certifies, and the
/// browsers they paired, live or withdrawn. Withdrawn ones stay, so a
/// stale copy of the seat never pairs one again.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeatControlCache {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<mesimon_core::team::SharedControlHost>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub peers: Vec<mesimon_core::team::SharedControlPeer>,
    /// Browser device id hex → its latest withdrawal anywhere in the seat,
    /// epoch ms (T-1627). Never capped as the withdrawn entries are: a
    /// pairing of that browser from at or before it is never adopted again,
    /// however long ago its tombstone rolled off; an explicit pairing after
    /// it still is.
    ///
    /// Since T-1631 kept for an older build: what decides is
    /// [`Self::revoked_gens`], which no clock moves.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub withdrawn: BTreeMap<String, u64>,
    /// Browser device id hex → a number barrier (T-1631, A-H5): a grant of
    /// that browser counts only while its own generation is above it. Since
    /// T-1665 local alone, never sent: what an older build's copy left, a
    /// tombstone from before the generations, or a pairing the relay
    /// withheld here.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub revoked_gens: BTreeMap<String, u64>,
    /// Bucket (a browser id's first byte, mod [`REVOKED_BUCKETS`], in
    /// decimal) → the highest generation an older build folded into it
    /// (T-1636). Legacy, local alone: nothing feeds it since T-1665.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub revoked_buckets: BTreeMap<String, u64>,
    /// Browser device id hex → withdrawing computer id hex → generation
    /// (T-1653, A-H4): each withdrawal by who made it. What decides for
    /// every withdrawal this build made or took with its maker named.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub withdrawals: BTreeMap<String, BTreeMap<String, u64>>,
    /// Withdrawing computer id hex → the highest generation of its
    /// withdrawals this computer took (T-1653): what a pairing here saw.
    /// Never falls, compaction or not.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub applied: BTreeMap<String, u64>,
    /// [`Self::applied`] as of the last moment both stores held what memory
    /// does (T-1653, A-H5): what this computer tells the seat it enforces.
    /// Behind `applied` while a grant file save is owed.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub acked: BTreeMap<String, u64>,
    /// Withdrawing computer id hex → the generation up to which every
    /// computer of the seat enforces its withdrawals (T-1653, Carbon B2):
    /// those were let go here, and are never taken again, from a tombstone
    /// or a sibling's copy. Never falls. Kept for a departed computer too
    /// (T-1665), at most [`DEPARTED_KEEP`] of them: up to where its
    /// withdrawals were re-issued, so an echo of one is not re-issued again.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub done: BTreeMap<String, u64>,
    /// Withdrawing computer id hex → its sweep (T-1665, Astra round 5): a
    /// grant whose pairing did not see that computer's withdrawals up to it
    /// is withdrawn, whatever its browser. What the oldest named
    /// withdrawals fold into past [`WITHDRAWALS_KEEP`], and let go, as a
    /// named one is, once every computer acknowledges it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sweeps: BTreeMap<String, u64>,
    /// Seat computer id hex → the revision of its own seat-control record
    /// that said it reads below the seat's rules (T-1672, Astra round 7
    /// H3): the record is refused, and while marked this computer holds,
    /// whatever its older entry said. Let go by that computer's own
    /// compatible record at a later revision, or its departure. Local only.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub downgraded: BTreeMap<String, u64>,
    /// Seat computer id hex → the revision of its own seat-control record
    /// last taken here (T-1674, Carbon B2): a record of its own below the
    /// rules counts as a downgrade only past it, whatever revision a
    /// sibling's copy of the object reached meanwhile. Local only.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub author_revs: BTreeMap<String, u64>,
}

/// The legacy clock watermark's cap (T-1636): older builds' copy only.
pub const REVOKED_GENS_KEEP: usize = 128;
/// The most browsers the seat names a withdrawal for (T-1653, A-M2). Past
/// it the oldest withdrawal folds into its maker's sweep (T-1665), which
/// withdraws every pairing that did not see it and drops no withdrawal:
/// the worst-case seat-control object stays well within
/// `4 * MAX_OBJECT_BYTES`, what a sibling takes.
pub const WITHDRAWALS_KEEP: usize = 160;
/// How many buckets an older build's overflowing withdrawal folded into
/// (T-1636). Legacy: read, never written.
pub const REVOKED_BUCKETS: u8 = 64;
/// The most departed computers whose [`SeatControlCache::done`] is kept
/// (T-1665): losing one only re-issues an echo of its withdrawals again.
pub const DEPARTED_KEEP: usize = 8;

impl SeatControlCache {
    pub fn is_empty(&self) -> bool {
        self.hosts.is_empty()
            && self.peers.is_empty()
            && self.withdrawn.is_empty()
            && self.revoked_gens.is_empty()
            && self.revoked_buckets.is_empty()
            && self.withdrawals.is_empty()
            && self.applied.is_empty()
            && self.acked.is_empty()
            && self.done.is_empty()
            && self.sweeps.is_empty()
            && self.downgraded.is_empty()
            && self.author_revs.is_empty()
    }
    /// The bucket `device` (hex) folds into: its first byte, mod
    /// [`REVOKED_BUCKETS`]; a device id is a hash, so they spread evenly.
    pub fn bucket_of(device: &str) -> u8 {
        device.get(..2).and_then(|b| u8::from_str_radix(b, 16).ok()).unwrap_or(0) % REVOKED_BUCKETS
    }
    /// The local number barrier a grant of `device` must pass: an older
    /// build's exact withdrawal or its bucket's, or a pairing the relay
    /// withheld here (T-1665); 0 when none. Never sent.
    pub fn revoked_gen(&self, device: &str) -> u64 {
        let exact = self.revoked_gens.get(device).copied().unwrap_or(0);
        let bucket = self.bucket_gen(Self::bucket_of(device));
        exact.max(bucket)
    }
    /// The highest generation of any named withdrawal of `device`; 0 when
    /// none.
    pub fn named_gen(&self, device: &str) -> u64 {
        self.withdrawals.get(device).and_then(|v| v.values().max().copied()).unwrap_or(0)
    }
    /// The highest generation the seat's copy knows, any browser's or any
    /// computer's: a new pairing or withdrawal takes one past it (T-1636),
    /// so a computer's own generations never repeat, compacted or not.
    pub fn max_gen(&self) -> u64 {
        self.revoked_gens
            .values()
            .chain(self.revoked_buckets.values())
            .chain(self.withdrawals.values().flat_map(|v| v.values()))
            .chain(self.applied.values())
            .chain(self.acked.values())
            .chain(self.done.values())
            .chain(self.sweeps.values())
            .copied()
            .chain(self.peers.iter().map(|p| p.revocation_gen))
            .max()
            .unwrap_or(0)
    }
    /// Whether a grant of `device` at generation `gen`, whose pairing saw
    /// `seen`, still counts: every named withdrawal of it was seen (T-1653,
    /// A-H4: a concurrent pairing loses, whatever its number), every sweep
    /// was (T-1665), and it is past any local number barrier.
    pub fn admits(&self, device: &str, gen: u64, seen: &BTreeMap<String, u64>) -> bool {
        let saw = |by: &String, g: &u64| seen.get(by).is_some_and(|s| s >= g);
        let named = self.withdrawals.get(device).is_none_or(|v| v.iter().all(|(by, g)| saw(by, g)));
        let swept = self.sweeps.iter().all(|(by, g)| saw(by, g));
        // A kept tombstone naming its maker is one too (Carbon B2): it
        // outlives the withdrawal's compaction, so a pairing that never saw
        // it stays out once every computer let the withdrawal go.
        let tombs = self
            .peers
            .iter()
            .filter(|p| p.revoked && p.device == device && !p.by.is_empty() && p.revocation_gen > 0)
            .all(|p| saw(&p.by, &p.revocation_gen));
        let barrier = self.revoked_gen(device);
        named && swept && tombs && (barrier == 0 || gen > barrier)
    }
    /// A withdrawal of `device` made by `by` at `gen` (T-1653): kept by its
    /// maker, never lowered, and counted as taken here.
    pub fn withdraw_by(&mut self, device: &str, by: &str, gen: u64) {
        // Let go already (Carbon B2): every computer enforces it, so taking
        // it again would only undo the compaction.
        if gen == 0 || gen <= self.done_of(by) {
            return;
        }
        let g = self
            .withdrawals
            .entry(device.to_owned())
            .or_default()
            .entry(by.to_owned())
            .or_insert(gen);
        *g = (*g).max(gen);
        let a = self.applied.entry(by.to_owned()).or_insert(gen);
        *a = (*a).max(gen);
    }
    /// A sweep of `by`'s withdrawals up to `gen` (T-1665): taken here, so a
    /// pairing here from now on saw it, and every named withdrawal of `by`
    /// it covers goes, since a pairing that saw the sweep saw them. One at
    /// or under what was let go moves nothing.
    pub fn take_sweep(&mut self, by: &str, gen: u64) {
        if gen == 0 || gen <= self.done_of(by) {
            return;
        }
        let s = self.sweeps.entry(by.to_owned()).or_insert(gen);
        *s = (*s).max(gen);
        let a = self.applied.entry(by.to_owned()).or_insert(gen);
        *a = (*a).max(gen);
        let covered = self.sweeps[by];
        for v in self.withdrawals.values_mut() {
            v.retain(|b, g| b != by || *g > covered);
        }
        self.withdrawals.retain(|_, v| !v.is_empty());
    }
    /// Up to where `by`'s withdrawals were let go; 0 when none.
    pub fn done_of(&self, by: &str) -> u64 {
        self.done.get(by).copied().unwrap_or(0)
    }
    /// Raise the local number barrier for `device` to `gen`; it never
    /// falls, and it is never sent (T-1665).
    pub fn revoke_gen(&mut self, device: &str, gen: u64) {
        if gen <= self.bucket_gen(Self::bucket_of(device))
            && !self.revoked_gens.contains_key(device)
        {
            return;
        }
        let r = self.revoked_gens.entry(device.to_owned()).or_insert(gen);
        *r = (*r).max(gen);
    }
    /// Only the seat's current computers are named as makers (T-1653,
    /// Carbon B3): a seat holds at most three, so no vector grows past them.
    ///
    /// A withdrawal or a sweep by any other computer (one removed from the
    /// seat, or a key no seat holds) is made stronger, never weaker
    /// (T-1665, Astra round 5): `me` re-issues it as its own at `next`, one
    /// past every generation known here, so a pairing of that browser counts
    /// only once it saw the re-issue, and the browser pairs again. Its
    /// [`Self::done`] keeps how far it was re-issued, so an echo of it is
    /// not taken twice. Returns the browsers re-issued by name.
    ///
    /// Nothing moves without `me` among `computers`: what is not current
    /// stays named, as it was.
    pub fn keep_computers(
        &mut self,
        computers: &BTreeSet<String>,
        me: &str,
        next: u64,
    ) -> Vec<String> {
        if me.is_empty() || !computers.contains(me) {
            return Vec::new();
        }
        let mut reissued: Vec<String> = Vec::new();
        let mut gone: BTreeMap<String, u64> = BTreeMap::new();
        for (device, v) in &self.withdrawals {
            for (by, g) in v.iter().filter(|(by, _)| !computers.contains(*by)) {
                let d = gone.entry(by.clone()).or_insert(0);
                *d = (*d).max(*g);
                if *g > self.done_of(by) && !reissued.contains(device) {
                    reissued.push(device.clone());
                }
            }
        }
        for v in self.withdrawals.values_mut() {
            v.retain(|by, _| computers.contains(by));
        }
        self.withdrawals.retain(|_, v| !v.is_empty());
        // A departed computer's downgrade holds the seat no more (T-1672).
        self.downgraded.retain(|by, _| computers.contains(by));
        self.author_revs.retain(|by, _| computers.contains(by));
        let mut sweep = false;
        for (by, g) in std::mem::take(&mut self.sweeps) {
            if computers.contains(&by) {
                self.sweeps.insert(by, g);
            } else {
                sweep |= g > self.done_of(&by);
                let d = gone.entry(by).or_insert(0);
                *d = (*d).max(g);
            }
        }
        for (by, g) in gone {
            let d = self.done.entry(by).or_insert(g);
            *d = (*d).max(g);
        }
        for device in &reissued {
            self.withdraw_by(device, me, next);
        }
        if sweep {
            self.take_sweep(me, next);
        }
        for m in [&mut self.applied, &mut self.acked] {
            m.retain(|by, _| computers.contains(by));
        }
        // A departed computer's floor is kept, the lowest let go first.
        while self.done.keys().filter(|by| !computers.contains(*by)).count() > DEPARTED_KEEP {
            let lowest = self
                .done
                .iter()
                .filter(|(by, _)| !computers.contains(*by))
                .min_by_key(|(by, g)| (**g, (*by).clone()))
                .map(|(by, _)| by.clone());
            let Some(lowest) = lowest else { break };
            self.done.remove(&lowest);
        }
        for h in &mut self.hosts {
            if let Some(a) = h.applied.as_mut() {
                a.retain(|by, _| computers.contains(by));
            }
        }
        for p in &mut self.peers {
            p.seen.retain(|by, _| computers.contains(by));
            if !p.by.is_empty() && !computers.contains(&p.by) {
                // Its grant stays named by the tombstone; its browser's
                // withdrawal is the re-issue now.
                p.by.clear();
            }
        }
        reissued
    }
    /// Past [`WITHDRAWALS_KEEP`] browsers named, the oldest browser's
    /// withdrawals fold into their makers' sweeps (T-1665, Astra round 5),
    /// each at its own generation: no withdrawal is lost, whether or not a
    /// computer has acknowledged it, and a sweep withdraws only pairings
    /// that did not see that maker's withdrawals so far. Applied once a copy
    /// is merged and what is let go has gone (Carbon B2). Local number
    /// barriers never count (Carbon R4).
    pub fn enforce_caps(&mut self) {
        while self.withdrawals.len() > WITHDRAWALS_KEEP {
            let oldest = self
                .withdrawals
                .iter()
                .map(|(d, v)| (v.values().max().copied().unwrap_or(0), d.clone()))
                .min()
                .and_then(|(_, d)| self.withdrawals.get(&d).cloned());
            let Some(entries) = oldest else { return };
            for (by, g) in entries {
                self.take_sweep(&by, g);
                // One at or under what was let go is acknowledged everywhere.
                let upto = self.done_of(&by).max(self.sweeps.get(&by).copied().unwrap_or(0));
                for v in self.withdrawals.values_mut() {
                    v.retain(|b, x| *b != by || *x > upto);
                }
            }
            self.withdrawals.retain(|_, v| !v.is_empty());
        }
    }
    /// Let go of every named withdrawal and sweep each reader has
    /// acknowledged (T-1653, A-H5; T-1665): `readers` is every computer of
    /// the seat, this one included, by what it says it enforces; one that
    /// says nothing (an older build, or one never heard from) holds all of
    /// them. Each maker's are let go up to the least any reader enforces,
    /// and that floor is kept in [`Self::done`] (Carbon B2).
    pub fn compact(&mut self, readers: &[Option<&BTreeMap<String, u64>>]) {
        let Some(readers) = readers.iter().copied().collect::<Option<Vec<_>>>() else {
            return;
        };
        let makers: BTreeSet<String> = self
            .withdrawals
            .values()
            .flat_map(|v| v.keys().cloned())
            .chain(self.sweeps.keys().cloned())
            .collect();
        for by in makers {
            let floor = readers.iter().map(|r| r.get(&by).copied().unwrap_or(0)).min().unwrap_or(0);
            if floor > self.done_of(&by) {
                self.done.insert(by, floor);
            }
        }
        let done = &self.done;
        for v in self.withdrawals.values_mut() {
            v.retain(|by, g| *g > done.get(by).copied().unwrap_or(0));
        }
        self.withdrawals.retain(|_, v| !v.is_empty());
        self.sweeps.retain(|by, g| *g > done.get(by).copied().unwrap_or(0));
    }
    /// A bucket's barrier; 0 when nothing folded into it.
    pub fn bucket_gen(&self, bucket: u8) -> u64 {
        self.revoked_buckets.get(&bucket.to_string()).copied().unwrap_or(0)
    }
    /// The legacy clock watermark, kept for an older build (T-1627), at
    /// most [`REVOKED_GENS_KEEP`] browsers, the oldest let go: it decides
    /// nothing since the generations.
    pub fn withdraw(&mut self, device: &str, at_ms: u64) {
        let w = self.withdrawn.entry(device.to_owned()).or_insert(at_ms);
        *w = (*w).max(at_ms);
        while self.withdrawn.len() > REVOKED_GENS_KEEP {
            let Some(oldest) = self
                .withdrawn
                .iter()
                .min_by_key(|(d, at)| (**at, (*d).clone()))
                .map(|(d, _)| d.clone())
            else {
                break;
            };
            self.withdrawn.remove(&oldest);
        }
    }
    /// A copy from before the generations (T-1631): each browser it had
    /// withdrawn is at generation 1. A live entry of it is never promoted
    /// past that by its pairing time (T-1636, A-H5): a clock that ran ahead
    /// would carry an unseen older pairing over the withdrawal, so it stays
    /// at 0, unadmitted, until the browser is paired again.
    pub fn seed_gens(&mut self) {
        let unseeded: Vec<String> = self
            .withdrawn
            .keys()
            .filter(|device| self.revoked_gen(device) == 0 && self.named_gen(device) == 0)
            .cloned()
            .collect();
        for device in unseeded {
            self.revoke_gen(&device, 1);
        }
    }
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// A number reserved on the board record for one ticket (A4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyReservation {
    pub n: u64,
    /// The board record that names it was accepted: the number is this
    /// computer's to publish on the ticket.
    #[serde(default)]
    pub confirmed: bool,
}

/// One attachment a note names whose bytes are not assembled here yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AwaitingAttachment {
    pub ticket: ulid::Ulid,
    pub note: ulid::Ulid,
    /// The note record's author, hex: whose chunk ids these are.
    pub author: String,
    pub manifest: mesimon_core::team::SharedAttachmentManifest,
}

/// What a claimed link waits for before the board is opened here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AwaitingRepo {
    pub fingerprint: RepoFingerprint,
    #[serde(default)]
    pub allow_empty_repo: bool,
    /// The board's own record arrived and names this repository: its
    /// content applies, and the board opens once the first read is whole.
    #[serde(default)]
    pub matched: bool,
}

impl TeamState {
    pub fn new(board: BoardId, role: Role, content_only: bool, owner_name: String) -> Self {
        Self {
            schema_version: TEAM_SCHEMA,
            board: board.to_hex(),
            role: role.word().into(),
            content_only,
            owner_name,
            title: None,
            notes_withheld: false,
            keys: BTreeMap::new(),
            cursor: 0,
            published: BTreeMap::new(),
            revision_floors: BTreeMap::new(),
            rejected_heads: BTreeMap::new(),
            pending_records: Vec::new(),
            newer_skipped: BTreeSet::new(),
            outbox: Vec::new(),
            invites: Vec::new(),
            members: Vec::new(),
            verified_members: BTreeMap::new(),
            verified_owner: None,
            membership_revision: 0,
            needs_rejoin: false,
            trust_anchors: BTreeMap::new(),
            trust_pins: BTreeMap::new(),
            verified_owners: BTreeMap::new(),
            genesis_owner: None,
            seat_certs: Vec::new(),
            revocations: Vec::new(),
            seat_tenure: BTreeMap::new(),
            seat_keys: BTreeMap::new(),
            pending_board_key: None,
            pending_seat_key: None,
            confirmed_links: BTreeMap::new(),
            repo_fingerprint: None,
            awaiting_repo: None,
            link_sas: None,
            tainted_tickets: BTreeSet::new(),
            canonical_keys: BTreeMap::new(),
            shared_next_key: 0,
            key_reservations: BTreeMap::new(),
            awaiting_attachments: Vec::new(),
            published_authority: BTreeMap::new(),
            seat_presence: BTreeMap::new(),
            seat_digests: BTreeMap::new(),
            seat_raised: BTreeMap::new(),
            seat_marks: BTreeMap::new(),
            seat_held_since: BTreeMap::new(),
            seat_crown_ms: 0,
            seat_crown_digest: String::new(),
            revocation_cutoffs: BTreeMap::new(),
            seat_vault_epoch: None,
            staged_seat_keys: BTreeMap::new(),
            owed_revokes: BTreeSet::new(),
            owed_control_revokes: BTreeSet::new(),
            note_tickets: BTreeMap::new(),
            assembled: BTreeMap::new(),
            assembled_by: BTreeMap::new(),
            seat_control: SeatControlCache::default(),
        }
    }

    /// The owner this device trusts first: itself on a board it shared, the
    /// owner its invite names on a board it joined. It anchors the seat; on
    /// a board this computer shared it is the genesis owner, entered at
    /// epoch 0, which no directory moves.
    pub fn pin_owner(&mut self, public: DevicePublic, display_name: String) {
        let id = public.id().to_hex();
        self.verified_owner = Some(id.clone());
        // Only the board this computer shared has it for its genesis owner.
        // A joiner's inviter may be a co-owner linked later: the genesis
        // owner and every entry epoch come from its first verified directory.
        if self.is_owner() {
            self.genesis_owner.get_or_insert_with(|| id.clone());
            self.seat_tenure.entry(id.clone()).or_insert(crate::team::verify::Tenure {
                public,
                from: 0,
                until: u32::MAX,
            });
        }
        self.pin_trust(&id, public);
        self.verified_owners.insert(id.clone(), public);
        self.verified_members
            .insert(id, VerifiedMember { public, display_name, role: Role::Owner, active: true });
    }

    /// Pin `id` as one of this computer's own trust anchors (T-1631).
    pub fn pin_trust(&mut self, id: &str, public: DevicePublic) {
        if public.id().to_hex() != id {
            return;
        }
        self.trust_pins.insert(id.to_owned(), public);
        self.trust_anchors.insert(id.to_owned(), public);
    }

    /// The roots every directory is checked from: the pins, or for a file
    /// none could be seeded for, what an older build trusted.
    pub fn anchors(&self) -> &BTreeMap<String, DevicePublic> {
        if !self.trust_pins.is_empty() {
            &self.trust_pins
        } else if !self.trust_anchors.is_empty() {
            &self.trust_anchors
        } else {
            &self.verified_owners
        }
    }

    /// The pins a file from before T-1631 still proves: the genesis owner
    /// (its founder), and the owner pin when that is the invite's owner or
    /// the founder itself. A computer whose link was claimed is reached
    /// from the founder; its own pin is not a root.
    fn seed_trust_pins(&mut self) {
        if !self.trust_pins.is_empty() {
            return;
        }
        let public_of = |state: &Self, id: &str| {
            state
                .seat_tenure
                .get(id)
                .map(|t| t.public)
                .or_else(|| state.verified_members.get(id).map(|m| m.public))
                .or_else(|| state.trust_anchors.get(id).copied())
                .filter(|p| p.id().to_hex() == id)
        };
        let mut seeds = Vec::new();
        if let Some(g) = self.genesis_owner.clone() {
            seeds.extend(public_of(self, &g).map(|p| (g, p)));
        }
        if let Some(pin) = self.verified_owner.clone() {
            if !self.is_owner() || self.genesis_owner.as_deref() == Some(pin.as_str()) {
                seeds.extend(public_of(self, &pin).map(|p| (pin, p)));
            }
        }
        for (id, public) in seeds {
            self.trust_pins.insert(id, public);
        }
    }

    /// Every identity this state trusts, gone: a test that turns one kind
    /// of board into another pins its owner afresh.
    #[cfg(test)]
    pub fn forget_trust_for_test(&mut self) {
        self.verified_members.clear();
        self.trust_anchors.clear();
        self.trust_pins.clear();
        self.verified_owners.clear();
        self.verified_owner = None;
        self.genesis_owner = None;
        self.seat_tenure.clear();
    }

    /// More than one owner computer may mint keys, or one is being linked:
    /// numbers are reserved on the board record, never minted alone (A4).
    pub fn mints_by_reservation(&self) -> bool {
        self.verified_owners.len() >= 2 || !self.confirmed_links.is_empty()
    }

    /// Whether `me` is the seat's lowest owner computer: the one that heals
    /// what an outsider wrote and promotes a teammate's tickets.
    ///
    /// An owner whose presence went quiet (T-1612 D2) is passed over: a lid
    /// closed on the lowest one no longer holds a heal or a teammate's
    /// number back. One that never wrote a presence still counts.
    pub fn is_seat_leader(&self, me: &DeviceId) -> bool {
        let now = crate::team::seat_plane::now_ms();
        let me = me.to_hex();
        let awake = self.verified_owners.keys().filter(|id| {
            **id == me
                || self
                    .seat_presence
                    .get(*id)
                    .is_none_or(|p| crate::team::seat_plane::awake(p, now))
        });
        crate::team::keys::leader(awake) == Some(me.as_str())
    }

    /// The canonical number this computer would publish for `ticket`: known,
    /// or reserved on an accepted board record.
    pub fn canonical_of(&self, ticket: ulid::Ulid) -> Option<u64> {
        self.canonical_keys
            .get(&ticket)
            .copied()
            .or_else(|| self.key_reservations.get(&ticket).filter(|r| r.confirmed).map(|r| r.n))
    }

    /// The counter the board record carries: the agreed one, or past it by
    /// this computer's reservations.
    pub fn board_next_key(&self) -> u64 {
        self.key_reservations.values().map(|r| r.n).fold(self.shared_next_key, u64::max)
    }

    /// The board id, for the seat's readers (E1).
    pub fn team_board_id(&self) -> Option<BoardId> {
        self.board_id()
    }

    /// Whether `device` is one of the board's verified owners: a computer
    /// of the seat, attested by a certificate chain. Owner authority.
    pub fn is_seat_owner(&self, device: &DeviceId) -> bool {
        self.verified_owners.contains_key(&device.to_hex())
    }

    /// Whether `device` is another of this computer's own seat: both are
    /// verified owners. A teammate's board names its owners too, and they
    /// are never the teammate's seat.
    pub fn is_attested_same_seat(&self, device: &DeviceId) -> bool {
        self.is_owner()
            && self
                .verified_owner
                .as_deref()
                .and_then(DeviceId::parse)
                .is_some_and(|me| self.is_seat_owner(&me))
            && self.is_seat_owner(device)
    }

    pub fn verified_owner_ids(&self) -> impl Iterator<Item = &str> {
        self.verified_owners.keys().map(String::as_str)
    }

    /// Every device an accepted seat revocation cut: never an owner again.
    /// Only effective cutoffs count (T-1627), never a revocation a chain
    /// ignored.
    pub fn revoked_devices(&self) -> std::collections::BTreeSet<DeviceId> {
        self.revocation_cutoffs.keys().filter_map(|id| DeviceId::parse(id)).collect()
    }

    /// Record an accepted cutoff: it only ever moves earlier.
    pub fn cut(&mut self, device: &str, epoch: u32) {
        let at = self.revocation_cutoffs.entry(device.to_owned()).or_insert(epoch);
        *at = (*at).min(epoch);
    }

    /// The revocations this file holds that its own seat history accepts
    /// (the migration of a file from before T-1627, whose history kept every
    /// revocation a directory carried): by a device whose saved tenure has
    /// its keys and covers the epoch, for this board, signed by it.
    fn effective_history(&self) -> Vec<SeatRevocation> {
        let Some(board) = self.board_id() else { return Vec::new() };
        self.revocations
            .iter()
            .filter(|r| {
                r.board == board
                    && r.by != r.revoked
                    && self.seat_tenure.get(&r.by.to_hex()).is_some_and(|t| {
                        t.public.id() == r.by
                            && t.from < r.new_epoch
                            && r.new_epoch < t.until
                            && r.verify(&t.public).is_ok()
                    })
            })
            .cloned()
            .collect()
    }

    pub fn seat_key(&self, epoch: u32) -> Option<SeatKey> {
        self.seat_keys.get(&epoch).and_then(|k| hex::decode::<32>(k)).map(SeatKey::from_bytes)
    }
    /// Take a seat key for `epoch`. An epoch's key never changes once held
    /// (T-1627): different bytes for one already here are refused (false).
    pub fn add_seat_key(&mut self, epoch: u32, key: &SeatKey) -> bool {
        let hexed = hex::encode(key.bytes());
        match self.seat_keys.get(&epoch) {
            Some(held) => *held == hexed,
            None => {
                self.seat_keys.insert(epoch, hexed);
                true
            }
        }
    }
    /// A seat key a vault put carries, saved before the put.
    pub fn staged_seat_key(&self, epoch: u32) -> Option<SeatKey> {
        self.staged_seat_keys
            .get(&epoch)
            .and_then(|k| hex::decode::<32>(k))
            .map(SeatKey::from_bytes)
    }
    /// Whether a vault the relay holds already covers `epoch`: its key is
    /// another holder's to hand over, never this computer's to mint.
    pub fn seat_epoch_established(&self, epoch: u32) -> bool {
        self.seat_vault_epoch.is_some_and(|v| epoch <= v)
    }
    pub fn pending_board_key(&self) -> Option<(u32, BoardKey)> {
        let (epoch, key) = self.pending_board_key.as_ref()?;
        Some((*epoch, BoardKey::from_bytes(hex::decode::<32>(key)?)))
    }
    pub fn pending_seat_key(&self) -> Option<(u32, SeatKey)> {
        let (epoch, key) = self.pending_seat_key.as_ref()?;
        Some((*epoch, SeatKey::from_bytes(hex::decode::<32>(key)?)))
    }

    pub fn board_id(&self) -> Option<BoardId> {
        BoardId::parse(&self.board)
    }
    pub fn role(&self) -> Role {
        Role::parse(&self.role).unwrap_or(Role::Viewer)
    }
    pub fn is_owner(&self) -> bool {
        self.role() == Role::Owner
    }
    pub fn current_epoch(&self) -> Option<u32> {
        self.keys.keys().next_back().copied()
    }
    pub fn key(&self, epoch: u32) -> Option<BoardKey> {
        self.keys.get(&epoch).and_then(|k| hex::decode::<32>(k)).map(BoardKey::from_bytes)
    }
    pub fn add_key(&mut self, epoch: u32, key: &BoardKey) {
        self.keys.insert(epoch, hex::encode(key.bytes()));
    }

    pub fn revision(&self, object: &str) -> Option<u64> {
        self.revision_floors
            .get(object)
            .copied()
            .max(self.published.get(object).map(|p| p.revision))
    }

    /// The digest of the seat vault accepted at `revision`, when this
    /// computer kept it (T-1653, A-H7): what a vault read again at that
    /// revision must match.
    pub fn retained_vault_digest(&self, revision: u64) -> Option<&str> {
        let object = ObjectId(mesimon_core::team::SEAT_VAULT_OBJECT).to_hex();
        self.published
            .get(&object)
            .filter(|p| p.revision == revision && !p.digest.is_empty())
            .map(|p| p.digest.as_str())
    }

    pub fn remember_revision(&mut self, object: &str, revision: u64) {
        let floor = self.revision(object).unwrap_or(0).max(revision);
        self.revision_floors.insert(object.to_owned(), floor);
        if self.rejected_heads.get(object).is_some_and(|&head| head <= floor) {
            self.rejected_heads.remove(object);
        }
    }

    /// The revision an outgoing edit of `object` names as `expected`: the
    /// accepted floor, or the relay's head past a rejected record above it.
    pub fn cas_revision(&self, object: &str) -> Option<u64> {
        self.revision(object).max(self.rejected_heads.get(object).copied())
    }

    /// The relay served `revision` of `object` and it was rejected. Raises
    /// only the CAS head, monotonically, and only above the accepted floor;
    /// whether anything changed.
    pub fn remember_rejected_head(&mut self, object: &str, revision: u64) -> bool {
        if self.cas_revision(object).is_some_and(|r| r >= revision) {
            return false;
        }
        self.rejected_heads.insert(object.to_owned(), revision);
        true
    }

    pub fn forget_published(&mut self, object: &str) {
        if let Some(published) = self.published.remove(object) {
            self.remember_revision(object, published.revision);
        }
    }

    /// Queue an edit, one entry per object. An entry already in flight is
    /// marked dirty instead of replaced, so its receipt still matches what
    /// was sent.
    pub fn enqueue(&mut self, object: ObjectId, body: RecordBody, in_flight: Option<&str>) {
        let key = object.to_hex();
        let expected = self.cas_revision(&key);
        if let Some(entry) = self.outbox.iter_mut().find(|o| o.object == key) {
            if in_flight == Some(entry.operation.as_str()) {
                entry.dirty = true;
            } else {
                entry.body = body;
                entry.expected = expected;
                entry.dirty = false;
            }
            return;
        }
        self.outbox.push(Outbound {
            operation: OperationId::random().to_hex(),
            object: key,
            expected,
            body,
            dirty: false,
        });
    }

    pub fn load(path: &Path) -> Result<Option<Self>> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
        };
        let mut state: Self =
            serde_json::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
        if state.schema_version > TEAM_SCHEMA_HELPERS {
            anyhow::bail!("{} was written by a newer mesimon", path.display());
        }
        if state.board_id().is_none() {
            anyhow::bail!("{} names no board", path.display());
        }
        if state.schema_version < 2 {
            state.verified_members.clear();
            state.verified_owner = None;
            state.needs_rejoin = !state.is_owner();
        }
        // A state written by a content-floors-only build may already have
        // schema 2 without identity pins. Version alone is not proof of trust.
        // The seat's verified owners are that trust too (T-1612): once the
        // genesis owner was revoked its pin is inactive, and the chain's
        // owners are whom the member trusts.
        let seat_trusted = state.verified_owners.iter().any(|(id, public)| {
            state
                .verified_members
                .get(id)
                .is_some_and(|p| p.active && p.role == Role::Owner && p.public == *public)
        });
        if !state.is_owner()
            && !seat_trusted
            && !state
                .verified_owner
                .as_ref()
                .and_then(|id| state.verified_members.get(id))
                .is_some_and(|p| p.active && p.role == Role::Owner)
        {
            state.needs_rejoin = true;
        }
        if state.schema_version < 4 {
            // The seat begins with what the file already trusts: the owner
            // pin, which is this device on an owned board and the invite's
            // owner on a joined one.
            let pin = state.verified_owner.as_ref().and_then(|id| {
                state.verified_members.get(id).filter(|p| p.active).map(|p| (id.clone(), p.public))
            });
            if let Some((id, public)) = pin {
                state.trust_anchors.entry(id.clone()).or_insert(public);
                state.verified_owners.entry(id.clone()).or_insert(public);
                if state.is_owner() {
                    state.genesis_owner.get_or_insert(id);
                }
            }
        }
        // A file from before the effective cutoffs (T-1627): only the
        // revocations its own seat history accepts are kept, and they are
        // the cutoffs. One a directory merely carried poisons nothing.
        if state.revocation_cutoffs.is_empty() && !state.revocations.is_empty() {
            state.revocations = state.effective_history();
            for r in state.revocations.clone() {
                state.cut(&r.revoked.to_hex(), r.new_epoch);
            }
        }
        state.seed_trust_pins();
        // What it was stamped for is the next save's to say.
        state.schema_version = state.schema_version.max(TEAM_SCHEMA);
        if state.verified_members.iter().any(|(id, m)| m.public.id().to_hex() != *id) {
            anyhow::bail!("{} holds an inconsistent member identity", path.display());
        }
        Ok(Some(state))
    }

    /// The schema a save of it is stamped. `tickets`: a ticket of the board has
    /// a helper's mark up, or a primary's whose `seat_raised` a start could not
    /// read again off `seat_digests` (`seat_primary_mark_kept_apart`). A
    /// statement that none is up counts as one does: its count is what keeps an
    /// older copy down. `seat_raised` alone does not: every paired board has it.
    pub fn schema_for(&self, tickets: bool) -> u32 {
        if tickets || !self.seat_marks.is_empty() {
            TEAM_SCHEMA_HELPERS
        } else {
            TEAM_SCHEMA
        }
    }

    /// Stamp it for its next save; true when that moved.
    pub fn stamp(&mut self, tickets: bool) -> bool {
        let schema = self.schema_for(tickets);
        std::mem::replace(&mut self.schema_version, schema) != schema
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        crate::store::write_atomic(path, &serde_json::to_string_pretty(self)?, 0o600)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesimon_core::team::SharedObject;

    fn body(title: &str) -> RecordBody {
        RecordBody::new(SharedObject::Board(mesimon_core::team::SharedBoard {
            title: title.into(),
            ..Default::default()
        }))
    }

    #[test]
    fn the_outbox_coalesces_per_object_and_respects_flight() {
        let mut state = TeamState::new(BoardId::random(), Role::Owner, false, "Amit".into());
        let object = ObjectId::random();
        state.enqueue(object, body("one"), None);
        state.enqueue(object, body("two"), None);
        assert_eq!(state.outbox.len(), 1);
        assert_eq!(state.outbox[0].body, body("two"));
        assert!(!state.outbox[0].dirty);
        let op = state.outbox[0].operation.clone();
        state.enqueue(object, body("three"), Some(&op));
        assert_eq!(state.outbox[0].body, body("two"), "an in-flight body is not rewritten");
        assert!(state.outbox[0].dirty);
        state.published.insert(
            object.to_hex(),
            Published {
                revision: 4,
                digest: "d".into(),
                ticket_scalars: None,
                kind: "board".into(),
                by: None,
            },
        );
        state.outbox.clear();
        state.enqueue(object, body("four"), None);
        assert_eq!(state.outbox[0].expected, Some(4));
    }

    #[test]
    fn legacy_rosters_never_seed_verified_authority() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("team.json");
        let owner = mesimon_team::crypto::DeviceKeys::generate();
        for role in [Role::Owner, Role::Contributor] {
            let mut state =
                TeamState::new(BoardId::random(), role, role != Role::Owner, "Owner".into());
            state.pin_owner(owner.public(), "Owner".into());
            state.members.push(Member {
                device: owner.id(),
                public: owner.public(),
                display_name: "Owner".into(),
                role: Role::Owner,
                status: mesimon_team::wire::MemberStatus::Active,
                proof: None,
                epochs: vec![0],
                standing: Default::default(),
                link_proof: None,
            });
            state.add_key(0, &BoardKey::generate());
            state.schema_version = 1;
            state.save(&path).unwrap();
            let migrated = TeamState::load(&path).unwrap().unwrap();
            assert_eq!(migrated.schema_version, TEAM_SCHEMA);
            assert!(migrated.verified_members.is_empty());
            assert!(migrated.verified_owner.is_none());
            assert_eq!(migrated.needs_rejoin, role != Role::Owner);
            assert_eq!(migrated.keys, state.keys);
            migrated.save(&path).unwrap();
            assert_eq!(TeamState::load(&path).unwrap().unwrap(), migrated);
        }
    }

    #[test]
    fn missing_owner_trust_is_closed_at_every_schema_and_newer_state_is_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("team.json");
        for version in [1, 2, TEAM_SCHEMA, TEAM_SCHEMA_HELPERS] {
            let mut state =
                TeamState::new(BoardId::random(), Role::Contributor, true, "Owner".into());
            state.schema_version = version;
            state.membership_revision = 7;
            state.save(&path).unwrap();
            let loaded = TeamState::load(&path).unwrap().unwrap();
            assert!(loaded.needs_rejoin);
            assert_eq!(loaded.membership_revision, 7);
        }
        let mut state = TeamState::new(BoardId::random(), Role::Owner, false, "Owner".into());
        state.schema_version = TEAM_SCHEMA_HELPERS + 1;
        state.save(&path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert!(TeamState::load(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn legacy_published_revisions_survive_forgetting_and_restart() {
        let mut old = TeamState::new(BoardId::random(), Role::Contributor, true, "Amit".into());
        let object = ObjectId::random();
        old.published.insert(
            object.to_hex(),
            Published {
                revision: 3,
                digest: "old".into(),
                ticket_scalars: None,
                kind: "ticket".into(),
                by: None,
            },
        );
        let mut json = serde_json::to_value(old).unwrap();
        json.as_object_mut().unwrap().remove("revision_floors");
        json["schema_version"] = serde_json::json!(1);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("team.json");
        std::fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();
        let mut state = TeamState::load(&path).unwrap().unwrap();
        assert_eq!(state.schema_version, TEAM_SCHEMA);
        assert_eq!(state.revision(&object.to_hex()), Some(3));
        state.forget_published(&object.to_hex());
        state.remember_revision(&object.to_hex(), 2);
        state.save(&path).unwrap();
        let mut restored = TeamState::load(&path).unwrap().unwrap();
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["schema_version"], TEAM_SCHEMA);
        // Schema-1 binaries must refuse to write migrated floors.
        const _: () = assert!(TEAM_SCHEMA > 1);
        assert!(restored.published.is_empty());
        assert_eq!(restored.revision(&object.to_hex()), Some(3));
        restored.enqueue(object, body("restored"), None);
        assert_eq!(restored.outbox[0].expected, Some(3));
    }

    #[test]
    fn a_schema_3_file_seeds_the_seat_from_its_owner_pin() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("team.json");
        let me = mesimon_team::crypto::DeviceKeys::generate();
        let owner = mesimon_team::crypto::DeviceKeys::generate();
        for (role, pin) in [(Role::Owner, &me), (Role::Contributor, &owner)] {
            let mut state =
                TeamState::new(BoardId::random(), role, role != Role::Owner, "O".into());
            state.pin_owner(pin.public(), "O".into());
            state.add_key(0, &BoardKey::generate());
            let mut json = serde_json::to_value(&state).unwrap();
            for field in ["trust_anchors", "verified_owners", "genesis_owner"] {
                json.as_object_mut().unwrap().remove(field);
            }
            json["schema_version"] = serde_json::json!(3);
            std::fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();
            let loaded = TeamState::load(&path).unwrap().unwrap();
            assert_eq!(loaded.schema_version, TEAM_SCHEMA);
            let id = pin.id().to_hex();
            assert_eq!(loaded.trust_anchors.keys().collect::<Vec<_>>(), vec![&id]);
            assert!(loaded.is_seat_owner(&pin.id()));
            assert_eq!(loaded.genesis_owner.is_some(), role == Role::Owner);
            assert_eq!(loaded.is_attested_same_seat(&pin.id()), role == Role::Owner);
            assert!(loaded.seat_keys.is_empty() && loaded.pending_board_key.is_none());
            assert!(!loaded.needs_rejoin);
        }
    }

    /// A member whose genesis owner was revoked trusts the chain's owners:
    /// a restart does not ask it to rejoin.
    #[test]
    fn a_revoked_genesis_pin_is_no_rejoin_while_the_chain_names_an_owner() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("team.json");
        let genesis = mesimon_team::crypto::DeviceKeys::generate();
        let sibling = mesimon_team::crypto::DeviceKeys::generate();
        let mut state = TeamState::new(BoardId::random(), Role::Contributor, true, "O".into());
        state.pin_owner(genesis.public(), "O".into());
        state.verified_members.get_mut(&genesis.id().to_hex()).unwrap().active = false;
        state.verified_owners.clear();
        state.save(&path).unwrap();
        assert!(TeamState::load(&path).unwrap().unwrap().needs_rejoin, "no owner left at all");
        state.verified_owners.insert(sibling.id().to_hex(), sibling.public());
        state.verified_members.insert(
            sibling.id().to_hex(),
            VerifiedMember {
                public: sibling.public(),
                display_name: "O".into(),
                role: Role::Owner,
                active: true,
            },
        );
        state.save(&path).unwrap();
        assert!(!TeamState::load(&path).unwrap().unwrap().needs_rejoin);
    }

    /// The board this computer shared pins itself as the genesis owner at
    /// epoch 0; a joiner pins its inviter as an anchor only (it may be a
    /// co-owner linked later) and learns the rest from its first directory.
    #[test]
    fn only_the_sharer_pins_the_genesis_owner() {
        let keys = mesimon_team::crypto::DeviceKeys::generate();
        let mut owned = TeamState::new(BoardId::random(), Role::Owner, false, "O".into());
        owned.pin_owner(keys.public(), "O".into());
        assert_eq!(owned.genesis_owner, Some(keys.id().to_hex()));
        assert_eq!(owned.seat_tenure[&keys.id().to_hex()].from, 0);
        let mut joined = TeamState::new(BoardId::random(), Role::Contributor, true, "O".into());
        joined.pin_owner(keys.public(), "O".into());
        assert!(joined.genesis_owner.is_none() && joined.seat_tenure.is_empty());
        assert!(joined.trust_anchors.contains_key(&keys.id().to_hex()));
    }

    #[test]
    fn newer_sharing_state_is_refused_without_rewriting_it() {
        let mut state = TeamState::new(BoardId::random(), Role::Owner, false, "Amit".into());
        state.schema_version = TEAM_SCHEMA_HELPERS + 1;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("team.json");
        state.save(&path).unwrap();
        let before = std::fs::read(&path).unwrap();
        assert!(TeamState::load(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn state_round_trips_privately() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("team.json");
        assert!(TeamState::load(&path).unwrap().is_none());
        let mut state = TeamState::new(BoardId::random(), Role::Contributor, true, "Amit".into());
        state.pin_owner(mesimon_team::crypto::DeviceKeys::generate().public(), "Amit".into());
        state.add_key(0, &BoardKey::generate());
        state.add_key(1, &BoardKey::generate());
        state.save(&path).unwrap();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        let back = TeamState::load(&path).unwrap().unwrap();
        assert_eq!(back, state);
        assert_eq!(back.current_epoch(), Some(1));
        assert_eq!(back.key(1), state.key(1));
        assert!(back.content_only && !back.is_owner());
    }

    /// ASTRA-H (T-1627): a file from before the effective cutoffs keeps only
    /// the revocations its own seat history accepts; one a directory merely
    /// carried (a stranger's, naming the genesis owner) marks no one revoked.
    #[test]
    fn a_file_from_before_cutoffs_keeps_only_revocations_its_seat_accepts() {
        use mesimon_team::crypto::DeviceKeys;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("team.json");
        let owner = DeviceKeys::generate();
        let laptop = DeviceKeys::generate();
        let stranger = DeviceKeys::generate();
        let board = BoardId::random();
        let mut state = TeamState::new(board, Role::Owner, false, "Amit".into());
        state.pin_owner(owner.public(), "Amit".into());
        let real = SeatRevocation::sign(&owner, board, laptop.id(), 2, 1).unwrap();
        let poison = SeatRevocation::sign(&stranger, board, owner.id(), 2, 1).unwrap();
        state.revocations = vec![real.clone(), poison];
        state.save(&path).unwrap();
        let loaded = TeamState::load(&path).unwrap().unwrap();
        assert_eq!(loaded.revocations, vec![real]);
        assert_eq!(loaded.revoked_devices(), [laptop.id()].into());
        assert_eq!(loaded.revocation_cutoffs[&laptop.id().to_hex()], 2);
    }

    // ---- T-1665: Astra round 5, the seat's withdrawals by their maker ----

    fn c(n: u8) -> String {
        format!("{n:02x}").repeat(16)
    }

    fn saw(pairs: &[(&String, u64)]) -> BTreeMap<String, u64> {
        pairs.iter().map(|(k, g)| ((*k).clone(), *g)).collect()
    }

    /// Astra H3: past `WITHDRAWALS_KEEP` browsers, with no computer having
    /// acknowledged any, the oldest browser's withdrawals fold into their
    /// makers' sweeps and none is lost: its concurrent pairing, however high
    /// its number, stays out. Another maker's pairing is untouched, and one
    /// that saw the swept withdrawals counts.
    #[test]
    fn past_the_cap_the_oldest_folds_into_its_makers_sweep() {
        let (me, desk, laptop) = (c(1), c(2), c(3));
        let mut cache = SeatControlCache::default();
        let first = c(0x10);
        cache.withdraw_by(&first, &desk, 3);
        for i in 0..WITHDRAWALS_KEEP as u64 {
            cache.withdraw_by(&format!("{:032x}", 1000 + i), &desk, 10 + i);
        }
        cache.enforce_caps();
        assert_eq!(cache.withdrawals.len(), WITHDRAWALS_KEEP);
        assert!(!cache.withdrawals.contains_key(&first), "the oldest folded");
        assert_eq!(cache.sweeps.get(&desk), Some(&3));
        // Its concurrent pairing at 21 never saw the desk's 3.
        assert!(!cache.admits(&first, 21, &saw(&[(&me, 50)])), "a higher number passed");
        assert!(cache.admits(&first, 21, &saw(&[(&desk, 3)])), "a pairing that saw it");
        // A browser only the laptop withdrew: the desk's sweep reaches only
        // pairings that did not see the desk's 3.
        let other = c(0x20);
        cache.withdraw_by(&other, &laptop, 400);
        cache.withdrawals.remove(&other);
        assert!(cache.admits(&c(0x30), 9, &saw(&[(&desk, 3)])), "an unrelated pairing");
        // No number, no bucket.
        assert!(cache.revoked_gens.is_empty() && cache.revoked_buckets.is_empty());
    }

    /// Carbon R4: only named withdrawals count toward the cap; a local
    /// number barrier never pushes one into a sweep.
    #[test]
    fn local_barriers_never_count_toward_the_cap() {
        let desk = c(2);
        let mut cache = SeatControlCache::default();
        for i in 0..WITHDRAWALS_KEEP as u64 {
            cache.withdraw_by(&format!("{:032x}", 1000 + i), &desk, 10 + i);
            cache.revoke_gen(&format!("{:032x}", 5000 + i), 7);
        }
        cache.enforce_caps();
        assert!(cache.sweeps.is_empty());
        assert_eq!(cache.withdrawals.len(), WITHDRAWALS_KEEP);
    }

    /// A sweep leaves as a named withdrawal does (I2): once every reader
    /// enforces its maker that far, and not before.
    #[test]
    fn a_sweep_leaves_only_when_every_reader_acknowledges_it() {
        let (me, desk) = (c(1), c(2));
        let mut cache = SeatControlCache::default();
        cache.take_sweep(&desk, 9);
        assert_eq!(cache.applied.get(&desk), Some(&9), "taken: a pairing here saw it");
        let mine = saw(&[(&desk, 9)]);
        let behind = saw(&[(&desk, 8)]);
        cache.compact(&[Some(&mine), None]);
        assert_eq!(cache.sweeps.get(&desk), Some(&9), "one reader said nothing");
        cache.compact(&[Some(&mine), Some(&behind)]);
        assert_eq!(cache.sweeps.get(&desk), Some(&9), "one is behind");
        cache.compact(&[Some(&mine), Some(&mine)]);
        assert!(cache.sweeps.is_empty(), "every reader enforces it");
        assert_eq!(cache.done_of(&desk), 9);
        cache.take_sweep(&desk, 9);
        assert!(cache.sweeps.is_empty(), "never taken again");
        let _ = me;
    }

    /// Astra H2: a computer removed from the seat with withdrawals no one
    /// acknowledged yet has them re-issued by this one, never weakened to a
    /// number: an unseen pairing at 21 against its 3 stays out, so does one
    /// that saw its 3 but not the re-issue, and one after the re-issue
    /// counts.
    #[test]
    fn a_departed_makers_withdrawal_is_reissued_never_weakened() {
        let (me, desk, gone) = (c(1), c(2), c(3));
        let phone = c(0x10);
        let mut cache = SeatControlCache::default();
        cache.withdraw_by(&phone, &gone, 3);
        cache.peers.push(mesimon_core::team::SharedControlPeer {
            device: phone.clone(),
            grant: c(0x40),
            revoked: true,
            revocation_gen: 3,
            by: gone.clone(),
            ..Default::default()
        });
        let now: BTreeSet<String> = [me.clone(), desk.clone()].into();
        let reissued = cache.keep_computers(&now, &me, 30);
        assert_eq!(reissued, vec![phone.clone()]);
        assert_eq!(cache.withdrawals[&phone], [(me.clone(), 30)].into());
        assert_eq!(cache.done_of(&gone), 3, "how far it was re-issued");
        assert!(cache.revoked_gens.is_empty(), "no number");
        assert!(cache.peers[0].by.is_empty(), "the tombstone names its grant alone");
        assert!(!cache.admits(&phone, 21, &saw(&[(&desk, 9)])), "unseen at 21");
        assert!(!cache.admits(&phone, 21, &saw(&[(&gone, 3)])), "saw it, not the re-issue");
        assert!(cache.admits(&phone, 31, &saw(&[(&me, 30)])), "paired again after it");
        // Nothing moves without this computer among the seat's.
        let mut other = SeatControlCache::default();
        other.withdraw_by(&phone, &gone, 3);
        assert!(other.keep_computers(&now, "", 30).is_empty());
        assert_eq!(other.withdrawals[&phone], [(gone.clone(), 3)].into(), "kept as it was");
    }

    /// Carbon R3: a departed computer's sweep is re-issued as this one's.
    #[test]
    fn a_departed_makers_sweep_is_reissued_as_a_sweep() {
        let (me, gone) = (c(1), c(3));
        let mut cache = SeatControlCache::default();
        cache.take_sweep(&gone, 7);
        let now: BTreeSet<String> = [me.clone()].into();
        cache.keep_computers(&now, &me, 40);
        assert_eq!(cache.sweeps, [(me.clone(), 40)].into());
        assert_eq!(cache.done_of(&gone), 7);
        assert!(!cache.admits(&c(0x10), 9, &saw(&[(&gone, 7)])));
        assert!(cache.admits(&c(0x10), 41, &saw(&[(&me, 40)])));
        assert!(cache.max_gen() >= 40 && !cache.is_empty());
    }

    /// Carbon R3: a departed computer's echo is taken at most once; past
    /// `DEPARTED_KEEP` the lowest floor goes, which only re-issues again.
    #[test]
    #[expect(clippy::unnecessary_get_then_check, reason = "keep the original regression assertion")]
    fn a_departed_makers_echo_is_taken_at_most_once() {
        let (me, gone) = (c(1), c(3));
        let phone = c(0x10);
        let now: BTreeSet<String> = [me.clone()].into();
        let mut cache = SeatControlCache::default();
        cache.withdraw_by(&phone, &gone, 3);
        cache.keep_computers(&now, &me, 30);
        // A lagging sibling's copy echoes it.
        cache.withdraw_by(&phone, &gone, 3);
        assert!(cache.withdrawals[&phone].get(&gone).is_none(), "ignored");
        assert!(cache.keep_computers(&now, &me, 31).is_empty(), "not re-issued twice");
        // One it never had is re-issued.
        cache.withdraw_by(&phone, &gone, 4);
        assert_eq!(cache.keep_computers(&now, &me, 32), vec![phone.clone()]);
        for n in 0..DEPARTED_KEEP as u8 + 2 {
            cache.withdraw_by(&c(0x50 + n), &c(0x60 + n), 100 + u64::from(n));
        }
        cache.keep_computers(&now, &me, 200);
        let departed = cache.done.keys().filter(|k| **k != me).count();
        assert_eq!(departed, DEPARTED_KEEP);
        assert!(!cache.done.contains_key(&gone), "the lowest let go");
    }

    /// T-1672 (Carbon R2): a downgrade alone keeps the seat copy in
    /// `team.json`, and a departed computer's downgrade goes with it.
    #[test]
    fn a_downgrade_is_kept_and_goes_with_its_computer() {
        let cache =
            SeatControlCache { downgraded: [("aa".repeat(16), 3)].into(), ..Default::default() };
        assert!(!cache.is_empty(), "a save keeps it");
        let text = serde_json::to_string(&cache).unwrap();
        let back: SeatControlCache = serde_json::from_str(&text).unwrap();
        assert_eq!(back, cache);
        let (me, here, gone) = ("11".repeat(16), "22".repeat(16), "33".repeat(16));
        let mut cache = SeatControlCache {
            downgraded: [(here.clone(), 4), (gone.clone(), 5)].into(),
            author_revs: [(here.clone(), 3), (gone.clone(), 4)].into(),
            ..Default::default()
        };
        let now: BTreeSet<String> = [me.clone(), here.clone()].into();
        cache.keep_computers(&now, &me, 30);
        assert_eq!(cache.downgraded, [(here.clone(), 4)].into());
        assert_eq!(cache.author_revs, [(here, 3)].into(), "T-1674: and its own last record");
        let revs = SeatControlCache { author_revs: [(me, 2)].into(), ..Default::default() };
        assert!(!revs.is_empty(), "a save keeps its last records");
    }
}
