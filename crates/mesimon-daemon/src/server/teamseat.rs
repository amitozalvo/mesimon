//! The seat on the writer (T-1612): "Link my computer", the owner chain,
//! and the seat's own keys.
//!
//! One person's computers co-own a board. A computer already in the seat
//! mints a `LINK-` code (`TeamMintLink`) and keeps it in memory; the new
//! computer claims it (`TeamClaimLink`) after checking, off the writer, that
//! its checkout may hold the board; both screens show the same six
//! characters; the person confirms on the first (`TeamConfirmLink`), which
//! certifies the new computer and hands it every board key. The claimer
//! opens nothing until the board's own record names its repository.
//!
//! Every member trusts a co-owner only through `verify_owner_graph`: a chain
//! of seat certificates from what it already trusts. A key wrapped by a
//! computer it does not know yet is opened tentatively, with the directory
//! that vouches for it, and kept only if the chain holds (S1).
use super::*;
use crate::team::repo_id::{self, RepoInfo};
use crate::team::state::AwaitingRepo;
use crate::team::verify::{self, VerifiedSeat};
use mesimon_core::team::{
    RepoFingerprint, SharedSeatVault, SharedWrappedKey, TeamPendingLink, TeamSeatDevice,
    BOARD_OBJECT, SEAT_VAULT_OBJECT,
};
use mesimon_team::crypto::{
    DeviceKeys, DevicePublic, SeatCert, SeatKey, WrappedKey, MAX_SEAT_HISTORY,
};
use mesimon_team::link::LinkCode;
use mesimon_team::wire::MemberStanding;
use std::collections::BTreeMap;

/// What the relay serves of the seat's contract (`TeamCapabilities`). A
/// relay from before answers `InvalidRequest`: none of it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Capabilities {
    pub frame_safe_sync: bool,
    pub seat_plane: bool,
    pub link_v2: bool,
}

/// The code this computer minted, in memory only: a restart forgets it, and
/// only its claim id's hash and its tag ever reached the relay.
pub(super) struct LinkGrant {
    pub code: LinkCode,
    /// Unix seconds, once the relay registered it.
    pub expires_at: Option<u64>,
}

/// The code this computer is claiming, until the relay names the board.
pub(super) struct LinkClaim {
    pub code: LinkCode,
    pub allow_empty_repo: bool,
    pub repo: Option<RepoInfo>,
}

/// A claimer whose proof this computer's code verified.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PendingLinkSeen {
    pub device: DeviceId,
    pub public: DevicePublic,
    pub display_name: String,
    pub sas: String,
}

/// The seat vault in flight and the keys it commits once accepted.
pub(super) struct VaultPut {
    pub operation: String,
    pub revision: u64,
    pub keys: BTreeMap<u32, SeatKey>,
}

/// A git read a seat command needed, done off the writer.
pub(crate) enum RepoCheck {
    /// The fingerprint a link code's board record carries.
    Grant(RepoFingerprint),
    /// Whether this checkout may hold a linked board.
    Claim(Result<RepoInfo, String>),
}

/// A directory that verified: its members, and the seat its chain names.
pub(super) struct Checked {
    verified: BTreeMap<String, VerifiedMember>,
    pub(super) seat: VerifiedSeat,
}

/// Check a directory against what this device trusts. `None` refuses it.
pub(super) fn check_directory(
    state: &TeamState,
    board: BoardId,
    members: &mesimon_core::team::SharedMembers,
    author: DeviceId,
) -> Option<Checked> {
    let seat = verify::verify_owner_graph(
        state.anchors(),
        &known_seat(state),
        &state.revoked_devices(),
        board,
        members,
        author,
    )
    .ok()?;
    let mut verified = BTreeMap::new();
    for m in &members.members {
        let pin = VerifiedMember::from_shared(m)?;
        if state.verified_members.get(&m.device).is_some_and(|p| p.public != pin.public)
            || verified.insert(m.device.clone(), pin).is_some()
        {
            return None;
        }
    }
    // The owners the directory lists are exactly the owners its chain
    // names, keys and all: no listed owner without a certificate, no
    // certified owner missing.
    let listed: BTreeMap<&String, &VerifiedMember> =
        verified.iter().filter(|(_, p)| p.active && p.role == Role::Owner).collect();
    if listed.len() != seat.owners.len()
        || !seat
            .owners
            .iter()
            .all(|(id, public)| listed.get(id).is_some_and(|p| p.public == *public))
    {
        return None;
    }
    Some(Checked { verified, seat })
}

/// What this device already knows of the seat, which no directory moves:
/// each saved entry epoch, and the genesis owner it learned first.
fn known_seat(state: &TeamState) -> verify::Known {
    let genesis = state.genesis_owner.as_ref().and_then(|id| {
        state
            .seat_tenure
            .get(id)
            .map(|t| t.public)
            .or_else(|| state.trust_anchors.get(id).copied())
            .or_else(|| state.verified_members.get(id).map(|p| p.public))
            .filter(|p| p.id().to_hex() == *id)
    });
    verify::Known {
        entered: state.seat_tenure.iter().map(|(id, t)| (id.clone(), t.from)).collect(),
        genesis,
        cutoffs: state
            .revocation_cutoffs
            .iter()
            .filter_map(|(id, at)| Some((DeviceId::parse(id)?, *at)))
            .collect(),
        certs: state.seat_certs.clone(),
    }
}

