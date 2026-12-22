//! The seat plane on the writer (T-1612 D2): what one person's computers
//! share among themselves, sealed under the seat key, which teammates never
//! hold. The board's `CROWN.md` (`<repo>/.mesimon/CROWN.md`, never the
//! global one), each ticket's hands, each computer's presence and the
//! seat's Remote Control.
//!
//! Outgoing is a diff, as the board's is: each pass builds this computer's
//! side of every object and queues the ones whose digest moved from what was
//! last sent or taken (`seat_digests`), so a sibling's state is never echoed
//! back. Incoming opens only from a computer of this seat
//! (`is_attested_same_seat`), each kind at its one id.
use super::*;
use crate::team::seat_plane::{self, MAX_OBJECT_BYTES};
use crate::team::state::TEAM_SCHEMA_HELPERS;
use mesimon_core::board::Raised;
use mesimon_core::command::CrownScope;
use mesimon_core::mesophon::PeerHost;
use mesimon_core::team::{
    SharedControlHost, SharedCrownDoc, SharedSeatControl, SharedSeatHands, SharedSeatPresence,
    SharedSeatRun, TeamRemoteRun, SEAT_CONTROL_OBJECT, SEAT_CROWN_DOC_OBJECT,
};
use mesimon_team::crypto::DeviceId;

/// What one ticket's edit gave the primary marks, taken back where the ticket
/// is then not saved (`seat_rollback_ticket_save`).
#[derive(Default)]
pub(in crate::server) struct PrimaryMarkUndo {
    /// The edit put its ticket in `pending_primary_marks`.
    pub(in crate::server) added_pending: bool,
    /// The object id, synced hands and mark it wrote to `seat_raised`.
    wrote_raised: Option<(String, String, String)>,
    /// The stamp `team.json` had before the edit moved it.
    bumped_schema_from: Option<u32>,
}

/// A digest of anything serializable, for `seat_digests`.
fn digest_of<T: serde::Serialize>(value: &T) -> String {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    format!("{:016x}", mesimon_core::text::fnv1a(bytes.into_iter()))
}

/// Every string in a sibling's object reads as the board would draw it:
/// no control character, no escape a pane would act on.
fn clean_strings(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::String(s) => mesimon_core::text::scrub_lines(s) == *s,
        serde_json::Value::Array(items) => items.iter().all(clean_strings),
        serde_json::Value::Object(map) => map.values().all(clean_strings),
        _ => true,
    }
}

/// The seat's Remote Control in one order, so two computers' copies of the
/// same pairings are the same bytes.
fn normalise_control(mut c: SharedSeatControl) -> SharedSeatControl {
    c.hosts.sort_by(|a, b| a.host.cmp(&b.host));
    for h in &mut c.hosts {
        h.grants.sort();
        h.grants.dedup();
    }
    c.peers.sort_by(|a, b| (a.revoked, &a.grant).cmp(&(b.revoked, &b.grant)));
    c
}

/// The most a seat-control record may hold, serialized as a record's
/// object is, its tag included: what `team_apply_seat` takes.
const SEAT_CONTROL_LIMIT: usize = 4 * MAX_OBJECT_BYTES;

/// Whether a seat-control object fits what a sibling takes (T-1665, Astra
/// M3): one check for the copy sent and the copy read.
pub(crate) fn seat_control_fits(c: &SharedSeatControl) -> bool {
    serde_json::to_vec(&SharedObject::SeatControl(c.clone()))
        .is_ok_and(|b| b.len() <= SEAT_CONTROL_LIMIT)
}

/// A ticket's hands less its helpers' marks: all a build before helpers knew
/// of them. No hand's detail leaves this computer (T-1884).
fn primary_hands(t: &Ticket) -> SharedSeatHands {
    SharedSeatHands {
        ticket: t.id,
        hands: t.person_hands().without_detail(),
        raised: t.raised.clone(),
        helper_marks: Default::default(),
    }
}

/// Whether a worktree binding holds its ticket on this computer.
fn holds_ticket(b: &worktree::Binding) -> bool {
    matches!(
        b.status,
        worktree::BindingStatus::Attached
            | worktree::BindingStatus::Provisioning
            | worktree::BindingStatus::Queued
    )
}

impl Daemon {
    pub(in crate::server) fn seat_me(&self) -> Option<DeviceId> {
        self.team.device_id
    }

    /// The other computers of this computer's own seat, by device id hex.
    pub(crate) fn seat_siblings(&self) -> Vec<String> {
        let (Some(state), Some(me)) = (self.team.state.as_ref(), self.seat_me()) else {
            return Vec::new();
        };
        if !state.is_attested_same_seat(&me) {
            return Vec::new();
        }
        state
            .verified_owner_ids()
            .filter(|id| *id != me.to_hex())
            .filter(|id| DeviceId::parse(id).is_some_and(|d| state.is_attested_same_seat(&d)))
            .map(str::to_owned)
            .collect()
    }

    /// A ticket's hands object: blinded by the seat's id key, so the relay
    /// cannot tell which ticket a hand is on.
    pub(super) fn seat_hands_object(&self, ticket: ulid::Ulid) -> Option<ObjectId> {
        let seat = self.team.state.as_ref()?.seat_key(0)?;
        Some(ObjectId::seat_hands(&crypto::derive_seat_id_key(&seat), ticket))
    }

    /// The sibling that holds `ticket` (its session or its worktree), by its
    /// latest presence, and whether it is awake. Asleep or offline, it still
    /// holds it.
    ///
    /// Two computers can both hold it (one took it over while the other's
    /// lid was closed): the later holder's it is, this computer included.
    pub(in crate::server) fn seat_remote_owner(
        &self,
        ticket: ulid::Ulid,
    ) -> Option<(String, bool)> {
        let p = self.seat_remote_holder(ticket)?;
        Some((self.seat_host_name(p), seat_plane::awake(p, seat_plane::now_ms())))
    }

    /// A sibling whose presence says it holds more tickets than it lists
    /// (T-1627), by name: any ticket may be its own.
    pub(in crate::server) fn seat_overflowing(&self) -> Option<String> {
        let state = self.team.state.as_ref()?;
        let siblings = self.seat_siblings();
        state
            .seat_presence
            .iter()
            .find(|(id, p)| p.overflow && siblings.iter().any(|s| s == *id))
            .map(|(_, p)| self.seat_host_name(p))
    }

    /// Who holds `ticket` across the seat, this computer included: its
    /// device id hex and since when, epoch ms (T-1627). What a paired
    /// browser routes a start, a prompt or a letter for it by.
    pub(in crate::server) fn seat_holder(&self, ticket: ulid::Ulid) -> Option<(String, u64)> {
        if let Some(p) = self.seat_remote_holder(ticket) {
            let since = p.tickets.iter().find(|r| r.ticket == ticket).map_or(0, |r| r.since_ms);
            return Some((p.host.clone(), since));
        }
        let since = self.seat_local_since(ticket)?;
        Some((self.seat_me()?.to_hex(), since))
    }

