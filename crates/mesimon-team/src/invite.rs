//! The invite code (T-334 reads it on screen, T-335 types it in).
//!
//! `XXXX-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX`: 20 bytes in Crockford base32.
//! Twelve bytes are a one-time secret; eight bytes commit to the owner's
//! device id. The code travels out of band (a chat message, a call), which is
//! exactly the channel a fingerprint ceremony would need — so the ceremony is
//! free. The joiner checks the owner's key against the hint; the owner checks
//! the joiner's key against a proof. A relay in the middle can do neither.
//!
//! v2 (T-1627): no byte of the secret crosses the wire. Two keys derive from
//! it by HKDF-SHA256: `claim_id`, which a join sends and the relay knows only
//! by hash, and `mac_key`, which keys the joiner's proof and never leaves the
//! two ends. A relay that saw the claim id still cannot forge a proof.
use crate::crypto::{DevicePublic, Transcript};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, ZeroizeOnDrop};

/// Crockford base32: the letters an invite or a link code is typed in.
pub(crate) const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Twenty bytes as 32 letters in groups of four, dash between groups.
pub(crate) fn encode_groups(bytes: &[u8; 20], out: &mut String) {
    let mut acc: u32 = 0;
    let mut bits = 0;
    let mut written = 0;
    for &byte in bytes {
        acc = (acc << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            if written > 0 && written % 4 == 0 {
                out.push('-');
            }
            out.push(ALPHABET[((acc >> bits) & 31) as usize] as char);
            written += 1;
        }
    }
}

/// The twenty bytes of exactly 32 letters, lenient on what people type:
/// case, dashes, spaces, and the Crockford look-alikes (`O`→`0`, `I`/`L`→`1`).
pub(crate) fn decode_groups(text: &str) -> Option<[u8; 20]> {
    let mut acc: u32 = 0;
    let mut bits = 0;
    let mut bytes = Vec::with_capacity(20);
    let mut count = 0;
    for c in text.chars() {
        if c == '-' || c.is_whitespace() {
            continue;
        }
        let c = match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        };
        // A typo past the first letters leaves secret bytes decoded: wiped too.
        let Some(value) = ALPHABET.iter().position(|a| *a as char == c) else {
            bytes.zeroize();
            return None;
        };
        acc = (acc << 5) | value as u32;
        bits += 5;
        count += 1;
        if bits >= 8 {
            bits -= 8;
            bytes.push(((acc >> bits) & 0xff) as u8);
        }
    }
    let out = <[u8; 20]>::try_from(bytes.as_slice()).ok().filter(|_| count == 32);
    bytes.zeroize();
    out
}

/// The relay computes this over a redeemed claim id to find the invite.
pub fn hash_secret(claim_id: &[u8; 12]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"mesimon-team invite-id-hash v2\0");
    h.update(claim_id);
    h.finalize().into()
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum InviteError {
    #[error("an invite code is 32 letters and digits, in groups of four")]
    Malformed,
}

#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct InviteCode {
    secret: [u8; 12],
    #[zeroize(skip)]
    owner_hint: [u8; 8],
    claim_id: [u8; 12],
    mac_key: [u8; 32],
}

impl InviteCode {
    /// Mint a code for a board whose owner key is `owner`.
    pub fn mint(owner: &DevicePublic) -> Self {
        use rand::RngCore;
        let mut secret = [0u8; 12];
        rand::rngs::OsRng.fill_bytes(&mut secret);
        let code = Self::from_parts(secret, owner.hint());
        secret.zeroize();
        code
    }

    fn from_parts(secret: [u8; 12], owner_hint: [u8; 8]) -> Self {
        let hk = Hkdf::<Sha256>::new(Some(b"mesimon-team invite v2"), &secret);
        let mut code = Self { secret, owner_hint, claim_id: [0; 12], mac_key: [0; 32] };
        // Outputs this short never exceed HKDF's limit; expand cannot fail.
        let _ = hk.expand(b"invite-id", &mut code.claim_id);
        let _ = hk.expand(b"invite-mac", &mut code.mac_key);
        code
    }

    /// What the relay stores: it can recognise the claim id without holding it.
    pub fn secret_hash(&self) -> [u8; 32] {
        hash_secret(&self.claim_id)
    }

    /// Legacy name for the derived claim ID sent by a join.
    pub fn secret(&self) -> &[u8; 12] {
        self.claim_id()
    }

    /// The same claim id by its v2 name.
    pub fn claim_id(&self) -> &[u8; 12] {
        &self.claim_id
    }

    /// Does the key the relay handed the joiner match what the owner typed
    /// into the code?
    pub fn names_owner(&self, owner: &DevicePublic) -> bool {
        self.owner_hint == owner.hint()
    }

    /// The joiner's proof that whoever redeemed the secret holds `joiner`.
    /// The owner, who minted the secret, recomputes it before wrapping a key.
    pub fn proof(&self, joiner: &DevicePublic) -> [u8; 32] {
        self.claim_mac(joiner).finalize().into_bytes().into()
    }

    /// Check the endpoint proof without a timing-dependent byte comparison.
    pub fn verifies_proof(&self, joiner: &DevicePublic, proof: &[u8]) -> bool {
        self.claim_mac(joiner).verify_slice(proof).is_ok()
    }