/// Make a verified directory this device's authority, in one change: the
/// members, the owners, the seat's history, the membership revision and
/// this device's role. The owners never become trust pins (T-1631): only
/// the founder the directory names is pinned, once its chain verified.
///
/// True when it promoted a claimed link to an owner. The seat plane was
/// withheld from this computer while it was pending, so its read starts
/// again from the board's first record (the cursor is reset here).
pub(super) fn commit_directory(
    state: &mut TeamState,
    keys: &DeviceKeys,
    checked: Checked,
    members: &mesimon_core::team::SharedMembers,
    revision: u64,
    body: &RecordBody,
) -> bool {
    let mut promoted = false;
    let mine = checked
        .verified
        .get(&keys.id().to_hex())
        .filter(|p| p.active && p.public == keys.public())
        .map(|p| p.role);
    match mine {
        Some(role) => {
            state.role = role.word().into();
            if role == Role::Owner && state.link_sas.take().is_some() {
                state.cursor = 0;
                promoted = true;
            }
        }
        // A claimed link waits for the directory that names it.
        None if state.link_sas.is_some() => {}
        None => state.role = Role::Viewer.word().into(),
    }
    state.verified_members = checked.verified;
    state.trust_anchors = checked.seat.owners.clone();
    state.verified_owners = checked.seat.owners;
    // The history only grows: a directory that drops a certificate or a
    // revocation never takes it from this device's copy.
    for c in checked.seat.certs {
        if !state.seat_certs.contains(&c) {
            state.seat_certs.push(c);
        }
    }
    // Only the revocations the chain accepted (T-1627), and their cutoffs
    // apart: one it ignored is never kept, so it can neither mark a device
    // revoked here nor be republished as this device's word.
    for r in checked.seat.revocations {
        if !state.revocations.contains(&r) {
            state.revocations.push(r);
        }
    }
    for (id, at) in &checked.seat.cutoffs {
        state.cut(id, *at);
    }
    // The seat's history is what the chain reaches now (T-1636, A-H1): a
    // device whose admission no valid certificate path carries any more (a
    // revocation of its issuer arrived that cuts before it) held no
    // authority, so its tenure goes and no key it wrapped is opened by it.
    // Its entry is the chain's, from every certificate this device kept
    // (so a directory leaving one out moves nothing), and a later directory
    // may add a revocation, never lift one.
    let reached = checked.seat.tenure;
    state.seat_tenure.retain(|id, _| reached.contains_key(id));
    for (id, t) in reached {
        match state.seat_tenure.get_mut(&id) {
            Some(held) if held.public == t.public => {
                held.from = t.from;
                held.until = held.until.min(t.until);
            }
            Some(_) => {}
            None => {
                state.seat_tenure.insert(id, t);
            }
        }
    }
    if state.genesis_owner.is_none() {
        state.genesis_owner = members.genesis_owner.clone();
    }
    // The founder, as the verified chain reached it, roots every later
    // check (T-1631): a computer linked by a co-owner keeps the seat when
    // that co-owner is revoked.
    let founder =
        state.genesis_owner.clone().and_then(|g| state.seat_tenure.get(&g).map(|t| (g, t.public)));
    if let Some((g, public)) = founder {
        if !state.trust_pins.contains_key(&g) {
            state.pin_trust(&g, public);
        }
    }
    state.membership_revision = revision;
    let object = ObjectId(MEMBERS_OBJECT).to_hex();
    state.remember_revision(&object, revision);
    state.published.insert(
        object,
        Published {
            revision,
            digest: project::digest(body),
            ticket_scalars: None,
            kind: "members".into(),
            by: None,
        },
    );
    promoted
}

/// Revoke a co-owner of the seat here: a revocation signed by this device,
/// naming the epoch the rotation after it mints. False when `device` is
/// this one.
pub(super) fn revoke_seat_owner(
    state: &mut TeamState,
    keys: &DeviceKeys,
    board: BoardId,
    device: DeviceId,
) -> bool {
    let epoch = state.current_epoch().unwrap_or(0).saturating_add(1);
    let Ok(revocation) =
        mesimon_team::crypto::SeatRevocation::sign(keys, board, device, epoch, now_secs())
    else {
        return false;
    };
    let id = device.to_hex();
    state.revocations.push(revocation);
    state.cut(&id, epoch);
    state.verified_owners.remove(&id);
    state.trust_anchors.remove(&id);
    if let Some(t) = state.seat_tenure.get_mut(&id) {
        t.until = t.until.min(epoch);
    }
    if let Some(member) = state.verified_members.get_mut(&id) {
        member.active = false;
    }
    true
}

/// The directory a seat owner publishes: the members it verified and the
/// seat's history, so every member can check the chain itself.
pub(super) fn directory_body(state: &TeamState) -> RecordBody {
    RecordBody::new(SharedObject::Members(SharedMembers {
        members: state.verified_members.values().map(VerifiedMember::shared).collect(),
        genesis_owner: state.genesis_owner.clone(),
        seat_certs: state.seat_certs.iter().map(verify::shared_cert).collect(),
        revocations: state.revocations.iter().map(verify::shared_revocation).collect(),
    }))
}

/// Whether the board's repository is this checkout's. A side with no
/// history (an empty `git init`, a board shared before its first commit)
/// matches only with the person's `--allow-empty-repo`.
pub(super) fn repo_matches(awaiting: &AwaitingRepo, board: Option<&RepoFingerprint>) -> bool {
    let board = board.cloned().unwrap_or_default();
    if awaiting.fingerprint.roots.is_empty() || board.roots.is_empty() {
        return awaiting.allow_empty_repo;
    }
    board.matches(&awaiting.fingerprint)
}

/// A wrap in core's hex mirror and back: the same JSON both ways.
fn mirror<A: serde::Serialize, B: serde::de::DeserializeOwned>(a: &A) -> Option<B> {
    serde_json::to_value(a).and_then(serde_json::from_value).ok()
}

impl Daemon {
    // ---- the person's commands -------------------------------------------

    /// "Link my computer", on a computer already in the seat.
    pub(in crate::server) fn team_mint_link(&mut self) -> Response {
        if !self.team_sharing() {
            return err(TEAMS_OFF);
        }
        if !self.team.signed_in() {
            return err("sign in to the relay first");
        }
        let Some(keys) = self.team.device.as_ref().and_then(|d| d.keys()) else {
            return err("sign in first");
        };
        let Some(state) = self.team.state.as_ref() else { return err("share the board first") };
        if !state.is_owner() || !state.is_seat_owner(&keys.id()) || state.awaiting_repo.is_some() {
            return err("only a computer in this board's seat can link another");
        }
        if self.team.caps.is_some_and(|c| !c.link_v2) {
            return err("this relay cannot link computers yet");
        }
        if state.seat_certs.len() >= MAX_SEAT_HISTORY {
            return err("this board's seat has linked as many computers as it keeps");
        }
        if self.team.inflight.contains(&Tag::MintLink) || self.team.busy == Some("linking") {
            return err("a link code is already being made");
        }
        self.team.busy = Some("linking");
        self.team.error = None;
        let root = self.paths.repo_root.clone();
        self.off_writer(move || Msg::TeamRepo(RepoCheck::Grant(repo_id::fingerprint(&root))));
        Response::Ok
    }

    /// On the new computer: claim a code typed from the other's screen.
    pub(in crate::server) fn team_claim_link(
        &mut self,
        code: String,
        allow_empty_repo: bool,
    ) -> Response {
        if !self.team_sharing() {
            return err(TEAMS_OFF);
        }
        if !self.team.signed_in() {
            return err("sign in to the relay first");
        }
        let Ok(code) = LinkCode::parse(&code) else {
            return err("a link code is LINK and 32 letters and digits, in groups of four");
        };
        if self.team.state.is_some() {
            return err("this board is already shared; link from a checkout whose board is not");
        }
        if self.team.claim.is_some() {
            return err("a link is already being claimed");
        }
        if !self.board.tickets.is_empty() {
            return err(
                "this checkout's board already has tickets; link from a checkout whose board is empty",
            );
        }
        if self.team.caps.is_some_and(|c| !c.link_v2) {
            return err("this relay cannot link computers yet");
        }
        self.team.claim = Some(LinkClaim { code, allow_empty_repo, repo: None });
        self.team.busy = Some("linking");
        self.team.error = None;
        let root = self.paths.repo_root.clone();
        self.off_writer(move || Msg::TeamRepo(RepoCheck::Claim(repo_id::inspect_checkout(&root))));
        Response::Ok
    }

