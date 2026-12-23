//! Board sharing, the pure half (T-215 v1).
//!
//! Two things live here. [`TeamInfo`] is what the snapshot carries about
//! sharing: who this device is, whether this board is shared, how the sync
//! stands, and the boards this device may open. [`SharedObject`] is the
//! plaintext inside a sealed record: the schema every member's daemon writes
//! and reads. The relay never sees it; `mesimon-team` seals it.
//!
//! Every id crosses as lowercase hex so this crate needs no crypto types.
use crate::channel::Channel;
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;

/// The highest plaintext schema this build reads. A record from a newer
/// build is skipped, its schema remembered, and the board read again once
/// the daemon is upgraded to read it (T-1772). Schema 3 (T-1612) is the
/// multi-computer seat: the tag vocabulary, attachments, column settings and
/// the seat plane's objects.
///
/// What a record is written at is its kind's own
/// [`SharedObject::min_schema`], never this: raising the reader leaves every
/// existing kind's bytes, and so every digest, as they were.
pub const RECORD_SCHEMA: u32 = 3;

/// The seat-control rules a computer enforces (T-1665, Astra round 5):
/// withdrawals named by their maker, per-maker sweeps, no number barrier on
/// the wire. A seat computer whose own host entry says less cannot enforce
/// them: while one does, or one has said nothing, the seat's Remote Control
/// serves no browser, and its copy of the seat is not read.
///
/// 3 (T-1669, Astra round 6): a held host tells the relay it is held, so
/// no withdrawal is let go; it collects no mail while held; and its entry
/// keeps naming its control board until it retires it, so an entry with no
/// board from a reader of 3 is a retirement, and from one below a lapse.
///
/// 4 (T-1672, Astra round 7): an entry with no board is a retirement only
/// where it says so ([`SharedControlHost::retired`]); without it the board
/// is unknown (an upgrade, a lost first acknowledgment) and the last one
/// read is kept. A reader of 3 reads every empty board as retired.
pub const SEAT_CONTROL_READER: u32 = 4;

/// The cap on a seat's shared `CROWN.md`: a note's, so the crown doc reads
/// and caps as a note does.
pub const CROWN_DOC_MAX_BYTES: usize = 32_768;
const _: () = assert!(CROWN_DOC_MAX_BYTES == crate::board::NOTE_MAX_BYTES);

pub use write_schema::WriteSchema;

mod write_schema {
    use super::RECORD_SCHEMA;

    /// A kind's write schema, made only by [`WriteSchema::at`], whose check
    /// runs when the build compiles (T-1772): a kind written at a schema its
    /// own build cannot read back fails the build, release included.
    ///
    /// ```
    /// use mesimon_core::team::{WriteSchema, RECORD_SCHEMA};
    /// assert_eq!(WriteSchema::at::<{ RECORD_SCHEMA }>().get(), RECORD_SCHEMA);
    /// ```
    ///
    /// ```compile_fail
    /// use mesimon_core::team::{WriteSchema, RECORD_SCHEMA};
    /// let _ = WriteSchema::at::<{ RECORD_SCHEMA + 1 }>();
    /// ```
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct WriteSchema(u32);

    impl WriteSchema {
        pub const fn at<const N: u32>() -> Self {
            const { assert!(N <= RECORD_SCHEMA, "a kind written past what its build reads") };
            WriteSchema(N)
        }

        pub const fn get(self) -> u32 {
            self.0
        }
    }
}

/// A sealed record's plaintext read schema first (T-1612): the envelope
/// parses whatever the object is, so a record from a newer build is known
/// by its schema before its object, whose kinds this build may not have,
/// is read at all.
#[derive(Debug, Deserialize)]
pub struct RawRecordEnvelope<'a> {
    pub schema: u32,
    #[serde(borrow)]
    pub object: &'a serde_json::value::RawValue,
}

/// What a record's plaintext is, read schema first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedRecord {
    Current(Box<RecordBody>),
    /// Written by a newer build: kept as bytes until this one is upgraded.
    Newer {
        schema: u32,
    },
}

/// Read a record's plaintext: the envelope, then the object only when this
/// build knows its schema. An unreadable envelope, or an object of a known
/// schema this build cannot read, is an error.
pub fn parse_record(bytes: &[u8]) -> Result<ParsedRecord, serde_json::Error> {
    let envelope: RawRecordEnvelope<'_> = serde_json::from_slice(bytes)?;
    if envelope.schema > RECORD_SCHEMA {
        return Ok(ParsedRecord::Newer { schema: envelope.schema });
    }
    let object = serde_json::from_str(envelope.object.get())?;
    Ok(ParsedRecord::Current(Box::new(RecordBody { schema: envelope.schema, object })))
}

/// The hosted relay (T-514): what the sign-in's relay field holds before a
/// person types. No pin: it presents a public certificate, verified against
/// the Mozilla roots the client carries. A self-hoster replaces it with their
/// own address and the pin their relay printed. This is the one place the
/// address is written; `docs/REMOTE-CONTROL.md` repeats it in prose.
///
/// It names port 443 (T-519) because an office network commonly lets out
/// only 80 and 443: the hosted relay serves Teams and the browser on that
/// one port, split by the name each connection asks for. The endpoint's
/// default port stays 8443, a self-hoster's, and the hosted relay still
/// answers there for a Mac that signed in before.
pub const HOSTED_RELAY: &str = "relay.mesimon.dev:443";

/// Where a license key for the hosted relay is bought (T-647): the sharing
/// dialog's `Get a license key` opens it.
pub const CHECKOUT_URL: &str = "https://mesimon.dev/relay/";

/// Board sharing and computer linking default to on in unstable builds and off
/// in stable builds. `MESIMON_TEAMS=1` enables them and `MESIMON_TEAMS=0`
/// disables them on either channel. Remote Control is available independently.
pub fn enabled() -> bool {
    enabled_for(Channel::running(), std::env::var_os("MESIMON_TEAMS").as_deref())
}

fn enabled_for(channel: Channel, env: Option<&OsStr>) -> bool {
    match env.and_then(OsStr::to_str) {
        Some("1") => true,
        Some("0") => false,
        _ => channel == Channel::Unstable,
    }
}

/// Whether `relay` (as typed: `host[:port]`, maybe a space and a pin) is the
/// hosted relay, on either of its ports. A self-hosted relay mints its own
/// codes and sells nothing, so the dialog offers the checkout for this one
/// alone.
pub fn is_hosted(relay: &str) -> bool {
    let (host, _) = HOSTED_RELAY.split_once(':').unwrap_or((HOSTED_RELAY, ""));
    let typed = relay.split_whitespace().next().unwrap_or("");
    let typed = typed.split_once(':').map_or(typed, |(h, _)| h);
    typed.eq_ignore_ascii_case(host)
}

