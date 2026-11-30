//! Board-key cryptography (T-332).
//!
//! One random 256-bit key per board. It is wrapped to each member's X25519
//! key by someone who holds it, and every wrap is signed by the wrapper's
//! Ed25519 key so the relay cannot inject a key of its own. Records are sealed
//! with XChaCha20-Poly1305 under the board key: the 24-byte nonce is random, so
//! nothing has to count, and the associated data binds the ciphertext to its
//! board, object and revision so the relay cannot move a record elsewhere. The
//! author signs the sealed record; readers verify against the member list.
//!
//! Removing a member mints a new key at the next epoch and re-wraps it to the
//! members that remain. Old epochs stay readable to everyone who held them:
//! a new member gets every epoch, a removed one gets nothing new. Forward
//! secrecy is deliberately absent — a board is a shared document, and a person
//! who joins it must read what is already there.
use crate::hex;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, ZeroizeOnDrop};

/// Ciphertext cap per record. A note body is 32 KiB at most and a ticket's
/// scalars are a few hundred bytes, so this is headroom, not a target.
pub const MAX_RECORD_BYTES: usize = 256 * 1024;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CryptoError {
    #[error("signature did not verify")]
    BadSignature,
    #[error("ciphertext did not authenticate")]
    BadCiphertext,
    #[error("malformed key material")]
    BadKey,
    #[error("record exceeds {MAX_RECORD_BYTES} bytes")]
    TooLarge,
    #[error("wrapped key is for another recipient")]
    WrongRecipient,
    /// A seat artifact of a version this build does not sign or read.
    #[error("unsupported seat artifact version")]
    BadVersion,
    /// A revocation whose signer names itself: a device leaves a seat by
    /// another of the person's devices revoking it, never by its own word.
    #[error("a device cannot revoke itself")]
    SelfRevocation,
}

macro_rules! id16 {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(#[serde(with = "hex")] pub [u8; 16]);
        impl $name {
            pub fn random() -> Self {
                use rand::RngCore;
                let mut bytes = [0u8; 16];
                rand::rngs::OsRng.fill_bytes(&mut bytes);
                Self(bytes)
            }
            pub fn to_hex(self) -> String {
                hex::encode(&self.0)
            }
            pub fn parse(text: &str) -> Option<Self> {
                hex::decode::<16>(text.trim()).map(Self)
            }
        }
        impl std::fmt::Debug for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "{}({})", stringify!($name), self.to_hex())
            }
        }
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.to_hex())
            }
        }
    };
}

id16!(
    /// A device: the first 16 bytes of a hash over its signing key, so the
    /// relay cannot rename one device into another.
    DeviceId
);
id16!(
    /// A shared board. Minted by the relay; never derived from a repo path.
    BoardId
);
id16!(
    /// A shared object: a ticket, a note, the column list, a request thread.
    /// Tickets and notes reuse their ULID bytes, so the local id is the
    /// shared id and no mapping table exists.
    ObjectId
);
id16!(
    /// Idempotency key for one mutation. Retrying with the same id returns the
    /// original receipt; a different payload under the same id is refused.
    OperationId
);
id16!(
    /// A minted invite, by id. The secret that redeems it is never an id.
    InviteId
);

impl From<ulid::Ulid> for ObjectId {
    fn from(id: ulid::Ulid) -> Self {
        Self(id.to_bytes())
    }
}
impl From<ObjectId> for ulid::Ulid {
    fn from(id: ObjectId) -> Self {
        ulid::Ulid::from_bytes(id.0)
    }
}

/// A device's public half: what the relay stores and what members verify.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DevicePublic {
    /// Ed25519 verifying key.
    #[serde(with = "hex")]
    pub sign: [u8; 32],
    /// X25519 public key.
    #[serde(with = "hex")]
    pub kex: [u8; 32],
}

impl DevicePublic {
    pub fn id(&self) -> DeviceId {
        let mut h = Sha256::new();
        h.update(b"mesimon-team device v1\0");
        h.update(self.sign);
        let digest = h.finalize();
        let mut id = [0u8; 16];
        id.copy_from_slice(&digest[..16]);
        DeviceId(id)
    }
    /// The bytes an invite code commits to. Eight bytes of the id: a relay
    /// that wants to substitute an owner key must find a second preimage of
    /// a 64-bit prefix before the code is redeemed.
    pub fn hint(&self) -> [u8; 8] {
        let mut hint = [0u8; 8];
        hint.copy_from_slice(&self.id().0[..8]);
        hint
    }
    fn verifying(&self) -> Result<VerifyingKey, CryptoError> {
        VerifyingKey::from_bytes(&self.sign).map_err(|_| CryptoError::BadKey)
    }
    fn verify(&self, transcript: &[u8], signature: &[u8; 64]) -> Result<(), CryptoError> {
        self.verifying()?
            .verify(transcript, &Signature::from_bytes(signature))
            .map_err(|_| CryptoError::BadSignature)
    }
}

impl std::fmt::Debug for DevicePublic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "DevicePublic({})", self.id())
    }
}

/// A device's secret half. One 32-byte seed on disk (0600, in the state dir)
/// derives both keys, so there is one file to protect and one to lose.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct DeviceKeys {
    seed: [u8; 32],
    #[zeroize(skip)]
    sign: SigningKey,
    #[zeroize(skip)]
    kex: x25519_dalek::StaticSecret,
}

