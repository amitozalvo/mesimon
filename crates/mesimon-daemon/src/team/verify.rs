//! Who owns a board (T-1612, S1): the seat's certificate chain, checked
//! against what this device already trusts.
//!
//! A directory (`MEMBERS_OBJECT`) carries the seat's certificates and
//! revocations. Its owners are not what it says: they are the devices
//! reachable from this device's trust anchors along certificates for this
//! board, each signed by a reachable issuer before that issuer's revocation,
//! minus every device a reachable sibling revoked. Pure: no I/O, no state.
use mesimon_core::team::{SharedMembers, SharedSeatCert, SharedSeatRevocation};
use mesimon_team::crypto::{
    BoardId, DeviceId, DevicePublic, SeatCert, SeatRevocation, MAX_SEAT_DEVICES, MAX_SEAT_HISTORY,
};
use std::collections::{BTreeMap, BTreeSet};

/// What a verified directory says of the seat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedSeat {
    /// Device id (hex) → keys: the seat's owners now.
    pub owners: BTreeMap<String, DevicePublic>,
    /// The directory's whole seat history, in its order: what this device
    /// publishes on, so every reader checks the chain from its own anchors.
    /// A certificate this device cannot reach is still another's chain.
    pub certs: Vec<SeatCert>,
    pub revocations: Vec<SeatRevocation>,
    /// Every device the chain reached, owner now or not, and the epochs it
    /// held the seat's authority over: what a key it wrapped at an earlier
    /// epoch is judged by after it was revoked.
    pub tenure: BTreeMap<String, Tenure>,
}

/// A seat device's authority: from the epoch it entered, until the epoch a
/// revocation named (`u32::MAX` while it holds).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Tenure {
    pub public: DevicePublic,
    pub from: u32,
    pub until: u32,
}

impl Tenure {
    pub fn covers(&self, epoch: u32) -> bool {
        self.from <= epoch && epoch < self.until
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeatError {
    History,
    Unreadable,
    NoOwner,
    TooMany,
    Author,
    Unsettled,
}

impl std::fmt::Display for SeatError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            SeatError::History => "the directory's seat history is longer than any seat keeps",
            SeatError::Unreadable => "a seat certificate or revocation is not readable",
            SeatError::NoOwner => "no owner of the board chains to a device this computer trusts",
            SeatError::TooMany => "the board names more owners than a seat holds",
            SeatError::Author => "the directory's author is not one of the board's owners",
            SeatError::Unsettled => "the seat's certificate chain does not settle",
        })
    }
}

/// The seat's certificates in their crypto form. Core carries them as hex
/// mirrors whose JSON is the team crate's, both ways.
pub fn seat_certs(shared: &[SharedSeatCert]) -> Result<Vec<SeatCert>, SeatError> {
    shared.iter().map(|c| convert(c)).collect()
}

pub fn seat_revocations(shared: &[SharedSeatRevocation]) -> Result<Vec<SeatRevocation>, SeatError> {
    shared.iter().map(|r| convert(r)).collect()
}

pub fn shared_cert(cert: &SeatCert) -> SharedSeatCert {
    convert(cert).unwrap_or_default()
}

pub fn shared_revocation(revocation: &SeatRevocation) -> SharedSeatRevocation {
    convert(revocation).unwrap_or_default()
}

fn convert<A: serde::Serialize, B: serde::de::DeserializeOwned>(a: &A) -> Result<B, SeatError> {
    serde_json::to_value(a).and_then(serde_json::from_value).map_err(|_| SeatError::Unreadable)
}

