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
use mesimon_core::command::CrownScope;
use mesimon_core::mesophon::PeerHost;
use mesimon_core::team::{
    SharedControlHost, SharedCrownDoc, SharedSeatControl, SharedSeatHands, SharedSeatPresence,
    SharedSeatRun, TeamRemoteRun, SEAT_CONTROL_OBJECT, SEAT_CROWN_DOC_OBJECT,
};
use mesimon_team::crypto::DeviceId;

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
    c.peers.sort_by(|a, b| (a.revoked, &a.grant).cmp(&(b.revoked, &b.grant)));
    c
}

impl Daemon {
    fn seat_me(&self) -> Option<DeviceId> {
        self.team.device.as_ref().and_then(|d| d.keys()).map(|k| k.id())
    }

    /// The other computers of this computer's own seat, by device id hex.
    pub(super) fn seat_siblings(&self) -> Vec<String> {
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
    pub(in crate::server) fn seat_remote_owner(
        &self,
        ticket: ulid::Ulid,
    ) -> Option<(String, bool)> {
        let state = self.team.state.as_ref()?;
        let siblings = self.seat_siblings();
        let p = seat_plane::owner_of(
            &state.seat_presence,
            |id| siblings.iter().any(|s| s == id),
            ticket,
        )?;
        Some((self.seat_host_name(p), seat_plane::awake(p, seat_plane::now_ms())))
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
        let mut runs = Vec::new();
        for id in self.seat_siblings() {
            let Some(p) = state.seat_presence.get(&id) else { continue };
            let awake = seat_plane::awake(p, now);
            for r in p.tickets.iter().filter(|r| r.owned()) {
                if self.board.ticket(r.ticket).is_none()
                    || runs.iter().any(|o: &TeamRemoteRun| o.ticket == r.ticket.to_string())
                {
                    continue;
                }
                runs.push(TeamRemoteRun {
                    ticket: r.ticket.to_string(),
                    device: id.clone(),
                    host: self.seat_host_name(p),
                    awake,
                });
            }
        }
        runs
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
    fn seat_my_runs(&self) -> (Vec<SharedSeatRun>, bool) {
        let mut runs: Vec<SharedSeatRun> = Vec::new();
        let mut running = false;
        for s in self.board.sessions.iter().filter(|s| s.kind.is_agent() && s.state.is_live()) {
            running |= s.state.has_pane();
            let state = match &s.state {
                SessionState::Sleeping => "asleep",
                SessionState::RequiresAction { .. } => "needs_you",
                SessionState::Idle { .. } => "idle",
                _ => "working",
            };
            if let Some(r) = runs.iter_mut().find(|r| r.ticket == s.ticket) {
                r.has_session = true;
                if r.state == "asleep" {
                    r.state = state.into();
                }
                continue;
            }
            runs.push(SharedSeatRun {
                ticket: s.ticket,
                state: state.into(),
                has_session: true,
                has_worktree: false,
            });
        }
        for (ticket, b) in &self.worktrees {
            if !matches!(
                b.status,
                worktree::BindingStatus::Attached
                    | worktree::BindingStatus::Provisioning
                    | worktree::BindingStatus::Queued
            ) {
                continue;
            }
            match runs.iter_mut().find(|r| r.ticket == *ticket) {
                Some(r) => r.has_worktree = true,
                None => runs.push(SharedSeatRun {
                    ticket: *ticket,
                    state: "idle".into(),
                    has_session: false,
                    has_worktree: true,
                }),
            }
        }
        (seat_plane::normalise_runs(runs), running)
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

    /// Queue `body` at `id` if its comparable part (`digest`) moved since
    /// this computer last sent or took it.
    fn seat_offer(&mut self, id: ObjectId, digest: String, body: RecordBody) -> bool {
        let in_flight = self.team.put_inflight().map(str::to_owned);
        let Some(state) = self.team.state.as_mut() else { return false };
        let hex = id.to_hex();
        if state.seat_digests.get(&hex) == Some(&digest) {
            return false;
        }
        state.enqueue(id, body, in_flight.as_deref());
        state.seat_digests.insert(hex, digest);
        self.team.state_dirty = true;
        true
    }

    /// One pass of the outgoing diff, on the tick's pull.
    pub(super) fn team_seat_outgoing(&mut self) {
        if !self.seat_plane_on() {
            return;
        }
        let Some(me) = self.seat_me() else { return };
        // A computer that left the seat holds nothing here any more.
        let siblings = self.seat_siblings();
        if let Some(state) = self.team.state.as_mut() {
            let before = state.seat_presence.len();
            state.seat_presence.retain(|id, _| siblings.contains(id));
            self.team.state_dirty |= state.seat_presence.len() != before;
        }

        // The board's CROWN.md: only a doc this computer has, or had.
        let doc = ObjectId(SEAT_CROWN_DOC_OBJECT);
        let (text, edited_ms) = match self.crown_docs.body(CrownScope::Board) {
            Some((meta, text)) => (text.to_owned(), meta.modified_ms.unwrap_or(0)),
            None => (String::new(), 0),
        };
        let known =
            self.team.state.as_ref().is_some_and(|s| s.seat_digests.contains_key(&doc.to_hex()));
        if (known || !text.is_empty()) && text.len() <= MAX_OBJECT_BYTES {
            let digest = digest_of(&text);
            let body = RecordBody::new(SharedObject::SeatCrownDoc(SharedCrownDoc {
                body: text,
                edited_ms,
            }));
            self.seat_offer(doc, digest, body);
        }

        // Each ticket's hands.
        if self.team.state.as_ref().is_some_and(|s| s.seat_key(0).is_some()) {
            let mut offers = Vec::new();
            for t in self.board.tickets.iter().filter(|t| !t.is_archived()) {
                let Some(id) = self.seat_hands_object(t.id) else { break };
                let hands = SharedSeatHands {
                    ticket: t.id,
                    hands: t.person_hands(),
                    raised: t.raised.clone(),
                };
                let known = self
                    .team
                    .state
                    .as_ref()
                    .is_some_and(|s| s.seat_digests.contains_key(&id.to_hex()));
                let empty = hands.raised.is_none()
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
                self.seat_offer(id, digest, RecordBody::new(SharedObject::SeatHands(hands)));
            }
        }

        // This computer's presence: on any change to what it holds, and on
        // a heartbeat only while one of its sessions runs.
        let (runs, running) = self.seat_my_runs();
        let name = self.team.device.as_ref().map(|d| d.display_name.clone()).unwrap_or_default();
        let presence_id = ObjectId::seat_presence(me);
        let comparable = digest_of(&(&name, &runs));
        let now = seat_plane::now_ms();
        let known = self
            .team
            .state
            .as_ref()
            .and_then(|s| s.seat_digests.get(&presence_id.to_hex()).cloned());
        let moved = known.as_ref() != Some(&comparable) && (known.is_some() || !runs.is_empty());
        let beat =
            running && now.saturating_sub(self.team.presence_sent_ms) >= seat_plane::heartbeat_ms();
        if moved || beat {
            let body = RecordBody::new(SharedObject::SeatPresence(SharedSeatPresence {
                host: me.to_hex(),
                display_name: name,
                at_ms: now,
                tickets: runs,
            }));
            if let Some(state) = self.team.state.as_mut() {
                state.seat_digests.remove(&presence_id.to_hex());
            }
            if self.seat_offer(presence_id, comparable, body) {
                self.team.presence_sent_ms = now;
            }
        }

        // The seat's Remote Control: sent when this computer's own part of
        // it moved, the rest being what it last read of its siblings'.
        let snapshot = normalise_control(self.control_seat_snapshot());
        if !snapshot.hosts.is_empty() || !snapshot.peers.is_empty() {
            let own = self.seat_control_own_part(&snapshot, me);
            let digest = digest_of(&own);
            self.seat_offer(
                ObjectId(SEAT_CONTROL_OBJECT),
                digest,
                RecordBody::new(SharedObject::SeatControl(snapshot)),
            );
        }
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

    /// This computer's own part of the seat's Remote Control: its host entry,
    /// the grants it issued and every withdrawal. A sibling's object that
    /// says otherwise of it is answered with this computer's own.
    fn seat_control_own_part(&self, c: &SharedSeatControl, me: DeviceId) -> SharedSeatControl {
        let me = me.to_hex();
        let mine: Vec<String> = self
            .control_seat_snapshot()
            .hosts
            .iter()
            .filter(|h| h.host == me)
            .flat_map(|h| h.browsers.clone())
            .collect();
        SharedSeatControl {
            hosts: c
                .hosts
                .iter()
                .filter(|h| h.host == me)
                .cloned()
                .collect::<Vec<SharedControlHost>>(),
            peers: c
                .peers
                .iter()
                .filter(|p| p.revoked || mine.contains(&p.device))
                .cloned()
                .collect(),
        }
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
        let fits = match &body.object {
            SharedObject::SeatCrownDoc(_) => record.object == ObjectId(SEAT_CROWN_DOC_OBJECT),
            SharedObject::SeatControl(_) => record.object == ObjectId(SEAT_CONTROL_OBJECT),
            SharedObject::SeatPresence(p) => {
                record.object == ObjectId::seat_presence(author) && p.host == author.to_hex()
            }
            SharedObject::SeatHands(h) => Some(record.object) == self.seat_hands_object(h.ticket),
            _ => false,
        };
        let value = serde_json::to_value(&body.object).unwrap_or_default();
        let size = serde_json::to_vec(&body.object).map_or(usize::MAX, |b| b.len());
        let limit = match &body.object {
            SharedObject::SeatControl(_) | SharedObject::SeatPresence(_) => 4 * MAX_OBJECT_BYTES,
            _ => MAX_OBJECT_BYTES + 4096,
        };
        if !fits || size > limit || !clean_strings(&value) {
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
            return ApplyOutcome::Rejected;
        }
        // A ticket's hands wait for the ticket itself.
        if matches!(&body.object, SharedObject::SeatHands(h) if self.board.ticket(h.ticket).is_none())
        {
            return ApplyOutcome::Deferred;
        }
        let pending = state.outbox.iter().any(|o| o.object == hex);
        let old = self.team.state.clone();
        let applied = match &body.object {
            SharedObject::SeatCrownDoc(doc) => self.seat_take_crown_doc(&hex, doc, pending),
            SharedObject::SeatHands(h) => self.seat_take_hands(&hex, h),
            SharedObject::SeatPresence(p) => self.seat_take_presence(p),
            SharedObject::SeatControl(c) => self.seat_take_control(&hex, c),
            _ => Ok(()),
        };
        if let Err(e) = applied {
            self.team.state = old;
            self.team.error = Some(format!("applying the seat's {}: {e}", kind_of(body)));
            return ApplyOutcome::Deferred;
        }
        let state = self.team.state.as_mut().expect("sharing state");
        state.remember_revision(&hex, record.revision);
        state.published.insert(
            hex,
            Published {
                revision: record.revision,
                digest: project::digest(body),
                kind: kind_of(body),
                by: None,
            },
        );
        self.team.state_dirty = true;
        if !self.team_save() {
            self.team.state = old;
            return ApplyOutcome::Deferred;
        }
        ApplyOutcome::Applied
    }

    /// The sibling's `CROWN.md`, unless this computer's own is newer: an
    /// edit of its own waiting to go, or a file changed here after the
    /// sibling's was. Written to the board's file only.
    fn seat_take_crown_doc(
        &mut self,
        hex: &str,
        doc: &SharedCrownDoc,
        pending: bool,
    ) -> Result<(), String> {
        let theirs = sanitize_note(&doc.body);
        let theirs = theirs.strip_suffix('\n').unwrap_or(&theirs).to_owned();
        if theirs.len() > MAX_OBJECT_BYTES {
            return Ok(());
        }
        self.refresh_crown_docs();
        let (mine, mine_ms, rev) = match self.crown_docs.body(CrownScope::Board) {
            Some((meta, text)) => (text.to_owned(), meta.modified_ms.unwrap_or(0), Some(meta.rev)),
            None => (String::new(), 0, None),
        };
        let last = self.team.state.as_ref().and_then(|s| s.seat_digests.get(hex).cloned());
        let changed_here =
            last.as_ref() != Some(&digest_of(&mine)) && (last.is_some() || !mine.is_empty());
        if mine == theirs {
            self.seat_mark(hex, digest_of(&theirs));
            return Ok(());
        }
        if pending || (changed_here && mine_ms > doc.edited_ms) {
            // Ours goes over it; the outgoing diff sends it.
            return Ok(());
        }
        let (resp, _) = self.crown_docs.write(&self.paths, CrownScope::Board, theirs.clone(), rev);
        if let Response::Err { message } = resp {
            return Err(message);
        }
        self.crown_rules.forget(None);
        self.seat_mark(hex, digest_of(&theirs));
        self.feed.board_detail("mesimon", "team_seat_crown_doc", "applied", "board CROWN.md");
        self.broadcast();
        Ok(())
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
        let mine =
            SharedSeatHands { ticket: id, hands: t.person_hands(), raised: t.raised.clone() };
        let last = self.team.state.as_ref().and_then(|s| s.seat_digests.get(hex).cloned());
        let changed_here = last.as_ref() != Some(&digest_of(&mine));
        let mut merged = seat_plane::merge_hands(&mine, theirs, changed_here);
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
        self.seat_mark(hex, digest_of(theirs));
        if merged == mine {
            return Ok(());
        }
        let SharedSeatHands { hands, raised, .. } = merged;
        self.save_ticket_change(id, |t| {
            t.open_hands = hands.open_hands;
            t.closed_hands = hands.closed_hands;
            t.raised = raised;
        })
    }

    fn seat_take_presence(&mut self, p: &SharedSeatPresence) -> Result<(), String> {
        let Some(state) = self.team.state.as_mut() else { return Ok(()) };
        if state.seat_presence.get(&p.host).is_some_and(|o| o.at_ms > p.at_ms) {
            return Ok(());
        }
        let mut p = p.clone();
        p.tickets = seat_plane::normalise_runs(p.tickets);
        state.seat_presence.insert(p.host.clone(), p);
        self.seat_presence_changed();
        Ok(())
    }

    /// The sibling's Remote Control: taken, and answered with this
    /// computer's own part where the sibling's copy says otherwise of it.
    fn seat_take_control(&mut self, hex: &str, theirs: &SharedSeatControl) -> Result<(), String> {
        self.control_apply_seat_control(theirs);
        let Some(me) = self.seat_me() else { return Ok(()) };
        let theirs = normalise_control(theirs.clone());
        let said = digest_of(&self.seat_control_own_part(&theirs, me));
        let mine = normalise_control(self.control_seat_snapshot());
        let own = digest_of(&self.seat_control_own_part(&mine, me));
        if said == own {
            self.seat_mark(hex, own);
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