    /// The person compared both screens' codes. A6: the claimer's keys are
    /// saved before the relay hears of it, so a restart finishes the job.
    pub(in crate::server) fn team_confirm_link(&mut self, device: String) -> Response {
        let Some(seen) = DeviceId::parse(&device)
            .and_then(|id| self.team.pending_links.iter().find(|p| p.device == id).cloned())
        else {
            return err("no computer with that id is waiting to link");
        };
        let Some(state) = self.team.state.as_mut() else { return err("share the board first") };
        let id = seen.device.to_hex();
        state.confirmed_links.insert(id.clone(), seen.public);
        if !self.team_save() {
            if let Some(state) = self.team.state.as_mut() {
                state.confirmed_links.remove(&id);
            }
            return err("could not save the confirmation; confirm again");
        }
        self.team.busy = Some("linking");
        self.team.error = None;
        self.team_drive_confirm();
        Response::Ok
    }

    /// Let one of the person's computers go from the seat: a lost one, or
    /// to make room. Never this computer: another of the seat releases it.
    pub(in crate::server) fn team_release_seat_device(&mut self, device: String) -> Response {
        if !self.team.signed_in() {
            return err("sign in to the relay first");
        }
        let Some(device) = DeviceId::parse(&device) else { return err("no such computer") };
        if self.team.device.as_ref().and_then(|d| d.keys()).is_some_and(|k| k.id() == device) {
            return err("release this computer from another of your computers");
        }
        // A computer let go of is no owner of this board any more: a signed
        // revocation and a rotation, as removing a member does, so no
        // directory names it again and no key past it reaches it.
        if self.team.state.as_ref().is_some_and(|s| s.is_seat_owner(&device)) {
            if let Response::Err { message } = self.team_revoke(device.to_hex()) {
                return err(message);
            }
        }
        self.team.busy = Some("releasing");
        self.team.error = None;
        self.team.call(Tag::ReleaseSeatDevice, Request::ReleaseSeatDevice { device });
        Response::Ok
    }

    /// Owe the relay these withdrawals (T-1627): each browser from a seat
    /// computer's Remote Control board, saved before any is sent, and sent
    /// again every pull until the relay acknowledges it. False if the debt
    /// could not be saved.
    pub(in crate::server) fn team_owe_control_revokes(
        &mut self,
        owed: &[(BoardId, DeviceId)],
    ) -> bool {
        let Some(state) = self.team.state.as_mut() else { return owed.is_empty() };
        let before = state.owed_control_revokes.clone();
        for (board, browser) in owed {
            state.owed_control_revokes.insert((board.to_hex(), browser.to_hex()));
        }
        if state.owed_control_revokes == before {
            self.team_drain_control_revokes();
            return true;
        }
        if !self.team_save() {
            if let Some(state) = self.team.state.as_mut() {
                state.owed_control_revokes = before;
            }
            return false;
        }
        self.team_drain_control_revokes();
        true
    }

    /// Every withdrawal still owed, one call per pair in flight.
    pub(super) fn team_drain_control_revokes(&mut self) {
        let Some(team_board) = self.team.board() else { return };
        let owed: Vec<(String, String)> = self
            .team
            .state
            .as_ref()
            .map(|s| s.owed_control_revokes.iter().cloned().collect())
            .unwrap_or_default();
        for (board, browser) in owed {
            let (Some(control_board), Some(device)) =
                (BoardId::parse(&board), DeviceId::parse(&browser))
            else {
                continue;
            };
            self.team.call(
                Tag::RevokeControlPeer(board, browser),
                Request::RevokeControlPeer { team_board, control_board, browser: device },
            );
        }
    }

    /// The relay's answer to one owed withdrawal: acknowledged (or the board
    /// or browser is gone there), the debt is paid; otherwise it stays owed.
    pub(super) fn team_on_control_revoke(
        &mut self,
        board: String,
        browser: String,
        result: Result<Wire, ErrorCode>,
    ) {
        match result {
            Ok(_) | Err(ErrorCode::NotFound) => {
                if let Some(state) = self.team.state.as_mut() {
                    if state.owed_control_revokes.remove(&(board, browser)) {
                        self.team.state_dirty = true;
                    }
                }
            }
            // The control board is a member's but not bound to this team
            // board yet (T-1631, A-H6): the relay's lock, owed until its host
            // publishes the binding; kept and sent again next pull.
            Err(ErrorCode::StaleRevision) => {}
            Err(code) => self.team.error = Some(format!("withdrawing a browser: {code}")),
        }
    }

    /// Owe the relay this member's or seat computer's removal (T-1627):
    /// saved with the removal, sent again every pull until acknowledged.
    pub(super) fn team_drain_revokes(&mut self) {
        let Some(board) = self.team.board() else { return };
        let owed: Vec<String> = self
            .team
            .state
            .as_ref()
            .map(|s| s.owed_revokes.iter().cloned().collect())
            .unwrap_or_default();
        for id in owed {
            let Some(device) = DeviceId::parse(&id) else { continue };
            self.team.call(Tag::Revoke(id), Request::Revoke { board, device });
        }
    }

    /// The relay's answer to one owed removal.
    pub(super) fn team_on_revoked(&mut self, id: String, result: Result<Wire, ErrorCode>) {
        match result {
            // Refused for good (this computer may not remove there): no
            // longer owed, and said.
            Err(code @ (ErrorCode::Denied | ErrorCode::InvalidRequest)) => {
                if let Some(state) = self.team.state.as_mut() {
                    state.owed_revokes.remove(&id);
                }
                self.team.state_dirty = true;
                self.team.fail("removing", code);
            }
            Ok(_) | Err(ErrorCode::NotFound) => {
                if let Some(state) = self.team.state.as_mut() {
                    state.owed_revokes.remove(&id);
                }
                self.team.state_dirty = true;
                if self.team.busy == Some("removing") {
                    self.team.busy = None;
                }
                self.team.rotate_after_members = true;
                self.team.want_members = true;
            }
            Err(code) => self.team.fail("removing", code),
        }
    }

    /// Certified co-owners the relay's roster lists as left or revoked, or
    /// a seat listing left out twice running, with no revocation here yet.
    /// The relay's word alone never revokes (FABLE-M7, T-1627): a signed
    /// revocation is permanent, so the person is told and decides, through
    /// Sharing's remove.
    pub(super) fn team_note_seat_suspects(&mut self, suspects: BTreeSet<String>) {
        if suspects == self.team.seat_suspects {
            return;
        }
        self.team.seat_suspects = suspects;
        self.notices.retain(|n| n.kind != "team_seat_suspect");
        let Some(state) = self.team.state.as_ref() else { return };
        let names: Vec<String> = self
            .team
            .seat_suspects
            .iter()
            .map(|id| {
                state
                    .verified_members
                    .get(id)
                    .map(|m| mesimon_core::text::scrub_text(&m.display_name))
                    .filter(|n| !n.trim().is_empty())
                    .unwrap_or_else(|| format!("computer {}", &id[..id.len().min(8)]))
            })
            .collect();
        if names.is_empty() {
            return;
        }
        for id in &self.team.seat_suspects {
            self.feed.board_detail("relay", "team_seat_suspect", "noticed", id);
        }
        self.notices.push(Notice::new(
            "team_seat_suspect",
            format!(
                "the relay no longer lists {} in this board's seat ∙ it still is one of its owners ∙ \
                 Remove it in Esc › Sharing if it is lost or gone",
                names.join(", ")
            ),
        ));
    }