impl DeviceKeys {
    pub fn generate() -> Self {
        use rand::RngCore;
        let mut seed = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut seed);
        Self::from_seed(seed)
    }
    pub fn from_seed(seed: [u8; 32]) -> Self {
        let hk = Hkdf::<Sha256>::new(Some(b"mesimon-team device v1"), &seed);
        let mut sign = [0u8; 32];
        let mut kex = [0u8; 32];
        // A 32-byte output can never exceed HKDF's limit; expand cannot fail.
        let _ = hk.expand(b"sign", &mut sign);
        let _ = hk.expand(b"kex", &mut kex);
        let keys = Self {
            seed,
            sign: SigningKey::from_bytes(&sign),
            kex: x25519_dalek::StaticSecret::from(kex),
        };
        sign.zeroize();
        kex.zeroize();
        keys
    }
    pub fn seed(&self) -> &[u8; 32] {
        &self.seed
    }
    pub fn public(&self) -> DevicePublic {
        DevicePublic {
            sign: self.sign.verifying_key().to_bytes(),
            kex: x25519_dalek::PublicKey::from(&self.kex).to_bytes(),
        }
    }
    pub fn id(&self) -> DeviceId {
        self.public().id()
    }
    fn sign(&self, transcript: &[u8]) -> [u8; 64] {
        self.sign.sign(transcript).to_bytes()
    }
}

impl std::fmt::Debug for DeviceKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "DeviceKeys({})", self.id())
    }
}

/// The symmetric key every member of a board holds, one per epoch.
#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct BoardKey([u8; 32]);

impl BoardKey {
    pub fn generate() -> Self {
        use rand::RngCore;
        let mut key = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut key);
        Self(key)
    }
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }
    pub fn bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl std::fmt::Debug for BoardKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BoardKey([REDACTED])")
    }
}

/// A board key at one epoch, sealed to one member and signed by the member
/// who sealed it. Stored by the relay as an opaque row per (board, device,
/// epoch); the relay learns the epoch and the two device ids and nothing else.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WrappedKey {
    pub epoch: u32,
    pub recipient: DeviceId,
    pub sender: DeviceId,
    #[serde(with = "hex")]
    pub ephemeral: [u8; 32],
    #[serde(with = "hex")]
    pub nonce: [u8; 24],
    #[serde(with = "hex::vec")]
    pub ciphertext: Vec<u8>,
    #[serde(with = "hex")]
    pub signature: [u8; 64],
}

impl std::fmt::Debug for WrappedKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WrappedKey")
            .field("epoch", &self.epoch)
            .field("recipient", &self.recipient)
            .field("sender", &self.sender)
            .finish_non_exhaustive()
    }
}

/// The board key's wrap domain. A seat key wraps under its own
/// ([`SEAT_WRAP_DOMAIN`]), so a wrap of one can never open as the other.
const BOARD_WRAP_DOMAIN: &[u8] = b"mesimon-team wrap v1";

fn wrap_transcript_in(domain: &[u8], board: BoardId, w: &WrappedKey) -> Vec<u8> {
    let mut t = Transcript::new(domain);
    t.bytes(&board.0);
    t.u32(w.epoch);
    t.bytes(&w.recipient.0);
    t.bytes(&w.sender.0);
    t.bytes(&w.ephemeral);
    t.bytes(&w.nonce);
    t.bytes(&w.ciphertext);
    t.finish()
}

fn wrap_key(domain: &[u8], shared: &[u8; 32], board: BoardId, epoch: u32) -> Key {
    let mut salt = Vec::with_capacity(20);
    salt.extend_from_slice(&board.0);
    salt.extend_from_slice(&epoch.to_be_bytes());
    let hk = Hkdf::<Sha256>::new(Some(&salt), shared);
    let mut okm = [0u8; 32];
    let _ = hk.expand(domain, &mut okm);
    let key = *Key::from_slice(&okm);
    okm.zeroize();
    key
}

/// Seal `key` for `recipient`. `sender` must hold the key; the relay stores
/// the result and any member can check who produced it.
pub fn wrap(
    key: &BoardKey,
    epoch: u32,
    board: BoardId,
    sender: &DeviceKeys,
    recipient: &DevicePublic,
) -> WrappedKey {
    wrap_in(BOARD_WRAP_DOMAIN, key.bytes(), epoch, board, sender, recipient)
}

fn wrap_in(
    domain: &[u8],
    key: &[u8; 32],
    epoch: u32,
    board: BoardId,
    sender: &DeviceKeys,
    recipient: &DevicePublic,
) -> WrappedKey {
    use rand::RngCore;
    let ephemeral = x25519_dalek::EphemeralSecret::random_from_rng(rand::rngs::OsRng);
    let ephemeral_public = x25519_dalek::PublicKey::from(&ephemeral).to_bytes();
    let shared = ephemeral.diffie_hellman(&x25519_dalek::PublicKey::from(recipient.kex));
    let aead = XChaCha20Poly1305::new(&wrap_key(domain, shared.as_bytes(), board, epoch));
    let mut nonce = [0u8; 24];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let mut w = WrappedKey {
        epoch,
        recipient: recipient.id(),
        sender: sender.id(),
        ephemeral: ephemeral_public,
        nonce,
        ciphertext: Vec::new(),
        signature: [0u8; 64],
    };
    // AAD is the transcript minus the ciphertext, i.e. everything the
    // recipient knows before opening.
    let aad = wrap_transcript_in(domain, board, &w);
    w.ciphertext = aead
        .encrypt(XNonce::from_slice(&nonce), Payload { msg: key, aad: &aad })
        .unwrap_or_default();
    w.signature = sender.sign(&wrap_transcript_in(domain, board, &w));
    w
}