    fn claim_mac(&self, joiner: &DevicePublic) -> Hmac<Sha256> {
        // HMAC accepts any key length: the 32-byte key never fails.
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&self.mac_key)
            .unwrap_or_else(|_| unreachable!("hmac takes a 32-byte key"));
        let mut t = Transcript::new(b"mesimon-team invite-claim v2");
        t.bytes(&joiner.sign);
        t.bytes(&joiner.kex);
        mac.update(&t.finish());
        mac
    }

    pub fn encode(&self) -> String {
        let mut bytes = [0u8; 20];
        bytes[..12].copy_from_slice(&self.secret);
        bytes[12..].copy_from_slice(&self.owner_hint);
        let mut out = String::with_capacity(39);
        encode_groups(&bytes, &mut out);
        out
    }

    /// Lenient on what people type: case, dashes, spaces, and the Crockford
    /// look-alikes (`O`→`0`, `I`/`L`→`1`) are all accepted.
    pub fn parse(text: &str) -> Result<Self, InviteError> {
        let mut bytes = decode_groups(text).ok_or(InviteError::Malformed)?;
        let mut secret = [0u8; 12];
        let mut owner_hint = [0u8; 8];
        secret.copy_from_slice(&bytes[..12]);
        owner_hint.copy_from_slice(&bytes[12..]);
        bytes.zeroize();
        let code = Self::from_parts(secret, owner_hint);
        secret.zeroize();
        Ok(code)
    }
}

impl std::fmt::Debug for InviteCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("InviteCode([REDACTED])")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::DeviceKeys;

    #[test]
    fn a_code_round_trips_through_what_a_person_types() {
        let owner = DeviceKeys::generate().public();
        let code = InviteCode::mint(&owner);
        let text = code.encode();
        assert_eq!(text.len(), 39);
        assert_eq!(text.split('-').count(), 8);
        assert!(text.chars().all(|c| c == '-' || ALPHABET.contains(&(c as u8))));
        assert_eq!(InviteCode::parse(&text).unwrap(), code);
        let sloppy = format!("  {} ", text.to_lowercase().replace('-', " "));
        assert_eq!(InviteCode::parse(&sloppy).unwrap(), code);
        assert_eq!(InviteCode::parse(&text[..38]), Err(InviteError::Malformed));
        assert_eq!(InviteCode::parse("not a code at all!"), Err(InviteError::Malformed));
    }

    #[test]
    fn the_code_names_its_owner_and_the_proof_names_the_joiner() {
        let owner = DeviceKeys::generate().public();
        let impostor = DeviceKeys::generate().public();
        let joiner = DeviceKeys::generate().public();
        let code = InviteCode::mint(&owner);
        assert!(code.names_owner(&owner));
        assert!(!code.names_owner(&impostor));
        let proof = code.proof(&joiner);
        assert_eq!(InviteCode::parse(&code.encode()).unwrap().proof(&joiner), proof);
        assert_ne!(code.proof(&impostor), proof);
        assert!(code.verifies_proof(&joiner, &proof));
        assert!(!code.verifies_proof(&impostor, &proof));
        assert!(!code.verifies_proof(&joiner, &[0; 32]));
        assert_ne!(InviteCode::mint(&owner).proof(&joiner), proof);
        assert_ne!(code.secret_hash(), InviteCode::mint(&owner).secret_hash());
        assert_eq!(format!("{code:?}"), "InviteCode([REDACTED])");
    }

    /// FABLE-H1: what the relay sees of a join (the claim id) neither is the
    /// secret nor keys the proof, so a relay that saw it cannot forge a
    /// joiner's proof for keys of its own.
    #[test]
    fn the_claim_id_on_the_wire_forges_no_proof() {
        let owner = DeviceKeys::generate().public();
        let joiner = DeviceKeys::generate().public();
        let relay = DeviceKeys::generate().public();
        let code = InviteCode::mint(&owner);
        assert_ne!(code.secret(), &code.secret, "the wire carries a derived id");
        assert_eq!(code.secret(), code.claim_id());
        assert_eq!(code.secret_hash(), hash_secret(code.claim_id()));
        // A relay that keys the proof with what it saw: refused.
        let mut forged = <Hmac<Sha256> as Mac>::new_from_slice(code.secret()).unwrap();
        let mut t = Transcript::new(b"mesimon-team invite-claim v2");
        t.bytes(&relay.sign);
        t.bytes(&relay.kex);
        forged.update(&t.finish());
        let forged: [u8; 32] = forged.finalize().into_bytes().into();
        assert!(!code.verifies_proof(&relay, &forged));
        // The v1 construction over the claim id: refused too.
        let mut v1 = <Hmac<Sha256> as Mac>::new_from_slice(code.secret()).unwrap();
        let mut t = Transcript::new(b"mesimon-team join v1");
        t.bytes(&relay.sign);
        t.bytes(&relay.kex);
        v1.update(&t.finish());
        let v1: [u8; 32] = v1.finalize().into_bytes().into();
        assert!(!code.verifies_proof(&relay, &v1));
        assert!(code.verifies_proof(&joiner, &code.proof(&joiner)));
    }
}