    /// Every certified co-owner the relay's roster lists as left or revoked,
    /// with no revocation here yet: noticed, never revoked by itself.
    pub(super) fn team_see_phantom_owners(&mut self, keys: &DeviceKeys) {
        let Some(state) = self.team.state.as_ref() else { return };
        let revoked = state.revoked_devices();
        let mut phantoms: BTreeSet<String> = state
            .verified_owners
            .keys()
            .filter(|id| {
                DeviceId::parse(id).is_some_and(|d| {
                    d != keys.id()
                        && !revoked.contains(&d)
                        && state
                            .members
                            .iter()
                            .any(|m| m.device == d && m.status != MemberStatus::Active)
                })
            })
            .cloned()
            .collect();
        phantoms.extend(self.team.seat_absent_twice.iter().cloned());
        self.team_note_seat_suspects(phantoms);
    }

    /// A certified co-owner the seat no longer lists in two readings running
    /// (T-1617's edge: a computer that signed out released its place, and
    /// stayed a certified owner of the board): noticed for the person, who
    /// removes it if it is gone (FABLE-M7, T-1627). One reading is never
    /// enough: a listing taken before a link was confirmed leaves the new
    /// computer out. A confirmation still owed, or a listing that leaves
    /// this computer out, notices nothing.
    pub(super) fn team_revoke_released_owners(&mut self) {
        let Some(keys) = self.team.device.as_ref().and_then(|d| d.keys()) else { return };
        let me = keys.id();
        let listed: BTreeSet<String> =
            self.team.seat_devices.iter().map(|d| d.device.to_hex()).collect();
        let Some(state) = self.team.state.as_ref() else { return };
        if !state.is_attested_same_seat(&me)
            || !listed.contains(&me.to_hex())
            || self.team.grant.is_some()
            || !state.confirmed_links.is_empty()
            || self.team.inflight.iter().any(|t| matches!(t, Tag::ConfirmLink(_)))
        {
            self.team.seat_absent.clear();
            self.team.seat_absent_twice.clear();
            self.team_see_phantom_owners(&keys);
            return;
        }
        let revoked = state.revoked_devices();
        let absent: BTreeSet<String> = state
            .verified_owners
            .keys()
            .filter(|id| **id != me.to_hex() && !listed.contains(*id))
            .filter(|id| DeviceId::parse(id).is_some_and(|d| !revoked.contains(&d)))
            .cloned()
            .collect();
        self.team.seat_absent_twice =
            absent.intersection(&self.team.seat_absent).cloned().collect();
        self.team.seat_absent = absent;
        self.team_see_phantom_owners(&keys);
    }

    // ---- results -------------------------------------------------------------

    pub(in crate::server) fn on_team_repo(&mut self, check: RepoCheck) {
        match check {
            RepoCheck::Grant(fingerprint) => self.team_grant_with(fingerprint),
            RepoCheck::Claim(result) => self.team_claim_with(result),
        }
        if self.team.state_dirty {
            self.team_save();
        }
        self.broadcast();
    }

    pub(super) fn team_grant_with(&mut self, fingerprint: RepoFingerprint) {
        let Some(keys) = self.team.device.as_ref().and_then(|d| d.keys()) else {
            self.team.busy = None;
            return;
        };
        let Some(state) = self.team.state.as_mut() else {
            self.team.busy = None;
            return;
        };
        let Some(board) = state.board_id() else { return };
        if state.repo_fingerprint.as_ref() != Some(&fingerprint) {
            state.repo_fingerprint = Some(fingerprint);
            self.team.state_dirty = true;
        }
        let code = LinkCode::mint();
        let granter_tag = code.granter_tag(board, &keys.public());
        let claim_id_hash = code.claim_id_hash();
        self.team.grant = Some(LinkGrant { code, expires_at: None });
        self.team.pending_links.clear();
        self.team.call(Tag::MintLink, Request::MintLink { board, claim_id_hash, granter_tag });
        // The board's record carries the fingerprint the claimer checks.
        self.team_after_broadcast();
    }

    pub(super) fn team_on_link_minted(&mut self, result: Result<Wire, ErrorCode>) {
        match result {
            Ok(Wire::LinkMinted { expires_at }) => {
                if let Some(grant) = self.team.grant.as_mut() {
                    grant.expires_at = Some(expires_at);
                }
                self.team.busy = None;
                self.team.want_members = true;
            }
            Ok(other) => {
                self.team.grant = None;
                self.team.busy = None;
                self.team.error =
                    Some(format!("unexpected relay answer to a link: {}", other_word(&other)));
            }
            Err(code) => {
                self.team.grant = None;
                self.team.fail("linking", code);
                if code == ErrorCode::GrantLapsed {
                    self.team_on_lapse();
                }
            }
        }
    }

    pub(super) fn team_claim_with(&mut self, result: Result<RepoInfo, String>) {
        let Some(keys) = self.team.device.as_ref().and_then(|d| d.keys()) else { return };
        let Some(claim) = self.team.claim.as_mut() else { return };
        match result {
            Err(why) => {
                self.team.claim = None;
                self.team.busy = None;
                self.team.error = Some(format!("linking: {why}"));
            }
            Ok(info) => {
                let proof = claim.code.claimer_proof(&keys.public());
                let claim_id = *claim.code.claim_id();
                claim.repo = Some(info);
                self.team.call(Tag::ClaimLink, Request::ClaimLink { claim_id, proof });
            }
        }
    }

