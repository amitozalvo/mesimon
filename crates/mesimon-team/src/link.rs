//! The link code (T-1612): "Link my computer", one person adding another of
//! their own computers to a board's seat.
//!
//! `LINK-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX`: a 160-bit secret in
//! Crockford base32, read off one screen and typed into the other. No byte
//! of the secret crosses the wire. Three keys derive from it:
//!
//! - `claim_id` names the pending link to the relay. The granter registers
//!   only its hash ([`LinkCode::claim_id_hash`]); the claimer sends the id
//!   itself, which the relay hashes to find the link.
//! - `mac_key` authenticates both ends: the granter's tag binds the board and
//!   its own keys ([`LinkCode::granter_tag`]), the claimer's proof binds its
//!   keys ([`LinkCode::claimer_proof`]). A relay that holds `claim_id` can
//!   forge neither.
//! - `sas_key` gives both screens the same six characters
//!   ([`LinkCode::sas_code`]) over the board and both devices' keys, for the
//!   person to compare before the granter confirms.
//!
//! A `LINK-` code is never an invite code: the prefix is required, and an
//! invite code's parser refuses one (`L`, `I`, `N`, `K` push it past 32).
use crate::crypto::{BoardId, DevicePublic, Transcript};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, ZeroizeOnDrop};

const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const PREFIX: &str = "LINK";

/// How long a minted link code stays claimable.
pub const LINK_TTL_SECS: u64 = 600;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum LinkError {
    #[error("a link code is LINK and 32 letters and digits, in groups of four")]
    Malformed,
}

/// The secret and what it derives. Debug never prints any of it.
#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct LinkCode {
    secret: [u8; 20],
    claim_id: [u8; 32],
    mac_key: [u8; 32],
    sas_key: [u8; 32],
}

impl LinkCode {
    /// A fresh code from the OS random source.
    pub fn mint() -> Self {
        use rand::RngCore;
        let mut secret = [0u8; 20];
        rand::rngs::OsRng.fill_bytes(&mut secret);
        let code = Self::from_secret(secret);
        secret.zeroize();
        code
    }

    pub fn from_secret(mut secret: [u8; 20]) -> Self {
        let hk = Hkdf::<Sha256>::new(Some(b"mesimon-team link v2"), &secret);
        let mut code = Self { secret, claim_id: [0; 32], mac_key: [0; 32], sas_key: [0; 32] };
        // 32-byte outputs never exceed HKDF's limit; expand cannot fail.
        let _ = hk.expand(b"link-id", &mut code.claim_id);
        let _ = hk.expand(b"link-mac", &mut code.mac_key);
        let _ = hk.expand(b"link-sas", &mut code.sas_key);
        secret.zeroize();
        code
    }

    /// What the claimer sends: the relay hashes it to find the link.
    pub fn claim_id(&self) -> &[u8; 32] {
        &self.claim_id
    }

    /// What the granter registers: the relay can recognise `claim_id`
    /// without being able to claim before the person types it.
    pub fn claim_id_hash(&self) -> [u8; 32] {
        hash_claim_id(&self.claim_id)
    }

    /// The granter's tag over the board and its own keys: the claimer checks
    /// it before trusting the board key the granter's device wraps to it.
    pub fn granter_tag(&self, board: BoardId, granter: &DevicePublic) -> [u8; 32] {
        self.mac(&grant_transcript(board, granter)).finalize().into_bytes().into()
    }

    pub fn verify_granter_tag(&self, board: BoardId, granter: &DevicePublic, tag: &[u8]) -> bool {
        self.mac(&grant_transcript(board, granter)).verify_slice(tag).is_ok()
    }

    /// The claimer's proof over its own keys: the granter checks it before
    /// confirming the device into the seat.
    pub fn claimer_proof(&self, claimer: &DevicePublic) -> [u8; 32] {
        self.mac(&claim_transcript(claimer)).finalize().into_bytes().into()
    }

    pub fn verify_claimer_proof(&self, claimer: &DevicePublic, proof: &[u8]) -> bool {
        self.mac(&claim_transcript(claimer)).verify_slice(proof).is_ok()
    }