/// Check a directory's seat. `anchors` is what this device trusts without a
/// certificate; `revoked` the devices it already knows were revoked, which
/// no directory admits again; `author` the device that signed the record.
pub fn verify_owner_graph(
    anchors: &BTreeMap<String, DevicePublic>,
    revoked: &BTreeSet<DeviceId>,
    board: BoardId,
    members: &SharedMembers,
    author: DeviceId,
) -> Result<VerifiedSeat, SeatError> {
    if members.seat_certs.len() > MAX_SEAT_HISTORY || members.revocations.len() > MAX_SEAT_HISTORY {
        return Err(SeatError::History);
    }
    let certs = seat_certs(&members.seat_certs)?;
    let revocations = seat_revocations(&members.revocations)?;
    // Revocations accepted so far: device → the epoch it was revoked at.
    // Accepting one can cut a certificate its target issued later, which can
    // cut a revoker: recompute from the anchors each round until it settles.
    let mut accepted: BTreeMap<DeviceId, u32> = BTreeMap::new();
    for _ in 0..=2 * MAX_SEAT_HISTORY {
        let reach = reachable(anchors, board, &certs, &accepted);
        let mut next: BTreeMap<DeviceId, u32> = BTreeMap::new();
        for r in &revocations {
            let Some((by, by_epoch)) = reach.get(&r.by) else { continue };
            let by_revoked_at = accepted.get(&r.by).copied().unwrap_or(u32::MAX);
            if r.board != board
                || r.by == r.revoked
                || r.new_epoch <= *by_epoch
                || r.new_epoch >= by_revoked_at
                || r.verify(by).is_err()
            {
                continue;
            }
            let at = next.entry(r.revoked).or_insert(r.new_epoch);
            *at = (*at).min(r.new_epoch);
        }
        if next == accepted {
            let owners: BTreeMap<String, DevicePublic> = reach
                .iter()
                .filter(|(id, _)| !accepted.contains_key(id) && !revoked.contains(id))
                .map(|(id, (public, _))| (id.to_hex(), *public))
                .collect();
            if owners.is_empty() {
                return Err(SeatError::NoOwner);
            }
            if owners.len() > MAX_SEAT_DEVICES {
                return Err(SeatError::TooMany);
            }
            if !owners.contains_key(&author.to_hex()) {
                return Err(SeatError::Author);
            }
            let tenure = reach
                .iter()
                .map(|(id, (public, from))| {
                    let until = accepted.get(id).copied().unwrap_or(u32::MAX);
                    (id.to_hex(), Tenure { public: *public, from: *from, until })
                })
                .collect();
            return Ok(VerifiedSeat { owners, certs, revocations, tenure });
        }
        accepted = next;
    }
    Err(SeatError::Unsettled)
}

/// Device → (keys, the epoch it entered the seat at): every anchor at the
/// epoch its own certificate names, and every subject of a valid
/// certificate from a reachable issuer, issued before that issuer was
/// revoked.
fn reachable(
    anchors: &BTreeMap<String, DevicePublic>,
    board: BoardId,
    certs: &[SeatCert],
    revoked_at: &BTreeMap<DeviceId, u32>,
) -> BTreeMap<DeviceId, (DevicePublic, u32)> {
    let mut reach: BTreeMap<DeviceId, (DevicePublic, u32)> = anchors
        .iter()
        .filter(|(id, public)| public.id().to_hex() == **id)
        .map(|(_, public)| (public.id(), (*public, anchor_entry(public, board, anchors, certs))))
        .collect();
    loop {
        let mut grew = false;
        for c in certs {
            let Some((issuer, _)) = reach.get(&c.issuer) else { continue };
            let subject = c.subject.id();
            if c.board != board
                || c.issued_epoch >= revoked_at.get(&c.issuer).copied().unwrap_or(u32::MAX)
                || c.verify(issuer).is_err()
            {
                continue;
            }
            match reach.get_mut(&subject) {
                Some((public, epoch)) if *public == c.subject => {
                    if c.issued_epoch < *epoch {
                        *epoch = c.issued_epoch;
                        grew = true;
                    }
                }
                Some(_) => {}
                None => {
                    reach.insert(subject, (c.subject, c.issued_epoch));
                    grew = true;
                }
            }
        }
        if !grew {
            return reach;
        }
    }
}