    /// The relay named the board and the computer that minted the code. Its
    /// tag, keyed by the code, is checked before anything is saved: a relay
    /// that substituted another device cannot mint it.
    pub(super) fn team_on_linked(&mut self, board: BoardId, granter: Member, tag: [u8; 32]) {
        let Some(claim) = self.team.claim.take() else { return };
        self.team.busy = None;
        let Some(keys) = self.team.device.as_ref().and_then(|d| d.keys()) else { return };
        let vouched = granter.device == granter.public.id()
            && granter.role == Role::Owner
            && claim.code.verify_granter_tag(board, &granter.public, &tag);
        if !vouched {
            self.team.error =
                Some("the relay named a computer the link code does not vouch for".into());
            self.team.call(Tag::Leave, Request::Leave { board });
            return;
        }
        if self.team.state.is_some() || !self.board.tickets.is_empty() {
            self.team.error =
                Some("this checkout's board changed while linking; link from an empty one".into());
            self.team.call(Tag::Leave, Request::Leave { board });
            return;
        }
        let fingerprint = claim.repo.map(|r| r.fingerprint).unwrap_or_default();
        let name = mesimon_core::text::scrub_text(&granter.display_name);
        let mut state = TeamState::new(board, Role::Owner, false, name.clone());
        let id = granter.device.to_hex();
        state.verified_owner = Some(keys.id().to_hex());
        state.pin_trust(&id, granter.public);
        state.verified_owners.insert(id.clone(), granter.public);
        state.verified_members.insert(
            id,
            VerifiedMember {
                public: granter.public,
                display_name: name,
                role: Role::Owner,
                active: true,
            },
        );
        state.awaiting_repo = Some(AwaitingRepo {
            fingerprint,
            allow_empty_repo: claim.allow_empty_repo,
            matched: false,
        });
        state.link_sas = Some(claim.code.sas_code(board, &granter.public, &keys.public()));
        // Note bodies stay here until the board's own record says the owner
        // shares them (T-1627): titles only is the safe default.
        state.notes_withheld = true;
        state.members = vec![granter];
        self.team.state = Some(state);
        if !self.team_save() {
            self.team.state = None;
            self.team.call(Tag::Leave, Request::Leave { board });
            return;
        }
        self.team_link_notice();
        self.team.want_members = true;
        self.team.want_keys = true;
        self.team.call(Tag::Boards, Request::Boards);
    }

    /// Ask the relay to admit the next confirmed computer, once the board's
    /// own record has landed: the claimer reads its fingerprint first.
    pub(super) fn team_drive_confirm(&mut self) {
        let Some(state) = self.team.state.as_ref() else { return };
        let Some(board) = state.board_id() else { return };
        let Some(id) = state.confirmed_links.keys().next().cloned() else { return };
        if self.team.inflight.iter().any(|t| matches!(t, Tag::ConfirmLink(_))) {
            return;
        }
        // The board record goes first, its key counter with it (A4): from the
        // confirmation on, the new computer reserves numbers past it, so a
        // number minted here alone and not yet published would be minted
        // twice. Minting by reservation starts with the confirmation's save.
        let board_object = ObjectId(BOARD_OBJECT).to_hex();
        let published = state.published.get(&board_object).map(|p| p.digest.clone());
        let flushed = self
            .team_projection()
            .get(&ObjectId(BOARD_OBJECT))
            .is_some_and(|body| published.as_deref() == Some(project::digest(body).as_str()));
        let Some(state) = self.team.state.as_ref() else { return };
        if !flushed || state.outbox.iter().any(|o| o.object == board_object) {
            if !flushed && !state.outbox.iter().any(|o| o.object == board_object) {
                self.team_after_broadcast();
            }
            return;
        }
        let Some(device) = DeviceId::parse(&id) else { return };
        self.team.call(Tag::ConfirmLink(id), Request::ConfirmLink { board, device });
    }

    pub(super) fn team_on_link_confirmed(&mut self, id: &str, result: Result<Wire, ErrorCode>) {
        match result {
            Ok(_) => self.team_seat_admit(id),
            // A transient failure keeps the confirmation (T-1627): it is
            // asked again at the next pull, and the relay answers a repeat
            // as done. Only the relay's refusal of the link itself drops it.
            Err(
                code @ (ErrorCode::Unavailable
                | ErrorCode::Capacity
                | ErrorCode::StaleRevision
                | ErrorCode::Unknown),
            ) => {
                self.team.busy = None;
                self.team.error = Some(format!("linking: {code}; trying again"));
            }
            Err(code) => {
                if let Some(state) = self.team.state.as_mut() {
                    state.confirmed_links.remove(id);
                }
                self.team.state_dirty = true;
                self.team.busy = None;
                self.team.error = Some(if code == ErrorCode::SeatFull {
                    "this board's seat holds as many computers as it can: release one, then confirm again".into()
                } else {
                    format!("linking: {code}")
                });
            }
        }
    }

    /// The relay admitted the confirmed computer: certify it, hand it every
    /// board key, and publish the directory and the vault that name it.
    pub(super) fn team_seat_admit(&mut self, id: &str) {
        let Some(keys) = self.team.device.as_ref().and_then(|d| d.keys()) else { return };
        // Nothing of the admission is kept unless all of it is saved: the
        // confirmation stays owed until the certificate is (T-1627).
        let before = self.team.state.clone();
        let pending_name = self
            .team
            .pending_links
            .iter()
            .find(|p| p.device.to_hex() == id)
            .map(|p| p.display_name.clone());
        let Some(state) = self.team.state.as_mut() else { return };
        let Some(board) = state.board_id() else { return };
        let Some(public) = state.confirmed_links.get(id).copied() else { return };
        let epoch = state.current_epoch().unwrap_or(0);
        let name = state
            .members
            .iter()
            .find(|m| m.device == public.id())
            .map(|m| m.display_name.clone())
            .or(pending_name)
            .unwrap_or_default();
        if !state.seat_certs.iter().any(|c| c.subject == public) {
            state.seat_certs.push(SeatCert::sign(&keys, board, public, epoch, now_secs()));
        }
        state.verified_owners.insert(id.to_owned(), public);
        state.pin_trust(id, public);
        state.seat_tenure.entry(id.to_owned()).or_insert(verify::Tenure {
            public,
            from: epoch,
            until: u32::MAX,
        });
        state.verified_members.insert(
            id.to_owned(),
            VerifiedMember {
                public,
                display_name: mesimon_core::text::scrub_text(&name),
                role: Role::Owner,
                active: true,
            },
        );
        state.confirmed_links.remove(id);
        let wrapped: Vec<_> = state
            .keys
            .keys()
            .filter_map(|e| state.key(*e).map(|k| crypto::wrap(&k, *e, board, &keys, &public)))
            .collect();
        self.team.grant = None;
        self.team.pending_links.retain(|p| p.device.to_hex() != id);
        self.team.vault_owed = true;
        self.team.busy = None;
        self.team.state_dirty = true;
        if !self.team_save() {
            self.team.state = before;
            return;
        }
        self.team_link_notice();
        if !wrapped.is_empty() {
            self.team.call(Tag::Keys, Request::PutKeys { board, epoch, wrapped });
        }
        self.team_after_broadcast();
    }

    /// From the member list: claimers whose proof this computer's code
    /// verifies, each with the code both screens show.
    pub(super) fn team_see_pending_links(&mut self) {
        let Some(keys) = self.team.device.as_ref().and_then(|d| d.keys()) else { return };
        let Some(state) = self.team.state.as_ref() else { return };
        let Some(board) = state.board_id() else { return };
        let mut seen = Vec::new();
        if let Some(grant) = &self.team.grant {
            for m in &state.members {
                let Some(proof) = m.link_proof else { continue };
                if m.standing != MemberStanding::PendingLink
                    || m.device != m.public.id()
                    || !grant.code.verify_claimer_proof(&m.public, &proof)
                {
                    continue;
                }
                seen.push(PendingLinkSeen {
                    device: m.device,
                    public: m.public,
                    display_name: mesimon_core::text::scrub_text(&m.display_name),
                    sas: grant.code.sas_code(board, &keys.public(), &m.public),
                });
            }
        }
        self.team.pending_links = seen;
        self.team_link_notice();
    }