    /// Six characters, `XXX-XXX`, both screens show for the person to
    /// compare: equal only when both ends saw the same board and the same
    /// two devices.
    pub fn sas_code(
        &self,
        board: BoardId,
        granter: &DevicePublic,
        claimer: &DevicePublic,
    ) -> String {
        let mut mac = keyed(&self.sas_key);
        let mut t = Transcript::new(b"mesimon-team link-sas v2");
        t.bytes(&board.0);
        t.bytes(&granter.sign);
        t.bytes(&granter.kex);
        t.bytes(&claimer.sign);
        t.bytes(&claimer.kex);
        mac.update(&t.finish());
        let digest = mac.finalize().into_bytes();
        // Thirty bits, the first four bytes' top thirty.
        let bits = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]) >> 2;
        let mut out = String::with_capacity(7);
        for i in 0..6 {
            if i == 3 {
                out.push('-');
            }
            out.push(ALPHABET[((bits >> (25 - 5 * i)) & 31) as usize] as char);
        }
        out
    }

    pub fn encode(&self) -> String {
        let mut out = String::with_capacity(PREFIX.len() + 40);
        out.push_str(PREFIX);
        let mut acc: u32 = 0;
        let mut bits = 0;
        let mut written = 0;
        for byte in self.secret {
            acc = (acc << 8) | u32::from(byte);
            bits += 8;
            while bits >= 5 {
                bits -= 5;
                if written % 4 == 0 {
                    out.push('-');
                }
                out.push(ALPHABET[((acc >> bits) & 31) as usize] as char);
                written += 1;
            }
        }
        out
    }

    /// Lenient on what people type: case, dashes, spaces and the Crockford
    /// look-alikes (`O`→`0`, `I`/`L`→`1`) after the `LINK` prefix, which is
    /// required.
    pub fn parse(text: &str) -> Result<Self, LinkError> {
        let text = text.trim();
        let head = text.get(..PREFIX.len()).ok_or(LinkError::Malformed)?;
        if !head.eq_ignore_ascii_case(PREFIX) {
            return Err(LinkError::Malformed);
        }
        let mut acc: u32 = 0;
        let mut bits = 0;
        let mut bytes = Vec::with_capacity(20);
        let mut count = 0;
        for c in text[PREFIX.len()..].chars() {
            if c == '-' || c.is_whitespace() {
                continue;
            }
            let c = match c.to_ascii_uppercase() {
                'O' => '0',
                'I' | 'L' => '1',
                c => c,
            };
            let value =
                ALPHABET.iter().position(|a| *a as char == c).ok_or(LinkError::Malformed)?;
            acc = (acc << 5) | value as u32;
            bits += 5;
            count += 1;
            if bits >= 8 {
                bits -= 8;
                bytes.push(((acc >> bits) & 0xff) as u8);
            }
        }
        let secret = <[u8; 20]>::try_from(bytes.as_slice());
        bytes.zeroize();
        match secret {
            Ok(mut secret) if count == 32 => {
                let code = Self::from_secret(secret);
                secret.zeroize();
                Ok(code)
            }
            _ => Err(LinkError::Malformed),
        }
    }

    fn mac(&self, transcript: &[u8]) -> Hmac<Sha256> {
        let mut mac = keyed(&self.mac_key);
        mac.update(transcript);
        mac
    }
}

impl std::fmt::Debug for LinkCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LinkCode([REDACTED])")
    }
}

/// The relay computes this over a claimed id to find the pending link.
pub fn hash_claim_id(claim_id: &[u8; 32]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"mesimon-team link-id-hash v2\0");
    h.update(claim_id);
    h.finalize().into()
}

fn keyed(key: &[u8; 32]) -> Hmac<Sha256> {
    // HMAC takes a key of any length; a 32-byte key is never refused.
    Hmac::<Sha256>::new_from_slice(key).unwrap_or_else(|_| unreachable!("hmac key"))
}

fn grant_transcript(board: BoardId, granter: &DevicePublic) -> Vec<u8> {
    let mut t = Transcript::new(b"mesimon-team link-grant v2");
    t.bytes(&board.0);
    t.bytes(&granter.sign);
    t.bytes(&granter.kex);
    t.finish()
}