    fn seat_remote_holder(&self, ticket: ulid::Ulid) -> Option<&SharedSeatPresence> {
        let state = self.team.state.as_ref()?;
        let siblings = self.seat_siblings();
        let me = self.seat_me().map(|d| d.to_hex()).unwrap_or_default();
        let mine = self.seat_local_since(ticket).map(|since| (since, me.as_str()));
        seat_plane::owner_of(
            &state.seat_presence,
            |id| siblings.iter().any(|s| s == id),
            ticket,
            mine,
        )
    }

    /// When this computer began holding `ticket`, where it holds it now: a
    /// hold not yet recorded (the pass after a start records it) is the
    /// oldest, so a doubt refuses rather than starts a second agent.
    pub(super) fn seat_local_since(&self, ticket: ulid::Ulid) -> Option<u64> {
        let session =
            self.board.sessions.iter().any(|s| s.ticket == ticket && s.holds_agent_seat());
        let worktree = self.worktrees.get(&ticket).is_some_and(holds_ticket);
        (session || worktree).then(|| {
            self.team
                .state
                .as_ref()
                .and_then(|s| s.seat_held_since.get(&ticket).copied())
                .unwrap_or(0)
        })
    }

    fn seat_host_name(&self, p: &SharedSeatPresence) -> String {
        let name = mesimon_core::text::scrub_text(&p.display_name);
        let name: String = name.trim().chars().take(48).collect();
        if !name.is_empty() {
            return name;
        }
        self.team
            .state
            .as_ref()
            .and_then(|s| s.verified_members.get(&p.host))
            .map(|m| mesimon_core::text::scrub_text(&m.display_name))
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| "another computer".into())
    }

    /// Tickets the seat's other computers hold, for the board's badges.
    pub(super) fn seat_remote_runs(&self) -> Vec<TeamRemoteRun> {
        let Some(state) = self.team.state.as_ref() else { return Vec::new() };
        let now = seat_plane::now_ms();
        let mut tickets: Vec<ulid::Ulid> = state
            .seat_presence
            .values()
            .flat_map(|p| p.tickets.iter().filter(|r| r.owned()).map(|r| r.ticket))
            .collect();
        tickets.sort();
        tickets.dedup();
        tickets
            .into_iter()
            .filter(|t| self.board.ticket(*t).is_some())
            .filter_map(|t| {
                let p = self.seat_remote_holder(t)?;
                Some(TeamRemoteRun {
                    ticket: t.to_string(),
                    device: p.host.clone(),
                    host: self.seat_host_name(p),
                    awake: seat_plane::awake(p, now),
                })
            })
            .collect()
    }

    /// The seat's other computers as Remote Control lists them.
    fn seat_peer_hosts(&self) -> Vec<PeerHost> {
        let Some(state) = self.team.state.as_ref() else { return Vec::new() };
        let now = seat_plane::now_ms();
        self.seat_siblings()
            .into_iter()
            .filter_map(|id| state.seat_presence.get(&id).map(|p| (id, p)))
            .map(|(id, p)| PeerHost {
                device: id,
                display_name: self.seat_host_name(p),
                online: seat_plane::awake(p, now),
                tickets: p
                    .tickets
                    .iter()
                    .filter(|r| r.has_session || (!r.has_worktree && !r.state.is_empty()))
                    .map(|r| r.ticket.to_string())
                    .collect(),
                ..PeerHost::default()
            })
            .collect()
    }

    /// What this computer holds now: each ticket with a session record or a
    /// worktree here.
    fn seat_my_runs(&mut self) -> (Vec<SharedSeatRun>, bool, bool) {
        let mut runs: Vec<SharedSeatRun> = Vec::new();
        let mut running = false;
        // One still stopping holds its ticket until its cleanup is done.
        for s in self.board.sessions.iter().filter(|s| s.holds_agent_seat()) {
            running |= s.state.has_pane();
            let state = match &s.state {
                SessionState::Sleeping => "asleep",
                SessionState::RequiresAction { .. } => "needs_you",
                SessionState::Idle { .. } | SessionState::Exited { .. } => "idle",
                _ => "working",
            };
            if let Some(r) = runs.iter_mut().find(|r| r.ticket == s.ticket) {
                r.has_session = true;
                if seat_plane::severity(state) > seat_plane::severity(&r.state) {
                    r.state = state.into();
                }
                continue;
            }
            runs.push(SharedSeatRun {
                ticket: s.ticket,
                state: state.into(),
                has_session: true,
                has_worktree: false,
                since_ms: 0,
            });
        }
        for (ticket, _) in self.worktrees.iter().filter(|(_, b)| holds_ticket(b)) {
            match runs.iter_mut().find(|r| r.ticket == *ticket) {
                Some(r) => r.has_worktree = true,
                None => runs.push(SharedSeatRun {
                    ticket: *ticket,
                    state: "idle".into(),
                    has_session: false,
                    has_worktree: true,
                    since_ms: 0,
                }),
            }
        }
        let overflow = seat_plane::overflows(&runs);
        let mut runs = seat_plane::normalise_runs(runs);
        let now = seat_plane::now_ms();
        if let Some(state) = self.team.state.as_mut() {
            let before = state.seat_held_since.clone();
            state.seat_held_since.retain(|t, _| runs.iter().any(|r| r.ticket == *t));
            for r in &mut runs {
                r.since_ms = *state.seat_held_since.entry(r.ticket).or_insert(now);
            }
            self.team.state_dirty |= before != state.seat_held_since;
        }
        (runs, running, overflow)
    }

    /// The person took `ticket` over here: this computer is its latest
    /// holder from now, and says so at once.
    pub(in crate::server) fn seat_took_over(&mut self, ticket: ulid::Ulid) {
        if let Some(state) = self.team.state.as_mut() {
            state.seat_held_since.insert(ticket, seat_plane::now_ms());
            self.team.state_dirty = true;
        }
        self.team_seat_outgoing();
    }

    /// The seat plane is on: this computer is a verified owner of its own
    /// seat, another computer shares it, and the relay serves the plane.
    fn seat_plane_on(&self) -> bool {
        self.team_sharing()
            && self.team.caps.is_some_and(|c| c.seat_plane)
            && self.team.state.as_ref().is_some_and(|s| {
                s.awaiting_repo.is_none() && s.link_sas.is_none() && !s.needs_rejoin
            })
            && !self.seat_siblings().is_empty()
    }

    /// What of a seat object's body is compared, sent to sent: a presence
    /// without its clock, the doc without its date, this computer's own
    /// part of the Remote Control.
    pub(super) fn seat_comparable(&self, body: &RecordBody) -> Option<String> {
        Some(match &body.object {
            SharedObject::SeatCrownDoc(d) => digest_of(&d.body),
            SharedObject::SeatHands(h) => digest_of(h),
            SharedObject::SeatPresence(p) => digest_of(&(&p.display_name, &p.tickets, p.overflow)),
            SharedObject::SeatControl(c) => {
                let me = self.seat_me()?;
                let own = self.control_seat_snapshot();
                digest_of(&seat_control_own_part(&normalise_control(c.clone()), me, &own))
            }
            _ => return None,
        })
    }

    /// Queue `body` at `id` if its comparable part (`digest`) moved from
    /// what the seat has (`seat_digests`, moved only by an accepted put or
    /// a sibling's record taken). Back at what the seat has, a queued edit
    /// not yet in flight is let go. `force` sends a presence's heartbeat.
    fn seat_offer(&mut self, id: ObjectId, digest: String, body: RecordBody, force: bool) -> bool {
        let in_flight = self.team.put_inflight().map(str::to_owned);
        let hex = id.to_hex();
        let queued = self.team.state.as_ref().and_then(|s| {
            s.outbox.iter().find(|o| o.object == hex).map(|o| {
                (
                    in_flight.as_deref() == Some(o.operation.as_str()),
                    o.dirty,
                    self.seat_comparable(&o.body),
                )
            })
        });
        let Some(state) = self.team.state.as_mut() else { return false };
        if !force && state.seat_digests.get(&hex) == Some(&digest) {
            if matches!(queued, Some((false, ..))) {
                state.outbox.retain(|o| o.object != hex);
                self.team.state_dirty = true;
            }
            return false;
        }
        match queued {
            // Already going as it stands.
            Some((false, _, Some(d))) if d == digest && !force => return false,
            Some((true, true, _)) => return false,
            _ => {}
        }
        state.enqueue(id, body, in_flight.as_deref());
        self.team.state_dirty = true;
        true
    }

    /// A seat object's put was accepted: the seat has that body now. An edit
    /// made while it was in flight is projected again at once.
    pub(super) fn seat_accepted(&mut self, entry: &crate::team::state::Outbound, newest: bool) {
        if newest {
            let digest = self.seat_comparable(&entry.body);
            if let SharedObject::SeatHands(h) = &entry.body.object {
                self.seat_mark_raised(&entry.object, &h.raised);
            }
            if let Some(state) = self.team.state.as_mut() {
                if let Some(d) = digest {
                    state.seat_digests.insert(entry.object.clone(), d);
                }
                self.team.state_dirty = true;
            }
        }
        if entry.dirty || !newest {
            self.team_seat_outgoing();
        }
        self.control_note_advertised();
    }

    /// The board's `CROWN.md` as this computer has it, and when it last
    /// changed (`seat_crown_ms` for the text `seat_crown_digest` names): a
    /// file changed since is dated by its time, a file gone since by now.
    fn seat_crown_local(&mut self) -> (String, u64, Option<u64>) {
        let (text, mtime, rev) = match self.crown_docs.body(CrownScope::Board) {
            Some((meta, text)) => (text.to_owned(), meta.modified_ms.unwrap_or(0), Some(meta.rev)),
            None => (String::new(), 0, None),
        };
        let digest = digest_of(&text);
        let Some(state) = self.team.state.as_mut() else { return (text, 0, rev) };
        if state.seat_crown_digest != digest {
            let had =
                !state.seat_crown_digest.is_empty() && state.seat_crown_digest != digest_of(&"");
            let ms = if !text.is_empty() {
                mtime
            } else if had {
                seat_plane::now_ms()
            } else {
                0
            };
            state.seat_crown_digest = digest;
            state.seat_crown_ms = ms;
            self.team.state_dirty = true;
        }
        let ms = state.seat_crown_ms;
        (text, ms, rev)
    }

    /// Whether the seat has, or is being sent, this object.
    fn seat_known(&self, id: ObjectId) -> bool {
        let hex = id.to_hex();
        self.team.state.as_ref().is_some_and(|s| {
            s.seat_digests.contains_key(&hex) || s.outbox.iter().any(|o| o.object == hex)
        })
    }

    /// One pass of the outgoing diff, on the tick's pull.
    pub(super) fn team_seat_outgoing(&mut self) {
        if self.team.seat_passing || self.team.applying || !self.seat_plane_on() {
            return;
        }
        self.team.seat_passing = true;
        self.seat_outgoing_pass();
        self.team.seat_passing = false;
    }

    fn seat_outgoing_pass(&mut self) {
        let Some(me) = self.seat_me() else { return };
        // A computer that left the seat holds nothing here any more.
        let siblings = self.seat_siblings();
        if let Some(state) = self.team.state.as_mut() {
            let before = state.seat_presence.len();
            state.seat_presence.retain(|id, _| siblings.contains(id));
            self.team.state_dirty |= state.seat_presence.len() != before;
        }
        self.seat_state_marks(me, &siblings);

        // The board's CROWN.md: only a doc this computer has, or had.
        let doc = ObjectId(SEAT_CROWN_DOC_OBJECT);
        self.refresh_crown_docs();
        let (text, edited_ms, _) = self.seat_crown_local();
        let known = self.seat_known(doc);
        if (known || !text.is_empty()) && text.len() <= MAX_OBJECT_BYTES {
            let digest = digest_of(&text);
            let body = RecordBody::new(SharedObject::SeatCrownDoc(SharedCrownDoc {
                body: text,
                edited_ms,
            }));
            self.seat_offer(doc, digest, body, false);
        }

        // Each ticket's hands.
        if self.team.state.as_ref().is_some_and(|s| s.seat_key(0).is_some()) {
            let mut offers = Vec::new();
            for t in self.board.tickets.iter().filter(|t| !t.is_archived()) {
                let Some(id) = self.seat_hands_object(t.id) else { break };
                // No hand's detail leaves this computer (T-1884).
                let hands = self.seat_hands_of(t);
                let known = self.seat_known(id);
                let empty = hands.raised.is_none()
                    && hands.helper_marks.is_empty()
                    && hands.hands.open_hands.is_empty()
                    && hands.hands.closed_hands.is_empty();
                if (!known && empty)
                    || serde_json::to_vec(&hands).map_or(true, |b| b.len() > MAX_OBJECT_BYTES)
                {
                    continue;
                }
                offers.push((id, digest_of(&hands), hands));
            }
            for (id, digest, hands) in offers {
                self.seat_offer(id, digest, RecordBody::new(SharedObject::SeatHands(hands)), false);
            }
        }

        // This computer's presence: on any change to what it holds, and on
        // a heartbeat only while one of its sessions runs.
        let (runs, running, overflow) = self.seat_my_runs();
        let name = self.team.device.as_ref().map(|d| d.display_name.clone()).unwrap_or_default();
        let presence_id = ObjectId::seat_presence(me);
        let comparable = digest_of(&(&name, &runs, overflow));
        let now = seat_plane::now_ms();
        let synced = self
            .team
            .state
            .as_ref()
            .and_then(|s| s.seat_digests.get(&presence_id.to_hex()).cloned());
        let moved = synced.as_ref() != Some(&comparable)
            && (self.seat_known(presence_id) || !runs.is_empty());
        let beat =
            running && now.saturating_sub(self.team.presence_sent_ms) >= seat_plane::heartbeat_ms();
        if moved || beat {
            let body = RecordBody::new(SharedObject::SeatPresence(SharedSeatPresence {
                host: me.to_hex(),
                display_name: name,
                at_ms: now,
                tickets: runs,
                overflow,
            }));
            if self.seat_offer(presence_id, comparable, body, beat && !moved) {
                self.team.presence_sent_ms = now;
            }
        }

        // The seat's Remote Control: sent when this computer's own part of
        // it moved, the rest being what it last read of its siblings'.
        let snapshot = normalise_control(self.control_seat_snapshot());
        if !seat_control_fits(&snapshot) {
            // Never by construction (T-1665): one a sibling would refuse
            // is not sent, and says so.
            self.feed.board_detail(
                "mesimon",
                "team_seat_control_oversize",
                "refused",
                "the seat's Remote Control",
            );
            self.team.error = Some("the seat's Remote Control is larger than it may be".into());
        } else if !snapshot.hosts.is_empty() || !snapshot.peers.is_empty() {
            let digest = digest_of(&seat_control_own_part(&snapshot, me, &snapshot));
            self.seat_offer(
                ObjectId(SEAT_CONTROL_OBJECT),
                digest,
                RecordBody::new(SharedObject::SeatControl(snapshot)),
                false,
            );
        }
        self.control_note_advertised();
        // Siblings' presence only ages: the board's badges move as it does.
        let asleep_now = self.seat_asleep_count(now);
        if asleep_now != self.team.seat_asleep {
            self.team.seat_asleep = asleep_now;
            self.seat_presence_changed();
        }
    }

    fn seat_asleep_count(&self, now: u64) -> usize {
        let Some(state) = self.team.state.as_ref() else { return 0 };
        state.seat_presence.values().filter(|p| !seat_plane::awake(p, now)).count()
    }

    /// Whether the seat holds this computer's own part of `snapshot` as it
    /// stands (T-1665): what an accepted put or a sibling's copy left.
    pub(crate) fn seat_control_told(&self, snapshot: &SharedSeatControl) -> bool {
        let Some(own) = self.seat_control_own_digest(snapshot) else { return false };
        self.team
            .state
            .as_ref()
            .and_then(|s| s.seat_digests.get(&ObjectId(SEAT_CONTROL_OBJECT).to_hex()))
            .is_some_and(|d| *d == own)
    }

    /// The digest the seat keeps of this computer's own part of `snapshot`.
    pub(crate) fn seat_control_own_digest(&self, snapshot: &SharedSeatControl) -> Option<String> {
        let me = self.seat_me()?;
        let own = self.control_seat_snapshot();
        Some(digest_of(&seat_control_own_part(&normalise_control(snapshot.clone()), me, &own)))
    }

    fn seat_presence_changed(&mut self) {
        let hosts = self.seat_peer_hosts();
        self.control_set_peer_presence(hosts);
        self.broadcast();
    }

    /// A seat-plane record from a computer of this seat, opened under the
    /// seat key: each kind at its one id, scrubbed, within its size.
    pub(super) fn team_apply_seat(
        &mut self,
        record: &StoredRecord,
        body: &RecordBody,
    ) -> ApplyOutcome {
        let author = record.record.author;
        let Some(state) = self.team.state.as_ref() else { return ApplyOutcome::Rejected };
        if !state.is_attested_same_seat(&author) {
            return ApplyOutcome::Rejected;
        }
        // Before Remote Control read the seat's copy at start, a seat-control
        // record waits (T-1674): it is taken against that copy, never an
        // empty one, and its downgrade is saved into it.
        if matches!(&body.object, SharedObject::SeatControl(_)) && self.team.seat_unread {
            return ApplyOutcome::Deferred;
        }
        let fits = match &body.object {
            SharedObject::SeatCrownDoc(_) => record.object == ObjectId(SEAT_CROWN_DOC_OBJECT),
            // Only from a computer that says, in its own entry, it enforces
            // the seat's rules (T-1665, Astra H1): an older build's copy is
            // not read, and while it is of the seat nothing is served.
            SharedObject::SeatControl(c) => {
                record.object == ObjectId(SEAT_CONTROL_OBJECT) && reads_seat_rules(c, &author)
            }
            SharedObject::SeatPresence(p) => {
                record.object == ObjectId::seat_presence(author) && p.host == author.to_hex()
            }
            SharedObject::SeatHands(h) => Some(record.object) == self.seat_hands_object(h.ticket),
            _ => false,
        };
        let value = serde_json::to_value(&body.object).unwrap_or_default();
        let size = serde_json::to_vec(&body.object).map_or(usize::MAX, |b| b.len());
        let limit = match &body.object {
            SharedObject::SeatControl(_) => SEAT_CONTROL_LIMIT,
            SharedObject::SeatPresence(_) => 4 * MAX_OBJECT_BYTES,
            _ => MAX_OBJECT_BYTES + 4096,
        };
        if !fits || size > limit || !clean_strings(&value) {
            // The author's own record says it reads below the seat's rules
            // (T-1672, Astra round 7 H3): refused, and recorded first, so
            // its older entry no longer stands for it and this computer
            // holds. Only a record newer than its author's own last taken
            // here (T-1674, Carbon B2), never measured against a sibling's
            // later copy of the object, which may have been taken first.
            // Refused only once `team.json` holds the downgrade (T-1674,
            // Astra round 8 H3): until then the record waits, so its head is
            // not recorded as refused, and the next pass takes it again.
            if let SharedObject::SeatControl(c) = &body.object {
                if record.object == ObjectId(SEAT_CONTROL_OBJECT)
                    && !reads_seat_rules(c, &author)
                    && self
                        .control
                        .seat
                        .author_revs
                        .get(&author.to_hex())
                        .is_none_or(|r| record.revision > *r)
                    && !self.control_seat_downgraded(author, record.revision)
                {
                    return ApplyOutcome::Deferred;
                }
            }
            self.feed.board_detail(
                "mesimon",
                "team_seat_refused",
                "refused",
                &record.object.to_hex(),
            );
            return ApplyOutcome::Rejected;
        }
        let hex = record.object.to_hex();
        if state.revision(&hex).is_some_and(|r| record.revision <= r) {
            // The author's own compatible record is its reader evidence at
            // its own revision (T-1679, Astra round 9 H3), whatever a
            // sibling's later copy of the object did to the body: its
            // downgrade, if older, goes, and the body is not taken. Until
            // `team.json` holds that, the record waits.
            if matches!(&body.object, SharedObject::SeatControl(_))
                && !self.control_seat_upgraded(author, record.revision)
            {
                return ApplyOutcome::Deferred;
            }
            return ApplyOutcome::Rejected;
        }
        // A ticket's hands wait for the ticket itself.
        if matches!(&body.object, SharedObject::SeatHands(h) if self.board.ticket(h.ticket).is_none())
        {
            return ApplyOutcome::Deferred;
        }
        let old = self.team.state.clone();
        // Nothing goes out while the sibling's record is taken: this
        // computer's edits are projected again against it afterwards.
        self.team.applying = true;
        let applied = match &body.object {
            SharedObject::SeatCrownDoc(doc) => self.seat_take_crown_doc(&hex, doc),
            SharedObject::SeatHands(h) => self.seat_take_hands(&hex, h),
            SharedObject::SeatPresence(p) => self.seat_take_presence(p),
            // The author's own compatible record, newer than its downgrade,
            // lets that downgrade go (T-1672, Carbon R2, B3): never another
            // host's entry in it, which may echo what that host said before,
            // and only with the copy it saves.
            SharedObject::SeatControl(c) => {
                self.seat_take_control(&hex, c, (author, record.revision))
            }
            _ => Ok(()),
        };
        self.team.applying = false;
        if let Err(e) = applied {
            self.seat_restore_state(old);
            self.team.error = Some(format!("applying the seat's {}: {e}", kind_of(body)));
            return ApplyOutcome::Deferred;
        }
        let in_flight = self.team.put_inflight().map(str::to_owned);
        let state = self.team.state.as_mut().expect("sharing state");
        state.remember_revision(&hex, record.revision);
        // A queued edit of this object was made against the older revision:
        // it goes, and the next pass projects this computer's state again.
        state
            .outbox
            .retain(|o| o.object != hex || in_flight.as_deref() == Some(o.operation.as_str()));
        state.published.insert(
            hex,
            Published {
                revision: record.revision,
                digest: project::digest(body),
                ticket_scalars: None,
                kind: kind_of(body),
                by: None,
            },
        );
        self.team.state_dirty = true;
        if !self.team_save() {
            self.seat_restore_state(old);
            return ApplyOutcome::Deferred;
        }
        self.team_seat_outgoing();
        ApplyOutcome::Applied
    }

    /// Put the sharing state back as it was before a seat record, but for
    /// the seat's Remote Control copy (T-1636, A-H4): a withdrawal that
    /// reached `team.json` before the record failed stays in memory too, so
    /// no later save of the state writes the older copy back over it. The
    /// record's revision is not taken; it is applied again.
    pub(in crate::server) fn seat_restore_state(&mut self, old: Option<TeamState>) {
        self.team.state = old;
        let seat = self.control_seat_cache().clone();
        if let Some(state) = self.team.state.as_mut() {
            state.seat_control = seat;
        }
    }

    /// The sibling's `CROWN.md` against this computer's, by last writer:
    /// the later `edited_ms` (then the larger text, the same pick on both
    /// computers) is the doc, written to the board's file only. An empty
    /// doc deletes the file.
    fn seat_take_crown_doc(&mut self, hex: &str, doc: &SharedCrownDoc) -> Result<(), String> {
        let theirs = sanitize_note(&doc.body);
        let theirs = theirs.strip_suffix('\n').unwrap_or(&theirs).to_owned();
        if theirs.len() > MAX_OBJECT_BYTES {
            return Ok(());
        }
        self.refresh_crown_docs();
        let (mine, mine_ms, rev) = self.seat_crown_local();
        // What the seat has now is theirs, whichever is kept here.
        self.seat_mark(hex, digest_of(&theirs));
        if mine == theirs {
            return Ok(());
        }
        if (mine_ms, digest_of(&mine)) > (doc.edited_ms, digest_of(&theirs)) {
            // Ours is the later: the outgoing pass sends it over theirs.
            return Ok(());
        }
        let (resp, refresh) =
            self.crown_docs.write(&self.paths, CrownScope::Board, theirs.clone(), rev);
        if let Response::Err { message } = resp {
            return Err(message);
        }
        self.refresh_crown_docs();
        if let Some(state) = self.team.state.as_mut() {
            state.seat_crown_digest = digest_of(&theirs);
            state.seat_crown_ms = doc.edited_ms;
        }
        if refresh.rules_changed {
            self.crown_rules.forget(None);
        }
        self.feed.board_detail("mesimon", "team_seat_crown_doc", "applied", "board CROWN.md");
        self.broadcast();
        Ok(())
    }

    fn seat_mark_raised(&mut self, hex: &str, raised: &Option<Raised>) {
        if let Some(state) = self.team.state.as_mut() {
            state.seat_raised.insert(hex.to_owned(), digest_of(raised));
        }
    }

    /// The first start on a build that keeps the primary's mark apart
    /// (`seat_raised`): where a ticket's hands are still what the older build
    /// last synced, so is the mark. Read before anything here moves a hand,
    /// since the one digest it kept cannot say which of them moved after. For
    /// the same reason a failed save keeps them for `team_read_state`: no later
    /// look at the board can read them again.
    pub(in crate::server) fn seat_seed_primary_marks(&mut self) {
        // `team_start` loads the state for the run and reports a bad file.
        let path = self.paths.team_file();
        let Ok(Some(mut state)) = TeamState::load(&path) else { return };
        let Some(seat) = state.seat_key(0) else { return };
        let ids = crypto::derive_seat_id_key(&seat);
        let mut seeded = BTreeMap::new();
        for t in &self.board.tickets {
            let hex = ObjectId::seat_hands(&ids, t.id).to_hex();
            if state.seat_raised.contains_key(&hex) {
                continue;
            }
            if state.seat_digests.get(&hex).is_some_and(|d| *d == digest_of(&primary_hands(t))) {
                seeded.insert(hex, digest_of(&t.raised));
            }
        }
        if seeded.is_empty() {
            return;
        }
        state.seat_raised.extend(seeded.clone());
        if let Err(e) = state.save(&path) {
            self.journal.line(&format!("could not save the primary marks last synced: {e}"));
            self.team.unsaved_primary_marks = seeded;
        }
    }

    /// What `seat_seed_primary_marks` reads, for a start that could not read the
    /// file: it reads again now, was last saved by the older build, and this edit
    /// moves a hand beside the primary's mark. The hands before it are the last
    /// that match the one digest, so the mark is kept apart, and stamped, first.
    /// A state in memory was seeded by its start. Nothing is refused for it: what
    /// cannot be saved now waits for the tick, as it was before the first edit.
    /// Answers what it did, for a ticket that is then not saved.
    pub(in crate::server) fn seat_keep_primary_mark(
        &mut self,
        before: &Ticket,
        after: &Ticket,
    ) -> PrimaryMarkUndo {
        if self.team.state.is_some() || before.raised.is_none() || before.raised != after.raised {
            return PrimaryMarkUndo::default();
        }
        let synced = digest_of(&primary_hands(before));
        if synced == digest_of(&primary_hands(after)) {
            return PrimaryMarkUndo::default();
        }
        let raised = digest_of(&before.raised);
        let added_pending = !self.team.pending_primary_marks.contains_key(&before.id);
        self.team.pending_primary_marks.entry(before.id).or_insert((synced, raised));
        // One that waited already is an earlier edit's, which was saved: written
        // now, it stands whatever comes of this one.
        let undo = self.seat_flush_pending_primary_marks(added_pending.then_some(before.id));
        PrimaryMarkUndo { added_pending, ..undo }
    }

    /// The marks `seat_keep_primary_mark` read, written to the file as it is now.
    /// One lowered since is let go of, and so is one the file already answers
    /// for; the rest stay until a save of them lands. Sharing stays off. Answers
    /// the stamp it moved, and what it wrote for `edited`.
    pub(in crate::server) fn seat_flush_pending_primary_marks(
        &mut self,
        edited: Option<ulid::Ulid>,
    ) -> PrimaryMarkUndo {
        let mut undo = PrimaryMarkUndo::default();
        if self.team.state.is_some() || self.team.pending_primary_marks.is_empty() {
            return undo;
        }
        let tickets = self.board.tickets.iter().chain(self.grace.values().map(|g| &g.ticket));
        // Each pending ticket's hands now, where its mark is still the one read.
        let now: BTreeMap<ulid::Ulid, String> = tickets
            .filter(|t| t.raised.is_some())
            .filter(|t| {
                let pending = self.team.pending_primary_marks.get(&t.id);
                pending.is_some_and(|(_, raised)| *raised == digest_of(&t.raised))
            })
            .map(|t| (t.id, digest_of(&primary_hands(t))))
            .collect();
        self.team.pending_primary_marks.retain(|id, _| now.contains_key(id));
        if self.team.pending_primary_marks.is_empty() {
            return undo;
        }
        let path = self.paths.team_file();
        let Ok(Some(mut disk)) = TeamState::load(&path) else { return undo };
        let Some(seat) = disk.seat_key(0) else { return undo };
        let ids = crypto::derive_seat_id_key(&seat);
        let (mut settled, mut changed) = (Vec::new(), false);
        for (id, (synced, raised)) in &self.team.pending_primary_marks {
            let hex = ObjectId::seat_hands(&ids, *id).to_hex();
            if disk.seat_raised.contains_key(&hex) || disk.seat_digests.get(&hex) != Some(synced) {
                settled.push(*id);
            } else if now.get(id) != Some(synced) {
                if edited == Some(*id) {
                    undo.wrote_raised = Some((hex.clone(), synced.clone(), raised.clone()));
                }
                disk.seat_raised.insert(hex, raised.clone());
                settled.push(*id);
                changed = true;
            }
        }
        if changed {
            let last = disk.schema_version;
            undo.bumped_schema_from = disk.stamp(true).then_some(last);
            if let Err(e) = disk.save(&path) {
                self.journal.line(&format!("could not save the primary mark last synced: {e}"));
                return PrimaryMarkUndo::default();
            }
        }
        for id in settled {
            self.team.pending_primary_marks.remove(&id);
        }
        undo
    }

    /// A ticket's save failed and its edit is off the board again: what
    /// `team.json` was given for that edit alone goes too, off the file as it is
    /// now. `stamped_from` is `team_stamp_helper_ticket`'s answer. The stamp
    /// stays where another ticket or a statement needs it; a run that could not
    /// read the file never takes one down later (`team_restamp`).
    pub(in crate::server) fn seat_rollback_ticket_save(
        &mut self,
        undo: PrimaryMarkUndo,
        stamped_from: Option<u32>,
    ) {
        let from = undo.bumped_schema_from.or(stamped_from);
        if undo.wrote_raised.is_none() && from.is_none() {
            return;
        }
        let path = self.paths.team_file();
        let mut disk = match TeamState::load(&path) {
            Ok(Some(disk)) => disk,
            Ok(None) => return,
            Err(e) => {
                self.journal.line(&format!("could not undo a refused ticket's stamp: {e}"));
                return;
            }
        };
        let mut changed = false;
        if let Some((hex, synced, raised)) = undo.wrote_raised {
            if disk.seat_raised.get(&hex) == Some(&raised)
                && disk.seat_digests.get(&hex) == Some(&synced)
            {
                disk.seat_raised.remove(&hex);
                changed = true;
            }
        }
        let up = |t: &Ticket| !t.helper_hands.is_empty();
        let needed = !disk.seat_marks.is_empty()
            || self.seat_primary_mark_kept_apart_in(&disk)
            || self.board.tickets.iter().any(up)
            || self.grace.values().any(|g| up(&g.ticket));
        let back = from.filter(|_| !needed && disk.schema_version == TEAM_SCHEMA_HELPERS);
        if let Some(from) = back {
            disk.schema_version = from;
            changed = true;
        }
        if !changed {
            return;
        }
        if let Err(e) = disk.save(&path) {
            self.journal.line(&format!("could not undo a refused ticket's stamp: {e}"));
            return;
        }
        // Only once the file has it: the tick takes down a stamp still in memory.
        if let (Some(from), Some(state)) = (back, self.team.state.as_mut()) {
            if state.schema_version == TEAM_SCHEMA_HELPERS {
                state.schema_version = from;
            }
        }
    }

    /// A primary's mark is up as last synced while its ticket's other hands
    /// have moved since: `seat_raised` alone says so. Without it the mark reads
    /// as edited here (`seat_take_hands`), and the next start cannot read it
    /// again (`seat_seed_primary_marks`). Asked of the file where the start
    /// could not read it, since it may read by now.
    pub(in crate::server) fn seat_primary_mark_kept_apart(&self) -> bool {
        if let Some(state) = self.team.state.as_ref() {
            return self.seat_primary_mark_kept_apart_in(state);
        }
        let mut tickets = self.board.tickets.iter().chain(self.grace.values().map(|g| &g.ticket));
        tickets.any(|t| t.raised.is_some())
            && TeamState::load(&self.paths.team_file())
                .is_ok_and(|s| s.is_some_and(|s| self.seat_primary_mark_kept_apart_in(&s)))
    }

    /// `seat_primary_mark_kept_apart`, asked of `state`.
    fn seat_primary_mark_kept_apart_in(&self, state: &TeamState) -> bool {
        let tickets = self.board.tickets.iter().chain(self.grace.values().map(|g| &g.ticket));
        let mut up = tickets.filter(|t| t.raised.is_some()).peekable();
        if up.peek().is_none() {
            return false;
        }
        let Some(seat) = state.seat_key(0) else { return false };
        let ids = crypto::derive_seat_id_key(&seat);
        up.any(|t| {
            let hex = ObjectId::seat_hands(&ids, t.id).to_hex();
            state.seat_raised.get(&hex).is_some_and(|last| *last == digest_of(&t.raised))
                && state.seat_digests.get(&hex) != Some(&digest_of(&primary_hands(t)))
        })
    }

    /// A ticket's hands as this computer states them to its seat.
    fn seat_hands_of(&self, t: &Ticket) -> SharedSeatHands {
        let marks = self.team.state.as_ref().and_then(|s| s.seat_marks.get(&t.id));
        SharedSeatHands { helper_marks: marks.cloned().unwrap_or_default(), ..primary_hands(t) }
    }

    /// A ticket's helper marks this computer has a say in: its own to state,
    /// the ones of sessions on this board, and the unclaimed. While its
    /// sessions could not be read, its own are the ones it stated last, and a
    /// mark no computer has stated in `held` is unclaimed: shown as it is, and
    /// stated by nobody until the sessions say whose it is.
    fn seat_own_marks(
        &self,
        marks: &[Raised],
        held: &seat_plane::SeatMarks,
    ) -> (Vec<Raised>, Vec<Raised>) {
        let me = self.seat_me().map(|me| me.to_hex()).unwrap_or_default();
        let (mut own, mut unclaimed) = (Vec::new(), Vec::new());
        for r in marks {
            let states = |s: &mesimon_core::team::HelperMarks| s.marks.iter().any(|m| m.by == r.by);
            if self.board.sessions.iter().any(|s| s.stands() && r.is_by(s.id))
                || (self.sessions_unread && held.get(&me).is_some_and(states))
            {
                own.push(r.clone());
            } else if self.sessions_unread && !held.values().any(states) {
                unclaimed.push(r.clone());
            }
        }
        (own, unclaimed)
    }

    /// Whether another computer of the seat states `mark` on `ticket` as its
    /// own helper's: it alone lowers it, offline or not. Read off the saved
    /// state, whether or not the plane is on or this computer signed in, so a
    /// computer that left the seat states nothing here, the last one included.
    pub(in crate::server) fn seat_sibling_states(&self, ticket: ulid::Ulid, mark: &Raised) -> bool {
        let Some(state) = self.team.state.as_ref() else { return false };
        let sibling = |host: &str| {
            state.verified_owner.as_deref() != Some(host)
                && DeviceId::parse(host).is_some_and(|d| state.is_attested_same_seat(&d))
        };
        state.seat_marks.get(&ticket).is_some_and(|held| {
            held.iter()
                .any(|(host, said)| sibling(host) && said.marks.iter().any(|m| m.by == mark.by))
        })
    }

    /// The sharing state is on disk and could not be read: whose marks are a
    /// sibling's is not known.
    pub(in crate::server) fn seat_state_unread(&self) -> bool {
        self.team.state.is_none() && self.paths.team_file().exists()
    }

    /// State this computer's helper marks where they moved, and take down the
    /// marks of a computer that left the seat, which can lower none itself.
    fn seat_state_marks(&mut self, me: DeviceId, siblings: &[String]) {
        let me = me.to_hex();
        let Some(state) = self.team.state.as_ref() else { return };
        let mut stated = Vec::new();
        let mut shown = Vec::new();
        for t in &self.board.tickets {
            let held = state.seat_marks.get(&t.id);
            if held.is_none() && t.helper_hands.is_empty() {
                continue;
            }
            let mut marks = held.cloned().unwrap_or_default();
            let (own, unclaimed) = self.seat_own_marks(&t.helper_hands, &marks);
            seat_plane::state_marks(&mut marks, &me, own.clone());
            let sibling = |h: &str| siblings.iter().any(|s| s == h);
            let show = seat_plane::shown_marks(&marks, own, unclaimed, sibling);
            if show != t.helper_hands {
                shown.push((t.id, show));
            }
            if held.map_or(!marks.is_empty(), |h| *h != marks) {
                stated.push((t.id, marks));
            }
        }
        if let Some(state) = self.team.state.as_mut() {
            self.team.state_dirty |= !stated.is_empty();
            state.seat_marks.extend(stated);
        }
        for (id, marks) in shown {
            if let Err(e) = self.save_ticket_change(id, |t| t.helper_hands = marks) {
                self.team.error = Some(format!("saving a ticket's helper marks: {e}"));
            }
        }
    }

    /// Let go of what was stated of a ticket that is gone for good: at the end
    /// of its undo, and at a start. One deleted a moment ago or left aside by a
    /// rename is not: whose its marks are, and each computer's count, are read
    /// again as it comes back.
    pub(in crate::server) fn seat_forget_gone_marks(&mut self) {
        let Some(state) = self.team.state.as_ref() else { return };
        let left =
            |t: &&ulid::Ulid| self.board.ticket(**t).is_none() && !self.ticket_may_return(**t);
        let gone: Vec<ulid::Ulid> = state.seat_marks.keys().filter(left).copied().collect();
        if let Some(state) = self.team.state.as_mut().filter(|_| !gone.is_empty()) {
            state.seat_marks.retain(|t, _| !gone.contains(t));
            self.team.state_dirty = true;
        }
    }

    fn seat_mark(&mut self, hex: &str, digest: String) {
        if let Some(state) = self.team.state.as_mut() {
            state.seat_digests.insert(hex.to_owned(), digest);
        }
    }

    /// The sibling's copy of a ticket's hands, merged with this one's.
    fn seat_take_hands(&mut self, hex: &str, theirs: &SharedSeatHands) -> Result<(), String> {
        let Some(t) = self.board.ticket(theirs.ticket) else { return Ok(()) };
        let id = t.id;
        // Merged as the sibling sees them, without any detail; this
        // computer's bodies go back on after (T-1884).
        let kept = t.person_hands();
        let mine = self.seat_hands_of(t);
        let shown = t.helper_hands.clone();
        // The primary's mark alone: a helper's mark moved here, or a person's
        // hand, never puts back one a sibling took down (T-2032).
        let changed_here = self.team.state.as_ref().is_none_or(|s| match s.seat_raised.get(hex) {
            Some(last) => *last != digest_of(&mine.raised),
            // Last synced by a build that kept one digest of the whole, and
            // already moved from it at the start (`seat_seed_primary_marks`).
            None => s.seat_digests.get(hex) != Some(&digest_of(&primary_hands(t))),
        });
        let mut merged = seat_plane::merge_hands(&mine, theirs, changed_here);
        merged.hands.restore_detail(&kept);
        if changed_here && mine.raised != theirs.raised {
            // Both may have moved it: the same pick on both computers.
            let pick = |r: &Option<mesimon_core::board::Raised>| {
                serde_json::to_string(r).unwrap_or_default()
            };
            merged.raised = if pick(&mine.raised) >= pick(&theirs.raised) {
                mine.raised.clone()
            } else {
                theirs.raised.clone()
            };
        }
        let siblings = self.seat_siblings();
        let mut marks = mine.helper_marks;
        let (own, unclaimed) = self.seat_own_marks(&shown, &marks);
        if let Some(me) = self.seat_me().map(|me| me.to_hex()) {
            seat_plane::state_marks(&mut marks, &me, own.clone());
            seat_plane::merge_marks(&mut marks, &theirs.helper_marks);
            // This computer's word on its own is never a sibling's copy of it.
            seat_plane::state_marks(&mut marks, &me, own.clone());
        }
        let sibling = |h: &str| siblings.iter().any(|s| s == h);
        let helper_hands = seat_plane::shown_marks(&marks, own, unclaimed, sibling);
        self.seat_mark(hex, digest_of(theirs));
        self.seat_mark_raised(hex, &theirs.raised);
        if let Some(state) = self.team.state.as_mut().filter(|_| !marks.is_empty()) {
            state.seat_marks.insert(id, marks);
        }
        if merged.hands == kept && merged.raised == mine.raised && helper_hands == shown {
            return Ok(());
        }
        let SharedSeatHands { hands, raised, .. } = merged;
        self.save_ticket_change(id, |t| {
            t.open_hands = hands.open_hands;
            t.closed_hands = hands.closed_hands;
            t.raised = raised;
            t.helper_hands = helper_hands;
        })
    }

    fn seat_take_presence(&mut self, p: &SharedSeatPresence) -> Result<(), String> {
        let Some(state) = self.team.state.as_mut() else { return Ok(()) };
        if state.seat_presence.get(&p.host).is_some_and(|o| o.at_ms > p.at_ms) {
            return Ok(());
        }
        let mut p = p.clone();
        // More than a presence lists is an overflow, whatever it says.
        p.overflow |= seat_plane::overflows(&p.tickets);
        p.tickets = seat_plane::normalise_runs(p.tickets);
        state.seat_presence.insert(p.host.clone(), p);
        self.seat_presence_changed();
        Ok(())
    }

    /// The sibling's Remote Control: taken, and answered with this
    /// computer's own part where the sibling's copy says otherwise of it.
    fn seat_take_control(
        &mut self,
        hex: &str,
        theirs: &SharedSeatControl,
        by: (DeviceId, u64),
    ) -> Result<(), String> {
        // A failed save defers the record (T-1631, A-H4): its revision is
        // not taken, so the next pull applies it again.
        if !self.control_apply_seat_control_by(theirs, Some(by)) {
            return Err("could not save the seat's Remote Control".into());
        }
        let Some(me) = self.seat_me() else { return Ok(()) };
        let theirs = normalise_control(theirs.clone());
        let mine = normalise_control(self.control_seat_snapshot());
        let said = digest_of(&seat_control_own_part(&theirs, me, &mine));
        let own = digest_of(&seat_control_own_part(&mine, me, &mine));
        if said == own {
            self.seat_mark(hex, own);
            self.control_note_advertised();
        } else if let Some(state) = self.team.state.as_mut() {
            // What the seat holds of this computer is stale: send ours again.
            state.seat_digests.remove(hex);
        }
        Ok(())
    }

    pub(in crate::server) fn seat_takeover_armed(&self, ticket: ulid::Ulid) -> bool {
        self.team.takeover == Some(ticket)
    }

    pub(in crate::server) fn seat_arm_takeover(&mut self, ticket: Option<ulid::Ulid>) {
        self.team.takeover = ticket;
    }

    /// A start's recipient for a hand whose asker runs on a sibling: the
    /// answer waits in the hands until that computer delivers it.
    pub(in crate::server) fn seat_remote_recipient(
        &self,
        ticket: ulid::Ulid,
        session: uuid::Uuid,
        conversation: &str,
    ) -> Option<mesimon_core::person_hand::Recipient> {
        (self.board.session(session).is_none()
            && !conversation.is_empty()
            && self.seat_remote_owner(ticket).is_some())
        .then(|| mesimon_core::person_hand::Recipient {
            session,
            conversation: conversation.to_owned(),
        })
    }
}