/// Open a wrapped key. `sender` is the public half of whoever the relay says
/// wrapped it, and must be a member whose signature the recipient trusts.
pub fn unwrap(
    w: &WrappedKey,
    board: BoardId,
    recipient: &DeviceKeys,
    sender: &DevicePublic,
) -> Result<BoardKey, CryptoError> {
    let mut bytes = unwrap_in(BOARD_WRAP_DOMAIN, w, board, recipient, sender)?;
    let key = BoardKey(bytes);
    bytes.zeroize();
    Ok(key)
}

fn unwrap_in(
    domain: &[u8],
    w: &WrappedKey,
    board: BoardId,
    recipient: &DeviceKeys,
    sender: &DevicePublic,
) -> Result<[u8; 32], CryptoError> {
    if w.recipient != recipient.id() {
        return Err(CryptoError::WrongRecipient);
    }
    if w.sender != sender.id() {
        return Err(CryptoError::BadSignature);
    }
    sender.verify(&wrap_transcript_in(domain, board, w), &w.signature)?;
    let shared = recipient.kex.diffie_hellman(&x25519_dalek::PublicKey::from(w.ephemeral));
    let aead = XChaCha20Poly1305::new(&wrap_key(domain, shared.as_bytes(), board, w.epoch));
    let stripped = WrappedKey { ciphertext: Vec::new(), ..w.clone() };
    let aad = wrap_transcript_in(domain, board, &stripped);
    let mut bytes = aead
        .decrypt(XNonce::from_slice(&w.nonce), Payload { msg: &w.ciphertext, aad: &aad })
        .map_err(|_| CryptoError::BadCiphertext)?;
    let key = <[u8; 32]>::try_from(bytes.as_slice()).map_err(|_| CryptoError::BadKey);
    bytes.zeroize();
    key
}

/// What a sealed record is bound to. The relay enforces the same three fields
/// on its side, so a record accepted for one object at one revision can never
/// be served as another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordScope {
    pub board: BoardId,
    pub object: ObjectId,
    pub revision: u64,
}

/// A record as the relay stores it: opaque bytes plus the epoch that unlocks
/// them and the author who signed them.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealedRecord {
    pub epoch: u32,
    pub author: DeviceId,
    #[serde(with = "hex")]
    pub nonce: [u8; 24],
    #[serde(with = "hex::vec")]
    pub ciphertext: Vec<u8>,
    #[serde(with = "hex")]
    pub signature: [u8; 64],
}

impl std::fmt::Debug for SealedRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SealedRecord")
            .field("epoch", &self.epoch)
            .field("author", &self.author)
            .field("byte_len", &self.ciphertext.len())
            .finish_non_exhaustive()
    }
}

fn record_transcript(scope: RecordScope, r: &SealedRecord) -> Vec<u8> {
    let mut t = Transcript::new(b"mesimon-team record v1");
    t.bytes(&scope.board.0);
    t.bytes(&scope.object.0);
    t.u64(scope.revision);
    t.u32(r.epoch);
    t.bytes(&r.author.0);
    t.bytes(&r.nonce);
    t.bytes(&r.ciphertext);
    t.finish()
}

/// Seal a plaintext record under the board key for `epoch`.
pub fn seal(
    key: &BoardKey,
    epoch: u32,
    scope: RecordScope,
    author: &DeviceKeys,
    plaintext: &[u8],
) -> Result<SealedRecord, CryptoError> {
    use rand::RngCore;
    if plaintext.len() + 16 > MAX_RECORD_BYTES {
        return Err(CryptoError::TooLarge);
    }
    let mut nonce = [0u8; 24];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let mut r = SealedRecord {
        epoch,
        author: author.id(),
        nonce,
        ciphertext: Vec::new(),
        signature: [0u8; 64],
    };
    let aad = record_transcript(scope, &r);
    let aead = XChaCha20Poly1305::new(Key::from_slice(key.bytes()));
    r.ciphertext = aead
        .encrypt(XNonce::from_slice(&nonce), Payload { msg: plaintext, aad: &aad })
        .map_err(|_| CryptoError::TooLarge)?;
    r.signature = author.sign(&record_transcript(scope, &r));
    Ok(r)
}

/// Open a sealed record. `author` is the public half of the member the
/// record names; the caller looks it up in the member list it trusts.
pub fn open(
    key: &BoardKey,
    scope: RecordScope,
    r: &SealedRecord,
    author: &DevicePublic,
) -> Result<Vec<u8>, CryptoError> {
    if r.ciphertext.len() > MAX_RECORD_BYTES {
        return Err(CryptoError::TooLarge);
    }
    if r.author != author.id() {
        return Err(CryptoError::BadSignature);
    }
    author.verify(&record_transcript(scope, r), &r.signature)?;
    let stripped = SealedRecord { ciphertext: Vec::new(), ..r.clone() };
    let aad = record_transcript(scope, &stripped);
    let aead = XChaCha20Poly1305::new(Key::from_slice(key.bytes()));
    aead.decrypt(XNonce::from_slice(&r.nonce), Payload { msg: &r.ciphertext, aad: &aad })
        .map_err(|_| CryptoError::BadCiphertext)
}

// ---- the seat: one person's computers on one board (T-1612) --------------

/// The most devices one seat holds at once: a person's computers, linked by
/// `LINK-` codes, co-owning one board.
pub const MAX_SEAT_DEVICES: usize = 3;
/// The most certificates and revocations a seat keeps in its history. A
/// directory past it is refused rather than grown without bound.
pub const MAX_SEAT_HISTORY: usize = 32;
/// The one version [`SeatCert`] and [`SeatRevocation`] are signed at.
pub const SEAT_ARTIFACT_VERSION: u32 = 2;