fn claim_transcript(claimer: &DevicePublic) -> Vec<u8> {
    let mut t = Transcript::new(b"mesimon-team link-claim v2");
    t.bytes(&claimer.sign);
    t.bytes(&claimer.kex);
    t.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::DeviceKeys;
    use crate::invite::InviteCode;

    #[test]
    fn a_code_round_trips_through_what_a_person_types() {
        let code = LinkCode::mint();
        let text = code.encode();
        assert_eq!(text.len(), 4 + 8 * 5);
        assert!(text.starts_with("LINK-"));
        assert_eq!(text.split('-').count(), 9);
        assert!(text[5..].chars().all(|c| c == '-' || ALPHABET.contains(&(c as u8))));
        assert_eq!(LinkCode::parse(&text).unwrap(), code);
        let sloppy = format!("  {} ", text.to_lowercase().replace('-', " "));
        assert_eq!(LinkCode::parse(&sloppy).unwrap(), code);
        assert_eq!(LinkCode::parse(&text.replace('-', "")).unwrap(), code);
        assert_eq!(LinkCode::parse(&text[..text.len() - 1]), Err(LinkError::Malformed));
        assert_eq!(LinkCode::parse(&format!("{text}0")), Err(LinkError::Malformed));
        assert_eq!(LinkCode::parse(&text[5..]), Err(LinkError::Malformed), "prefix required");
        assert_eq!(LinkCode::parse("LINK"), Err(LinkError::Malformed));
        assert_eq!(LinkCode::parse("é"), Err(LinkError::Malformed));
        assert_eq!(format!("{code:?}"), "LinkCode([REDACTED])");
    }

    #[test]
    fn link_and_invite_codes_never_read_as_each_other() {
        let owner = DeviceKeys::generate().public();
        let invite = InviteCode::mint(&owner).encode();
        assert_eq!(LinkCode::parse(&invite), Err(LinkError::Malformed));
        assert!(InviteCode::parse(&LinkCode::mint().encode()).is_err());
    }

    #[test]
    fn the_three_keys_are_distinct_and_only_the_id_hash_names_the_link() {
        let code = LinkCode::from_secret([7; 20]);
        let again = LinkCode::from_secret([7; 20]);
        assert_eq!(code.claim_id(), again.claim_id());
        assert_ne!(code.claim_id, code.mac_key);
        assert_ne!(code.mac_key, code.sas_key);
        assert_ne!(code.claim_id, code.sas_key);
        assert_eq!(code.claim_id_hash(), hash_claim_id(code.claim_id()));
        assert_ne!(&code.claim_id_hash(), code.claim_id());
        assert_ne!(LinkCode::from_secret([8; 20]).claim_id_hash(), code.claim_id_hash());
        // Nothing the wire carries is a key the person's screen holds.
        let board = BoardId::random();
        let granter = DeviceKeys::generate().public();
        let tag = code.granter_tag(board, &granter);
        for wire in [*code.claim_id(), code.claim_id_hash(), tag] {
            assert_ne!(wire, code.mac_key);
            assert_ne!(wire, code.sas_key);
            assert_ne!(&wire[..20], &code.secret[..]);
        }
    }

    #[test]
    fn the_granter_tag_binds_the_board_and_the_granter() {
        let code = LinkCode::mint();
        let board = BoardId::random();
        let granter = DeviceKeys::generate().public();
        let relay = DeviceKeys::generate().public();
        let tag = code.granter_tag(board, &granter);
        assert!(code.verify_granter_tag(board, &granter, &tag));
        assert!(!code.verify_granter_tag(BoardId::random(), &granter, &tag));
        assert!(!code.verify_granter_tag(board, &relay, &tag));
        assert!(!LinkCode::mint().verify_granter_tag(board, &granter, &tag));
        let mut flipped = tag;
        flipped[31] ^= 1;
        assert!(!code.verify_granter_tag(board, &granter, &flipped));
        assert!(!code.verify_granter_tag(board, &granter, &tag[..31]));
        assert!(!code.verify_granter_tag(board, &granter, &[]));
        // A relay that knows the claim id cannot mint the tag.
        let mut keyed_by_id = keyed(code.claim_id());
        keyed_by_id.update(&grant_transcript(board, &relay));
        let forged: [u8; 32] = keyed_by_id.finalize().into_bytes().into();
        assert!(!code.verify_granter_tag(board, &relay, &forged));
    }

    #[test]
    fn the_claimer_proof_binds_the_claimer_and_differs_from_the_tag() {
        let code = LinkCode::mint();
        let claimer = DeviceKeys::generate().public();
        let other = DeviceKeys::generate().public();
        let proof = code.claimer_proof(&claimer);
        assert!(code.verify_claimer_proof(&claimer, &proof));
        assert!(!code.verify_claimer_proof(&other, &proof));
        assert!(!LinkCode::mint().verify_claimer_proof(&claimer, &proof));
        let mut flipped = proof;
        flipped[0] ^= 0x80;
        assert!(!code.verify_claimer_proof(&claimer, &flipped));
        // Domain separation: the claimer's proof is no granter tag for any
        // board, even over the same keys.
        assert!(!code.verify_granter_tag(BoardId([0; 16]), &claimer, &proof));
        // And an invite proof over the same keys is not a link proof.
        let invite = InviteCode::mint(&claimer);
        assert!(!code.verify_claimer_proof(&claimer, &invite.proof(&claimer)));
    }

    #[test]
    fn both_screens_show_the_same_sas_only_over_the_same_three_facts() {
        let code = LinkCode::from_secret([42; 20]);
        let board = BoardId::random();
        let granter = DeviceKeys::generate().public();
        let claimer = DeviceKeys::generate().public();
        let sas = code.sas_code(board, &granter, &claimer);
        assert_eq!(sas.len(), 7);
        assert_eq!(sas.as_bytes()[3], b'-');
        assert!(sas.chars().filter(|c| *c != '-').all(|c| ALPHABET.contains(&(c as u8))));
        assert_eq!(LinkCode::from_secret([42; 20]).sas_code(board, &granter, &claimer), sas);
        let relay = DeviceKeys::generate().public();
        assert_ne!(code.sas_code(board, &granter, &relay), sas);
        assert_ne!(code.sas_code(board, &relay, &claimer), sas);
        assert_ne!(code.sas_code(board, &claimer, &granter), sas, "roles are ordered");
        assert_ne!(code.sas_code(BoardId::random(), &granter, &claimer), sas);
        assert_ne!(LinkCode::from_secret([43; 20]).sas_code(board, &granter, &claimer), sas);
    }
}
