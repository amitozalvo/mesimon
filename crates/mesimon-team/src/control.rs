//! Mesophon transport and connection encryption. Routing carries only opaque ids.
use crate::crypto::{
    self, BoardId, BoardKey, DeviceId, DeviceKeys, DevicePublic, ObjectId, RecordScope,
    SealedRecord, WrappedKey,
};
use crate::wire::Credential;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const VERSION: u32 = 1;
pub const MAX_BYTES: usize = 256 * 1024;
pub const QUEUE: usize = 32;
/// The refusal word for mail a host's lapsed grant does not admit: a
/// `Refused` code to the browser, and (T-522) an `Error` code to the
/// collecting host, which renews on it. A host from before drops any
/// `Error` frame unread, so the relay may send it to every host.
pub const LAPSED: &str = "lapsed";
/// The `Error` code for an authentication the relay refuses (T-852): a
/// credential it does not know, or a key it holds already. It comes before
/// `Authenticated` and so never speaks for a board; a browser drops the
/// credential it sent and registers again. A host reads any first frame but
/// `Authenticated` as a failed connect, as it read the bare close before.
pub const DENIED: &str = "denied";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Auth {
    pub credential: Option<Credential>,
    pub register: Option<Registration>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Registration {
    pub name: String,
    pub public: DevicePublic,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Wire {
    Authenticated {
        device: DeviceId,
        credential: Option<Credential>,
    },
    Host {
        board: BoardId,
        invites: Vec<String>,
        devices: Vec<DeviceId>,
        /// The team board this Remote Control board serves, on a board
        /// shared as an owned team board (T-1627): the relay binds the two,
        /// so a seat sibling may withdraw a browser from this board only
        /// in that team board's name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        team_board: Option<BoardId>,
        /// This host serves no browser for now (T-1669): its seat holds it.
        /// The relay empties the board's live access and keeps every
        /// withdrawal it holds out, which an ordinary shorter list lets go.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        hold: bool,
        /// The seat-control rules this host enforces
        /// (`mesimon_core::team::SEAT_CONTROL_READER`, T-1669), sent by a
        /// computer with a Teams identity: the relay holds a control board
        /// bound to a team board whose host reads less. Absent at 0, so a
        /// solo board's frame is the one it was.
        #[serde(default, skip_serializing_if = "is_zero_u32")]
        reader: u32,
    },
    Pair {
        hash: String,
        public: DevicePublic,
        proof: String,
        challenge: ObjectId,
    },
    Connect {
        challenge: ObjectId,
        host: DeviceId,
        board: BoardId,
        public: DevicePublic,
    },
    Peer {
        peer: String,
        device: DeviceId,
        name: String,
        public: DevicePublic,
        proof: Option<String>,
        challenge: ObjectId,
    },
    Welcome {
        peer: String,
        welcome: Box<Welcome>,
    },
    Packet {
        peer: String,
        record: SealedRecord,
    },
    Close {
        peer: String,
    },
    Gone {
        peer: String,
    },
    Error {
        code: String,
    },
    /// Relay → host: the board's list was taken. `devices` (T-1665) is the
    /// list it serves, which leaves out a browser a seat computer withdrew
    /// from this board until that browser pairs here again; absent from an
    /// older relay, which serves the list it was sent. A host from before
    /// read this frame as a unit and ignores the field.
    Published {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        devices: Option<Vec<DeviceId>>,
    },
    // ---- the mailbox (T-497): tickets for a host that may be away --------
    /// Browser → relay: keep this envelope for the board's host.
    Deposit {
        board: BoardId,
        envelope: Box<Envelope>,
    },
    /// Relay → browser: the envelope is kept. The one tick.
    Deposited {
        id: ObjectId,
    },
    /// Relay → browser: the envelope was not kept, and why.
    Refused {
        id: ObjectId,
        code: String,
    },
    /// Browser → relay: take back an envelope the host has not been sent.
    Withdraw {
        board: BoardId,
        id: ObjectId,
    },
    /// Relay → browser: whether it was taken back; never once the host has it.
    Withdrawn {
        id: ObjectId,
        removed: bool,
    },
    /// Browser → relay: what became of these envelopes. It also subscribes
    /// the connection to this board's receipts.
    Sync {
        board: BoardId,
        ids: Vec<ObjectId>,
    },
    /// Relay → browser: the answer to `Sync`, one state per id asked about.
    Mailbox {
        board: BoardId,
        items: Vec<MailState>,
    },
    /// Relay → browser: a receipt, as it arrives.
    Receipt {
        board: BoardId,
        receipt: Box<Envelope>,
    },
    /// Host → relay: this host files its board's envelopes, and wants the
    /// next ones. Sent only to a relay whose `ControlMail` answered, so an
    /// older relay never reads it.
    Collect {
        board: BoardId,
    },
    /// Relay → host: envelopes to file, oldest first; empty when none wait.
    Mail {
        items: Vec<MailItem>,
    },
    /// Host → relay: one envelope answered by its sealed receipt, which
    /// carries the envelope's id.
    Collected {
        device: DeviceId,
        receipt: Box<Envelope>,
    },
    /// Host → relay: drop one envelope unanswered: its sender holds no grant,
    /// or it does not open.
    Discard {
        device: DeviceId,
        id: ObjectId,
    },
    // ---- the shelf (T-698): what a browser reads while its host is away --
    /// Host → relay: the slots one paired browser's shelf keeps, every one
    /// of them, and at most one sealed item to put in its slot. A slot not
    /// in `keep` is emptied, so `keep` alone empties a shelf. Sent only to a
    /// relay whose `ControlShelf` answered.
    Shelve {
        device: DeviceId,
        keep: Vec<ObjectId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<Box<Envelope>>,
    },
    /// Browser → relay: what this browser's host left it on the board.
    Peek {
        board: BoardId,
    },
    /// Relay → browser: the shelf, a few items a frame; `last` on the last.
    Shelf {
        board: BoardId,
        items: Vec<Envelope>,
        last: bool,
    },
    // ---- an assistant on one more board of its Mac (T-2072) --------------
    /// Host → relay: the board this connection published joins the sign-in
    /// that holds `anchor_device` on `anchor_board`, another board of this
    /// same host. `public` is the device the host granted here, `switches`
    /// what it allowed it (the core's `assistant::Switches`, as it spells
    /// itself: this crate reads none of it), and `envelope` that device's
    /// key, sealed to the anchor's device (`seal_attach`). Sent, like every
    /// frame below, only to a relay whose `ControlAttach` answered.
    Attach {
        anchor_board: BoardId,
        anchor_device: DeviceId,
        public: DevicePublic,
        #[serde(default)]
        switches: Value,
        envelope: Box<Envelope>,
    },
    /// Relay → host: the attach that named this device was taken.
    Attached {
        device: DeviceId,
    },
    /// Relay → host: the attach that named this device was not, and why
    /// (an `attach` word).
    AttachRefused {
        device: DeviceId,
        code: String,
    },
    /// Host → relay: these devices hold nothing on the board this
    /// connection published any more; the person disconnected them.
    Forget {
        devices: Vec<DeviceId>,
    },
    /// Relay → host: every device asked about is forgotten there, known
    /// or not.
    Forgotten {
        devices: Vec<DeviceId>,
    },
    /// Host → relay in place of Host after ControlPush v1 on this connection.
    /// Same Published answer. Only phone grants are named in grants.
    PushHost {
        board: BoardId,
        invites: Vec<String>,
        devices: Vec<DeviceId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        team_board: Option<BoardId>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        hold: bool,
        #[serde(default, skip_serializing_if = "is_zero_u32")]
        reader: u32,
        grants: Vec<PushGrant>,
    },
    /// Browser → relay, on its own authenticated connection. Reads its
    /// revision even before a board has a subscription.
    PushGet {
        id: ObjectId,
        board: BoardId,
    },
    /// Browser → relay. Random subscription id shared with the host inside
    /// the sealed channel. One opaque group per logical board across Macs.
    PushSet {
        id: ObjectId,
        board: BoardId,
        grant: BoardId,
        expected_revision: u64,
        endpoint: String,
        vapid_key_id: String,
        subscription_id: ObjectId,
        group: ObjectId,
    },
    PushClear {
        id: ObjectId,
        expected_revision: u64,
        group: ObjectId,
    },
    PushClearAll {
        id: ObjectId,
        expected_revision: u64,
    },
    /// Relay → browser after PushGet. Unknown status words do not enable push.
    PushState {
        id: ObjectId,
        revision: u64,
        status: String,
        group: Option<ObjectId>,
        subscription_id: Option<ObjectId>,
    },
    /// Host → relay. Body is the base64url (unpadded) aes128gcm record.
    /// Topic is an opaque keyed digest. TTL is in seconds.
    PushSend {
        id: ObjectId,
        device: DeviceId,
        grant: BoardId,
        subscription_id: ObjectId,
        body: String,
        topic: String,
        urgency: String,
        ttl: u32,
    },
    /// Answers a change or send. Only "accepted" means a push service
    /// accepted the request. Unknown outcomes are failures.
    PushResult {
        id: ObjectId,
        outcome: String,
        retry_after: Option<u32>,
    },
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PushGrant {
    pub device: DeviceId,
    pub grant: BoardId,
}

/// Why an `Attach` was not taken (T-2072).
pub mod attach {
    /// No open sign-in holds the anchor under this host.
    pub const GONE: &str = "gone";
    /// The anchor is itself a board attached since its sign-in last renewed.
    pub const UNSETTLED: &str = "unsettled";
    /// The anchor's host is connected and does not list the anchor device.
    pub const UNLISTED: &str = "unlisted";
    /// The sign-in holds as many other boards as one can.
    pub const FULL: &str = "full";
    /// Too many attaches on this connection for now.
    pub const BUSY: &str = "busy";
    /// The frame is not one the relay takes.
    pub const INVALID: &str = "invalid";
    pub const UNAVAILABLE: &str = "unavailable";
}

/// The longest attach envelope the relay takes, serialized (T-2072): one
/// device seed and two ids, sealed.
pub const ATTACH_BYTES: usize = 4096;
/// The most devices one `Forget` names.
pub const FORGET_MAX: usize = 64;

fn is_zero_u32(n: &u32) -> bool {
    *n == 0
}

/// The longest envelope the relay keeps, serialized. A ticket's title and a
/// 32 KiB description fit with room; a larger one waits for a live host.
pub const MAIL_BYTES: usize = 128 * 1024;

/// The longest shelf item the relay keeps, serialized (T-698): a board
/// answer, a transcript page or a ticket's notes, sealed and in hex.
pub const SHELF_BYTES: usize = 160 * 1024;
/// The most plain bytes the host seals into one shelf item: hex doubles
/// it, and the letter's own fields fit in what is left of `SHELF_BYTES`.
pub const SHELF_PLAIN_BYTES: usize = 72 * 1024;
/// The most slots one browser's shelf keeps, and their bytes together,
/// serialized: what the relay holds per paired browser and sends back in
/// a dozen frames.
pub const SHELF_SLOTS: usize = 64;
pub const SHELF_TOTAL_BYTES: usize = 2 * 1024 * 1024;
/// How long the relay keeps a shelf its host stopped refreshing, in days:
/// the board as it was a week ago is history.
pub const SHELF_KEEP_DAYS: u32 = 7;

/// A letter the relay keeps while its reader is away (T-497): a fresh key
/// wrapped to the recipient, and one record sealed under it, both signed by
/// the sender. A browser's is a ticket for the host; the host's is the
/// receipt that answers it. The relay sees the id and the two device ids.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Envelope {
    pub id: ObjectId,
    pub wrapped: WrappedKey,
    pub record: SealedRecord,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailItem {
    pub device: DeviceId,
    pub envelope: Envelope,
}
/// Where one envelope is. `Sent` can no longer be taken back: the host has
/// seen it and will file it, at most once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MailStage {
    Waiting,
    Sent,
    Answered,
    Gone,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailState {
    pub id: ObjectId,
    pub stage: MailStage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<Envelope>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Letter {
    domain: String,
    version: u32,
    board: BoardId,
    grant: BoardId,
    id: ObjectId,
    direction: String,
    body: Value,
}
/// Each way has its own record revision, so a ticket never opens as a
/// receipt, nor a receipt as a ticket, and a shelf item (T-698) as neither.
#[derive(Clone, Copy)]
enum Way {
    ToHost,
    ToBrowser,
    Shelf,
    /// A host's key for one more board (T-2072), to an assistant's device.
    Attach,
}
impl Way {
    fn word(self) -> &'static str {
        match self {
            Way::ToHost => "browser",
            Way::ToBrowser => "host",
            Way::Shelf => "shelf",
            Way::Attach => "attach",
        }
    }
    fn revision(self) -> u64 {
        match self {
            Way::ToHost => 1,
            Way::ToBrowser => 2,
            Way::Shelf => 3,
            Way::Attach => 4,
        }
    }
}
fn seal_letter(
    way: Way,
    (board, grant, id): (BoardId, BoardId, ObjectId),
    sender: &DeviceKeys,
    recipient: &DevicePublic,
    body: Value,
) -> Result<Envelope, crypto::CryptoError> {
    let key = BoardKey::generate();
    let wrapped = crypto::wrap(&key, VERSION, grant, sender, recipient);
    let letter = Letter {
        domain: "mesophon-mail".into(),
        version: VERSION,
        board,
        grant,
        id,
        direction: way.word().into(),
        body,
    };
    let bytes = serde_json::to_vec(&letter).map_err(|_| crypto::CryptoError::BadCiphertext)?;
    let scope = RecordScope { board: grant, object: id, revision: way.revision() };
    let record = crypto::seal(&key, VERSION, scope, sender, &bytes)?;
    Ok(Envelope { id, wrapped, record })
}
fn open_letter(
    way: Way,
    (board, grant): (BoardId, BoardId),
    envelope: &Envelope,
    recipient: &DeviceKeys,
    sender: &DevicePublic,
) -> Result<Value, crypto::CryptoError> {
    if envelope.wrapped.epoch != VERSION || envelope.record.epoch != VERSION {
        return Err(crypto::CryptoError::BadCiphertext);
    }
    let key = crypto::unwrap(&envelope.wrapped, grant, recipient, sender)?;
    let scope = RecordScope { board: grant, object: envelope.id, revision: way.revision() };
    let bytes = crypto::open(&key, scope, &envelope.record, sender)?;
    let letter: Letter =
        serde_json::from_slice(&bytes).map_err(|_| crypto::CryptoError::BadCiphertext)?;
    if letter.domain != "mesophon-mail"
        || letter.version != VERSION
        || letter.board != board
        || letter.grant != grant
        || letter.id != envelope.id
        || letter.direction != way.word()
    {
        return Err(crypto::CryptoError::BadCiphertext);
    }
    Ok(letter.body)
}
/// A browser seals a ticket for its host, under a fresh id.
pub fn seal_mail(
    board: BoardId,
    grant: BoardId,
    browser: &DeviceKeys,
    host: &DevicePublic,
    body: Value,
) -> Result<Envelope, crypto::CryptoError> {
    seal_letter(Way::ToHost, (board, grant, ObjectId::random()), browser, host, body)
}
/// The host opens a browser's ticket; `browser` is the grant's device key.
pub fn open_mail(
    board: BoardId,
    grant: BoardId,
    envelope: &Envelope,
    host: &DeviceKeys,
    browser: &DevicePublic,
) -> Result<Value, crypto::CryptoError> {
    open_letter(Way::ToHost, (board, grant), envelope, host, browser)
}
/// The host answers one envelope; only the browser that sent it can read it.
pub fn seal_receipt(
    board: BoardId,
    grant: BoardId,
    id: ObjectId,
    host: &DeviceKeys,
    browser: &DevicePublic,
    body: Value,
) -> Result<Envelope, crypto::CryptoError> {
    seal_letter(Way::ToBrowser, (board, grant, id), host, browser, body)
}
/// A browser opens its host's receipt; `host` is the key it pinned at pairing.
pub fn open_receipt(
    board: BoardId,
    grant: BoardId,
    receipt: &Envelope,
    browser: &DeviceKeys,
    host: &DevicePublic,
) -> Result<Value, crypto::CryptoError> {
    open_letter(Way::ToBrowser, (board, grant), receipt, browser, host)
}
/// The slot a shelf item of one grant's takes (T-698), by what it holds:
/// `board`, or a ticket's `notes:<ulid>` or `transcript:<ulid>`. The same
/// name lands in the same slot across restarts, so the host replaces in
/// place what it left before; the relay reads no name back from it.
pub fn shelf_slot(grant: BoardId, name: &str) -> ObjectId {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(b"mesimon-shelf v1\0");
    h.update(grant.0);
    h.update(name.as_bytes());
    let digest = h.finalize();
    let mut id = [0u8; 16];
    id.copy_from_slice(&digest[..16]);
    ObjectId(id)
}
/// The host seals one shelf item for one paired browser (T-698).
pub fn seal_shelf(
    board: BoardId,
    grant: BoardId,
    slot: ObjectId,
    host: &DeviceKeys,
    browser: &DevicePublic,
    body: Value,
) -> Result<Envelope, crypto::CryptoError> {
    seal_letter(Way::Shelf, (board, grant, slot), host, browser, body)
}
/// A browser opens a shelf item; `host` is the key it pinned at pairing, so
/// the relay can serve an item late or not at all, never one of its own.
pub fn open_shelf(
    board: BoardId,
    grant: BoardId,
    item: &Envelope,
    browser: &DeviceKeys,
    host: &DevicePublic,
) -> Result<Value, crypto::CryptoError> {
    open_letter(Way::Shelf, (board, grant), item, browser, host)
}
/// The device an assistant is on one more board of its Mac (T-2072): the
/// key's seed, and the board and grant it was made for. The Mac makes it,
/// seals it and forgets the seed.
#[derive(Clone, PartialEq, Eq)]
pub struct AttachKey {
    pub seed: [u8; 32],
    pub board: BoardId,
    pub grant: BoardId,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AttachBody {
    v: u32,
    seed: String,
    board: BoardId,
    grant: BoardId,
}
/// The host seals a new board's device key to the device the same
/// assistant holds on `anchor_board`, under that board's grant: only the
/// holder of the anchor's key opens it, and only as this host's.
pub fn seal_attach(
    anchor_board: BoardId,
    anchor_grant: BoardId,
    host: &DeviceKeys,
    anchor: &DevicePublic,
    key: &AttachKey,
) -> Result<Envelope, crypto::CryptoError> {
    let body = AttachBody {
        v: VERSION,
        seed: crate::hex::encode(&key.seed),
        board: key.board,
        grant: key.grant,
    };
    let body = serde_json::to_value(body).map_err(|_| crypto::CryptoError::BadCiphertext)?;
    seal_letter(Way::Attach, (anchor_board, anchor_grant, ObjectId::random()), host, anchor, body)
}
/// The anchor's device opens what its host sealed for one more board;
/// `host` is the key it pinned at pairing.
pub fn open_attach(
    anchor_board: BoardId,
    anchor_grant: BoardId,
    envelope: &Envelope,
    anchor: &DeviceKeys,
    host: &DevicePublic,
) -> Result<AttachKey, crypto::CryptoError> {
    let body = open_letter(Way::Attach, (anchor_board, anchor_grant), envelope, anchor, host)?;
    let body: AttachBody =
        serde_json::from_value(body).map_err(|_| crypto::CryptoError::BadCiphertext)?;
    let seed = crate::hex::decode::<32>(&body.seed).ok_or(crypto::CryptoError::BadCiphertext)?;
    if body.v != VERSION {
        return Err(crypto::CryptoError::BadCiphertext);
    }
    Ok(AttachKey { seed, board: body.board, grant: body.grant })
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Welcome {
    pub host: DevicePublic,
    pub board: BoardId,
    pub grant: BoardId,
    pub connection: ObjectId,
    pub incarnation: ObjectId,
    pub wrapped: WrappedKey,
    pub hello: SealedRecord,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Plain {
    domain: String,
    version: u32,
    board: BoardId,
    incarnation: ObjectId,
    direction: String,
    body: Value,
}

pub struct Channel {
    key: BoardKey,
    board: BoardId,
    grant: BoardId,
    connection: ObjectId,
    incarnation: ObjectId,
    remote: DevicePublic,
    host: bool,
    sent: u64,
    received: u64,
}
impl Channel {
    pub fn host(
        board: BoardId,
        grant: BoardId,
        incarnation: ObjectId,
        remote: DevicePublic,
        keys: &DeviceKeys,
        ready: Value,
        connection: ObjectId,
    ) -> Result<(Self, Welcome), crypto::CryptoError> {
        let key = BoardKey::generate();
        let wrapped = crypto::wrap(&key, VERSION, grant, keys, &remote);
        let mut c = Self {
            key,
            board,
            grant,
            connection,
            incarnation,
            remote,
            host: true,
            sent: 0,
            received: 0,
        };
        let hello = c.seal(keys, ready)?;
        let welcome =
            Welcome { host: keys.public(), board, grant, connection, incarnation, wrapped, hello };
        Ok((c, welcome))
    }
    /// The caller must pin `welcome.host` against its pairing code or stored key.
    pub fn client(w: &Welcome, keys: &DeviceKeys) -> Result<(Self, Value), crypto::CryptoError> {
        let key = crypto::unwrap(&w.wrapped, w.grant, keys, &w.host)?;
        let mut c = Self {
            key,
            board: w.board,
            grant: w.grant,
            connection: w.connection,
            incarnation: w.incarnation,
            remote: w.host,
            host: false,
            sent: 0,
            received: 0,
        };
        let hello = c.open(&w.hello)?;
        Ok((c, hello))
    }
    pub fn seal(
        &mut self,
        keys: &DeviceKeys,
        body: Value,
    ) -> Result<SealedRecord, crypto::CryptoError> {
        let next = self.sent.checked_add(1).ok_or(crypto::CryptoError::BadCiphertext)?;
        let plain = Plain {
            domain: "mesophon-control".into(),
            version: VERSION,
            board: self.board,
            incarnation: self.incarnation,
            direction: if self.host { "host" } else { "browser" }.into(),
            body,
        };
        let bytes = serde_json::to_vec(&plain).map_err(|_| crypto::CryptoError::BadCiphertext)?;
        let record = crypto::seal(
            &self.key,
            VERSION,
            RecordScope { board: self.grant, object: self.connection, revision: next },
            keys,
            &bytes,
        )?;
        self.sent = next;
        Ok(record)
    }
    pub fn open(&mut self, record: &SealedRecord) -> Result<Value, crypto::CryptoError> {
        let next = self.received.checked_add(1).ok_or(crypto::CryptoError::BadCiphertext)?;
        if record.epoch != VERSION {
            return Err(crypto::CryptoError::BadCiphertext);
        }
        let bytes = crypto::open(
            &self.key,
            RecordScope { board: self.grant, object: self.connection, revision: next },
            record,
            &self.remote,
        )?;
        let p: Plain =
            serde_json::from_slice(&bytes).map_err(|_| crypto::CryptoError::BadCiphertext)?;
        if p.domain != "mesophon-control"
            || p.version != VERSION
            || p.board != self.board
            || p.incarnation != self.incarnation
            || p.direction != if self.host { "browser" } else { "host" }
        {
            return Err(crypto::CryptoError::BadCiphertext);
        }
        self.received = next;
        Ok(p.body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The host hears its lapse (T-522) on a frame every host already
    /// parses: an `Error`, which a host from before drops unread.
    #[test]
    fn the_lapsed_word_rides_an_error_frame() {
        let text = serde_json::to_string(&Wire::Error { code: LAPSED.into() }).unwrap();
        assert_eq!(text, r#"{"kind":"error","code":"lapsed"}"#);
        assert!(matches!(serde_json::from_str(&text), Ok(Wire::Error { code }) if code == LAPSED));
    }
    /// The relay's answer names what it serves (T-1665, Astra M2): absent,
    /// as an older relay sends it, it reads as none said and writes as the
    /// bare frame; and a host from before, whose `published` was a unit,
    /// takes the frame with the list in it all the same.
    #[test]
    fn published_carries_what_the_relay_serves_and_an_older_host_reads_it() {
        let bare = r#"{"kind":"published"}"#;
        assert!(matches!(serde_json::from_str(bare), Ok(Wire::Published { devices: None })));
        assert_eq!(serde_json::to_string(&Wire::Published { devices: None }).unwrap(), bare);
        let d = DeviceKeys::generate().id();
        let text = serde_json::to_string(&Wire::Published { devices: Some(vec![d]) }).unwrap();
        assert_eq!(text, format!(r#"{{"kind":"published","devices":["{}"]}}"#, d.to_hex()));
        assert!(matches!(
            serde_json::from_str(&text),
            Ok(Wire::Published { devices: Some(v) }) if v == vec![d]
        ));
        // The frame as a host from before declared it.
        #[derive(Deserialize)]
        #[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
        enum Before {
            #[allow(dead_code)]
            Error {
                code: String,
            },
            Published,
        }
        assert!(matches!(serde_json::from_str(&text), Ok(Before::Published)));
    }
    #[test]
    fn web_push_is_opt_in_and_result_words_are_extensible() {
        use crate::wire::{Request, Response};
        let probe = Request::ControlPush;
        assert_eq!(probe.board(), None);
        assert_eq!(probe.word(), "control_push");
        assert_eq!(serde_json::to_string(&probe).unwrap(), r#"{"kind":"control_push"}"#);
        let answer = Response::ControlPush { version: 1 };
        assert_eq!(answer.word(), probe.word());
        assert_eq!(
            serde_json::to_string(&answer).unwrap(),
            r#"{"kind":"control_push","version":1}"#
        );
        let id = ObjectId::random();
        let board = BoardId::random();
        let device = DeviceKeys::from_seed([4; 32]).id();
        for wire in [
            Wire::PushGet { id, board },
            Wire::PushSet {
                id,
                board,
                grant: board,
                expected_revision: 1,
                endpoint: "opaque".into(),
                vapid_key_id: "key".into(),
                subscription_id: id,
                group: id,
            },
            Wire::PushHost {
                board,
                invites: vec![],
                devices: vec![device],
                team_board: None,
                hold: false,
                reader: 0,
                grants: vec![PushGrant { device, grant: board }],
            },
            Wire::PushClear { id, expected_revision: 1, group: id },
            Wire::PushClearAll { id, expected_revision: 2 },
            Wire::PushState {
                id,
                revision: 3,
                status: "future".into(),
                group: None,
                subscription_id: None,
            },
            Wire::PushResult { id, outcome: "future".into(), retry_after: Some(1) },
            Wire::PushSend {
                id,
                device,
                grant: board,
                subscription_id: id,
                body: "body".into(),
                topic: "digest".into(),
                urgency: "high".into(),
                ttl: 300,
            },
        ] {
            let value = serde_json::to_value(&wire).unwrap();
            let back: Wire = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(serde_json::to_value(back).unwrap(), value);
            for key in ["auth", "p256dh", "extra"] {
                let mut bad = value.clone();
                bad[key] = "secret".into();
                assert!(serde_json::from_value::<Wire>(bad).is_err());
            }
        }
    }

    /// A solo board's publish is the frame it was (T-1669): `hold` and
    /// `reader` are written only when they say something, and a held,
    /// team-read publish reads back whole.
    #[test]
    fn a_host_frame_writes_hold_and_reader_only_when_set() {
        let board = BoardId::random();
        let bare =
            format!(r#"{{"kind":"host","board":"{}","invites":[],"devices":[]}}"#, board.to_hex());
        let solo = Wire::Host {
            board,
            invites: Vec::new(),
            devices: Vec::new(),
            team_board: None,
            hold: false,
            reader: 0,
        };
        assert_eq!(serde_json::to_string(&solo).unwrap(), bare);
        assert!(matches!(
            serde_json::from_str(&bare),
            Ok(Wire::Host { hold: false, reader: 0, .. })
        ));
        let team = BoardId::random();
        let held = Wire::Host {
            board,
            invites: Vec::new(),
            devices: Vec::new(),
            team_board: Some(team),
            hold: true,
            reader: 3,
        };
        let text = serde_json::to_string(&held).unwrap();
        assert!(text.ends_with(r#""hold":true,"reader":3}"#), "{text}");
        assert!(matches!(
            serde_json::from_str(&text),
            Ok(Wire::Host { hold: true, reader: 3, team_board: Some(t), .. }) if t == team
        ));
    }
    /// The page spells the refusal word itself (T-852): it must be this one.
    #[test]
    fn the_page_reads_the_denied_word() {
        let page = include_str!("../../../web/mesophon/connection.js");
        assert!(page.contains(&format!("const DENIED = \"{DENIED}\";")));
    }
    /// A phone's largest picture piece (T-629), sealed and framed as the
    /// relay carries it, stays under the frame cap: base64 and then hex
    /// nearly triple it, which is what `PICTURE_CHUNK_BYTES` was cut for.
    #[test]
    fn a_maximum_file_piece_and_its_receipt_fit_the_sealed_control_channel() {
        use mesimon_core::mesophon::{Request, PICTURE_CHUNK_BYTES};
        let host = DeviceKeys::generate();
        let browser = DeviceKeys::generate();
        let (mut a, w) = Channel::host(
            BoardId::random(),
            BoardId::random(),
            ObjectId::random(),
            browser.public(),
            &host,
            serde_json::json!({}),
            ObjectId::random(),
        )
        .unwrap();
        let (mut b, _) = Channel::client(&w, &browser).unwrap();
        let request = Request::Upload {
            restart: None,
            file: Some("\"".repeat(255)),
            ticket: Some("01JZZZZZZZZZZZZZZZZZZZZZZZ".into()),
            upload: Some("01JZZZZZZZZZZZZZZZZZZZZZZZ".into()),
            offset: 9 * 1024 * 1024,
            data: format!("{}=", "A".repeat(PICTURE_CHUNK_BYTES.div_ceil(3) * 4 - 1)),
            complete: true,
        };
        let command = serde_json::json!({
            "incarnation": "f".repeat(64), "id": 9_007_199_254_740_000u64, "request": request,
        });
        let record = b.seal(&browser, command.clone()).unwrap();
        assert_eq!(a.open(&record).unwrap(), command);
        let reply = serde_json::json!({"result":"uploaded","upload":"01JZZZZZZZZZZZZZZZZZZZZZZZ"});
        let ack = a.seal(&host, reply.clone()).unwrap();
        assert_eq!(b.open(&ack).unwrap(), reply);
        let frame = Wire::Packet { peer: "p".repeat(64), record };
        let bytes = serde_json::to_vec(&frame).unwrap().len();
        assert!(bytes < MAX_BYTES - 16 * 1024, "{bytes} bytes");
    }
    #[test]
    fn connection_binds_identity_scope_direction_and_sequence() {
        let host = DeviceKeys::generate();
        let browser = DeviceKeys::generate();
        let (mut a, w) = Channel::host(
            BoardId::random(),
            BoardId::random(),
            ObjectId::random(),
            browser.public(),
            &host,
            serde_json::json!({"ready":true}),
            ObjectId::random(),
        )
        .unwrap();
        let (mut b, ready) = Channel::client(&w, &browser).unwrap();
        assert_eq!(ready["ready"], true);
        let packet = b.seal(&browser, serde_json::json!({"prompt":"canary"})).unwrap();
        assert!(!serde_json::to_string(&packet).unwrap().contains("canary"));
        assert!(b.open(&packet).is_err());
        assert_eq!(a.open(&packet).unwrap()["prompt"], "canary");
        assert!(a.open(&packet).is_err());
        assert!(Channel::client(&w, &DeviceKeys::generate()).is_err());
        let mut wrong = w.clone();
        wrong.board = BoardId::random();
        assert!(Channel::client(&wrong, &browser).is_err());
        let mut wrong = w.clone();
        wrong.incarnation = ObjectId::random();
        assert!(Channel::client(&wrong, &browser).is_err());
        let (_, other) = Channel::host(
            w.board,
            w.grant,
            w.incarnation,
            browser.public(),
            &host,
            Value::Null,
            ObjectId::random(),
        )
        .unwrap();
        let (mut other, _) = Channel::client(&other, &browser).unwrap();
        assert!(other.open(&a.seal(&host, Value::Null).unwrap()).is_err());
    }

    /// The mailbox's letters (T-497): only the host opens a ticket, only the
    /// sending browser opens its receipt, each only for its board and grant,
    /// and neither opens as the other.
    #[test]
    fn letters_open_only_for_their_reader_board_grant_and_direction() {
        let host = DeviceKeys::generate();
        let browser = DeviceKeys::generate();
        let stranger = DeviceKeys::generate();
        let (board, grant) = (BoardId::random(), BoardId::random());
        let body = serde_json::json!({"title": "letter-canary"});
        let mail = seal_mail(board, grant, &browser, &host.public(), body.clone()).unwrap();
        assert!(!serde_json::to_string(&mail).unwrap().contains("letter-canary"));
        assert_eq!(open_mail(board, grant, &mail, &host, &browser.public()).unwrap(), body);
        assert!(open_mail(board, grant, &mail, &stranger, &browser.public()).is_err());
        assert!(open_mail(board, grant, &mail, &host, &stranger.public()).is_err());
        assert!(open_mail(BoardId::random(), grant, &mail, &host, &browser.public()).is_err());
        assert!(open_mail(board, BoardId::random(), &mail, &host, &browser.public()).is_err());
        let mut moved = mail.clone();
        moved.id = ObjectId::random();
        assert!(open_mail(board, grant, &moved, &host, &browser.public()).is_err());

        let answer = serde_json::json!({"result": "created", "key": "T-1"});
        let receipt =
            seal_receipt(board, grant, mail.id, &host, &browser.public(), answer.clone()).unwrap();
        assert_eq!(receipt.id, mail.id);
        assert_eq!(open_receipt(board, grant, &receipt, &browser, &host.public()).unwrap(), answer);
        assert!(open_receipt(board, grant, &receipt, &stranger, &host.public()).is_err());
        // A relay cannot answer for the host, nor turn one letter into the other.
        let forged =
            seal_receipt(board, grant, mail.id, &stranger, &browser.public(), answer).unwrap();
        assert!(open_receipt(board, grant, &forged, &browser, &host.public()).is_err());
        let back = seal_letter(
            Way::ToHost,
            (board, grant, mail.id),
            &host,
            &browser.public(),
            Value::Null,
        )
        .unwrap();
        assert!(open_receipt(board, grant, &back, &browser, &host.public()).is_err());
        assert!(serde_json::to_vec(&mail).unwrap().len() < MAIL_BYTES);
    }

    /// The shelf (T-698): only the paired browser opens an item, only as
    /// its host sealed it, and a shelf item opens as neither a ticket nor a
    /// receipt, nor they as it. A full item fits its cap, and a frame.
    #[test]
    fn a_shelf_item_opens_only_for_its_browser_and_only_as_one() {
        let host = DeviceKeys::generate();
        let browser = DeviceKeys::generate();
        let stranger = DeviceKeys::generate();
        let (board, grant) = (BoardId::random(), BoardId::random());
        let slot = shelf_slot(grant, "board");
        assert_eq!(slot, shelf_slot(grant, "board"));
        assert_ne!(slot, shelf_slot(BoardId::random(), "board"));
        assert_ne!(slot, shelf_slot(grant, "notes:x"));
        let body = serde_json::json!({"title": "shelf-canary"});
        let item = seal_shelf(board, grant, slot, &host, &browser.public(), body.clone()).unwrap();
        assert_eq!(item.id, slot);
        assert!(!serde_json::to_string(&item).unwrap().contains("shelf-canary"));
        assert_eq!(open_shelf(board, grant, &item, &browser, &host.public()).unwrap(), body);
        assert!(open_shelf(board, grant, &item, &stranger, &host.public()).is_err());
        assert!(open_shelf(board, grant, &item, &browser, &stranger.public()).is_err());
        assert!(open_shelf(board, BoardId::random(), &item, &browser, &host.public()).is_err());
        assert!(open_receipt(board, grant, &item, &browser, &host.public()).is_err());
        let receipt =
            seal_receipt(board, grant, slot, &host, &browser.public(), body.clone()).unwrap();
        assert!(open_shelf(board, grant, &receipt, &browser, &host.public()).is_err());
        let mut moved = item.clone();
        moved.id = shelf_slot(grant, "notes:x");
        assert!(open_shelf(board, grant, &moved, &browser, &host.public()).is_err());

        let full = serde_json::json!({ "text": "x".repeat(SHELF_PLAIN_BYTES - 64) });
        let item = seal_shelf(board, grant, slot, &host, &browser.public(), full).unwrap();
        let bytes = serde_json::to_vec(&item).unwrap().len();
        assert!(bytes <= SHELF_BYTES, "{bytes}");
        let frame = Wire::Shelve {
            device: browser.id(),
            keep: vec![slot; SHELF_SLOTS],
            item: Some(Box::new(item)),
        };
        assert!(serde_json::to_vec(&frame).unwrap().len() < MAX_BYTES - 16 * 1024);
    }

    /// An attach (T-2072): only the anchor's device opens the new board's
    /// key, only as its own host sealed it, only for the anchor's board and
    /// grant, and it opens as no other letter, nor they as it. It fits its
    /// cap, and its frames read back.
    #[test]
    fn an_attach_opens_only_for_its_anchor_from_its_host_and_only_as_one() {
        let host = DeviceKeys::generate();
        let anchor = DeviceKeys::generate();
        let stranger = DeviceKeys::generate();
        let (board, grant) = (BoardId::random(), BoardId::random());
        let new = DeviceKeys::generate();
        let key =
            AttachKey { seed: *new.seed(), board: BoardId::random(), grant: BoardId::random() };
        let sealed = seal_attach(board, grant, &host, &anchor.public(), &key).unwrap();
        let text = serde_json::to_string(&sealed).unwrap();
        assert!(!text.contains(&crate::hex::encode(&key.seed)), "the seed is not on the wire");
        assert!(text.len() <= ATTACH_BYTES, "{}", text.len());
        let opened = open_attach(board, grant, &sealed, &anchor, &host.public()).unwrap();
        assert!(opened == key);
        assert_eq!(DeviceKeys::from_seed(opened.seed).id(), new.id());
        assert!(open_attach(board, grant, &sealed, &stranger, &host.public()).is_err());
        // Another Mac's key, or the relay's own, seals nothing that opens.
        assert!(open_attach(board, grant, &sealed, &anchor, &stranger.public()).is_err());
        let forged = seal_attach(board, grant, &stranger, &anchor.public(), &key).unwrap();
        assert!(open_attach(board, grant, &forged, &anchor, &host.public()).is_err());
        assert!(open_attach(BoardId::random(), grant, &sealed, &anchor, &host.public()).is_err());
        assert!(open_attach(board, BoardId::random(), &sealed, &anchor, &host.public()).is_err());
        let mut moved = sealed.clone();
        moved.id = ObjectId::random();
        assert!(open_attach(board, grant, &moved, &anchor, &host.public()).is_err());
        // Not a shelf item, a receipt or a ticket, and none of them an attach.
        assert!(open_shelf(board, grant, &sealed, &anchor, &host.public()).is_err());
        assert!(open_receipt(board, grant, &sealed, &anchor, &host.public()).is_err());
        let shelf =
            seal_shelf(board, grant, sealed.id, &host, &anchor.public(), Value::Null).unwrap();
        assert!(open_attach(board, grant, &shelf, &anchor, &host.public()).is_err());
        // A body that is not a key is no attach.
        let other = seal_letter(
            Way::Attach,
            (board, grant, ObjectId::random()),
            &host,
            &anchor.public(),
            serde_json::json!({"v": 1, "seed": "00", "board": board, "grant": grant}),
        )
        .unwrap();
        assert!(open_attach(board, grant, &other, &anchor, &host.public()).is_err());

        let switches = mesimon_core::assistant::Switches { notes: true, ..Default::default() };
        let frame = Wire::Attach {
            anchor_board: board,
            anchor_device: anchor.id(),
            public: new.public(),
            switches: serde_json::to_value(switches).unwrap(),
            envelope: Box::new(sealed),
        };
        let text = serde_json::to_string(&frame).unwrap();
        assert!(text.starts_with(r#"{"kind":"attach","#), "{text}");
        let Ok(Wire::Attach { anchor_device, switches: said, .. }) = serde_json::from_str(&text)
        else {
            panic!("{text}")
        };
        assert_eq!(anchor_device, anchor.id());
        assert_eq!(
            serde_json::from_value::<mesimon_core::assistant::Switches>(said).unwrap(),
            switches
        );
        let device = new.id();
        for (frame, kind) in [
            (Wire::Attached { device }, "attached"),
            (Wire::AttachRefused { device, code: attach::GONE.into() }, "attach_refused"),
            (Wire::Forget { devices: vec![device] }, "forget"),
            (Wire::Forgotten { devices: vec![device] }, "forgotten"),
        ] {
            let text = serde_json::to_string(&frame).unwrap();
            assert!(text.starts_with(&format!(r#"{{"kind":"{kind}","#)), "{text}");
            assert!(serde_json::from_str::<Wire>(&text).is_ok(), "{text}");
        }
    }

    /// T-1755: proposal decision requests and 48 KiB diff/sheet replies ride
    /// sealed `Wire::Packet` frames in both directions, staying well below
    /// `MAX_BYTES` with zero plaintext canary leakage on the relay wire.
    #[test]
    fn proposal_decisions_and_diff_pages_ride_opaque_bounded_packets() {
        let host_keys = DeviceKeys::generate();
        let browser_keys = DeviceKeys::generate();
        let (board, grant) = (BoardId::random(), BoardId::random());
        let (incarnation, conn) = (ObjectId::random(), ObjectId::random());
        let ready = serde_json::json!({
            "id": 0,
            "reply": {
                "result": "ready",
                "incarnation": incarnation.to_hex(),
                "next": 1,
                "features": ["proposal", "proposal_decisions_v1"]
            }
        });
        let (mut host_ch, welcome) = Channel::host(
            board,
            grant,
            incarnation,
            browser_keys.public(),
            &host_keys,
            ready,
            conn,
        )
        .unwrap();
        let (mut browser_ch, opened_ready) = Channel::client(&welcome, &browser_keys).unwrap();
        assert_eq!(opened_ready["reply"]["features"][1], "proposal_decisions_v1");

        let req_canary = "CANARY-APPLY-NOTE-9f21c8";
        let req_body = serde_json::json!({
            "incarnation": incarnation.to_hex(),
            "id": 1,
            "request": {
                "op": "apply_proposal",
                "ticket": "01TICKET",
                "hand": "01HAND",
                "revision": 2,
                "digest": "abcd1234abcd1234",
                "review_stamp": "ef012345ef012345",
                "keep": ["doc:board", "col:REVIEW:on_merged"],
                "note": req_canary,
                "operation": "00000000-0000-0000-0000-000000000007"
            }
        });
        let req_record = browser_ch.seal(&browser_keys, req_body.clone()).unwrap();
        let req_wire =
            serde_json::to_string(&Wire::Packet { peer: "p1".into(), record: req_record.clone() })
                .unwrap();
        assert!(req_wire.len() < MAX_BYTES, "req packet size {}", req_wire.len());
        assert!(!req_wire.contains(req_canary), "request note leaked in Wire::Packet");
        assert!(!req_wire.contains("apply_proposal"), "request op leaked in Wire::Packet");
        assert_eq!(host_ch.open(&req_record).unwrap(), req_body);

        let diff_canary = "CANARY-CROWN-DIFF-LINE-44b8";
        let big_rows: Vec<Value> = (0..300)
            .map(|i| serde_json::json!({"mark": "+", "line": i + 1, "text": format!("{diff_canary}-{i}-{}", "x".repeat(72))}))
            .collect();
        let reply_body = serde_json::json!({
            "id": 1,
            "reply": {
                "result": "proposal_diff",
                "ticket": "01TICKET",
                "hand": "01HAND",
                "revision": 2,
                "digest": "abcd1234abcd1234",
                "doc_rev": "0000000000000001",
                "key": "doc:board",
                "offset": 0,
                "total": 800,
                "rows": big_rows,
            }
        });
        assert!(serde_json::to_vec(&reply_body).unwrap().len() <= 48 * 1024);
        let reply_record = host_ch.seal(&host_keys, reply_body.clone()).unwrap();
        let reply_wire = serde_json::to_string(&Wire::Packet {
            peer: "p1".into(),
            record: reply_record.clone(),
        })
        .unwrap();
        assert!(reply_wire.len() < MAX_BYTES, "reply packet size {}", reply_wire.len());
        assert!(!reply_wire.contains(diff_canary), "diff row leaked in Wire::Packet");
        assert!(!reply_wire.contains("proposal_diff"), "reply result leaked in Wire::Packet");
        assert_eq!(browser_ch.open(&reply_record).unwrap(), reply_body);
    }
}
