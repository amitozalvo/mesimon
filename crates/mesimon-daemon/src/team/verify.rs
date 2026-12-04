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
    /// The revocations this chain accepted, and only those (T-1627): one
    /// it ignored (a stranger's, one for another board, one past its
    /// signer's own revocation) is never kept, so it cannot poison
    /// [`crate::team::state::TeamState::revoked_devices`].
    pub revocations: Vec<SeatRevocation>,
    /// Device (hex) → the epoch its accepted revocation cut it at: the
    /// effective cutoffs, those this device already held included.
    pub cutoffs: BTreeMap<String, u32>,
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
    shared.iter().map(convert).collect()
}

pub fn seat_revocations(shared: &[SharedSeatRevocation]) -> Result<Vec<SeatRevocation>, SeatError> {
    shared.iter().map(convert).collect()
}

pub fn shared_cert(cert: &SeatCert) -> SharedSeatCert {
    convert(cert).unwrap_or_default()
}

pub fn shared_revocation(revocation: &SeatRevocation) -> SharedSeatRevocation {
    convert(revocation).unwrap_or_default()
}

/// A seat artifact in core's hex mirror and back: the same JSON both ways.
pub fn convert<A: serde::Serialize, B: serde::de::DeserializeOwned>(a: &A) -> Result<B, SeatError> {
    serde_json::to_value(a).and_then(serde_json::from_value).map_err(|_| SeatError::Unreadable)
}

/// Check a directory's seat. `anchors` is what this device trusts without a
/// certificate; `revoked` the devices it already knows were revoked, which
/// no directory admits again; `author` the device that signed the record.
pub fn verify_owner_graph(
    anchors: &BTreeMap<String, DevicePublic>,
    known: &Known,
    revoked: &BTreeSet<DeviceId>,
    board: BoardId,
    members: &SharedMembers,
    author: DeviceId,
) -> Result<VerifiedSeat, SeatError> {
    if members.seat_certs.len() > MAX_SEAT_HISTORY || members.revocations.len() > MAX_SEAT_HISTORY {
        return Err(SeatError::History);
    }
    let carried = seat_certs(&members.seat_certs)?;
    let revocations = seat_revocations(&members.revocations)?;
    // The graph is the history this device kept and the directory's
    // (T-1631): a directory that drops a certificate drops no owner the
    // pins reach through it.
    let mut certs = carried.clone();
    for c in &known.certs {
        if certs.len() >= 2 * MAX_SEAT_HISTORY {
            break;
        }
        if !certs.contains(c) {
            certs.push(c.clone());
        }
    }
    let genesis = known.genesis.or_else(|| directory_genesis(anchors, members));
    let entry = entry_epochs(anchors, known, genesis, board, &certs);
    let (mut reach, mut accepted) =
        settle(anchors, &entry, known, board, &certs, &revocations).ok_or(SeatError::Unsettled)?;
    // A computer that trusts a later co-owner (it was linked or invited by
    // it) reaches neither the genesis owner nor its other branches from
    // that anchor alone. When the directory's author is an owner this
    // device's anchors already vouch for, the genesis owner it names roots
    // the seat too, provided a causal chain from it reaches an anchor: so an
    // active ancestor and a sibling branch verify alongside, while a
    // stranger forging a genesis of its own reaches no anchor's trust.
    let vouched = reach.contains_key(&author)
        && !accepted.contains_key(&author)
        && !revoked.contains(&author);
    if let Some(g) = genesis.filter(|g| !anchors.contains_key(&g.id().to_hex())) {
        if vouched && reaches_an_anchor(g, anchors, board, &certs) {
            let mut roots = anchors.clone();
            roots.insert(g.id().to_hex(), g);
            let mut entry = entry.clone();
            entry.insert(g.id(), 0);
            (reach, accepted) = settle(&roots, &entry, known, board, &certs, &revocations)
                .ok_or(SeatError::Unsettled)?;
        }
    }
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
    let effective =
        revocations.into_iter().filter(|r| admits(r, board, &reach, &accepted)).collect();
    let cutoffs = accepted.iter().map(|(id, at)| (id.to_hex(), *at)).collect();
    Ok(VerifiedSeat { owners, certs: carried, revocations: effective, tenure, cutoffs })
}