/// Whether `text` has the shape of a license key a relay accepts (T-647):
/// a relay-minted `MSMN-XXXX-XXXX-XXXX-XXXX`, or the merchant's
/// `<PREFIX>-<UUID>`. Case, dashes and spaces in a relay-minted one are
/// the reader's. Only ever a reassurance under the field: the relay is
/// the judge, so a key this does not recognise is still sent.
pub fn looks_like_license_key(text: &str) -> bool {
    let text = text.trim();
    let minted: String = text
        .chars()
        .filter(|c| *c != '-' && !c.is_whitespace())
        .flat_map(char::to_uppercase)
        .collect();
    let crockford = |c: char| c.is_ascii_digit() || (c.is_ascii_uppercase() && !"ILOU".contains(c));
    if minted.len() == 20 && minted.starts_with("MSMN") && minted[4..].chars().all(crockford) {
        return true;
    }
    let uuid = |s: &str| {
        s.len() == 36
            && s.bytes().enumerate().all(|(i, b)| match i {
                8 | 13 | 18 | 23 => b == b'-',
                _ => b.is_ascii_hexdigit(),
            })
    };
    text.len() > 37 && text.is_char_boundary(text.len() - 37) && {
        let (prefix, tail) = text.split_at(text.len() - 37);
        !prefix.is_empty() && tail.starts_with('-') && uuid(&tail[1..])
    }
}

/// What is inside a sealed record. One object per ticket (its scalars), one
/// per note (its body), one for the column list, one for the board's own
/// name. The object id of a ticket or a note is its ULID, so nothing maps
/// local ids to shared ones.
///
/// Schema 3 (T-1612) turned the three singletons into structs, whose JSON is
/// the struct variant's they were, and added the tag vocabulary, attachment
/// chunks and the seat plane: objects one person's computers share among
/// themselves, sealed under the seat key, which teammates never hold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SharedObject {
    Ticket(SharedTicket),
    Note(SharedNote),
    Columns(SharedColumns),
    Board(SharedBoard),
    /// Owner-signed authority for peer authors, carried inside the sealed record.
    Members(SharedMembers),
    /// The board's tag vocabulary, at [`TAGS_OBJECT`].
    Tags(SharedTags),
    /// One chunk of a note's attachment, at a `0x01` id.
    AttachmentChunk(SharedAttachmentChunk),
    /// The seat keys, wrapped to each verified co-owner, at
    /// [`SEAT_VAULT_OBJECT`]: the one seat-plane object sealed under the
    /// board key, since it carries the seat keys themselves.
    SeatVault(SharedSeatVault),
    /// The seat's own `CROWN.md`, at [`SEAT_CROWN_DOC_OBJECT`].
    SeatCrownDoc(SharedCrownDoc),
    /// One ticket's hands, at its blinded `0x03 0x01` id.
    SeatHands(SharedSeatHands),
    /// What one host of the seat runs, at its `0x03 0x02` id.
    SeatPresence(SharedSeatPresence),
    /// The seat's Remote Control pairings, at [`SEAT_CONTROL_OBJECT`].
    SeatControl(SharedSeatControl),
}

impl SharedObject {
    /// Written only by a schema-3 build: tags, attachments and the seat.
    pub fn is_schema_3_kind(&self) -> bool {
        matches!(
            self,
            SharedObject::Tags(_)
                | SharedObject::AttachmentChunk(_)
                | SharedObject::SeatVault(_)
                | SharedObject::SeatCrownDoc(_)
                | SharedObject::SeatHands(_)
                | SharedObject::SeatPresence(_)
                | SharedObject::SeatControl(_)
        )
    }
    /// The schema a record of this kind is written at (T-1772): the oldest
    /// reader that can read it. Every kind here is 3; a kind a later build
    /// adds takes its own number, so a reader below it skips only that kind
    /// and every other record keeps its bytes. No wildcard: a new kind does
    /// not compile without one, nor with a number past [`RECORD_SCHEMA`]
    /// ([`WriteSchema::at`]), in every profile.
    pub const fn min_schema(&self) -> u32 {
        self.write_schema().get()
    }

    const fn write_schema(&self) -> WriteSchema {
        match self {
            SharedObject::Ticket(_)
            | SharedObject::Note(_)
            | SharedObject::Columns(_)
            | SharedObject::Board(_)
            | SharedObject::Members(_)
            | SharedObject::Tags(_)
            | SharedObject::AttachmentChunk(_)
            | SharedObject::SeatVault(_)
            | SharedObject::SeatCrownDoc(_)
            | SharedObject::SeatHands(_)
            | SharedObject::SeatPresence(_)
            | SharedObject::SeatControl(_) => WriteSchema::at::<3>(),
        }
    }
    /// Sealed under the seat key: the seat plane less its vault.
    pub fn is_seat_sealed(&self) -> bool {
        matches!(
            self,
            SharedObject::SeatCrownDoc(_)
                | SharedObject::SeatHands(_)
                | SharedObject::SeatPresence(_)
                | SharedObject::SeatControl(_)
        )
    }
}

/// The column list, and from schema 3 each column's shared settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedColumns {
    pub names: Vec<String>,
    /// One per named column that has a setting worth sharing; a column
    /// absent here has every default. Absent from a schema-2 record.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<SharedColumn>,
}

/// A column's settings every member's board reads the same way, each the
/// `ColumnSettings` field of its name and type: what the column is for, what
/// it admits, where its tickets move and what the header offers. How an agent
/// runs there (workspace, modes, tools, the train, sleep, worktree freeing)
/// and how it is drawn stay on each machine, as a ticket's execution policy
/// does.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedColumn {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub refuses_new: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_working: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_done: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_merged: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_ticked: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub requires_merge: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub requires_pipeline: bool,
    #[serde(default, skip_serializing_if = "arrives_on_nothing")]
    pub arrives_on: crate::board::Arrival,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arrives_env: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub requires_ticked: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_tags: Vec<crate::board::TagRef>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub reclaim: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offers: Option<crate::board::ColumnOffers>,
}

fn arrives_on_nothing(arrival: &crate::board::Arrival) -> bool {
    *arrival == crate::board::Arrival::Nothing
}

/// The board's own name, and from schema 3 its key counter and repository.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedBoard {
    pub title: String,
    /// The owner's `Board::next_key`: a co-owner mints `T-<n>` keys past
    /// it, and a key minted while offline is provisional until then.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub next_key: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_fingerprint: Option<RepoFingerprint>,
    /// The owner keeps note bodies on its own computers (titles only,
    /// T-1627): every owner computer withholds them. Absent (an older
    /// owner's record) is unknown, and a newly linked owner withholds until
    /// the board says `Some(false)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes_withheld: Option<bool>,
}

/// What names the board's repository without a path: a linked computer
/// opens the board only over a checkout of the same history.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoFingerprint {
    /// The repository's root commits, sorted, hex: the history's origin.
    #[serde(default)]
    pub roots: Vec<String>,
}

impl RepoFingerprint {
    /// A checkout matches when it shares a root commit. An empty
    /// fingerprint (a board with no commit yet) matches only an empty one.
    pub fn matches(&self, other: &RepoFingerprint) -> bool {
        if self.roots.is_empty() || other.roots.is_empty() {
            return self.roots.is_empty() && other.roots.is_empty();
        }
        self.roots.iter().any(|r| other.roots.contains(r))
    }
}

/// The member directory, and from schema 3 the seat: the board's genesis
/// owner and the certificates and revocations that make other devices its
/// co-owners. Hex, as [`SharedMember`]'s keys are.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedMembers {
    pub members: Vec<SharedMember>,
    /// The device id that created the board, hex: every seat cert chains
    /// back to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub genesis_owner: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seat_certs: Vec<SharedSeatCert>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub revocations: Vec<SharedSeatRevocation>,
}

/// A device's two public keys, hex: `mesimon_team::crypto::DevicePublic`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedDevicePublic {
    pub sign: String,
    pub kex: String,
}