/// This computer's (`me`) own part of the seat's Remote Control `c`: its host
/// entry, the grants it issued and every withdrawal. A sibling's object that
/// says otherwise of it is answered with this computer's own. `own` is this
/// computer's snapshot (`control_seat_snapshot`), whose grants are its own.
fn seat_control_own_part(
    c: &SharedSeatControl,
    me: DeviceId,
    own: &SharedSeatControl,
) -> SharedSeatControl {
    let me = me.to_hex();
    // The grants this computer holds (T-1665, Carbon R6).
    let mine: Vec<&String> =
        own.hosts.iter().filter(|h| h.host == me).flat_map(|h| &h.grants).collect();
    SharedSeatControl {
        hosts: c.hosts.iter().filter(|h| h.host == me).cloned().collect::<Vec<SharedControlHost>>(),
        peers: c.peers.iter().filter(|p| p.revoked || mine.contains(&&p.grant)).cloned().collect(),
        // Every withdrawal by its maker (T-1653) and every sweep (T-1665);
        // its own host entry above carries what it acknowledges.
        withdrawals: c.withdrawals.clone(),
        sweeps: c.sweeps.clone(),
        ..Default::default()
    }
}

/// Whether a seat-control copy's author says, in its own entry, that it
/// enforces the seat's rules (T-1665, Astra H1).
fn reads_seat_rules(c: &mesimon_core::team::SharedSeatControl, author: &DeviceId) -> bool {
    c.hosts
        .iter()
        .any(|h| h.host == author.to_hex() && h.reader >= mesimon_core::team::SEAT_CONTROL_READER)
}