    /// The header line a link waits on, on either computer.
    pub(super) fn team_link_notice(&mut self) {
        self.notices.retain(|n| n.kind != "team_link");
        if let Some(p) = self.team.pending_links.first() {
            self.notices.push(Notice::new(
                "team_link",
                format!(
                    "{} asks to join this board's seat with code {} ∙ Confirm only if your other computer shows the same code ∙ Esc › Sharing",
                    p.display_name, p.sas
                ),
            ));
        } else if let Some(sas) = self.team.state.as_ref().and_then(|s| s.link_sas.as_deref()) {
            self.notices.push(Notice::new(
                "team_link",
                format!("waiting for your other computer to confirm code {sas}"),
            ));
        }
    }

    pub(super) fn team_on_capabilities(&mut self, result: Result<Wire, ErrorCode>) {
        let before = self.team.caps;
        self.team.caps = match result {
            Ok(Wire::TeamCapabilities { frame_safe_sync, seat_plane, link_v2, .. }) => {
                Some(Capabilities { frame_safe_sync, seat_plane, link_v2 })
            }
            Err(ErrorCode::InvalidRequest) => Some(Capabilities::default()),
            // A transient failure: asked again at the next pull (T-1627).
            _ => None,
        };
        // Known now: the notes that waited on it (never marked sent) are
        // projected again.
        if before.is_none() && self.team.caps.is_some() {
            self.team_after_broadcast();
        }
    }

    // ---- the snapshot ----------------------------------------------------------

    pub(super) fn team_link_code(&self) -> Option<String> {
        let grant = self.team.grant.as_ref()?;
        grant.expires_at.filter(|at| now_secs() < *at).map(|_| grant.code.encode())
    }

    pub(super) fn team_pending_link_rows(&self) -> Vec<TeamPendingLink> {
        self.team
            .pending_links
            .iter()
            .map(|p| TeamPendingLink {
                device: p.device.to_hex(),
                display_name: p.display_name.clone(),
                sas: p.sas.clone(),
            })
            .collect()
    }

    pub(super) fn team_seat_device_rows(&self) -> Vec<TeamSeatDevice> {
        self.team
            .seat_devices
            .iter()
            .map(|d| TeamSeatDevice {
                device: d.device.to_hex(),
                display_name: mesimon_core::text::scrub_text(&d.display_name),
                current: d.current,
            })
            .collect()
    }

    // ---- the wheel ---------------------------------------------------------------

    /// On every pull: a minted code's time, an owed confirmation, the vault.
    pub(super) fn team_seat_tick(&mut self) {
        if self.team.grant.as_ref().is_some_and(|g| g.expires_at.is_some_and(|t| now_secs() >= t)) {
            self.team.grant = None;
            self.team.pending_links.clear();
            self.team_link_notice();
        }
        self.team_drive_confirm();
        self.team_heal_vault();
        self.team_refetch_chunks();
    }

    /// A linked computer's first whole read: everything that waited for the
    /// repository applies, and the board is this computer's to publish.
    pub(super) fn team_finish_catch_up(&mut self) {
        let Some(state) = self.team.state.as_ref() else { return };
        if !state.awaiting_repo.as_ref().is_some_and(|a| a.matched) || state.link_sas.is_some() {
            return;
        }
        loop {
            let before = self.team.state.as_ref().map_or(0, |s| s.pending_records.len());
            self.team_retry_pending_records();
            let after = self.team.state.as_ref().map_or(0, |s| s.pending_records.len());
            if after == 0 || after >= before {
                break;
            }
        }
        if let Some(state) = self.team.state.as_mut() {
            state.awaiting_repo = None;
        }
        self.team.state_dirty = true;
        if self.team_save() {
            self.team_link_notice();
            self.team_after_broadcast();
        }
    }

    /// The board's record names another repository: leave before anything
    /// of the board is written here.
    pub(super) fn team_repo_mismatch(&mut self, board: BoardId) {
        self.team.error =
            Some("this checkout is not the board's repository: link from a clone of it".into());
        self.team.call(Tag::Leave, Request::Leave { board });
    }

    // ---- the seat vault (S4) -------------------------------------------------------

    /// Every seat key `0..=epoch`, wrapped to every verified owner, sealed
    /// under the board key. A seat owner that finds the current epoch's seat
    /// key missing once its read reached the relay's head mints a candidate
    /// and puts it by compare-and-swap: the first owner's wins, and every
    /// other drops its candidate and reads the winner.
    pub(super) fn team_heal_vault(&mut self) {
        if self.team.vault.is_some()
            || self.team.inflight.contains(&Tag::Sync)
            || self.team.inflight.contains(&Tag::Rotate)
        {
            return;
        }
        let Some(keys) = self.team.device.as_ref().and_then(|d| d.keys()) else { return };
        let Some(state) = self.team.state.as_ref() else { return };
        if !state.is_owner()
            || !state.is_seat_owner(&keys.id())
            || state.awaiting_repo.is_some()
            || state.link_sas.is_some()
            || state.pending_board_key.is_some()
            || self.team.caps.is_some_and(|c| !c.seat_plane)
        {
            return;
        }
        let Some(epoch) = state.current_epoch() else { return };
        let Some(board_key) = state.key(epoch) else { return };
        let missing = (0..=epoch).any(|e| state.seat_key(e).is_none());
        if !missing && !self.team.vault_owed {
            return;
        }
        if self.team.head_seq.is_none_or(|head| state.cursor < head) {
            return;
        }
        // A vault this computer accepted whose epoch it never noted (a file
        // from before T-1627): what it covers is learned from the vault
        // itself, read again from the board's first record, before any key
        // is minted or any vault is put over it (T-1631, A-H2). A relay that
        // never serves it holds the heal here, never a mint.
        if state.seat_vault_epoch.is_none()
            && state.revision(&ObjectId(SEAT_VAULT_OBJECT).to_hex()).is_some_and(|r| r > 0)
        {
            if !self.team.vault_recovery {
                self.team.vault_recovery = true;
                let Some(state) = self.team.state.as_mut() else { return };
                state.cursor = 0;
                self.team.state_dirty = true;
                self.team.last_pull = 0;
                self.feed.board_detail(
                    "mesimon",
                    "team_seat_vault_recovery",
                    "reading",
                    "reading the seat's keys again before any is made",
                );
            }
            return;
        }
        // An epoch a vault on the relay already covers has its key (T-1627):
        // it is recovered from that vault (this computer's own wrap of it
        // included) or handed over by a holder, never minted a second time.
        // A key staged for a put is reused, so a put the relay took whose
        // answer was lost goes again with the same bytes.
        let staged = state.pending_seat_key();
        let mut candidate: BTreeMap<u32, SeatKey> = BTreeMap::new();
        let mut minted = false;
        for e in 0..=epoch {
            let key = match state.seat_key(e) {
                Some(key) => key,
                // Its holders' to hand over: a vault short of this computer
                // is owed by whichever holder reads it.
                None if state.seat_epoch_established(e) => return,
                None => match state
                    .staged_seat_key(e)
                    .or_else(|| staged.as_ref().filter(|(s, _)| *s == e).map(|(_, k)| k.clone()))
                {
                    Some(key) => key,
                    None => {
                        minted = true;
                        SeatKey::generate()
                    }
                },
            };
            candidate.insert(e, key);
        }
        if minted {
            let Some(state) = self.team.state.as_mut() else { return };
            for (e, key) in &candidate {
                if state.seat_key(*e).is_none() {
                    state.staged_seat_keys.insert(*e, mesimon_team::hex::encode(key.bytes()));
                }
            }
            if !self.team_save() {
                if let Some(state) = self.team.state.as_mut() {
                    state.staged_seat_keys.clear();
                }
                return;
            }
        }
        self.team_put_vault(epoch, board_key, candidate);
    }