/// Whether `r` counts against `reach` and the cutoffs `accepted`: for this
/// board, by a reached device other than its target, dated after its signer
/// entered and before its signer's own cutoff, and signed by it.
fn admits(
    r: &SeatRevocation,
    board: BoardId,
    reach: &Reach,
    accepted: &BTreeMap<DeviceId, u32>,
) -> bool {
    let Some((by, by_epoch)) = reach.get(&r.by) else { return false };
    let by_revoked_at = accepted.get(&r.by).copied().unwrap_or(u32::MAX);
    r.board == board
        && r.by != r.revoked
        && r.new_epoch > *by_epoch
        && r.new_epoch < by_revoked_at
        && r.verify(by).is_ok()
}

type Reach = BTreeMap<DeviceId, (DevicePublic, u32)>;

/// The seat's fixed point from `roots`: who is reached, and the revocations
/// accepted (device → the epoch it was revoked at). Accepting one can cut a
/// certificate its target issued later, which can cut a revoker: recomputed
/// from the roots each round until it settles. `None` if it never does.
///
/// The cutoffs this device already accepted (`known.cutoffs`) hold in every
/// round (T-1627): a directory that leaves a revocation out cannot bring
/// back a certificate its target issued past it.
fn settle(
    roots: &BTreeMap<String, DevicePublic>,
    entry: &BTreeMap<DeviceId, u32>,
    known: &Known,
    board: BoardId,
    certs: &[SeatCert],
    revocations: &[SeatRevocation],
) -> Option<(Reach, BTreeMap<DeviceId, u32>)> {
    let mut accepted: BTreeMap<DeviceId, u32> = known.cutoffs.clone();
    for _ in 0..=2 * MAX_SEAT_HISTORY {
        let reach = reachable(roots, entry, board, certs, &accepted);
        let mut next: BTreeMap<DeviceId, u32> = known.cutoffs.clone();
        for r in revocations {
            if !admits(r, board, &reach, &accepted) {
                continue;
            }
            let at = next.entry(r.revoked).or_insert(r.new_epoch);
            *at = (*at).min(r.new_epoch);
        }
        if next == accepted {
            return Some((reach, accepted));
        }
        accepted = next;
    }
    None
}