/// A co-owner certificate: an owner device (`issuer`) vouches that
/// `subject` is another of the same person's computers, a co-owner of
/// `board` from `issued_epoch`. Members trust a co-owner's records only
/// through a chain of these back to the board's genesis owner.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeatCert {
    pub version: u32,
    pub board: BoardId,
    pub issuer: DeviceId,
    pub subject: DevicePublic,
    pub issued_epoch: u32,
    /// Unix seconds.
    pub issued_at: u64,
    #[serde(with = "hex")]
    pub signature: [u8; 64],
}

impl std::fmt::Debug for SeatCert {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SeatCert")
            .field("board", &self.board)
            .field("issuer", &self.issuer)
            .field("subject", &self.subject.id())
            .field("issued_epoch", &self.issued_epoch)
            .finish_non_exhaustive()
    }
}

impl SeatCert {
    fn transcript(&self) -> Vec<u8> {
        let mut t = Transcript::new(b"mesimon-team seat-cert v2");
        t.u32(self.version);
        t.bytes(&self.board.0);
        t.bytes(&self.issuer.0);
        t.bytes(&self.subject.sign);
        t.bytes(&self.subject.kex);
        t.u32(self.issued_epoch);
        t.u64(self.issued_at);
        t.finish()
    }

    /// `issuer` certifies `subject` as a co-owner of `board`.
    pub fn sign(
        issuer: &DeviceKeys,
        board: BoardId,
        subject: DevicePublic,
        issued_epoch: u32,
        issued_at: u64,
    ) -> Self {
        let mut cert = Self {
            version: SEAT_ARTIFACT_VERSION,
            board,
            issuer: issuer.id(),
            subject,
            issued_epoch,
            issued_at,
            signature: [0u8; 64],
        };
        cert.signature = issuer.sign(&cert.transcript());
        cert
    }

    /// Check the certificate against the issuer's public half, which the
    /// caller found in a directory it already trusts.
    pub fn verify(&self, issuer: &DevicePublic) -> Result<(), CryptoError> {
        if self.version != SEAT_ARTIFACT_VERSION {
            return Err(CryptoError::BadVersion);
        }
        if issuer.id() != self.issuer {
            return Err(CryptoError::BadSignature);
        }
        issuer.verify(&self.transcript(), &self.signature)
    }
}

/// A co-owner's removal from a seat, signed by another device of the seat
/// (`by`, never `revoked` itself). `new_epoch` is the board epoch the
/// rotation that follows it mints, so a revoked device holds nothing past it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeatRevocation {
    pub version: u32,
    pub board: BoardId,
    pub revoked: DeviceId,
    pub by: DeviceId,
    pub new_epoch: u32,
    /// Unix seconds.
    pub revoked_at: u64,
    #[serde(with = "hex")]
    pub signature: [u8; 64],
}

impl std::fmt::Debug for SeatRevocation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SeatRevocation")
            .field("board", &self.board)
            .field("revoked", &self.revoked)
            .field("by", &self.by)
            .field("new_epoch", &self.new_epoch)
            .finish_non_exhaustive()
    }
}

impl SeatRevocation {
    fn transcript(&self) -> Vec<u8> {
        let mut t = Transcript::new(b"mesimon-team seat-revoke v2");
        t.u32(self.version);
        t.bytes(&self.board.0);
        t.bytes(&self.revoked.0);
        t.bytes(&self.by.0);
        t.u32(self.new_epoch);
        t.u64(self.revoked_at);
        t.finish()
    }

    pub fn sign(
        by: &DeviceKeys,
        board: BoardId,
        revoked: DeviceId,
        new_epoch: u32,
        revoked_at: u64,
    ) -> Result<Self, CryptoError> {
        if by.id() == revoked {
            return Err(CryptoError::SelfRevocation);
        }
        let mut revocation = Self {
            version: SEAT_ARTIFACT_VERSION,
            board,
            revoked,
            by: by.id(),
            new_epoch,
            revoked_at,
            signature: [0u8; 64],
        };
        revocation.signature = by.sign(&revocation.transcript());
        Ok(revocation)
    }

    pub fn verify(&self, by: &DevicePublic) -> Result<(), CryptoError> {
        if self.version != SEAT_ARTIFACT_VERSION {
            return Err(CryptoError::BadVersion);
        }
        if self.by == self.revoked {
            return Err(CryptoError::SelfRevocation);
        }
        if by.id() != self.by {
            return Err(CryptoError::BadSignature);
        }
        by.verify(&self.transcript(), &self.signature)
    }
}

/// The seat's own symmetric key, one per epoch, held by the seat's devices
/// alone: the board's teammates hold the board key and never this one.
///
/// The seat vault (`SEAT_VAULT_OBJECT`) is sealed under the board key at the
/// current epoch and carries, inside, [`wrap_seat_key`] wraps of every seat
/// key `0..=epoch` to each verified co-owner. Every other seat-plane object
/// (crown doc, hands, presence, control) is sealed directly under the seat
/// key at its epoch, with the same [`seal`] and [`open`] a board record uses.
#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct SeatKey([u8; 32]);

impl SeatKey {
    pub fn generate() -> Self {
        use rand::RngCore;
        let mut bytes = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut bytes);
        let key = Self(bytes);
        bytes.zeroize();
        key
    }
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }
    pub fn bytes(&self) -> &[u8; 32] {
        &self.0
    }
    /// The seat plane's records seal with the board record machinery; this
    /// is the key that machinery takes.
    pub fn as_record_key(&self) -> BoardKey {
        BoardKey(self.0)
    }
}

impl std::fmt::Debug for SeatKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SeatKey([REDACTED])")
    }
}

const SEAT_WRAP_DOMAIN: &[u8] = b"mesimon-team seat-wrap v1";