    pub(super) fn team_put_vault(
        &mut self,
        epoch: u32,
        board_key: BoardKey,
        candidate: BTreeMap<u32, SeatKey>,
    ) {
        let Some(keys) = self.team.device.as_ref().and_then(|d| d.keys()) else { return };
        let Some(state) = self.team.state.as_ref() else { return };
        let Some(board) = state.board_id() else { return };
        let mut wraps = Vec::new();
        for public in state.verified_owners.values() {
            for (e, key) in &candidate {
                let w = crypto::wrap_seat_key(key, *e, board, &keys, public);
                if let Some(shared) = mirror::<WrappedKey, SharedWrappedKey>(&w) {
                    wraps.push(shared);
                }
            }
        }
        let body = RecordBody::new(SharedObject::SeatVault(SharedSeatVault { epoch, wraps }));
        let object = ObjectId(SEAT_VAULT_OBJECT);
        let expected = state.cas_revision(&object.to_hex());
        let Some(revision) = expected.unwrap_or(0).checked_add(1) else { return };
        let scope = RecordScope { board, object, revision };
        let plaintext = serde_json::to_vec(&body).unwrap_or_default();
        let record = match crypto::seal(&board_key, epoch, scope, &keys, &plaintext) {
            Ok(record) => record,
            Err(e) => {
                self.team.error = Some(format!("could not seal the seat's keys: {e}"));
                return;
            }
        };
        let operation = OperationId::random();
        self.team.vault =
            Some(VaultPut { operation: operation.to_hex(), revision, keys: candidate });
        self.team.vault_owed = false;
        self.team.call(
            Tag::Vault(operation.to_hex()),
            Request::Put { board, operation, object, expected, record },
        );
    }

    pub(super) fn team_on_vault(&mut self, operation: &str, result: Result<Wire, ErrorCode>) {
        let Some(put) = self.team.vault.take().filter(|v| v.operation == operation) else { return };
        let Some(state) = self.team.state.as_mut() else { return };
        match result {
            Ok(Wire::Accepted { receipt })
                if receipt.object == ObjectId(SEAT_VAULT_OBJECT)
                    && receipt.revision == put.revision =>
            {
                for (e, key) in &put.keys {
                    state.add_seat_key(*e, key);
                    state.staged_seat_keys.remove(e);
                }
                if state
                    .pending_seat_key
                    .as_ref()
                    .is_some_and(|(e, _)| state.seat_keys.contains_key(e))
                {
                    state.pending_seat_key = None;
                }
                let top = put.keys.keys().next_back().copied();
                state.seat_vault_epoch = state.seat_vault_epoch.max(top);
                state.remember_revision(&receipt.object.to_hex(), receipt.revision);
                self.team.state_dirty = true;
            }
            // A sibling's vault landed first: read it, never overwrite it.
            Err(ErrorCode::StaleRevision) => self.team.last_pull = 0,
            Err(ErrorCode::StaleEpoch) => self.team.want_keys = true,
            Err(code) => {
                self.team.vault_owed = true;
                self.team.error = Some(format!("publishing the seat's keys: {code}"));
            }
            Ok(other) => {
                self.team.vault_owed = true;
                self.team.error = Some(format!(
                    "unexpected relay answer to the seat's keys: {}",
                    other_word(&other)
                ));
            }
        }
    }