/// `mesimon_team::crypto::SeatCert` in its own JSON, which this crate
/// carries without the crypto to check it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedSeatCert {
    pub version: u32,
    pub board: String,
    pub issuer: String,
    pub subject: SharedDevicePublic,
    pub issued_epoch: u32,
    pub issued_at: u64,
    pub signature: String,
}

/// `mesimon_team::crypto::SeatRevocation` in its own JSON.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedSeatRevocation {
    pub version: u32,
    pub board: String,
    pub revoked: String,
    pub by: String,
    pub new_epoch: u32,
    pub revoked_at: u64,
    pub signature: String,
}

/// `mesimon_team::crypto::WrappedKey` in its own JSON: one seat key at one
/// epoch, wrapped to one co-owner.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedWrappedKey {
    pub epoch: u32,
    pub recipient: String,
    pub sender: String,
    pub ephemeral: String,
    pub nonce: String,
    pub ciphertext: String,
    pub signature: String,
}

/// The board's tag vocabulary, as the registry keeps it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedTags {
    #[serde(default)]
    pub tags: Vec<crate::board::Tag>,
}

/// What a note says of one attachment; the bytes are chunk objects.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedAttachmentManifest {
    pub name: String,
    #[serde(default)]
    pub content_type: String,
    pub size: u64,
    /// The whole file's SHA-256, hex: what each chunk's id is derived from.
    pub sha256: String,
    pub chunks: u16,
}

/// The most bytes one attachment chunk carries, before hex: twice this
/// stays well under a sealed record's cap.
pub const ATTACHMENT_CHUNK_BYTES: usize = 96 * 1024;

/// The most chunks one attachment's manifest may name: a whole 10 MiB file
/// at [`ATTACHMENT_CHUNK_BYTES`] is 107, with room to spare.
pub const ATTACHMENT_MAX_CHUNKS: u16 = 112;
const _: () = assert!(
    crate::attachment::MAX_BYTES.div_ceil(ATTACHMENT_CHUNK_BYTES) <= ATTACHMENT_MAX_CHUNKS as usize
);

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedAttachmentChunk {
    /// The manifest's `sha256`.
    pub manifest: String,
    pub index: u16,
    /// The chunk's bytes, hex.
    pub data: String,
}

/// The seat vault: every seat key `0..=epoch`, each wrapped to each
/// verified co-owner, inside a record sealed under the board key.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedSeatVault {
    pub epoch: u32,
    #[serde(default)]
    pub wraps: Vec<SharedWrappedKey>,
}

/// The seat's `CROWN.md`, capped as a note is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedCrownDoc {
    pub body: String,
    /// When the writing computer's file last changed, epoch ms (T-1612 D2):
    /// of two computers' edits, the later one is the doc. Absent: unknown.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub edited_ms: u64,
}

impl SharedCrownDoc {
    /// The doc as it is shared: scrubbed and capped at
    /// [`CROWN_DOC_MAX_BYTES`] by [`crate::board::sanitize_note`].
    pub fn new(raw: &str) -> Self {
        Self { body: crate::board::sanitize_note(raw), edited_ms: 0 }
    }
}

/// One ticket's hands, shared between the seat's computers only: the
/// person's open and closed hands as the ticket keeps them
/// (`Ticket::person_hands`), and its raised hand with the crown's mark.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedSeatHands {
    pub ticket: ulid::Ulid,
    #[serde(default)]
    pub hands: crate::person_hand::PersonHands,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raised: Option<crate::board::Raised>,
    /// The crown's marks of the ticket's helpers, by the computer (its device
    /// id, hex) whose session raised them: each states its own and passes the
    /// others' on.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub helper_marks: std::collections::BTreeMap<String, HelperMarks>,
}

/// The marks one computer's helpers have up on a ticket, as that computer
/// last stated them. None up is stated too, so a mark taken down stays down
/// against an older copy, and a computer left out has said nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelperMarks {
    /// Counts the statements: the higher is the later.
    #[serde(default)]
    pub n: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<crate::board::Raised>,
}

/// What one host of the seat runs: which tickets' agents are on it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedSeatPresence {
    /// The host's device id, hex.
    pub host: String,
    pub display_name: String,
    /// Epoch ms the host last wrote this.
    pub at_ms: u64,
    #[serde(default)]
    pub tickets: Vec<SharedSeatRun>,
    /// The host holds more tickets than one presence lists (T-1627): a
    /// ticket it leaves out may still be its own, so every sibling refuses
    /// a start until a presence that lists them all.
    #[serde(default, skip_serializing_if = "is_false")]
    pub overflow: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedSeatRun {
    pub ticket: ulid::Ulid,
    /// `working` | `idle` | `asleep` | `needs_you`: words, so a newer host
    /// never blanks an older one.
    pub state: String,
    /// The host holds a session record for the ticket, live or asleep
    /// (T-1612 D2). With `has_worktree`, what "owned" means: a lid closed
    /// on it keeps it, and only a newer presence without it lets it go.
    /// Absent from an older host's record: read with `state`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub has_session: bool,
    /// The host holds the ticket's worktree.
    #[serde(default, skip_serializing_if = "is_false")]
    pub has_worktree: bool,
    /// When the host began holding it, epoch ms (T-1621 review): of two
    /// computers that both hold a ticket (one took it over while the
    /// other's lid was closed), the later holder's it is. Absent: 0.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub since_ms: u64,
}

impl SharedSeatRun {
    /// The ticket is the host's: a session or a worktree there, or, from a
    /// host that wrote neither flag, any state it named.
    pub fn owned(&self) -> bool {
        self.has_session || self.has_worktree || !self.state.is_empty()
    }
}

/// The seat's Remote Control pairings: per host, the control board it runs
/// for this team board and the browsers paired to it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedSeatControl {
    #[serde(default)]
    pub hosts: Vec<SharedControlHost>,
    /// Every browser paired to a host of the seat, with the keys and grant
    /// each sibling registers it under (T-1620), and the ones withdrawn,
    /// kept as `revoked` so a sibling that slept withdraws them too.
    #[serde(default)]
    pub peers: Vec<SharedControlPeer>,
    /// Browser device id hex → its revocation generation (T-1631, A-H5).
    /// Legacy: read from an older copy, never written since T-1665, whose
    /// number barriers a concurrent pairing passed (Astra round 5).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub revoked_gens: std::collections::BTreeMap<String, u64>,
    /// Bucket → the highest generation folded into it (T-1636). Legacy, as
    /// [`Self::revoked_gens`]: never written since T-1665.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub revoked_buckets: std::collections::BTreeMap<String, u64>,
    /// Browser device id hex → withdrawing computer's device id hex → the
    /// generation of its latest withdrawal of that browser (T-1653, A-H4):
    /// each withdrawal by who made it, so a grant counts only where its
    /// pairing saw every one of them ([`SharedControlPeer::seen`]), and a
    /// concurrent pairing loses whatever its number. Entries leave only once
    /// every computer of the seat acknowledged them
    /// ([`SharedControlHost::applied`]), or once a stronger withdrawal
    /// replaces them: a sweep, or a departed maker's re-issue (T-1665).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub withdrawals: std::collections::BTreeMap<String, std::collections::BTreeMap<String, u64>>,
    /// Withdrawing computer id hex → a generation (T-1665, Astra round 5):
    /// every grant whose pairing did not see that computer's withdrawals up
    /// to it is withdrawn, whatever browser it is. What the oldest named
    /// withdrawals fold into once the seat names more browsers than its
    /// copy holds, so no withdrawal is lost while a computer has not
    /// acknowledged it; those browsers pair again.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub sweeps: std::collections::BTreeMap<String, u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedControlHost {
    /// Device id, hex.
    pub host: String,
    /// The Remote Control board id, hex.
    pub control_board: String,
    /// Paired browser device ids, hex.
    #[serde(default)]
    pub browsers: Vec<String>,
    /// The host's Ed25519 public key, hex (T-1620): what a browser pins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_sign: Option<String>,
    /// The host's X25519 public key, hex.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_kex: Option<String>,
    /// Withdrawing computer id hex → the highest generation of its
    /// withdrawals this host has applied, durably, to what it serves
    /// (T-1653, A-H5). Absent from a build that cannot enforce
    /// [`SharedSeatControl::withdrawals`]: while any computer of the seat
    /// reads so, no withdrawal is let go.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied: Option<std::collections::BTreeMap<String, u64>>,
    /// The seat-control rules this host enforces ([`SEAT_CONTROL_READER`],
    /// T-1665). Absent: an older build, which holds the seat's Remote
    /// Control on every computer that reads it.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub reader: u32,
    /// The grant ids this host holds, hex (T-1665): only a grant some
    /// computer of the seat holds travels in the seat's copy, so a grant a
    /// pairing again replaced leaves it once no computer holds it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grants: Vec<String>,
    /// This host has no control board, its last one retired with the relay
    /// (T-1672, Astra round 7 H1): the seat forgets the board it knew. An
    /// empty `control_board` without it is unknown, and the board last read
    /// is kept, so a sibling's withdrawal still reaches its shelves.
    #[serde(default, skip_serializing_if = "is_false")]
    pub retired: bool,
}