/// Seal a seat key for one co-owner device, as [`wrap`] seals a board key,
/// under the seat's own domain.
pub fn wrap_seat_key(
    key: &SeatKey,
    epoch: u32,
    board: BoardId,
    sender: &DeviceKeys,
    recipient: &DevicePublic,
) -> WrappedKey {
    wrap_in(SEAT_WRAP_DOMAIN, key.bytes(), epoch, board, sender, recipient)
}

pub fn unwrap_seat_key(
    w: &WrappedKey,
    board: BoardId,
    recipient: &DeviceKeys,
    sender: &DevicePublic,
) -> Result<SeatKey, CryptoError> {
    let mut bytes = unwrap_in(SEAT_WRAP_DOMAIN, w, board, recipient, sender)?;
    let key = SeatKey(bytes);
    bytes.zeroize();
    Ok(key)
}

/// The key that blinds a ticket's hands object id, so the relay cannot tell
/// which ticket a seat's hands belong to. Derived from the epoch-0 seat key
/// alone, so the id of a ticket's hands never moves with a rotation.
#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct SeatIdKey([u8; 32]);

impl std::fmt::Debug for SeatIdKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SeatIdKey([REDACTED])")
    }
}

pub fn derive_seat_id_key(seat_key_epoch_0: &SeatKey) -> SeatIdKey {
    let hk = Hkdf::<Sha256>::new(Some(b"mesimon-seat-obj-id v1"), seat_key_epoch_0.bytes());
    let mut okm = [0u8; 32];
    let _ = hk.expand(b"seat-hands", &mut okm);
    let key = SeatIdKey(okm);
    okm.zeroize();
    key
}

// ---- reserved object ids (16 bytes) ---------------------------------------
//
// An id whose first six bytes are zero is reserved: a ULID's first six are a
// millisecond timestamp, non-zero since the 1970s. Byte 6 names the plane.
// `mesimon_core::team` holds the fixed ids of each plane; the derived ones,
// which need a hash, are minted here.

/// Plane `0x00`: the board's own singletons (columns, board, members).
pub const PLANE_BOARD: u8 = 0x00;
/// Plane `0x01`: attachment chunks.
pub const PLANE_ATTACHMENT: u8 = 0x01;
/// Plane `0x02`: the tag vocabulary.
pub const PLANE_TAGS: u8 = 0x02;
/// Plane `0x03`: the seat's own objects, sealed under the seat key.
pub const PLANE_SEAT: u8 = 0x03;
/// Seat-plane kinds, byte 7.
pub const SEAT_KIND_VAULT: u8 = 0x00;
pub const SEAT_KIND_HANDS: u8 = 0x01;
pub const SEAT_KIND_PRESENCE: u8 = 0x02;
pub const SEAT_KIND_CROWN_DOC: u8 = 0x04;
pub const SEAT_KIND_CONTROL: u8 = 0x05;

impl ObjectId {
    /// The first six bytes are zero: never a ULID, one of the planes.
    pub fn is_reserved_namespace(&self) -> bool {
        self.0[..6] == [0; 6]
    }
    /// The plane byte of a reserved id; `None` for a ticket or a note.
    pub fn plane(&self) -> Option<u8> {
        self.is_reserved_namespace().then_some(self.0[6])
    }
    pub fn is_seat_plane(&self) -> bool {
        self.plane() == Some(PLANE_SEAT)
    }
    pub fn is_attachment_plane(&self) -> bool {
        self.plane() == Some(PLANE_ATTACHMENT)
    }

    /// One chunk of a note's attachment: `[0;6] 0x01 sha9`, where `sha9` is
    /// nine bytes of a hash over the note's author, the manifest's digest
    /// and the chunk's index, so two notes never share a chunk id.
    pub fn attachment_chunk(note_author: DeviceId, manifest_sha256: &[u8; 32], index: u16) -> Self {
        let mut h = Sha256::new();
        h.update(b"mesimon-att-chunk v2\0");
        h.update(note_author.0);
        h.update(manifest_sha256);
        h.update(index.to_be_bytes());
        let digest = h.finalize();
        let mut id = [0u8; 16];
        id[6] = PLANE_ATTACHMENT;
        id[7..].copy_from_slice(&digest[..9]);
        Self(id)
    }

    /// One ticket's hands in the seat plane: `[0;6] 0x03 0x01 hmac8`, blinded
    /// by the seat id key so the relay learns no ticket id.
    pub fn seat_hands(seat_id_key: &SeatIdKey, ticket: ulid::Ulid) -> Self {
        use hmac::{Hmac, Mac};
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&seat_id_key.0)
            .expect("HMAC accepts any key length");
        let mut t = Transcript::new(b"mesimon-team seat-hands v1");
        t.bytes(&ticket.to_bytes());
        mac.update(&t.finish());
        let tag = mac.finalize().into_bytes();
        let mut id = [0u8; 16];
        id[6] = PLANE_SEAT;
        id[7] = SEAT_KIND_HANDS;
        id[8..].copy_from_slice(&tag[..8]);
        Self(id)
    }

    /// One host's presence in the seat plane: `[0;6] 0x03 0x02 device8`.
    pub fn seat_presence(host: DeviceId) -> Self {
        let mut id = [0u8; 16];
        id[6] = PLANE_SEAT;
        id[7] = SEAT_KIND_PRESENCE;
        id[8..].copy_from_slice(&host.0[..8]);
        Self(id)
    }
}

/// Length-prefixed, domain-separated byte encoding for everything that is
/// signed or used as associated data. Two transcripts are equal only when
/// every field is.
pub(crate) struct Transcript(Vec<u8>);