/// The epoch an anchor entered the seat at: its earliest certificate that
/// verifies under a key the directory or the anchors name, or 0 for one no
/// certificate names (the genesis owner). An anchor promoted from a
/// verified directory keeps its admission epoch, so it can never sign a
/// revocation dated before it joined.
fn anchor_entry(
    anchor: &DevicePublic,
    board: BoardId,
    anchors: &BTreeMap<String, DevicePublic>,
    certs: &[SeatCert],
) -> u32 {
    let known = |id: DeviceId| {
        anchors
            .values()
            .find(|p| p.id() == id)
            .copied()
            .or_else(|| certs.iter().map(|c| c.subject).find(|p| p.id() == id))
    };
    certs
        .iter()
        .filter(|c| c.board == board && c.subject == *anchor)
        .filter(|c| known(c.issuer).is_some_and(|issuer| c.verify(&issuer).is_ok()))
        .map(|c| c.issued_epoch)
        .min()
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesimon_team::crypto::DeviceKeys;

    struct Seat {
        board: BoardId,
        a: DeviceKeys,
        b: DeviceKeys,
        c: DeviceKeys,
    }

    fn seat() -> Seat {
        Seat {
            board: BoardId::random(),
            a: DeviceKeys::generate(),
            b: DeviceKeys::generate(),
            c: DeviceKeys::generate(),
        }
    }

    fn anchors(keys: &[&DeviceKeys]) -> BTreeMap<String, DevicePublic> {
        keys.iter().map(|k| (k.id().to_hex(), k.public())).collect()
    }

    fn members(certs: &[SeatCert], revocations: &[SeatRevocation]) -> SharedMembers {
        SharedMembers {
            members: Vec::new(),
            genesis_owner: None,
            seat_certs: certs.iter().map(shared_cert).collect(),
            revocations: revocations.iter().map(shared_revocation).collect(),
        }
    }

    fn owners(v: &VerifiedSeat) -> BTreeSet<String> {
        v.owners.keys().cloned().collect()
    }

    fn ids(keys: &[&DeviceKeys]) -> BTreeSet<String> {
        keys.iter().map(|k| k.id().to_hex()).collect()
    }

    #[test]
    fn a_chain_from_the_anchor_names_every_linked_computer() {
        let s = seat();
        let ab = SeatCert::sign(&s.a, s.board, s.b.public(), 0, 1);
        let bc = SeatCert::sign(&s.b, s.board, s.c.public(), 0, 2);
        let dir = members(&[bc.clone(), ab.clone()], &[]);
        let none = BTreeSet::new();
        let v = verify_owner_graph(&anchors(&[&s.a]), &none, s.board, &dir, s.c.id()).unwrap();
        assert_eq!(owners(&v), ids(&[&s.a, &s.b, &s.c]));
        assert_eq!(v.certs, vec![bc.clone(), ab.clone()], "the history as carried");
        // From B as the anchor, A is not reachable: a cert names a subject,
        // never its issuer.
        let v = verify_owner_graph(&anchors(&[&s.b]), &none, s.board, &dir, s.b.id()).unwrap();
        assert_eq!(owners(&v), ids(&[&s.b, &s.c]));
    }

    #[test]
    fn a_forged_or_misdirected_certificate_reaches_no_one() {
        let s = seat();
        let none = BTreeSet::new();
        let x = DeviceKeys::generate();
        // Signed by a stranger, for another board, or tampered after signing.
        let by_stranger = SeatCert::sign(&x, s.board, s.b.public(), 0, 1);
        let other_board = SeatCert::sign(&s.a, BoardId::random(), s.b.public(), 0, 1);
        let mut tampered = SeatCert::sign(&s.a, s.board, s.b.public(), 0, 1);
        tampered.subject = s.c.public();
        for cert in [by_stranger, other_board, tampered] {
            let dir = members(&[cert], &[]);
            let v = verify_owner_graph(&anchors(&[&s.a]), &none, s.board, &dir, s.a.id()).unwrap();
            assert_eq!(owners(&v), ids(&[&s.a]));
            assert_eq!(
                verify_owner_graph(&anchors(&[&s.a]), &none, s.board, &dir, s.b.id()),
                Err(SeatError::Author)
            );
        }
    }

    #[test]
    fn a_revoked_anchor_issues_nothing_after_its_revocation_and_never_returns() {
        let s = seat();
        let none = BTreeSet::new();
        let ab = SeatCert::sign(&s.a, s.board, s.b.public(), 0, 1);
        let revoke_a = SeatRevocation::sign(&s.b, s.board, s.a.id(), 1, 2).unwrap();
        // A, stolen, certifies C at the epoch it was revoked at: refused.
        let ac_late = SeatCert::sign(&s.a, s.board, s.c.public(), 1, 3);
        let dir = members(&[ab.clone(), ac_late], &[revoke_a.clone()]);
        let v = verify_owner_graph(&anchors(&[&s.a]), &none, s.board, &dir, s.b.id()).unwrap();
        assert_eq!(owners(&v), ids(&[&s.b]));
        // B certifies C after the rotation: admitted.
        let bc = SeatCert::sign(&s.b, s.board, s.c.public(), 1, 4);
        let dir = members(&[ab.clone(), bc.clone()], &[revoke_a.clone()]);
        let v = verify_owner_graph(&anchors(&[&s.a]), &none, s.board, &dir, s.c.id()).unwrap();
        assert_eq!(owners(&v), ids(&[&s.b, &s.c]));
        // The directory's author must be an owner: A signs nothing now.
        assert_eq!(
            verify_owner_graph(&anchors(&[&s.a]), &none, s.board, &dir, s.a.id()),
            Err(SeatError::Author)
        );
        // A directory that drops the revocation does not readmit A to a
        // device that already knows of it.
        let known: BTreeSet<DeviceId> = [s.a.id()].into();
        let dir = members(&[ab, bc], &[]);
        let v = verify_owner_graph(&anchors(&[&s.b]), &known, s.board, &dir, s.b.id()).unwrap();
        assert_eq!(owners(&v), ids(&[&s.b, &s.c]));
    }

    #[test]
    fn a_revocation_needs_a_reachable_sibling_newer_than_the_revoker_and_before_its_own() {
        let s = seat();
        let none = BTreeSet::new();
        let ab = SeatCert::sign(&s.a, s.board, s.b.public(), 2, 1);
        // B entered at epoch 2: a revocation naming epoch 2 or less is refused.
        let early = SeatRevocation::sign(&s.b, s.board, s.a.id(), 2, 2).unwrap();
        let dir = members(&[ab.clone()], &[early]);
        let v = verify_owner_graph(&anchors(&[&s.a]), &none, s.board, &dir, s.a.id()).unwrap();
        assert_eq!(owners(&v), ids(&[&s.a, &s.b]));
        // By a stranger: refused.
        let x = DeviceKeys::generate();
        let stranger = SeatRevocation::sign(&x, s.board, s.a.id(), 3, 2).unwrap();
        let dir = members(&[ab.clone()], &[stranger]);
        let v = verify_owner_graph(&anchors(&[&s.a]), &none, s.board, &dir, s.a.id()).unwrap();
        assert_eq!(owners(&v), ids(&[&s.a, &s.b]));
        // Mutual revocations: A revokes B at 3, B revokes A at 4. A's lands
        // first (B is cut before it may revoke at 4), and B's is moot.
        let a_cuts_b = SeatRevocation::sign(&s.a, s.board, s.b.id(), 3, 2).unwrap();
        let b_cuts_a = SeatRevocation::sign(&s.b, s.board, s.a.id(), 4, 2).unwrap();
        let dir = members(&[ab], &[b_cuts_a, a_cuts_b]);
        let v = verify_owner_graph(&anchors(&[&s.a]), &none, s.board, &dir, s.a.id()).unwrap();
        assert_eq!(owners(&v), ids(&[&s.a]));
    }

    /// A co-owner promoted to an anchor keeps the epoch it was admitted at:
    /// it cannot revoke the genesis owner with a revocation dated before it.
    #[test]
    fn a_promoted_anchor_cannot_backdate_a_revocation_below_its_admission() {
        let s = seat();
        let none = BTreeSet::new();
        let ab = SeatCert::sign(&s.a, s.board, s.b.public(), 2, 1);
        let backdated = SeatRevocation::sign(&s.b, s.board, s.a.id(), 1, 2).unwrap();
        let dir = members(&[ab.clone()], &[backdated]);
        let both = anchors(&[&s.a, &s.b]);
        let v = verify_owner_graph(&both, &none, s.board, &dir, s.a.id()).unwrap();
        assert_eq!(owners(&v), ids(&[&s.a, &s.b]), "B entered at 2; a revocation at 1 is moot");
        assert_eq!(v.tenure[&s.b.id().to_hex()].from, 2);
        assert_eq!(v.tenure[&s.a.id().to_hex()].from, 0, "the genesis owner has no certificate");
        // Dated after its admission it stands.
        let later = SeatRevocation::sign(&s.b, s.board, s.a.id(), 3, 2).unwrap();
        let dir = members(&[ab], &[later]);
        let v = verify_owner_graph(&both, &none, s.board, &dir, s.b.id()).unwrap();
        assert_eq!(owners(&v), ids(&[&s.b]));
        let a = v.tenure[&s.a.id().to_hex()];
        assert!(a.covers(2) && !a.covers(3), "A held the seat until epoch 3");
    }

    #[test]
    fn the_seat_is_bounded() {
        let s = seat();
        let none = BTreeSet::new();
        let d = DeviceKeys::generate();
        let certs: Vec<SeatCert> = [&s.b, &s.c, &d]
            .iter()
            .map(|k| SeatCert::sign(&s.a, s.board, k.public(), 0, 1))
            .collect();
        let dir = members(&certs, &[]);
        assert_eq!(
            verify_owner_graph(&anchors(&[&s.a]), &none, s.board, &dir, s.a.id()),
            Err(SeatError::TooMany)
        );
        let long = vec![certs[0].clone(); MAX_SEAT_HISTORY + 1];
        assert_eq!(
            verify_owner_graph(&anchors(&[&s.a]), &none, s.board, &members(&long, &[]), s.a.id()),
            Err(SeatError::History)
        );
        // Every anchor revoked and nothing else: no owner.
        let known: BTreeSet<DeviceId> = [s.a.id()].into();
        assert_eq!(
            verify_owner_graph(&anchors(&[&s.a]), &known, s.board, &members(&[], &[]), s.a.id()),
            Err(SeatError::NoOwner)
        );
    }
}