/// One browser of the seat's Remote Control (T-1620). Keys and ids hex.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedControlPeer {
    #[serde(default)]
    pub device: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub sign: String,
    #[serde(default)]
    pub kex: String,
    #[serde(default)]
    pub grant: String,
    /// Withdrawn: every host of the seat drops this grant.
    #[serde(default, skip_serializing_if = "is_false")]
    pub revoked: bool,
    /// Epoch ms (T-1627): when the browser was paired, on a live entry, or
    /// withdrawn, on a revoked one. A host adopts a pairing only past the
    /// browser's latest withdrawal; absent is 0, before any.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub at_ms: u64,
    /// The revocation generation (T-1631, A-H5): on a live entry, the
    /// grant's own, one past the browser's withdrawal its pairing saw; on a
    /// withdrawn one, the generation the withdrawal set.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub revocation_gen: u64,
    /// On a live entry (T-1653, A-H4): the withdrawals its pairing saw, as
    /// withdrawing computer id hex → highest generation. A withdrawal of the
    /// browser it did not see takes the grant. Absent: none seen.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub seen: std::collections::BTreeMap<String, u64>,
    /// On a withdrawn entry (T-1653): the computer that withdrew it, id hex.
    /// Absent from an older build: its generation then decides by number.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub by: String,
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

fn is_zero_u32(n: &u32) -> bool {
    *n == 0
}

/// One identity authorized by the board owner. Keys are hex so core stays
/// independent of the crypto implementation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedMember {
    pub device: String,
    pub sign: String,
    pub kex: String,
    pub display_name: String,
    pub role: String,
    pub active: bool,
}

/// A ticket's shared scalars. Nothing here is a session, a worktree, an
/// execution policy or a path: those stay on the machine they belong to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedTicket {
    pub title: String,
    pub column: String,
    /// The fractional index, shared as-is so every member orders the column
    /// the same way.
    pub order: String,
    pub created_at: String,
    /// `member:<name>` or the owner's own author word; display only.
    pub created_by: String,
    #[serde(default)]
    pub archived: bool,
    /// Note ids in display order; each body is its own object.
    #[serde(default)]
    pub notes: Vec<ulid::Ulid>,
    /// A ticket that was removed for good. Kept as a tombstone so a member
    /// that was offline does not resurrect it.
    #[serde(default)]
    pub deleted: bool,
    /// The board's `T-<n>` once the genesis owner's counter assigned it; a
    /// ticket a co-owner filed offline reads [`provisional_key`] until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical_key: Option<u64>,
    /// The tags it wears, each with its group: a name is unique within a
    /// group only, and a ticket may arrive before the vocabulary
    /// ([`SharedTags`]) does.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<crate::board::TagRef>,
    /// Words from outside the seat (a teammate, an import) reached it: the
    /// ticket starts only at its owner's keyboard.
    #[serde(default, skip_serializing_if = "is_false")]
    pub tainted: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedNote {
    pub ticket: ulid::Ulid,
    pub body: String,
    #[serde(default)]
    pub deleted: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<SharedAttachmentManifest>,
    /// The helper that wrote it (T-2033, `NoteMeta::helper`): on every board
    /// it is no ticket's description, Summary or pull request. A build before
    /// it reads an agent's note, and an edit from there comes without the
    /// name, which a board that has it keeps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub helper: Option<String>,
}

/// A ticket's key before the genesis owner numbers it: `P-` and the last
/// eight characters of its ULID, lowercase, so a key minted on two
/// computers at once never reads as the same `T-<n>`.
pub fn provisional_key(ticket: ulid::Ulid) -> String {
    provisional_key_wide(ticket, PROVISIONAL_TAIL)
}

/// The characters of a ULID a provisional key carries, at its narrowest.
pub const PROVISIONAL_TAIL: usize = 8;

/// A provisional key carrying the last `width` characters of the ULID
/// (8 to 26): a ticket made here whose narrow key another ticket's
/// directory already holds takes a wider one (T-1631).
pub fn provisional_key_wide(ticket: ulid::Ulid, width: usize) -> String {
    let text = ticket.to_string();
    let width = width.clamp(PROVISIONAL_TAIL, text.len());
    format!("P-{}", text[text.len() - width..].to_ascii_lowercase())
}

/// The ULID characters of a provisional key (8 to 26), lowercase, or `None`
/// for anything else. Case is the reader's.
pub fn parse_provisional_key(key: &str) -> Option<String> {
    let tail = key.strip_prefix("P-").or_else(|| key.strip_prefix("p-"))?;
    let crockford =
        |c: char| c.is_ascii_digit() || (c.is_ascii_alphabetic() && !"ILOUilou".contains(c));
    ((PROVISIONAL_TAIL..=26).contains(&tail.len()) && tail.chars().all(crockford))
        .then(|| tail.to_ascii_lowercase())
}

/// Whether `key` is `ticket`'s provisional key, at any width.
pub fn is_provisional_key_of(key: &str, ticket: ulid::Ulid) -> bool {
    parse_provisional_key(key)
        .is_some_and(|tail| provisional_key_wide(ticket, tail.len())[2..] == tail)
}

/// The fixed object ids of the two singletons. Ticket and note ids are
/// ULIDs, which never start with a zero byte in this century, so neither can
/// collide with a real object.
pub const COLUMNS_OBJECT: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
pub const BOARD_OBJECT: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2];

/// The owner's authenticated member directory.
pub const MEMBERS_OBJECT: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3];

// Schema 3's reserved ids (T-1612). Six zero bytes, then the plane at byte 6:
// `0x00` the singletons above, `0x01` attachment chunks (`[0;6] 0x01 sha9`,
// minted by `mesimon_team::crypto::ObjectId::attachment_chunk`), `0x02` the
// tags, `0x03` the seat, whose kind is byte 7. A ticket's hands
// (`[0;6] 0x03 0x01 hmac8`) are blinded by the seat id key and minted by
// `ObjectId::seat_hands`; the rest are fixed or need no secret.