impl Transcript {
    pub fn new(domain: &[u8]) -> Self {
        let mut t = Self(Vec::with_capacity(256));
        t.bytes(domain);
        t
    }
    pub fn bytes(&mut self, b: &[u8]) {
        self.0.extend_from_slice(&(b.len() as u64).to_be_bytes());
        self.0.extend_from_slice(b);
    }
    pub fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }
    pub fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }
    pub fn finish(self) -> Vec<u8> {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope() -> RecordScope {
        RecordScope { board: BoardId::random(), object: ObjectId::random(), revision: 3 }
    }

    #[test]
    fn seed_derives_the_same_keys_every_time() {
        let a = DeviceKeys::generate();
        let b = DeviceKeys::from_seed(*a.seed());
        assert_eq!(a.public(), b.public());
        assert_eq!(a.id(), b.id());
        assert_ne!(a.id(), DeviceKeys::generate().id());
    }

    #[test]
    fn a_record_opens_only_in_its_scope_with_its_key_and_author() {
        let key = BoardKey::generate();
        let author = DeviceKeys::generate();
        let other = DeviceKeys::generate();
        let s = scope();
        let sealed = seal(&key, 0, s, &author, b"hello board").unwrap();
        assert_eq!(open(&key, s, &sealed, &author.public()).unwrap(), b"hello board");

        let moved = RecordScope { revision: 4, ..s };
        assert_eq!(open(&key, moved, &sealed, &author.public()), Err(CryptoError::BadSignature));
        assert_eq!(
            open(&BoardKey::generate(), s, &sealed, &author.public()),
            Err(CryptoError::BadCiphertext)
        );
        assert_eq!(open(&key, s, &sealed, &other.public()), Err(CryptoError::BadSignature));

        let mut tampered = sealed.clone();
        tampered.ciphertext[0] ^= 1;
        assert_eq!(open(&key, s, &tampered, &author.public()), Err(CryptoError::BadSignature));
        let mut resigned = tampered.clone();
        resigned.author = other.id();
        resigned.signature = other.sign(&record_transcript(s, &resigned));
        assert_eq!(open(&key, s, &resigned, &other.public()), Err(CryptoError::BadCiphertext));
    }

    #[test]
    fn a_wrapped_key_opens_for_its_recipient_and_no_one_else() {
        let key = BoardKey::generate();
        let board = BoardId::random();
        let owner = DeviceKeys::generate();
        let member = DeviceKeys::generate();
        let stranger = DeviceKeys::generate();
        let w = wrap(&key, 2, board, &owner, &member.public());
        assert_eq!(w.epoch, 2);
        assert_eq!(unwrap(&w, board, &member, &owner.public()).unwrap(), key);
        assert_eq!(unwrap(&w, board, &stranger, &owner.public()), Err(CryptoError::WrongRecipient));
        assert_eq!(
            unwrap(&w, BoardId::random(), &member, &owner.public()),
            Err(CryptoError::BadSignature)
        );
        // A relay that relabels the sender cannot make the member trust it.
        assert_eq!(unwrap(&w, board, &member, &stranger.public()), Err(CryptoError::BadSignature));
        let mut forged = wrap(&BoardKey::generate(), 2, board, &stranger, &member.public());
        forged.sender = owner.id();
        assert_eq!(
            unwrap(&forged, board, &member, &owner.public()),
            Err(CryptoError::BadSignature)
        );
    }

    #[test]
    fn a_removed_member_cannot_read_the_next_epoch() {
        let owner = DeviceKeys::generate();
        let epoch0 = BoardKey::generate();
        let epoch1 = BoardKey::generate();
        let s = scope();
        let old = seal(&epoch0, 0, s, &owner, b"before").unwrap();
        let new = seal(&epoch1, 1, s, &owner, b"after").unwrap();
        // The removed member keeps epoch 0 and can read what it already saw.
        assert_eq!(open(&epoch0, s, &old, &owner.public()).unwrap(), b"before");
        // With only epoch 0 in hand the new record is noise.
        assert_eq!(open(&epoch0, s, &new, &owner.public()), Err(CryptoError::BadCiphertext));
        assert_eq!(open(&epoch1, s, &new, &owner.public()).unwrap(), b"after");
    }

    #[test]
    fn sizes_are_bounded() {
        let key = BoardKey::generate();
        let author = DeviceKeys::generate();
        let big = vec![0u8; MAX_RECORD_BYTES];
        assert_eq!(seal(&key, 0, scope(), &author, &big), Err(CryptoError::TooLarge));
        let fits = vec![0u8; MAX_RECORD_BYTES - 16];
        assert!(seal(&key, 0, scope(), &author, &fits).is_ok());
    }

    #[test]
    fn the_device_id_is_still_the_v1_hash_of_the_signing_key() {
        let keys = DeviceKeys::from_seed([9; 32]);
        let mut h = Sha256::new();
        h.update(b"mesimon-team device v1\0");
        h.update(keys.public().sign);
        assert_eq!(keys.id().0[..], h.finalize()[..16]);
    }

    #[test]
    fn a_seat_cert_verifies_against_its_issuer_alone() {
        let owner = DeviceKeys::generate();
        let laptop = DeviceKeys::generate();
        let stranger = DeviceKeys::generate();
        let board = BoardId::random();
        let cert = SeatCert::sign(&owner, board, laptop.public(), 4, 1_796_000_000);
        assert_eq!((cert.version, cert.issuer, cert.issued_epoch), (2, owner.id(), 4));
        assert_eq!(cert.verify(&owner.public()), Ok(()));
        assert_eq!(cert.verify(&stranger.public()), Err(CryptoError::BadSignature));
        // Every field is signed.
        let tampered = [
            SeatCert { board: BoardId::random(), ..cert.clone() },
            SeatCert { subject: stranger.public(), ..cert.clone() },
            SeatCert { issued_epoch: 5, ..cert.clone() },
            SeatCert { issued_at: 1, ..cert.clone() },
        ];
        for t in &tampered {
            assert_eq!(t.verify(&owner.public()), Err(CryptoError::BadSignature));
        }
        // A relabelled issuer is refused before any signature is checked.
        let relabelled = SeatCert { issuer: stranger.id(), ..cert.clone() };
        assert_eq!(relabelled.verify(&owner.public()), Err(CryptoError::BadSignature));
        let mut flipped = cert.clone();
        flipped.signature[0] ^= 1;
        assert_eq!(flipped.verify(&owner.public()), Err(CryptoError::BadSignature));
        let old = SeatCert { version: 1, ..cert.clone() };
        assert_eq!(old.verify(&owner.public()), Err(CryptoError::BadVersion));
        // The JSON carries hex, and round-trips.
        let text = serde_json::to_string(&cert).unwrap();
        assert!(text.contains(&format!("\"signature\":\"{}\"", hex::encode(&cert.signature))));
        assert_eq!(serde_json::from_str::<SeatCert>(&text).unwrap(), cert);
    }

    #[test]
    fn a_seat_revocation_is_never_its_own_and_binds_every_field() {
        let owner = DeviceKeys::generate();
        let laptop = DeviceKeys::generate();
        let board = BoardId::random();
        assert_eq!(
            SeatRevocation::sign(&laptop, board, laptop.id(), 3, 1).unwrap_err(),
            CryptoError::SelfRevocation
        );
        let r = SeatRevocation::sign(&owner, board, laptop.id(), 3, 1_796_000_000).unwrap();
        assert_eq!(r.verify(&owner.public()), Ok(()));
        assert_eq!(r.verify(&laptop.public()), Err(CryptoError::BadSignature));
        for t in [
            SeatRevocation { board: BoardId::random(), ..r.clone() },
            SeatRevocation { revoked: DeviceKeys::generate().id(), ..r.clone() },
            SeatRevocation { new_epoch: 2, ..r.clone() },
            SeatRevocation { revoked_at: 2, ..r.clone() },
        ] {
            assert_eq!(t.verify(&owner.public()), Err(CryptoError::BadSignature));
        }
        // A self-revocation a forger signed by hand is still refused.
        let mut own = SeatRevocation { revoked: owner.id(), ..r.clone() };
        own.signature = owner.sign(&own.transcript());
        assert_eq!(own.verify(&owner.public()), Err(CryptoError::SelfRevocation));
        // A cert's signature is no revocation's: the domains differ.
        let cert = SeatCert::sign(&owner, board, laptop.public(), 3, 1_796_000_000);
        let spliced = SeatRevocation { signature: cert.signature, ..r.clone() };
        assert_eq!(spliced.verify(&owner.public()), Err(CryptoError::BadSignature));
        let text = serde_json::to_string(&r).unwrap();
        assert_eq!(serde_json::from_str::<SeatRevocation>(&text).unwrap(), r);
    }

    #[test]
    fn a_seat_key_wrap_is_not_a_board_key_wrap() {
        let seat = SeatKey::generate();
        let board = BoardId::random();
        let owner = DeviceKeys::generate();
        let laptop = DeviceKeys::generate();
        let w = wrap_seat_key(&seat, 1, board, &owner, &laptop.public());
        assert_eq!(unwrap_seat_key(&w, board, &laptop, &owner.public()).unwrap(), seat);
        assert_eq!(
            unwrap_seat_key(&w, board, &DeviceKeys::generate(), &owner.public()),
            Err(CryptoError::WrongRecipient)
        );
        assert_eq!(
            unwrap_seat_key(&w, BoardId::random(), &laptop, &owner.public()),
            Err(CryptoError::BadSignature)
        );
        // Domain separation both ways: neither wrap opens as the other.
        assert_eq!(unwrap(&w, board, &laptop, &owner.public()), Err(CryptoError::BadSignature));
        let board_wrap = wrap(&BoardKey::generate(), 1, board, &owner, &laptop.public());
        assert_eq!(
            unwrap_seat_key(&board_wrap, board, &laptop, &owner.public()),
            Err(CryptoError::BadSignature)
        );
        assert_eq!(format!("{seat:?}"), "SeatKey([REDACTED])");
        // A seat-plane record seals under the seat key, not the board key.
        let s = RecordScope { board, object: ObjectId::seat_presence(owner.id()), revision: 1 };
        let sealed = seal(&seat.as_record_key(), 1, s, &owner, b"here").unwrap();
        assert_eq!(open(&seat.as_record_key(), s, &sealed, &owner.public()).unwrap(), b"here");
        assert_eq!(
            open(&BoardKey::generate(), s, &sealed, &owner.public()),
            Err(CryptoError::BadCiphertext)
        );
    }

    #[test]
    fn reserved_ids_name_their_plane_and_never_collide() {
        let seat = SeatKey::from_bytes([3; 32]);
        let id_key = derive_seat_id_key(&seat);
        assert_eq!(derive_seat_id_key(&SeatKey::from_bytes([3; 32])), id_key);
        assert_ne!(derive_seat_id_key(&SeatKey::from_bytes([4; 32])), id_key);
        assert_eq!(format!("{id_key:?}"), "SeatIdKey([REDACTED])");
        let author = DeviceKeys::from_seed([1; 32]).id();
        let manifest = [5u8; 32];
        let mut seen = std::collections::BTreeSet::new();
        for index in 0..64u16 {
            let id = ObjectId::attachment_chunk(author, &manifest, index);
            assert!(id.is_attachment_plane() && !id.is_seat_plane());
            assert_eq!(id.plane(), Some(PLANE_ATTACHMENT));
            assert!(seen.insert(id));
        }
        assert_ne!(
            ObjectId::attachment_chunk(DeviceKeys::from_seed([2; 32]).id(), &manifest, 0),
            ObjectId::attachment_chunk(author, &manifest, 0)
        );
        assert_ne!(
            ObjectId::attachment_chunk(author, &[6; 32], 0),
            ObjectId::attachment_chunk(author, &manifest, 0)
        );
        for _ in 0..64 {
            let ticket = ulid::Ulid::new();
            let hands = ObjectId::seat_hands(&id_key, ticket);
            assert!(hands.is_seat_plane() && !hands.is_attachment_plane());
            assert_eq!(hands.0[7], SEAT_KIND_HANDS);
            assert_eq!(hands, ObjectId::seat_hands(&id_key, ticket), "stable");
            // The relay learns no ticket id: none of its bytes are the ULID's.
            assert!(!hands.0[8..].windows(4).any(|w| ticket.to_bytes().windows(4).any(|u| u == w)));
            assert!(seen.insert(hands));
            assert!(!ObjectId::from(ticket).is_reserved_namespace());
            assert_eq!(ObjectId::from(ticket).plane(), None);
        }
        let host = DeviceKeys::from_seed([7; 32]).id();
        let presence = ObjectId::seat_presence(host);
        assert_eq!(presence.0[..8], [0, 0, 0, 0, 0, 0, PLANE_SEAT, SEAT_KIND_PRESENCE]);
        assert_eq!(presence.0[8..], host.0[..8]);
        assert!(seen.insert(presence));
    }

    /// Core carries the seat's artifacts as hex mirrors it cannot check;
    /// each mirror is the artifact's own JSON, both ways, and core's
    /// reserved ids are the planes this crate's predicates read.
    #[test]
    fn core_mirrors_the_seat_artifacts_and_the_reserved_ids() {
        use mesimon_core::team as core;
        let owner = DeviceKeys::generate();
        let laptop = DeviceKeys::generate();
        let board = BoardId::random();
        let cert = SeatCert::sign(&owner, board, laptop.public(), 1, 1_796_000_000);
        let mirror: core::SharedSeatCert =
            serde_json::from_value(serde_json::to_value(&cert).unwrap()).unwrap();
        assert_eq!(mirror.signature, hex::encode(&cert.signature));
        let back: SeatCert =
            serde_json::from_value(serde_json::to_value(&mirror).unwrap()).unwrap();
        assert_eq!(back.verify(&owner.public()), Ok(()));
        let r = SeatRevocation::sign(&owner, board, laptop.id(), 2, 1_796_000_001).unwrap();
        let mirror: core::SharedSeatRevocation =
            serde_json::from_value(serde_json::to_value(&r).unwrap()).unwrap();
        let back: SeatRevocation =
            serde_json::from_value(serde_json::to_value(&mirror).unwrap()).unwrap();
        assert_eq!(back, r);
        let w = wrap_seat_key(&SeatKey::generate(), 0, board, &owner, &laptop.public());
        let mirror: core::SharedWrappedKey =
            serde_json::from_value(serde_json::to_value(&w).unwrap()).unwrap();
        let back: WrappedKey =
            serde_json::from_value(serde_json::to_value(&mirror).unwrap()).unwrap();
        assert_eq!(back, w);

        for (id, plane) in [
            (core::COLUMNS_OBJECT, PLANE_BOARD),
            (core::BOARD_OBJECT, PLANE_BOARD),
            (core::MEMBERS_OBJECT, PLANE_BOARD),
            (core::TAGS_OBJECT, PLANE_TAGS),
            (core::SEAT_VAULT_OBJECT, PLANE_SEAT),
            (core::SEAT_CROWN_DOC_OBJECT, PLANE_SEAT),
            (core::SEAT_CONTROL_OBJECT, PLANE_SEAT),
        ] {
            assert_eq!(ObjectId(id).plane(), Some(plane));
            assert_eq!(core::plane_of(&id), Some(plane));
        }
        assert_eq!(core::SEAT_VAULT_OBJECT[7], SEAT_KIND_VAULT);
        assert_eq!(core::SEAT_CROWN_DOC_OBJECT[7], SEAT_KIND_CROWN_DOC);
        assert_eq!(core::SEAT_CONTROL_OBJECT[7], SEAT_KIND_CONTROL);
        assert_eq!(
            (core::PLANE_BOARD, core::PLANE_ATTACHMENT, core::PLANE_TAGS, core::PLANE_SEAT),
            (PLANE_BOARD, PLANE_ATTACHMENT, PLANE_TAGS, PLANE_SEAT)
        );
        let host = owner.id();
        assert_eq!(ObjectId::seat_presence(host).0, core::seat_presence_object(host.0));
    }

    #[test]
    fn ids_and_keys_serialize_as_hex_and_redact_secrets() {
        let id = ObjectId::from(ulid::Ulid::new());
        let text = serde_json::to_string(&id).unwrap();
        assert_eq!(text.len(), 34);
        assert_eq!(serde_json::from_str::<ObjectId>(&text).unwrap(), id);
        assert_eq!(format!("{:?}", BoardKey::generate()), "BoardKey([REDACTED])");
        let keys = DeviceKeys::generate();
        assert!(!format!("{keys:?}").contains(&hex::encode(keys.seed())));
    }
}