    /// A sibling owner's vault: the seat keys wrapped to this computer.
    pub(super) fn team_apply_vault(
        &mut self,
        record: &StoredRecord,
        vault: &SharedSeatVault,
        body: &RecordBody,
    ) -> ApplyOutcome {
        let Some(keys) = self.team.device.as_ref().and_then(|d| d.keys()) else {
            return ApplyOutcome::Deferred;
        };
        let Some(state) = self.team.state.as_mut() else { return ApplyOutcome::Rejected };
        let Some(board) = state.board_id() else { return ApplyOutcome::Rejected };
        let object = record.object.to_hex();
        // The vault this computer accepted before it noted its epoch is read
        // again, at the same revision, for that epoch alone (T-1631, A-H2).
        let recovering = state.seat_vault_epoch.is_none()
            && state.revision(&object).is_some_and(|r| r > 0 && r == record.revision);
        if record.object != ObjectId(SEAT_VAULT_OBJECT)
            || (state.revision(&object).is_some_and(|r| record.revision <= r) && !recovering)
        {
            return ApplyOutcome::Rejected;
        }
        // The contents accepted at that revision, compared before any key or
        // coverage moves (T-1653, A-H7): another body at the same revision is
        // refused. With no digest kept, only current owners' keys open it.
        let retained = state.retained_vault_digest(record.revision).map(str::to_owned);
        if recovering && retained.as_ref().is_some_and(|d| *d != project::digest(body)) {
            self.feed.board_detail(
                "mesimon",
                "team_seat_vault_refused",
                "refused",
                "the seat vault read again is not the one taken at its revision",
            );
            return ApplyOutcome::Rejected;
        }
        // Only the revision kept: a current owner alone recovers it.
        let author = record.record.author;
        if recovering
            && retained.is_none()
            && author != keys.id()
            && !state.verified_owners.contains_key(&author.to_hex())
        {
            return ApplyOutcome::Rejected;
        }
        let historical_ok = recovering && retained.is_some();
        let me = keys.id().to_hex();
        // This computer's own vault, read back (T-1627): the put landed but
        // its answer was lost. Only its wraps from itself are taken.
        let own = record.record.author == keys.id();
        let mut learned = BTreeMap::new();
        for shared in &vault.wraps {
            let Some(w) = mirror::<SharedWrappedKey, WrappedKey>(shared) else { continue };
            if shared.recipient != me || w.epoch > vault.epoch || (own && w.sender != keys.id()) {
                continue;
            }
            // Read again for its coverage (T-1636, A-H2), a wrap from an
            // owner revoked since opens with the keys its tenure over that
            // epoch certified.
            let historical = state
                .seat_tenure
                .get(&w.sender.to_hex())
                .filter(|t| historical_ok && t.public.id() == w.sender && t.covers(w.epoch))
                .map(|t| t.public);
            let Some(sender) =
                state.verified_owners.get(&w.sender.to_hex()).copied().or(historical)
            else {
                continue;
            };
            if let Ok(key) = crypto::unwrap_seat_key(&w, board, &keys, &sender) {
                learned.insert(w.epoch, key);
            }
        }
        let old = state.clone();
        for (e, key) in &learned {
            // An epoch's key never changes (T-1627): different bytes for one
            // this computer holds are a vault it refuses.
            if !state.add_seat_key(*e, key) {
                *state = old;
                self.feed.board_detail(
                    "mesimon",
                    "team_seat_key_refused",
                    "refused",
                    &format!("a vault named another key for seat epoch {e}"),
                );
                return ApplyOutcome::Rejected;
            }
            state.staged_seat_keys.remove(e);
        }
        state.seat_vault_epoch = state.seat_vault_epoch.max(Some(vault.epoch));
        // A candidate for an epoch this vault covers lost the race.
        state.staged_seat_keys.retain(|e, _| *e > vault.epoch);
        if state.pending_seat_key.as_ref().is_some_and(|(e, _)| state.seat_keys.contains_key(e)) {
            state.pending_seat_key = None;
        }
        state.remember_revision(&object, record.revision);
        state.published.insert(
            object,
            Published {
                revision: record.revision,
                digest: project::digest(body),
                ticket_scalars: None,
                kind: "seat_vault".into(),
                by: None,
            },
        );
        // A vault that leaves an owner or an epoch out is owed again, by
        // whichever owner reads it.
        let short = state.verified_owners.keys().any(|id| {
            (0..=vault.epoch)
                .any(|e| !vault.wraps.iter().any(|w| w.recipient == *id && w.epoch == e))
        });
        if short && state.is_seat_owner(&keys.id()) {
            self.team.vault_owed = true;
        }
        if !self.team_save() {
            self.team.state = Some(old);
            return ApplyOutcome::Deferred;
        }
        ApplyOutcome::Applied
    }

    /// A key for an epoch its sender held the seat's authority over, by the
    /// tenure a verified chain gave it: a co-owner revoked since still
    /// wrapped the key of an epoch it was an owner at. Opened with the
    /// certified keys, never the relay roster's.
    pub(super) fn team_historical_unwrap(&mut self, w: &WrappedKey) -> bool {
        let Some(keys) = self.team.device.as_ref().and_then(|d| d.keys()) else { return false };
        let Some(state) = self.team.state.as_mut() else { return false };
        let Some(board) = state.board_id() else { return false };
        let Some(tenure) = state
            .seat_tenure
            .get(&w.sender.to_hex())
            .copied()
            .filter(|t| t.public.id() == w.sender && t.covers(w.epoch))
        else {
            return false;
        };
        let Ok(key) = crypto::unwrap(w, board, &keys, &tenure.public) else { return false };
        state.add_key(w.epoch, &key);
        true
    }

    // ---- S1: a key from a computer this device does not know yet ------------------

    /// An offline member's catch-up: the key is wrapped by a co-owner it has
    /// never seen (the seat changed while it was away). The sender's keys
    /// come from the relay's roster, in memory and trusted for nothing; the
    /// key opens the directory the sender signed at that epoch, and only if
    /// that directory's chain reaches this device's anchors are the key and
    /// the directory kept. Any failure leaves the state exactly as it was.
    pub(super) fn team_tentative_unwrap(&mut self, w: &WrappedKey) -> bool {
        let Some(keys) = self.team.device.as_ref().and_then(|d| d.keys()) else { return false };
        let Some(state) = self.team.state.as_ref() else { return false };
        let Some(board) = state.board_id() else { return false };
        if state.revoked_devices().contains(&w.sender) {
            return false;
        }
        let Some(sender) = state
            .members
            .iter()
            .find(|m| {
                m.device == w.sender
                    && m.public.id() == w.sender
                    && m.status == MemberStatus::Active
            })
            .map(|m| m.public)
        else {
            // Not on the roster as last read: read it again, at most once a
            // pull.
            if self.ticks.saturating_sub(self.team.last_members) >= pull_every() {
                self.team.want_members = true;
            }
            return false;
        };
        let Ok(key) = crypto::unwrap(w, board, &keys, &sender) else { return false };
        let roster = |device: DeviceId| {
            state
                .members
                .iter()
                .find(|m| {
                    m.device == device
                        && m.public.id() == device
                        && m.status == MemberStatus::Active
                })
                .map(|m| m.public)
        };
        // The newest directory sealed at that epoch, by whichever owner
        // signed it last: the relay serves only an object's current version.
        let object = ObjectId(MEMBERS_OBJECT);
        let Some(candidate) = state
            .pending_records
            .iter()
            .map(|p| &p.record)
            .filter(|r| {
                r.object == object
                    && r.record.epoch == w.epoch
                    && r.revision > state.membership_revision
            })
            .max_by_key(|r| r.revision)
            .cloned()
        else {
            return false;
        };
        let author = candidate.record.author;
        let Some(signer) = roster(author) else { return false };
        let scope = RecordScope { board, object, revision: candidate.revision };
        let Ok(plain) = crypto::open(&key, scope, &candidate.record, &signer) else { return false };
        let Ok(ParsedRecord::Current(body)) = parse_record(&plain) else { return false };
        let SharedObject::Members(members) = &body.object else { return false };
        // The directory must chain to this device's anchors, and name both
        // its signer and the key's sender owners.
        let Some(checked) = check_directory(state, board, members, author)
            .filter(|c| c.seat.owners.contains_key(&w.sender.to_hex()))
        else {
            self.feed.board_outcome(
                "relay",
                "team_seat_refused",
                None,
                &format!(
                    "a key for epoch {} came from a computer no owner chain vouches for",
                    w.epoch
                ),
            );
            return false;
        };
        let old = self.team.state.clone();
        let state = self.team.state.as_mut().expect("sharing state");
        state.add_key(w.epoch, &key);
        if commit_directory(state, &keys, checked, members, candidate.revision, &body)
            && (self.team.in_page || self.team.inflight.contains(&Tag::Sync))
        {
            self.team.resync = true;
        }
        state
            .pending_records
            .retain(|p| !(p.record.object == object && p.record.revision <= candidate.revision));
        if !self.team_save() {
            self.team.state = old;
            return false;
        }
        self.team_link_notice();
        // The seat's computers may have moved (T-1665, Carbon R3).
        self.control_seat_reevaluate();
        true
    }
}