/// Byte 6 of a reserved id.
pub const PLANE_BOARD: u8 = 0x00;
pub const PLANE_ATTACHMENT: u8 = 0x01;
pub const PLANE_TAGS: u8 = 0x02;
pub const PLANE_SEAT: u8 = 0x03;

/// The board's tag vocabulary.
pub const TAGS_OBJECT: [u8; 16] = [0, 0, 0, 0, 0, 0, 0x02, 0, 0, 0, 0, 0, 0, 0, 0, 1];
/// The owner's shared vocabulary is the first 64 entries in registry order.
pub const MAX_BOARD_TAGS: usize = 64;
/// Highest tag group applied from an owner's shared record.
pub const MAX_SHARED_TAG_GROUP: u8 = 9;
/// The seat keys, wrapped to each co-owner, under the board key.
pub const SEAT_VAULT_OBJECT: [u8; 16] = [0, 0, 0, 0, 0, 0, 0x03, 0x00, 0, 0, 0, 0, 0, 0, 0, 1];
/// The seat's `CROWN.md`.
pub const SEAT_CROWN_DOC_OBJECT: [u8; 16] = [0, 0, 0, 0, 0, 0, 0x03, 0x04, 0, 0, 0, 0, 0, 0, 0, 1];
/// The seat's Remote Control pairings.
pub const SEAT_CONTROL_OBJECT: [u8; 16] = [0, 0, 0, 0, 0, 0, 0x03, 0x05, 0, 0, 0, 0, 0, 0, 0, 1];

/// One host's presence: `[0;6] 0x03 0x02` and the first eight bytes of its
/// device id.
pub fn seat_presence_object(host_device: [u8; 16]) -> [u8; 16] {
    let mut id = [0u8; 16];
    id[6] = PLANE_SEAT;
    id[7] = 0x02;
    id[8..].copy_from_slice(&host_device[..8]);
    id
}

/// The plane of a reserved id, or `None` for a ULID's.
pub fn plane_of(id: &[u8; 16]) -> Option<u8> {
    (id[..6] == [0; 6]).then_some(id[6])
}

/// A sealed record's plaintext, versioned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordBody {
    pub schema: u32,
    pub object: SharedObject,
}

impl RecordBody {
    /// Stamped with its kind's schema, not the reader's (T-1772).
    pub fn new(object: SharedObject) -> Self {
        Self { schema: object.min_schema(), object }
    }
}

// ---- what the snapshot says ------------------------------------------------

/// Who this machine is on the relay, or nothing when not signed in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamDevice {
    pub display_name: String,
    /// `host` or `host:port`, as typed.
    pub relay: String,
    /// The device id, hex.
    pub device: String,
    /// The relay accepted the registration and handed back a credential.
    /// False is an identity minted here that the relay has not admitted —
    /// a sign-in that failed or never finished — which is not signed in.
    #[serde(default)]
    pub registered: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamMember {
    pub device: String,
    pub display_name: String,
    /// `owner` | `contributor` | `viewer`.
    pub role: String,
    /// `active` | `revoked` | `left`.
    pub status: String,
    /// Joined, verified, and still waiting for the owner's daemon to hand
    /// them a key — or joined with a proof the owner cannot verify.
    #[serde(default)]
    pub pending: bool,
    #[serde(default)]
    pub unverified: bool,
    /// This machine.
    #[serde(default)]
    pub me: bool,
}

/// How the sync stands. Words, not an enum, for the same reason
/// `Notice::kind` is: a newer daemon must not blank an older client.
/// `synced` | `syncing` | `offline` | `frozen` (rotation pending) | `gone`
/// (the owner unshared) | `error`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncState {
    pub state: String,
    /// Edits made here and not yet accepted by the relay.
    #[serde(default)]
    pub drafts: usize,
    /// Epoch ms of the last successful exchange, if any.
    #[serde(default)]
    pub synced_at_ms: Option<u64>,
    /// Why, when `state` is `error`. Mesimon's own words, never relay text.
    #[serde(default)]
    pub detail: Option<String>,
}

/// This board's sharing, when it is shared or joined.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamBoard {
    /// The board id, hex.
    pub board: String,
    /// This device's role: `owner` | `contributor` | `viewer`.
    pub role: String,
    /// True when this daemon holds the repository: a joined board on a
    /// synthetic root has no checkout, no sessions and no execution.
    #[serde(default)]
    pub repository: bool,
    #[serde(default)]
    pub members: Vec<TeamMember>,
    #[serde(default)]
    pub sync: SyncState,
    /// The most recently minted invite code, until the next one.
    #[serde(default)]
    pub invite: Option<String>,
    /// The owner's display name.
    #[serde(default)]
    pub owner_name: String,
    /// The owner shared titles, columns and order and kept the notes on
    /// their machine (`ShareBoard { notes: false }`). Absent means shared.
    #[serde(default)]
    pub notes_withheld: bool,
    /// Tickets and notes whose last accepted change came from another
    /// member, by ULID, with that member's display name (T-335): what a
    /// card's initials and a note editor's `changed elsewhere` read. An
    /// entry leaves when this machine changes the object again.
    #[serde(default)]
    pub edited_elsewhere: std::collections::BTreeMap<String, String>,
    /// The `LINK-` code this computer minted for another of the person's
    /// computers (T-1612), while it is claimable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_code: Option<String>,
    /// Computers that claimed this computer's link code and wait for the
    /// person to compare both screens' codes and confirm.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_links: Vec<TeamPendingLink>,
    /// On a computer that claimed a link and waits for its confirmation:
    /// the six characters the other computer shows too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_sas: Option<String>,
    /// The person's own computers in this board's seat, as the relay lists
    /// them (`SeatDevices`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seat_devices: Vec<TeamSeatDevice>,
    /// Tickets another of the person's computers holds a session or a
    /// worktree for (T-1612 D2): what a card's and a ticket page's host
    /// badge reads, and what a start here is refused over.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remote_runs: Vec<TeamRemoteRun>,
    /// Tickets with an open hand that this computer does not hold
    /// (T-1952): another of the person's computers runs them, or lists
    /// more tickets than it names. What the hand rule's `held` is on the
    /// board's client, so the client offers what its daemon takes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hands_elsewhere: Vec<String>,
}

/// A ticket held on another computer of this seat.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamRemoteRun {
    /// The ticket's ULID.
    pub ticket: String,
    /// That computer's device id, hex.
    pub device: String,
    /// Its display name, scrubbed.
    pub host: String,
    /// It wrote its presence in the last 90 seconds; false reads `asleep`.
    #[serde(default)]
    pub awake: bool,
}

/// A computer waiting to join this board's seat.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamPendingLink {
    /// Device id, hex.
    pub device: String,
    pub display_name: String,
    /// `XXX-XXX`: equal on both screens only over the same board and the
    /// same two computers.
    pub sas: String,
}

/// One of the person's computers in the seat.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamSeatDevice {
    /// Device id, hex.
    pub device: String,
    pub display_name: String,
    /// This computer.
    #[serde(default)]
    pub current: bool,
}