/// Whether a causal chain from `genesis` reaches one of the anchors, keys
/// and all.
fn reaches_an_anchor(
    genesis: DevicePublic,
    anchors: &BTreeMap<String, DevicePublic>,
    board: BoardId,
    certs: &[SeatCert],
) -> bool {
    let mut walk: Reach = [(genesis.id(), (genesis, 0))].into();
    loop {
        let mut grew = false;
        for c in certs {
            let Some(issuer) = walk.get(&c.issuer).copied() else { continue };
            if causal(c, board, &issuer) && !walk.contains_key(&c.subject.id()) {
                walk.insert(c.subject.id(), (c.subject, c.issued_epoch));
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    anchors
        .iter()
        .any(|(id, p)| p.id().to_hex() == *id && walk.get(&p.id()).is_some_and(|(w, _)| w == p))
}

/// What this device already knows of the seat, which no directory moves.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Known {
    /// Device id (hex) → the epoch it entered the seat at, as this device
    /// saved it from an earlier verified chain (`TeamState::seat_tenure`).
    pub entered: BTreeMap<String, u32>,
    /// The board's genesis owner, entered at 0: the one root no
    /// certificate names.
    pub genesis: Option<DevicePublic>,
    /// Device → the epoch an accepted revocation cut it at, as this device
    /// saved them (`TeamState::revocation_cutoffs`): they hold whatever a
    /// directory carries.
    pub cutoffs: BTreeMap<DeviceId, u32>,
    /// The seat certificates this device kept from earlier verified
    /// directories (`TeamState::seat_certs`, T-1631): traversed beside a
    /// directory's own, from the same pins.
    pub certs: Vec<SeatCert>,
}

impl Known {
    fn fixed(&self, device: DeviceId, genesis: Option<DevicePublic>) -> Option<u32> {
        // The genesis owner entered at 0 whatever was saved for it (T-1636):
        // a saved entry is never the genesis owner's word against itself.
        genesis
            .filter(|g| g.id() == device)
            .map(|_| 0)
            .or_else(|| self.entered.get(&device.to_hex()).copied())
    }
}

/// The genesis owner a directory names, when this device knows nothing of
/// it yet: its keys from the anchors or the directory's own member list.
fn directory_genesis(
    anchors: &BTreeMap<String, DevicePublic>,
    members: &SharedMembers,
) -> Option<DevicePublic> {
    let id = members.genesis_owner.as_deref()?;
    anchors.get(id).copied().filter(|p| p.id().to_hex() == id).or_else(|| {
        members.members.iter().filter(|m| m.device == id).find_map(|m| {
            let public = DevicePublic {
                sign: mesimon_team::hex::decode(&m.sign)?,
                kex: mesimon_team::hex::decode(&m.kex)?,
            };
            (public.id().to_hex() == id).then_some(public)
        })
    })
}

/// A certificate that may extend a chain from `issuer` (its keys and entry
/// epoch): for this board, never naming its own issuer, dated no earlier
/// than the issuer entered, and signed by it.
fn causal(c: &SeatCert, board: BoardId, issuer: &(DevicePublic, u32)) -> bool {
    c.board == board
        && c.subject.id() != c.issuer
        && c.issued_epoch >= issuer.1
        && c.verify(&issuer.0).is_ok()
}

/// The epoch each anchor entered the seat at. Fixed where this device
/// already knows it (its saved tenure, the genesis owner at 0); otherwise
/// the earliest along a causal chain from those roots alone, never from a
/// key the directory merely lists; 0 for an anchor no such chain reaches.
/// So a co-owner can neither date its own entry earlier (a self-certificate,
/// a chain of throwaway keys) nor date another's later (a poison
/// certificate naming the genesis owner at `u32::MAX`).
fn entry_epochs(
    anchors: &BTreeMap<String, DevicePublic>,
    known: &Known,
    genesis: Option<DevicePublic>,
    board: BoardId,
    certs: &[SeatCert],
) -> BTreeMap<DeviceId, u32> {
    let mut walk: BTreeMap<DeviceId, (DevicePublic, u32)> = BTreeMap::new();
    if let Some(g) = genesis {
        walk.insert(g.id(), (g, 0));
    }
    for (id, public) in anchors.iter().filter(|(id, p)| p.id().to_hex() == **id) {
        if let Some(e) = known.entered.get(id) {
            walk.entry(public.id()).or_insert((*public, *e));
        }
    }
    loop {
        let mut grew = false;
        for c in certs {
            let Some(issuer) = walk.get(&c.issuer).copied() else { continue };
            let subject = c.subject.id();
            if !causal(c, board, &issuer) || known.fixed(subject, genesis).is_some() {
                continue;
            }
            match walk.get_mut(&subject) {
                Some((public, epoch)) if *public == c.subject => {
                    if c.issued_epoch < *epoch {
                        *epoch = c.issued_epoch;
                        grew = true;
                    }
                }
                Some(_) => {}
                None => {
                    walk.insert(subject, (c.subject, c.issued_epoch));
                    grew = true;
                }
            }
        }
        if !grew {
            break;
        }
    }
    anchors
        .values()
        .map(|p| {
            let id = p.id();
            let epoch = known
                .fixed(id, genesis)
                .or_else(|| walk.get(&id).filter(|(w, _)| w == p).map(|(_, e)| *e))
                .unwrap_or(0);
            (id, epoch)
        })
        .collect()
}

/// Device → (keys, the epoch it entered the seat at): every anchor at its
/// entry epoch, and every subject of a causal certificate from a reachable
/// issuer, issued before that issuer was revoked. A root's entry is
/// `entry`'s; every other device enters at the earliest certificate of a
/// path that holds now (T-1636, A-H1), whatever was saved before: a
/// certificate this device kept is in `certs` (`Known::certs`), so a
/// directory that leaves it out moves nothing, and one whose issuer was cut
/// before it no longer dates the entry, early or late. So neither a
/// certificate that fell nor a poison one dated near `u32::MAX` holds a
/// device's entry once a valid path names it earlier.
fn reachable(
    anchors: &BTreeMap<String, DevicePublic>,
    entry: &BTreeMap<DeviceId, u32>,
    board: BoardId,
    certs: &[SeatCert],
    revoked_at: &BTreeMap<DeviceId, u32>,
) -> BTreeMap<DeviceId, (DevicePublic, u32)> {
    let mut reach: BTreeMap<DeviceId, (DevicePublic, u32)> = anchors
        .iter()
        .filter(|(id, public)| public.id().to_hex() == **id)
        .map(|(_, public)| (public.id(), (*public, entry.get(&public.id()).copied().unwrap_or(0))))
        .collect();
    let roots: BTreeSet<DeviceId> = reach.keys().copied().collect();
    loop {
        let mut grew = false;
        for c in certs {
            let Some(issuer) = reach.get(&c.issuer).copied() else { continue };
            let subject = c.subject.id();
            if !causal(c, board, &issuer)
                || c.issued_epoch >= revoked_at.get(&c.issuer).copied().unwrap_or(u32::MAX)
            {
                continue;
            }
            if roots.contains(&subject) {
                continue;
            }
            let at = c.issued_epoch;
            match reach.get_mut(&subject) {
                Some((public, epoch)) if *public == c.subject => {
                    if at < *epoch {
                        *epoch = at;
                        grew = true;
                    }
                }
                Some(_) => {}
                None => {
                    reach.insert(subject, (c.subject, at));
                    grew = true;
                }
            }
        }
        if !grew {
            return reach;
        }
    }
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

    /// As a cold caller knows the seat: nothing saved, the genesis owner
    /// as the directory names it.
    fn verify_owner_graph_t(
        anchors: &BTreeMap<String, DevicePublic>,
        revoked: &BTreeSet<DeviceId>,
        board: BoardId,
        members: &SharedMembers,
        author: DeviceId,
    ) -> Result<VerifiedSeat, SeatError> {
        verify_owner_graph(anchors, &Known::default(), revoked, board, members, author)
    }

    fn genesis(mut m: SharedMembers, keys: &DeviceKeys) -> SharedMembers {
        m.genesis_owner = Some(keys.id().to_hex());
        m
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
        let v = verify_owner_graph_t(&anchors(&[&s.a]), &none, s.board, &dir, s.c.id()).unwrap();
        assert_eq!(owners(&v), ids(&[&s.a, &s.b, &s.c]));
        assert_eq!(v.certs, vec![bc.clone(), ab.clone()], "the history as carried");
        // From B as the anchor, A is not reachable: a cert names a subject,
        // never its issuer.
        let v = verify_owner_graph_t(&anchors(&[&s.b]), &none, s.board, &dir, s.b.id()).unwrap();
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
            let v =
                verify_owner_graph_t(&anchors(&[&s.a]), &none, s.board, &dir, s.a.id()).unwrap();
            assert_eq!(owners(&v), ids(&[&s.a]));
            assert_eq!(
                verify_owner_graph_t(&anchors(&[&s.a]), &none, s.board, &dir, s.b.id()),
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
        let dir = members(&[ab.clone(), ac_late], std::slice::from_ref(&revoke_a));
        let v = verify_owner_graph_t(&anchors(&[&s.a]), &none, s.board, &dir, s.b.id()).unwrap();
        assert_eq!(owners(&v), ids(&[&s.b]));
        // B certifies C after the rotation: admitted.
        let bc = SeatCert::sign(&s.b, s.board, s.c.public(), 1, 4);
        let dir = members(&[ab.clone(), bc.clone()], std::slice::from_ref(&revoke_a));
        let v = verify_owner_graph_t(&anchors(&[&s.a]), &none, s.board, &dir, s.c.id()).unwrap();
        assert_eq!(owners(&v), ids(&[&s.b, &s.c]));
        // The directory's author must be an owner: A signs nothing now.
        assert_eq!(
            verify_owner_graph_t(&anchors(&[&s.a]), &none, s.board, &dir, s.a.id()),
            Err(SeatError::Author)
        );
        // A directory that drops the revocation does not readmit A to a
        // device that already knows of it.
        let known: BTreeSet<DeviceId> = [s.a.id()].into();
        let dir = members(&[ab, bc], &[]);
        let v = verify_owner_graph_t(&anchors(&[&s.b]), &known, s.board, &dir, s.b.id()).unwrap();
        assert_eq!(owners(&v), ids(&[&s.b, &s.c]));
    }

    #[test]
    fn a_revocation_needs_a_reachable_sibling_newer_than_the_revoker_and_before_its_own() {
        let s = seat();
        let none = BTreeSet::new();
        let ab = SeatCert::sign(&s.a, s.board, s.b.public(), 2, 1);
        // B entered at epoch 2: a revocation naming epoch 2 or less is refused.
        let early = SeatRevocation::sign(&s.b, s.board, s.a.id(), 2, 2).unwrap();
        let dir = members(std::slice::from_ref(&ab), &[early]);
        let v = verify_owner_graph_t(&anchors(&[&s.a]), &none, s.board, &dir, s.a.id()).unwrap();
        assert_eq!(owners(&v), ids(&[&s.a, &s.b]));
        // By a stranger: refused.
        let x = DeviceKeys::generate();
        let stranger = SeatRevocation::sign(&x, s.board, s.a.id(), 3, 2).unwrap();
        let dir = members(std::slice::from_ref(&ab), &[stranger]);
        let v = verify_owner_graph_t(&anchors(&[&s.a]), &none, s.board, &dir, s.a.id()).unwrap();
        assert_eq!(owners(&v), ids(&[&s.a, &s.b]));
        // Mutual revocations: A revokes B at 3, B revokes A at 4. A's lands
        // first (B is cut before it may revoke at 4), and B's is moot.
        let a_cuts_b = SeatRevocation::sign(&s.a, s.board, s.b.id(), 3, 2).unwrap();
        let b_cuts_a = SeatRevocation::sign(&s.b, s.board, s.a.id(), 4, 2).unwrap();
        let dir = members(&[ab], &[b_cuts_a, a_cuts_b]);
        let v = verify_owner_graph_t(&anchors(&[&s.a]), &none, s.board, &dir, s.a.id()).unwrap();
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
        let dir = genesis(members(std::slice::from_ref(&ab), &[backdated]), &s.a);
        let both = anchors(&[&s.a, &s.b]);
        let v = verify_owner_graph_t(&both, &none, s.board, &dir, s.a.id()).unwrap();
        assert_eq!(owners(&v), ids(&[&s.a, &s.b]), "B entered at 2; a revocation at 1 is moot");
        assert_eq!(v.tenure[&s.b.id().to_hex()].from, 2);
        assert_eq!(v.tenure[&s.a.id().to_hex()].from, 0, "the genesis owner has no certificate");
        // Dated after its admission it stands.
        let later = SeatRevocation::sign(&s.b, s.board, s.a.id(), 3, 2).unwrap();
        let dir = genesis(members(&[ab], &[later]), &s.a);
        let v = verify_owner_graph_t(&both, &none, s.board, &dir, s.b.id()).unwrap();
        assert_eq!(owners(&v), ids(&[&s.b]));
        let a = v.tenure[&s.a.id().to_hex()];
        assert!(a.covers(2) && !a.covers(3), "A held the seat until epoch 3");
    }

    /// Backdating: a co-owner admitted at 2 cannot move its own entry earlier,
    /// by a self-certificate, a chain of throwaway keys, or a certificate it
    /// issues dated before it entered, and so cannot revoke the genesis owner
    /// with a revocation dated 1.
    #[test]
    fn a_co_owner_cannot_backdate_its_entry_to_revoke_the_genesis_owner() {
        let s = seat();
        let none = BTreeSet::new();
        let (z1, z2) = (DeviceKeys::generate(), DeviceKeys::generate());
        let ab = SeatCert::sign(&s.a, s.board, s.b.public(), 2, 1);
        let backdated = SeatRevocation::sign(&s.b, s.board, s.a.id(), 1, 2).unwrap();
        let attempts = [
            vec![ab.clone(), SeatCert::sign(&s.b, s.board, s.b.public(), 0, 1)],
            vec![
                ab.clone(),
                SeatCert::sign(&z1, s.board, z2.public(), 0, 1),
                SeatCert::sign(&z2, s.board, s.b.public(), 0, 1),
            ],
        ];
        for certs in attempts {
            let dir = genesis(members(&certs, std::slice::from_ref(&backdated)), &s.a);
            for anchors in [anchors(&[&s.a, &s.b]), anchors(&[&s.a])] {
                let v = verify_owner_graph_t(&anchors, &none, s.board, &dir, s.b.id()).unwrap();
                assert_eq!(owners(&v), ids(&[&s.a, &s.b]), "the revocation at 1 is moot");
                assert_eq!(v.tenure[&s.b.id().to_hex()].from, 2);
                assert!(!v.tenure.contains_key(&z2.id().to_hex()), "no throwaway key reached");
            }
        }
        // B, entered at 2, certifies C at 0: a certificate before its issuer
        // entered reaches no one; at 2 it does.
        let early = SeatCert::sign(&s.b, s.board, s.c.public(), 0, 1);
        let dir = genesis(members(&[ab.clone(), early], &[]), &s.a);
        let v = verify_owner_graph_t(&anchors(&[&s.a]), &none, s.board, &dir, s.a.id()).unwrap();
        assert_eq!(owners(&v), ids(&[&s.a, &s.b]));
        let on_time = SeatCert::sign(&s.b, s.board, s.c.public(), 2, 1);
        let dir = genesis(members(&[ab.clone(), on_time], &[]), &s.a);
        let v = verify_owner_graph_t(&anchors(&[&s.a]), &none, s.board, &dir, s.a.id()).unwrap();
        assert_eq!(owners(&v), ids(&[&s.a, &s.b, &s.c]));
        // An entry this device saved is never moved, even with the
        // admitting certificate left out of the directory.
        let known = Known { entered: [(s.b.id().to_hex(), 2)].into(), ..Known::default() };
        let selfish = SeatCert::sign(&s.b, s.board, s.b.public(), 0, 1);
        let dir = members(&[selfish], &[backdated]);
        let v = verify_owner_graph(&anchors(&[&s.a, &s.b]), &known, &none, s.board, &dir, s.b.id())
            .unwrap();
        assert_eq!(owners(&v), ids(&[&s.a, &s.b]));
        assert_eq!(v.tenure[&s.b.id().to_hex()].from, 2);
    }

    /// A-H1 (T-1636): a device's entry is the chain's now, never a saved
    /// date. Once the certificate that admitted C falls (its issuer B cut
    /// before it), C is not reached; certified again later, C enters at the
    /// later epoch. And a poison certificate from B dating C near `u32::MAX`
    /// holds nothing once A cuts B and certifies C at 1, though that date was
    /// saved: C enters at 1.
    #[test]
    fn a_device_enters_where_a_valid_path_says_never_at_a_saved_date() {
        let s = seat();
        let none = BTreeSet::new();
        let ab = SeatCert::sign(&s.a, s.board, s.b.public(), 0, 1);
        let bc = SeatCert::sign(&s.b, s.board, s.c.public(), 3, 2);
        let known = |c_at: u32| Known {
            entered: [(s.b.id().to_hex(), 0), (s.c.id().to_hex(), c_at)].into(),
            genesis: Some(s.a.public()),
            ..Known::default()
        };
        let a_cuts_b = SeatRevocation::sign(&s.a, s.board, s.b.id(), 2, 3).unwrap();
        let dir = members(&[ab.clone(), bc.clone()], std::slice::from_ref(&a_cuts_b));
        let v = verify_owner_graph(&anchors(&[&s.a]), &known(3), &none, s.board, &dir, s.a.id())
            .unwrap();
        assert!(!v.tenure.contains_key(&s.c.id().to_hex()), "C's admission fell with B's cut");
        let ac = SeatCert::sign(&s.a, s.board, s.c.public(), 5, 4);
        let dir = members(&[ab.clone(), bc, ac], &[a_cuts_b]);
        let v = verify_owner_graph(&anchors(&[&s.a]), &known(3), &none, s.board, &dir, s.a.id())
            .unwrap();
        assert_eq!(v.tenure[&s.c.id().to_hex()].from, 5, "re-admitted at the later epoch");
        // The poison: B dates C at u32::MAX - 1, and that was saved.
        let poison = SeatCert::sign(&s.b, s.board, s.c.public(), u32::MAX - 1, 5);
        let a_cuts_b_at_1 = SeatRevocation::sign(&s.a, s.board, s.b.id(), 1, 6).unwrap();
        let ac1 = SeatCert::sign(&s.a, s.board, s.c.public(), 1, 7);
        let dir = members(&[ab, poison, ac1], &[a_cuts_b_at_1]);
        let v = verify_owner_graph(
            &anchors(&[&s.a]),
            &known(u32::MAX - 1),
            &none,
            s.board,
            &dir,
            s.a.id(),
        )
        .unwrap();
        assert_eq!(v.tenure[&s.c.id().to_hex()].from, 1, "the poison holds nothing");
        assert!(owners(&v).contains(&s.c.id().to_hex()));
        // A saved entry for the genesis owner is never its own entry.
        let lying = Known { entered: [(s.a.id().to_hex(), 9)].into(), ..known(1) };
        let v =
            verify_owner_graph(&anchors(&[&s.a]), &lying, &none, s.board, &dir, s.a.id()).unwrap();
        assert_eq!(v.tenure[&s.a.id().to_hex()].from, 0);
    }

    /// Forward-dating: a co-owner cannot gag the genesis owner with a poison
    /// certificate naming it at `u32::MAX` (directly or through throwaway
    /// keys); the genesis owner entered at 0 and still revokes it.
    #[test]
    fn a_poison_certificate_cannot_forward_date_the_genesis_owner() {
        let s = seat();
        let none = BTreeSet::new();
        let z = DeviceKeys::generate();
        let ab = SeatCert::sign(&s.a, s.board, s.b.public(), 1, 1);
        // Directly, and through a key no owner ever certified (`Z -> Z -> A`).
        let poison = [
            SeatCert::sign(&s.b, s.board, s.a.public(), u32::MAX, 2),
            SeatCert::sign(&z, s.board, z.public(), 0, 2),
            SeatCert::sign(&z, s.board, s.a.public(), u32::MAX, 3),
        ];
        let a_cuts_b = SeatRevocation::sign(&s.a, s.board, s.b.id(), 2, 4).unwrap();
        let mut certs = vec![ab];
        certs.extend(poison);
        let dir = genesis(members(&certs, std::slice::from_ref(&a_cuts_b)), &s.a);
        for anchors in [anchors(&[&s.a, &s.b]), anchors(&[&s.a])] {
            let v = verify_owner_graph_t(&anchors, &none, s.board, &dir, s.a.id()).unwrap();
            assert_eq!(owners(&v), ids(&[&s.a]), "the genesis owner revoked B");
            assert_eq!(v.tenure[&s.a.id().to_hex()].from, 0);
            assert_eq!(v.tenure[&s.b.id().to_hex()].until, 2);
        }
        // The genesis owner known to this device is 0 whatever the
        // directory names as its genesis.
        let known = Known { genesis: Some(s.a.public()), ..Known::default() };
        let mut lying = dir.clone();
        lying.genesis_owner = Some(z.id().to_hex());
        let v =
            verify_owner_graph(&anchors(&[&s.a, &s.b]), &known, &none, s.board, &lying, s.a.id())
                .unwrap();
        assert_eq!(owners(&v), ids(&[&s.a]));
    }

    /// The directory lists `keys` as a member, keys and all.
    fn listing(mut m: SharedMembers, keys: &DeviceKeys) -> SharedMembers {
        m.members.push(mesimon_core::team::SharedMember {
            device: keys.id().to_hex(),
            sign: mesimon_team::hex::encode(&keys.public().sign),
            kex: mesimon_team::hex::encode(&keys.public().kex),
            display_name: "Amit".into(),
            role: "owner".into(),
            active: true,
        });
        m
    }

    /// A computer linked or invited by co-owner B trusts B alone. B's
    /// directory names the genesis owner A, still active, and A's other
    /// branch D: both verify alongside B, since B (whom the newcomer trusts)
    /// signed it and A's chain reaches B. A stranger forging a genesis of its
    /// own does not, and A revoking B leaves B no author.
    #[test]
    fn a_newcomer_trusting_a_co_owner_verifies_the_active_genesis_owner_too() {
        let s = seat();
        let none = BTreeSet::new();
        let d = DeviceKeys::generate();
        let ab = SeatCert::sign(&s.a, s.board, s.b.public(), 0, 1);
        let b_only = anchors(&[&s.b]);
        // B links C.
        let bc = SeatCert::sign(&s.b, s.board, s.c.public(), 0, 2);
        let dir = listing(genesis(members(&[ab.clone(), bc.clone()], &[]), &s.a), &s.a);
        let v = verify_owner_graph_t(&b_only, &none, s.board, &dir, s.b.id()).unwrap();
        assert_eq!(owners(&v), ids(&[&s.a, &s.b, &s.c]));
        assert_eq!(v.tenure[&s.a.id().to_hex()].from, 0);
        // B invites a teammate: the seat is A and B.
        let dir = listing(genesis(members(std::slice::from_ref(&ab), &[]), &s.a), &s.a);
        let v = verify_owner_graph_t(&b_only, &none, s.board, &dir, s.b.id()).unwrap();
        assert_eq!(owners(&v), ids(&[&s.a, &s.b]));
        // A's other branch, A -> D.
        let ad = SeatCert::sign(&s.a, s.board, d.public(), 0, 3);
        let dir = listing(genesis(members(&[ab.clone(), ad], &[]), &s.a), &s.a);
        let v = verify_owner_graph_t(&b_only, &none, s.board, &dir, s.b.id()).unwrap();
        assert_eq!(owners(&v), ids(&[&s.a, &s.b, &d]));
        // Without the genesis owner named, B's anchor alone is all there is.
        let dir = members(&[ab.clone(), bc.clone()], &[]);
        let v = verify_owner_graph_t(&b_only, &none, s.board, &dir, s.b.id()).unwrap();
        assert_eq!(owners(&v), ids(&[&s.b, &s.c]));

        // A rogue forges a genesis that certifies B and itself, and signs.
        let (fake, rogue) = (DeviceKeys::generate(), DeviceKeys::generate());
        let forged = [
            SeatCert::sign(&fake, s.board, s.b.public(), 0, 1),
            SeatCert::sign(&fake, s.board, rogue.public(), 0, 1),
        ];
        let dir = listing(genesis(members(&forged, &[]), &fake), &fake);
        assert_eq!(
            verify_owner_graph_t(&b_only, &none, s.board, &dir, rogue.id()),
            Err(SeatError::Author),
            "B never vouched for the rogue"
        );

        // A revokes B: B's directory saying so leaves B no authority.
        let a_cuts_b = SeatRevocation::sign(&s.a, s.board, s.b.id(), 1, 4).unwrap();
        let dir = listing(genesis(members(&[ab, bc], &[a_cuts_b]), &s.a), &s.a);
        assert_eq!(
            verify_owner_graph_t(&b_only, &none, s.board, &dir, s.b.id()),
            Err(SeatError::Author)
        );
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
            verify_owner_graph_t(&anchors(&[&s.a]), &none, s.board, &dir, s.a.id()),
            Err(SeatError::TooMany)
        );
        let long = vec![certs[0].clone(); MAX_SEAT_HISTORY + 1];
        assert_eq!(
            verify_owner_graph_t(&anchors(&[&s.a]), &none, s.board, &members(&long, &[]), s.a.id()),
            Err(SeatError::History)
        );
        // Every anchor revoked and nothing else: no owner.
        let known: BTreeSet<DeviceId> = [s.a.id()].into();
        assert_eq!(
            verify_owner_graph_t(&anchors(&[&s.a]), &known, s.board, &members(&[], &[]), s.a.id()),
            Err(SeatError::NoOwner)
        );
    }

    /// ASTRA-H (T-1627): a revocation the chain ignores is never returned,
    /// so a stranger's word cannot mark the genesis owner revoked here.
    #[test]
    fn an_ignored_revocation_is_never_returned() {
        let s = seat();
        let x = DeviceKeys::generate();
        let ab = SeatCert::sign(&s.a, s.board, s.b.public(), 0, 1);
        let stranger = SeatRevocation::sign(&x, s.board, s.a.id(), 3, 2).unwrap();
        let other_board = SeatRevocation::sign(&s.b, BoardId::random(), s.a.id(), 3, 2).unwrap();
        let real = SeatRevocation::sign(&s.a, s.board, s.b.id(), 2, 3).unwrap();
        let dir = members(&[ab], &[stranger, other_board, real.clone()]);
        let none = BTreeSet::new();
        let v = verify_owner_graph_t(&anchors(&[&s.a]), &none, s.board, &dir, s.a.id()).unwrap();
        assert_eq!(v.revocations, vec![real], "only the accepted one");
        assert_eq!(v.cutoffs, [(s.b.id().to_hex(), 2)].into());
        assert_eq!(owners(&v), ids(&[&s.a]));
    }

    /// ASTRA-H (T-1627): a cutoff this device already accepted holds in
    /// every traversal. A directory that leaves the revocation out brings
    /// back neither the revoked device nor what it certified past it.
    #[test]
    fn a_known_cutoff_holds_when_a_directory_omits_its_revocation() {
        let s = seat();
        let ab = SeatCert::sign(&s.a, s.board, s.b.public(), 0, 1);
        let bc = SeatCert::sign(&s.b, s.board, s.c.public(), 3, 2);
        let omitted = members(&[ab, bc], &[]);
        let none = BTreeSet::new();
        let open = verify_owner_graph_t(&anchors(&[&s.a]), &none, s.board, &omitted, s.a.id());
        assert_eq!(owners(&open.unwrap()), ids(&[&s.a, &s.b, &s.c]), "without the cutoff");
        let known = Known {
            genesis: Some(s.a.public()),
            cutoffs: [(s.b.id(), 2)].into(),
            ..Known::default()
        };
        let revoked: BTreeSet<DeviceId> = [s.b.id()].into();
        let v =
            verify_owner_graph(&anchors(&[&s.a]), &known, &revoked, s.board, &omitted, s.a.id())
                .unwrap();
        assert_eq!(owners(&v), ids(&[&s.a]), "B and the C it certified past its cutoff");
        assert_eq!(v.cutoffs, [(s.b.id().to_hex(), 2)].into());
        assert_eq!(v.tenure[&s.b.id().to_hex()].until, 2);
    }
}