/// A board this device belongs to, as the relay lists it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamBoardSummary {
    pub board: String,
    pub role: String,
    pub owner_name: String,
    /// The local root to open it at, once joined on this machine.
    #[serde(default)]
    pub root: Option<std::path::PathBuf>,
    /// The board's own title, when this daemon has decrypted it.
    #[serde(default)]
    pub title: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamInfo {
    #[serde(default)]
    pub device: Option<TeamDevice>,
    #[serde(default)]
    pub board: Option<TeamBoard>,
    #[serde(default)]
    pub boards: Vec<TeamBoardSummary>,
    /// What the relay thread is doing for a person right now: `signing in`,
    /// `sharing`, `joining`, `inviting`, `revoking`, … Empty when idle.
    #[serde(default)]
    pub busy: Option<String>,
    /// The last thing that failed, in mesimon's words. Cleared by the next
    /// success of the same kind.
    #[serde(default)]
    pub error: Option<String>,
    /// The relay refused the sign-in for want of an access code (T-515):
    /// the dialog's code field is what answers it.
    #[serde(default)]
    pub code_required: bool,
    /// The relay refused a write because this machine's access ran out:
    /// shared boards are read-only until a code is redeemed.
    #[serde(default)]
    pub lapsed: bool,
    /// The last code entered was accepted; cleared by the next sign-in or
    /// code.
    #[serde(default)]
    pub granted: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sharing_follows_the_build_channel_unless_explicitly_overridden() {
        for (env, stable, unstable) in [
            (None, false, true),
            (Some("1"), true, true),
            (Some("0"), false, false),
            (Some(""), false, true),
            (Some("true"), false, true),
        ] {
            let env = env.map(OsStr::new);
            assert_eq!(enabled_for(Channel::Stable, env), stable, "stable {env:?}");
            assert_eq!(enabled_for(Channel::Unstable, env), unstable, "unstable {env:?}");
        }
    }

    #[test]
    fn the_hosted_relay_is_known_by_its_host() {
        assert!(is_hosted(HOSTED_RELAY));
        assert!(is_hosted("relay.mesimon.dev"));
        assert!(is_hosted("Relay.Mesimon.dev:8443"));
        assert!(!is_hosted("relay.example:8443 abcd"));
        assert!(!is_hosted("relay.mesimon.dev.example"));
        assert!(!is_hosted(""));
    }

    #[test]
    fn a_license_key_is_known_by_its_shape() {
        assert!(looks_like_license_key("MSMN-7A3K-M9Q2-XB4D-H8FN"));
        assert!(looks_like_license_key(" msmn7a3km9q2xb4dh8fn "));
        assert!(looks_like_license_key("MSMN-POLAR-6F0E0C4A-2B7D-4E3A-9C1F-0A1B2C3D4E5F"));
        assert!(looks_like_license_key("SHOP-6F0E0C4A-2B7D-4E3A-9C1F-0A1B2C3D4E5F"));
        assert!(!looks_like_license_key("MSMN-7A3K-M9Q2-XB4D"), "short");
        assert!(!looks_like_license_key("MSMN-7A3K-M9Q2-XB4D-H8FI"), "I is not Crockford");
        assert!(!looks_like_license_key("6F0E0C4A-2B7D-4E3A-9C1F-0A1B2C3D4E5F"), "no prefix");
        assert!(!looks_like_license_key("ééé-6F0E0C4A-2B7D-4E3A-9C1F-0A1B2C3D4E5"));
        assert!(!looks_like_license_key(""));
    }

    #[test]
    fn an_old_snapshot_without_team_parses_as_signed_out() {
        let info: TeamInfo = serde_json::from_str("{}").unwrap();
        assert_eq!(info, TeamInfo::default());
        assert!(info.device.is_none() && info.board.is_none());
    }

    #[test]
    fn records_carry_their_schema_and_round_trip() {
        let body = RecordBody::new(SharedObject::Ticket(SharedTicket {
            title: "Share the board".into(),
            column: "TODO".into(),
            order: "a0".into(),
            created_at: "@1".into(),
            created_by: "local".into(),
            archived: false,
            notes: vec![ulid::Ulid::nil()],
            deleted: false,
            ..Default::default()
        }));
        let text = serde_json::to_string(&body).unwrap();
        assert!(text.contains("\"schema\":3"));
        assert_eq!(serde_json::from_str::<RecordBody>(&text).unwrap(), body);
        let columns = serde_json::to_string(&SharedObject::Columns(SharedColumns {
            names: vec!["TODO".into()],
            columns: vec![],
        }))
        .unwrap();
        assert_eq!(columns, r#"{"kind":"columns","names":["TODO"]}"#);
    }

    /// One of each kind, at its defaults.
    fn every_kind() -> [SharedObject; 12] {
        [
            SharedObject::Ticket(Default::default()),
            SharedObject::Note(Default::default()),
            SharedObject::Columns(Default::default()),
            SharedObject::Board(Default::default()),
            SharedObject::Members(Default::default()),
            SharedObject::Tags(Default::default()),
            SharedObject::AttachmentChunk(Default::default()),
            SharedObject::SeatVault(Default::default()),
            SharedObject::SeatCrownDoc(Default::default()),
            SharedObject::SeatHands(Default::default()),
            SharedObject::SeatPresence(Default::default()),
            SharedObject::SeatControl(Default::default()),
        ]
    }

    /// T-1772: a record is written at its kind's schema, never the reader's,
    /// so raising `RECORD_SCHEMA` (S2's 4) moves no existing kind's bytes,
    /// and with them no digest: nothing is republished. The literals are the
    /// bytes a schema-3 build wrote.
    #[test]
    fn every_existing_kind_writes_schema_3_whatever_the_reader() {
        let written: [&str; 12] = WRITTEN_AT_3;
        for (object, literal) in every_kind().into_iter().zip(written) {
            assert_eq!(object.min_schema(), 3, "{literal}");
            assert!(object.min_schema() <= RECORD_SCHEMA, "{literal}");
            let bytes = serde_json::to_string(&RecordBody::new(object)).unwrap();
            assert_eq!(bytes, literal);
        }
    }

    const WRITTEN_AT_3: [&str; 12] = [
        r#"{"schema":3,"object":{"kind":"ticket","title":"","column":"","order":"","created_at":"","created_by":"","archived":false,"notes":[],"deleted":false}}"#,
        r#"{"schema":3,"object":{"kind":"note","ticket":"00000000000000000000000000","body":"","deleted":false}}"#,
        r#"{"schema":3,"object":{"kind":"columns","names":[]}}"#,
        r#"{"schema":3,"object":{"kind":"board","title":""}}"#,
        r#"{"schema":3,"object":{"kind":"members","members":[]}}"#,
        r#"{"schema":3,"object":{"kind":"tags","tags":[]}}"#,
        r#"{"schema":3,"object":{"kind":"attachment_chunk","manifest":"","index":0,"data":""}}"#,
        r#"{"schema":3,"object":{"kind":"seat_vault","epoch":0,"wraps":[]}}"#,
        r#"{"schema":3,"object":{"kind":"seat_crown_doc","body":""}}"#,
        r#"{"schema":3,"object":{"kind":"seat_hands","ticket":"00000000000000000000000000","hands":{}}}"#,
        r#"{"schema":3,"object":{"kind":"seat_presence","host":"","display_name":"","at_ms":0,"tickets":[]}}"#,
        r#"{"schema":3,"object":{"kind":"seat_control","hosts":[],"peers":[]}}"#,
    ];

    /// Every object a schema-2 build wrote reads in this one as it was, and
    /// what schema 3 adds stays off the wire while it is default, so the
    /// singletons' JSON is the struct variants' they replaced.
    #[test]
    fn a_schema_2_record_reads_and_writes_as_it_did() {
        let ticket = ulid::Ulid::from_parts(1_796_000_000_000, 7);
        let v2 = [
            format!(
                r#"{{"schema":2,"object":{{"kind":"ticket","title":"t","column":"TODO","order":"a0","created_at":"@1","created_by":"local","archived":false,"notes":["{ticket}"],"deleted":false}}}}"#
            ),
            format!(r#"{{"schema":2,"object":{{"kind":"note","ticket":"{ticket}","body":"b","deleted":false}}}}"#),
            r#"{"schema":2,"object":{"kind":"columns","names":["TODO","DONE"]}}"#.into(),
            r#"{"schema":2,"object":{"kind":"board","title":"Board"}}"#.into(),
            r#"{"schema":2,"object":{"kind":"members","members":[{"device":"d","sign":"s","kex":"k","display_name":"Dana","role":"owner","active":true}]}}"#.into(),
        ];
        for text in &v2 {
            let body: RecordBody = serde_json::from_str(text).unwrap();
            assert_eq!(body.schema, 2);
            let Ok(ParsedRecord::Current(parsed)) = parse_record(text.as_bytes()) else {
                panic!("{text}")
            };
            assert_eq!(*parsed, body);
            // Written back, the object is byte-for-byte what it was.
            let object: serde_json::Value = serde_json::from_str(text).unwrap();
            assert_eq!(serde_json::to_value(&body.object).unwrap(), object["object"], "{text}");
        }
        let SharedObject::Ticket(t) = serde_json::from_str::<RecordBody>(&v2[0]).unwrap().object
        else {
            panic!("ticket")
        };
        assert_eq!((t.canonical_key, t.tags.is_empty(), t.tainted), (None, true, false));
        let SharedObject::Board(b) = serde_json::from_str::<RecordBody>(&v2[3]).unwrap().object
        else {
            panic!("board")
        };
        assert_eq!((b.next_key, b.repo_fingerprint), (0, None));
        let SharedObject::Members(m) = serde_json::from_str::<RecordBody>(&v2[4]).unwrap().object
        else {
            panic!("members")
        };
        assert!(m.genesis_owner.is_none() && m.seat_certs.is_empty() && m.revocations.is_empty());
        assert_eq!(m.members.len(), 1);
    }

    /// T-1620: a seat-control object from before the pin material reads
    /// with no peers and no host keys, and a live peer writes no
    /// `revoked`, so C1's bytes are unchanged for what C1 wrote.
    #[test]
    fn a_seat_control_object_without_pin_material_reads_and_writes_as_c1s() {
        let old = serde_json::json!({
            "hosts": [{"host": "11", "control_board": "22", "browsers": ["33"]}]
        });
        let control: SharedSeatControl = serde_json::from_value(old).unwrap();
        assert!(control.peers.is_empty());
        assert_eq!(control.hosts[0].host_sign, None);
        let back = serde_json::to_value(&control).unwrap();
        assert_eq!(
            back,
            serde_json::json!({
                "hosts": [{"host": "11", "control_board": "22", "browsers": ["33"]}],
                "peers": []
            })
        );
        let live =
            SharedControlPeer { device: "33".into(), grant: "44".into(), ..Default::default() };
        let text = serde_json::to_string(&live).unwrap();
        assert!(!text.contains("revoked"), "{text}");
        let tomb: SharedControlPeer =
            serde_json::from_value(serde_json::json!({"device": "33", "revoked": true})).unwrap();
        assert!(tomb.revoked && tomb.grant.is_empty());
    }

    #[test]
    fn schema_3_fields_and_kinds_round_trip() {
        let ticket = ulid::Ulid::from_parts(1_796_000_000_000, 9);
        let objects = [
            SharedObject::Ticket(SharedTicket {
                title: "t".into(),
                canonical_key: Some(41),
                tags: vec![crate::board::TagRef { name: "FEATURE".into(), group: 1 }],
                tainted: true,
                ..Default::default()
            }),
            SharedObject::Note(SharedNote {
                ticket,
                body: "see the picture".into(),
                deleted: false,
                attachments: vec![SharedAttachmentManifest {
                    name: "shot.png".into(),
                    content_type: "image/png".into(),
                    size: 10,
                    sha256: "ab".repeat(32),
                    chunks: 1,
                }],
                helper: Some("Review".into()),
            }),
            SharedObject::Columns(SharedColumns {
                names: vec!["TODO".into()],
                columns: vec![SharedColumn {
                    name: "TODO".into(),
                    description: Some("soon".into()),
                    requires_merge: true,
                    requires_pipeline: true,
                    arrives_on: crate::board::Arrival::PrOpened,
                    offers: Some(crate::board::ColumnOffers::Sleep),
                    ..Default::default()
                }],
            }),
            SharedObject::Board(SharedBoard {
                title: "b".into(),
                next_key: 42,
                repo_fingerprint: Some(RepoFingerprint { roots: vec!["c0ffee".into()] }),
                notes_withheld: Some(true),
            }),
            SharedObject::Members(SharedMembers {
                members: vec![],
                genesis_owner: Some("00".repeat(16)),
                seat_certs: vec![SharedSeatCert { version: 2, ..Default::default() }],
                revocations: vec![SharedSeatRevocation { version: 2, ..Default::default() }],
            }),
            SharedObject::Tags(SharedTags {
                tags: vec![crate::board::Tag {
                    name: "BUG".into(),
                    group: 1,
                    color: Some(2),
                    proposal: None,
                }],
            }),
            SharedObject::AttachmentChunk(SharedAttachmentChunk {
                manifest: "ab".repeat(32),
                index: 0,
                data: "00ff".into(),
            }),
            SharedObject::SeatVault(SharedSeatVault {
                epoch: 1,
                wraps: vec![SharedWrappedKey { epoch: 0, ..Default::default() }],
            }),
            SharedObject::SeatCrownDoc(SharedCrownDoc::new("# Crown\n")),
            SharedObject::SeatHands(SharedSeatHands {
                ticket,
                hands: crate::person_hand::PersonHands::default(),
                raised: Some(crate::board::Raised {
                    at: "@1".into(),
                    by: "agent:x".into(),
                    reason: "look".into(),
                    for_crown: true,
                }),
                helper_marks: Default::default(),
            }),
            SharedObject::SeatPresence(SharedSeatPresence {
                host: "11".repeat(16),
                display_name: "Studio".into(),
                at_ms: 1,
                tickets: vec![SharedSeatRun {
                    ticket,
                    state: "working".into(),
                    ..Default::default()
                }],
                overflow: true,
            }),
            SharedObject::SeatControl(SharedSeatControl {
                hosts: vec![SharedControlHost {
                    host: "11".repeat(16),
                    control_board: "22".repeat(16),
                    browsers: vec!["33".repeat(16)],
                    host_sign: Some("44".repeat(32)),
                    host_kex: Some("55".repeat(32)),
                    applied: Some([("11".repeat(16), 3)].into()),
                    reader: SEAT_CONTROL_READER,
                    grants: vec!["88".repeat(16)],
                    retired: false,
                }],
                peers: vec![SharedControlPeer {
                    device: "33".repeat(16),
                    name: "Phone".into(),
                    sign: "66".repeat(32),
                    kex: "77".repeat(32),
                    grant: "88".repeat(16),
                    revoked: true,
                    at_ms: 7,
                    revocation_gen: 3,
                    seen: Default::default(),
                    by: "11".repeat(16),
                }],
                revoked_gens: [("33".repeat(16), 3)].into(),
                revoked_buckets: [("7".into(), 2)].into(),
                withdrawals: [("33".repeat(16), [("11".repeat(16), 3)].into())].into(),
                sweeps: [("11".repeat(16), 2)].into(),
            }),
        ];
        let kinds = [
            "ticket",
            "note",
            "columns",
            "board",
            "members",
            "tags",
            "attachment_chunk",
            "seat_vault",
            "seat_crown_doc",
            "seat_hands",
            "seat_presence",
            "seat_control",
        ];
        for (object, kind) in objects.into_iter().zip(kinds) {
            let body = RecordBody::new(object);
            let text = serde_json::to_string(&body).unwrap();
            assert!(text.contains(&format!(r#""kind":"{kind}""#)), "{text}");
            assert_eq!(
                parse_record(text.as_bytes()).unwrap(),
                ParsedRecord::Current(Box::new(body.clone()))
            );
            let new_kind = !matches!(kind, "ticket" | "note" | "columns" | "board" | "members");
            assert_eq!(body.object.is_schema_3_kind(), new_kind, "{kind}");
            assert_eq!(
                body.object.is_seat_sealed(),
                matches!(kind, "seat_crown_doc" | "seat_hands" | "seat_presence" | "seat_control"),
                "{kind}"
            );
        }
    }

    /// The envelope is read before the object: a newer build's record, with a
    /// kind this build has never heard of, is known by its schema and kept,
    /// never refused as unreadable.
    #[test]
    fn a_record_is_read_schema_first() {
        let newer = br#"{"schema":4,"object":{"kind":"hologram","beams":3}}"#;
        assert!(serde_json::from_slice::<RecordBody>(newer).is_err(), "the old road refused it");
        assert_eq!(parse_record(newer).unwrap(), ParsedRecord::Newer { schema: 4 });
        let unknown_now = br#"{"schema":3,"object":{"kind":"hologram"}}"#;
        assert!(parse_record(unknown_now).is_err());
        assert!(parse_record(br#"{"object":{}}"#).is_err());
        assert!(parse_record(b"not json").is_err());
        let envelope: RawRecordEnvelope<'_> =
            serde_json::from_slice(br#"{"schema":3,"object":{"kind":"board","title":"x"}}"#)
                .unwrap();
        assert_eq!(envelope.schema, 3);
        assert_eq!(envelope.object.get(), r#"{"kind":"board","title":"x"}"#);
    }

    /// Every shared column setting is the live `ColumnSettings` field of its
    /// name, spelled the same on the wire, so a member's board reads each
    /// one into the setting it names and none is silently dropped.
    #[test]
    fn a_shared_column_is_the_column_settings_it_names() {
        let column = SharedColumn {
            name: "REVIEW".into(),
            description: Some("look".into()),
            refuses_new: true,
            on_working: Some("DOING".into()),
            on_done: Some("REVIEW".into()),
            on_merged: Some("DONE".into()),
            on_ticked: Some("SHIPPED".into()),
            requires_merge: true,
            requires_pipeline: true,
            arrives_on: crate::board::Arrival::PrOpened,
            arrives_env: Some("staging".into()),
            requires_ticked: true,
            blocked_tags: vec![crate::board::TagRef { name: "Verify".into(), group: 1 }],
            reclaim: true,
            offers: Some(crate::board::ColumnOffers::Sleep),
        };
        let mut shared = serde_json::to_value(&column).unwrap();
        shared.as_object_mut().unwrap().remove("name");
        let settings: crate::board::ColumnSettings =
            serde_json::from_value(shared.clone()).unwrap();
        let live = serde_json::to_value(&settings).unwrap();
        for (key, value) in shared.as_object().unwrap() {
            assert_eq!(live.get(key), Some(value), "{key} is not ColumnSettings' {key}");
        }
        assert_eq!(shared.as_object().unwrap().len(), 14, "every field set above is on the wire");
    }

    #[test]
    fn the_crown_doc_is_capped_and_scrubbed_as_a_note() {
        let doc = SharedCrownDoc::new(&format!("a\u{1b}[31mb\n{}", "x".repeat(40_000)));
        assert!(doc.body.len() <= CROWN_DOC_MAX_BYTES);
        assert!(!doc.body.contains('\u{1b}'));
    }

    #[test]
    fn a_provisional_key_names_its_ulid_tail() {
        let ticket: ulid::Ulid = "01KBZQ0F2M7XGN4D9W3HVTRS8Y".parse().unwrap();
        let key = provisional_key(ticket);
        assert_eq!(key, "P-3hvtrs8y");
        assert_eq!(parse_provisional_key(&key).as_deref(), Some("3hvtrs8y"));
        assert_eq!(parse_provisional_key("p-3HVTRS8Y").as_deref(), Some("3hvtrs8y"));
        assert!(is_provisional_key_of("P-3HVTRS8Y", ticket));
        assert!(!is_provisional_key_of(&provisional_key(ulid::Ulid::new()), ticket));
        // A wider key names the same ticket (T-1631).
        let wide = provisional_key_wide(ticket, 12);
        assert_eq!(wide.len(), 14);
        assert!(wide.ends_with(&key[2..]) && is_provisional_key_of(&wide, ticket));
        assert!(is_provisional_key_of(&provisional_key_wide(ticket, 40), ticket), "clamped");
        let too_wide = format!("P-{}", "3".repeat(27));
        for bad in ["T-12", "P-3hvtrs8", too_wide.as_str(), "P-3hvtrsiy", "3hvtrs8y", "P-", ""] {
            assert_eq!(parse_provisional_key(bad), None, "{bad}");
        }
    }

    #[test]
    fn reserved_ids_name_their_plane_and_are_sixteen_bytes() {
        let host = [0xab; 16];
        let presence = seat_presence_object(host);
        let fixed = [
            (COLUMNS_OBJECT, PLANE_BOARD),
            (BOARD_OBJECT, PLANE_BOARD),
            (MEMBERS_OBJECT, PLANE_BOARD),
            (TAGS_OBJECT, PLANE_TAGS),
            (SEAT_VAULT_OBJECT, PLANE_SEAT),
            (SEAT_CROWN_DOC_OBJECT, PLANE_SEAT),
            (SEAT_CONTROL_OBJECT, PLANE_SEAT),
            (presence, PLANE_SEAT),
        ];
        let mut seen = std::collections::BTreeSet::new();
        for (id, plane) in fixed {
            assert_eq!(plane_of(&id), Some(plane));
            assert!(seen.insert(id), "{id:?} collides");
            assert!(ulid::Ulid::from_bytes(id).timestamp_ms() < 1_000_000_000_000);
        }
        assert_eq!(presence[7], 0x02);
        assert_eq!(presence[8..], host[..8]);
        assert_eq!(plane_of(&ulid::Ulid::new().to_bytes()), None);
    }

    #[test]
    fn the_singleton_ids_cannot_be_ulids() {
        // A ULID's first six bytes are a millisecond timestamp; the year 2000
        // already has a non-zero first byte.
        for id in [COLUMNS_OBJECT, BOARD_OBJECT, MEMBERS_OBJECT, TAGS_OBJECT, SEAT_VAULT_OBJECT] {
            assert_eq!(id[0], 0);
            assert!(ulid::Ulid::from_bytes(id).timestamp_ms() < 1_000_000_000_000);
        }
    }
}
