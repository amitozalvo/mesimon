//! One automatic idle delivery for an explicitly steered crown ask whose
//! addressed turn ended before the Codex relay could write its frame.
use super::*;
use crate::agents::codex::{
    self,
    dispatch::{self, Action as Input, Outcome, RefusalCause},
};
use crownask::{CodexDelivery, CodexTarget, CrownAsk, Stage};

pub(super) const TURN_MISSED: &str = "The turn ended before Codex received the words.";

pub(super) const HANDOVER_UNKNOWN: &str =
    "the board restarted without confirmation that Codex received the words";

const UNCONFIRMED: &str = "Codex did not confirm whether it received the words";

const REFUSED_UNSENT: &str = "Codex refused the input before delivery";

impl Daemon {
    /// The ask's fate is unknown across a board restart: it never retries.
    fn crown_ask_lost_in_handover(&mut self, ticket: SeatKey, ask: ulid::Ulid) {
        self.crown_ask_lost(ticket, Some(ask), HANDOVER_UNKNOWN);
        self.crown_ask_mut(ticket, ask).expect("lost ask stays in the ledger").codex =
            Some(CodexDelivery::UnconfirmedAfterRestart);
    }

    /// Never create a fresh mailbox request on restore. Reattach only to an
    /// exact durable dispatch, so the ordinary observer can consume its reply.
    pub(super) fn reconcile_codex_asks_after_restart(&mut self) {
        let pending: Vec<_> = self
            .crown_asks
            .iter()
            .flat_map(|(ticket, list)| {
                list.iter()
                    .filter(|a| a.stage == Stage::Sent && a.codex.is_some())
                    .map(|a| (*ticket, a.clone()))
            })
            .collect();
        for (ticket, a) in pending {
            let Some(id) = a.session else { continue };
            let Some(CodexDelivery::Steering(delivery) | CodexDelivery::Starting(delivery)) =
                a.codex
            else {
                continue;
            };
            // A session save may already include the exact Start response,
            // while its new turn has not yet reached the writer. Wait for
            // the relay to repeat that same id, without publishing anything.
            if matches!(a.codex, Some(CodexDelivery::Starting(_))) {
                if let Some(r) = self.board.sessions.iter_mut().find(|r| {
                    r.id == id
                        && r.pane_key == a.pane
                        && r.state.has_pane()
                        && r.codex_dispatch.is_none()
                        && r.codex_submit_sent
                        && r.codex_board_submit
                        && r.codex_dispatch_turn.is_some()
                }) {
                    r.codex_dispatch = Some(delivery);
                    r.codex_dispatch_start = true;
                    r.codex_dispatch_since = now_ms();
                }
            }
            if self.board.session(id).is_some_and(|r| {
                r.codex_dispatch == Some(delivery) && r.pane_key == a.pane && r.state.has_pane()
            }) && !self.owed.contains_key(&id)
            {
                let mut owed =
                    Owed::pasted(ticket, Ack { board_authored: true, ..Ack::QUEUED }, now_ms());
                owed.ask = Some(a.id);
                owed.sent = a.text.map(|text| Parked { text, brief: false, title: false });
                owed.expires = None;
                self.owed.insert(id, owed);
            } else {
                self.crown_ask_lost_in_handover(ticket, a.id);
            }
        }
    }

    pub(super) fn arm_codex_retry(&mut self, ticket: SeatKey) {
        let Some(ask) = self.crown_ask_latest_clone(ticket) else { return };
        let Some(id) = ask.session else { return };
        let Some(seat) = self.codex_input_seat(id).filter(|s| !s.native_send) else { return };
        let Some(turn) = self.board.session(id).and_then(|s| s.codex_turn_id.clone()) else {
            return;
        };
        if ask.pane.is_none()
            || !self.steering(id)
            || !ask.text.as_deref().is_some_and(|t| !road::is_command(t))
        {
            return;
        }
        let target = CodexTarget {
            generation: seat.generation,
            thread: seat.thread.clone(),
            turn,
            unpublished: None,
        };
        let a = self.crown_ask_mut(ticket, ask.id).expect("just read the latest ask");
        a.codex = Some(CodexDelivery::Armed);
        a.target = Some(target);
    }

    pub(super) fn waiting_codex_retry(&self, ticket: SeatKey) -> Option<&CrownAsk> {
        self.crown_asks
            .get(ticket)?
            .last()
            .filter(|a| a.stage == Stage::Queued && a.codex == Some(CodexDelivery::Waiting))
    }

    fn retry_invalid(&self, ticket: SeatKey, a: &CrownAsk) -> Option<&'static str> {
        let Some((id, target)) = a.session.zip(a.target.as_ref()) else {
            return Some("the board restarted before delivering the words");
        };
        if self.prompt_target(ticket) != Some(id)
            || self.pane_of(id) != a.pane
            || self.tier_owed(id)
        {
            return Some("the pane addressed by the ask changed");
        }
        let Some(seat) = self.codex_input_seat(id).filter(|s| !s.native_send) else {
            return Some("bound Codex input is no longer available on the addressed pane");
        };
        if target.thread != seat.thread || target.generation != seat.generation {
            return Some("the Codex thread addressed by the ask changed");
        }
        if self.board.session(id).and_then(|s| s.unsent.as_ref()).is_some_and(|u| !u.from_crown_ask)
        {
            return Some("a person's unsent prompt is waiting in the pane");
        }
        if a.stage != Stage::Queued && self.queued.iter().any(|q| q.key() == ticket) {
            return Some("a newer input is waiting on the ticket");
        }
        if self.crown_asks.get(ticket)?.last()?.id != a.id {
            return Some("a newer crown ask was accepted");
        }
        let by = Principal::Automation { rule: "queued_ask".into() };
        if authorize(&by, &Action::Mutate, &Resource::Session { id }).denied()
            || self.board.crown != Some(a.crown)
            || self.open_ticket(ticket.ticket).is_err()
            || self.crown_ask_hold(a.crown, ticket, &QueuedSeat::Pane(id)).is_some()
        {
            return Some("the crown no longer has permission to send to this pane");
        }
        None
    }

    pub(super) fn codex_retry_hold(&self, ticket: SeatKey, a: &CrownAsk) -> Option<&'static str> {
        let id = a.session?;
        let rec = self.board.session(id)?;
        let sid = rec.sid16();
        let q = self.queued.iter().find(|q| q.key() == ticket);
        if self.pane_waits_on_you(id) || q.is_some_and(|q| q.held.is_some()) {
            return Some("A dialog or question is waiting for a person.");
        }
        if rec.state == SessionState::Running {
            return Some("The board is waiting for the agent's idle.");
        }
        if !self.codex_ready.contains(&id) || rec.codex_side_work || rec.codex_stopping {
            return Some("Codex has not reported a ready composer.");
        }
        match self.person_hold(id) {
            Some(crownwake::PersonHold::Client(crownwake::ClientHold::Recent)) => {
                return Some("A person is typing in the pane.")
            }
            Some(crownwake::PersonHold::Client(_)) => {
                return Some("A person's activity in the pane is unknown.")
            }
            Some(crownwake::PersonHold::Draft) => {
                return Some("A person's draft is in the composer.")
            }
            None => {}
        }
        let after = rec.state_changed_at.unwrap_or(0).max(q.map_or(0, |q| q.queued_at));
        if self
            .person_read_at(&sid)
            .is_none_or(|at| at < after || now_ms().saturating_sub(at) > PERSON_READ_MS)
        {
            return Some("The board is waiting for a fresh reading of the pane.");
        }
        if !self.screens.get(&sid).and_then(|(_, s)| self.codex_view(id, s)).is_some_and(|s| {
            codex::input_ready(&s) && !codex::dialog_shown(&s) && !codex::composer_holds_text(&s)
        }) {
            return Some("The Codex composer is not ready for the words.");
        }
        if q.is_some_and(|q| !self.ask_holders(q).is_empty() || self.ask_unresolved(q)) {
            return Some("The checkout is busy.");
        }
        None
    }

    pub(super) fn drop_invalid_codex_retries(&mut self) -> bool {
        let mut dropped = false;
        for i in (0..self.queued.len()).rev() {
            let q = &self.queued[i];
            let Some(a) = self.waiting_codex_retry(q.key()).filter(|a| Some(a.crown) == q.by)
            else {
                continue;
            };
            if let Some(why) = self.retry_invalid(q.key(), a) {
                let ask = a.id;
                let ticket = self.queued.remove(i).key();
                self.crown_ask_dropped(ticket, Some(ask), "board", why);
                dropped = true;
            }
        }
        if dropped {
            self.persist_queue();
        }
        dropped
    }

    /// Consume the queue entry before publishing. This idle send has no
    /// native-key fallback and no second entry for a manual send to take.
    pub(super) fn start_codex_retry(&mut self, i: usize) -> bool {
        let ticket = self.queued[i].key();
        let Some(a) = self.waiting_codex_retry(ticket).cloned() else { return false };
        let Some(id) = a.session else { return false };
        if self.owed.contains_key(&id) {
            return false;
        }
        let Some(seat) = self.codex_input_seat(id) else { return false };
        let expected_turn = seat.turn.clone();
        let q = self.queued.remove(i);
        let ack = q.ack(Ack::QUEUED);
        let action = Input::Start { text: q.text.clone(), plan: false, expected_turn };
        let words = Parked { text: q.text, brief: false, title: false };
        // Only the named reply is owed. A parked copy would enter the
        // generic handover-to-unsent path after Started but before TurnStarted.
        let mut owed = Owed::pasted(ticket, ack, now_ms());
        owed.sent = Some(words);
        owed.expires = None;
        self.owed.insert(id, owed);
        self.crown_ask_sent(ticket, id, false, None);
        self.crown_ask_mut(ticket, a.id).expect("sent ask stays in the ledger").codex =
            Some(CodexDelivery::Waiting);
        if self.dispatch_codex(id, action) {
            self.feed.board_ask(
                "agent",
                "ask_agent_sent",
                Some(ticket.ticket),
                None,
                Some(a.id),
                &[],
            );
        } else {
            self.drop_owed(id);
            self.crown_ask_dropped(
                ticket,
                Some(a.id),
                "board",
                "bound Codex input was unavailable",
            );
        }
        self.persist_queue();
        true
    }

    pub(super) fn bind_codex_ask(
        &mut self,
        id: uuid::Uuid,
        action: &Input,
        delivery: uuid::Uuid,
    ) -> Option<(SeatKey, ulid::Ulid)> {
        let o = self.owed.get(&id)?;
        let (ticket, ask) = (o.seat, o.ask?);
        let a = self.crown_ask_mut(ticket, ask)?;
        a.codex = Some(match (&a.codex, action) {
            (Some(CodexDelivery::Armed), Input::Steer { turn, .. })
                if a.target.as_ref().is_some_and(|t| &t.turn == turn) =>
            {
                CodexDelivery::Steering(delivery)
            }
            (Some(CodexDelivery::Waiting), Input::Start { .. }) => {
                CodexDelivery::Starting(delivery)
            }
            _ => return None,
        });
        if let Some(target) = &mut a.target {
            target.unpublished = Some(delivery);
        }
        self.persist_crown();
        Some((ticket, ask))
    }

    /// The save callback runs on a later writer turn. Re-read the seat and
    /// checkout there. If a hold arrived during the save no frame exists.
    pub(super) fn hold_unpublished_start(
        &mut self,
        id: uuid::Uuid,
        ticket: SeatKey,
        ask: ulid::Ulid,
        delivery: uuid::Uuid,
    ) -> bool {
        let Some(a) = self.crown_ask(ticket, ask).cloned() else {
            return false;
        };
        if a.codex != Some(CodexDelivery::Starting(delivery))
            || self.retry_invalid(ticket, &a).is_some()
        {
            return false;
        }
        let cwd = &self.board.session(id).expect("validated retry has a session").cwd;
        let runtime_hold = self.codex_input_seat(id).is_none_or(|s| s.runtime_hold);
        // Its entry has left the queue, so what the queue read off it is read
        // again off the words on their way (T-2114).
        let words = self.owed.get(&id).and_then(|o| o.sent.as_ref());
        let past =
            words.is_some_and(|w| self.words_pass_helpers(id, &w.text)).then_some(ticket.ticket);
        let held = runtime_hold
            || self.codex_retry_hold(ticket, &a).is_some()
            || self.unresolved_past(cwd, past)
            || self.others_work_past(cwd, id, past);
        if !held {
            return false;
        }
        self.drop_owed(id);
        let rec = self.board.sessions.iter_mut().find(|r| r.id == id).expect("just read the seat");
        codex_input::release_dispatch(rec);
        rec.observation_hold = runtime_hold;
        self.queue_missed_codex_ask(ticket, id, a);
        self.persist_crown();
        true
    }

    pub(super) fn codex_ask_publication_error(
        &self,
        ticket: SeatKey,
        ask: ulid::Ulid,
    ) -> Option<&'static str> {
        let Some(a) = self.crown_ask(ticket, ask) else {
            return Some("the ask no longer owns this delivery");
        };
        if !self.crown_saved() {
            return Some("the board could not save the ask receipt");
        }
        if matches!(a.codex, Some(CodexDelivery::Starting(_))) {
            self.retry_invalid(ticket, a)
        } else {
            let id = a.session?;
            if self.board.crown != Some(a.crown)
                || self.crown_ask_hold(a.crown, ticket, &QueuedSeat::Pane(id)).is_some()
            {
                return Some("the crown no longer has permission to send to this pane");
            }
            let seat = self.codex_input_seat(id);
            (self.pane_of(id) != a.pane
                || !a.target.as_ref().is_some_and(|t| {
                    seat.is_some_and(|s| s.thread == t.thread && s.generation == t.generation)
                }))
            .then_some("the pane or thread addressed by the ask changed")
        }
    }

    /// The retained dispatch id, independent of which ask is latest or owns
    /// the current owed entry. Only turn-miss evidence can re-arm the queue.
    pub(super) fn settle_codex_ask(
        &mut self,
        id: uuid::Uuid,
        delivery: uuid::Uuid,
        outcome: &Outcome,
        cause: Option<RefusalCause>,
        local: Option<&str>,
        independent_hold: bool,
    ) -> bool {
        let Some(rec) = self.board.session(id) else { return false };
        if rec.codex_dispatch != Some(delivery) {
            return false;
        }
        let ticket = rec.seat_key();
        let Some(a) = self.crown_asks.get(ticket).and_then(|list| list.iter().find(|a|
            a.session == Some(id) && matches!(a.codex, Some(CodexDelivery::Starting(x) | CodexDelivery::Steering(x)) if x == delivery))).cloned()
        else {
            let Some(o) = self.owed.get(&id).filter(|o| o.codex_dispatch == Some(delivery)) else {
                return false;
            };
            let Some(ask) = o.ask else { return false };
            let unsupported_steer = *outcome == Outcome::Unsupported && o.parked.is_none()
                && !rec.codex_plan_owed && !self.control_has_codex_answer(id);
            if let Some(why) = local {
                self.crown_ask_dropped(ticket, Some(ask), "board", why);
            } else if unsupported_steer || dispatch::refused_before_write(outcome, cause) {
                self.crown_ask_dropped(ticket, Some(ask), "agent", REFUSED_UNSENT);
            } else if matches!(outcome, Outcome::Unknown | Outcome::Refused) {
                self.crown_ask_lost(ticket, Some(ask), UNCONFIRMED);
            }
            return false; // The ordinary dispatcher still settles the seat and its phone.
        };
        let start = a.codex == Some(CodexDelivery::Starting(delivery));
        let owns = self.owed.get(&id).is_some_and(|o| o.ask == Some(a.id));
        let success = codex_input::confirms_delivery(delivery, start, outcome);
        if success && owns {
            return false;
        } // ordinary named receipt settles the ask
        if owns {
            self.drop_owed(id);
        }
        if let Some(rec) = self
            .board
            .sessions
            .iter_mut()
            .find(|s| s.id == id && s.codex_dispatch == Some(delivery))
        {
            codex_input::release_dispatch(rec);
            rec.pending_submit = self.owed.contains_key(&id);
            rec.observation_hold = independent_hold || rec.pending_submit;
        }
        let missed =
            *outcome == Outcome::Refused && cause == Some(RefusalCause::TurnEndedBeforeWrite);
        let unwritten = missed
            || cause == Some(RefusalCause::RejectedBeforeWrite)
            || matches!(outcome, Outcome::Unsupported | Outcome::Deferred)
            || local.is_some();
        if success {
            self.crown_ask_handed(ticket, a.id);
        } else if !unwritten {
            if a.target.is_none() {
                self.crown_ask_lost_in_handover(ticket, a.id);
            } else {
                self.crown_ask_lost(ticket, Some(a.id), UNCONFIRMED);
            }
        } else {
            let reason = local.or_else(|| self.retry_invalid(ticket, &a)).or_else(|| {
                (!owns || self.queued.iter().any(|q| q.key() == ticket))
                    .then_some("another input took the seat")
            });
            if let Some(why) = reason {
                self.crown_ask_dropped(ticket, Some(a.id), "board", why);
            } else if missed && !start {
                self.queue_missed_codex_ask(ticket, id, a);
            } else {
                self.crown_ask_dropped(ticket, Some(a.id), "board", REFUSED_UNSENT);
            }
        }
        self.persist_crown();
        self.feed.board(
            "daemon",
            if unwritten { "prompt_submit_refused" } else { "prompt_submit_unreceived" },
            Some(ticket.ticket),
        );
        true
    }

    pub(super) fn queue_missed_codex_ask(&mut self, ticket: SeatKey, id: uuid::Uuid, a: CrownAsk) {
        let ask = self.crown_ask_mut(ticket, a.id).expect("requeueing an existing ask");
        ask.stage = Stage::Queued;
        ask.codex = Some(CodexDelivery::Waiting);
        ask.again = true;
        ask.own_turn = false;
        ask.released = false;
        ask.since_ms = now_ms();
        self.requeue_crown_ask(ticket, id, a.id, a.text.expect("a bound steer carries words"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crownask::ledger_tests::{bed, Bed};

    const WORDS: &str = "keep the same words";
    fn sent(name: &str) -> (Bed, ulid::Ulid, uuid::Uuid) {
        sent_as(name, None)
    }
    /// `sent`, the agent asked being the ticket's helper `role`, if named.
    fn sent_as(name: &str, role: Option<&str>) -> (Bed, ulid::Ulid, uuid::Uuid) {
        let mut b = bed(name);
        let d = &mut b.d;
        let r = &mut d.board.sessions[0];
        r.role = role.map(Into::into);
        let key = r.seat_key();
        r.kind = SessionKind::Codex;
        r.started_by = Some(b.crown);
        r.codex_generation = Some(7);
        r.codex_turn_id = Some("old".into());
        d.codex_bound.insert(
            b.seat,
            codex_input::Seat {
                generation: 7,
                thread: "thread".into(),
                turn: Some("old".into()),
                ..Default::default()
            },
        );
        d.crown_ask_queued(key, b.crown);
        let mut owed = Owed::pasted(key, Ack::QUEUED, now_ms());
        owed.steer = Some(0);
        owed.sent = Some(Parked { text: WORDS.into(), brief: false, title: false });
        d.owed.insert(b.seat, owed);
        d.crown_ask_sent(key, b.seat, true, Some(WORDS.into()));
        let ask = d.crown_ask_sent_id(key).unwrap();
        d.arm_codex_retry(key);
        d.owed.get_mut(&b.seat).unwrap().steer = None;
        assert!(d.dispatch_codex(b.seat, Input::Steer { turn: "old".into(), text: WORDS.into() }));
        let delivery = d.board.sessions[0].codex_dispatch.unwrap();
        (b, ask, delivery)
    }
    fn mailbox(b: &Bed) -> std::path::PathBuf {
        dispatch::mailbox(&codex::snapshot_path(&b.d.paths, b.seat), 7)
    }
    fn frame(b: &mut Bed) -> dispatch::Request {
        // The previous callback may have queued another session revision.
        while !b.d.session_saves.idle() {
            b.d.sessions_saved(Ok(()));
        }
        let path = mailbox(b);
        let f = serde_json::from_slice(&std::fs::read(&path).expect("published mailbox")).unwrap();
        std::fs::remove_file(path).unwrap();
        f
    }
    fn idle(b: &mut Bed) {
        b.d.board.sessions[0].state = SessionState::Idle { stop_reason: StopReason::EndTurn };
        b.d.codex_ready.insert(b.seat);
        let key = b.d.board.sessions[0].seat_key();
        b.d.crown_ask_turn_ended(key, None);
    }
    fn sample(b: &mut Bed, line: &str) {
        let now = now_ms();
        b.d.attached_at = now;
        b.d.screens.insert(
            b.d.board.sessions[0].sid16(),
            (
                now,
                mesimon_backend_tmux::InputScreen {
                    lines: vec![line.into()],
                    cursor: Some((2, 0)),
                },
            ),
        );
    }
    fn refused(b: &mut Bed, delivery: uuid::Uuid, cause: Option<RefusalCause>, held: bool) -> bool {
        b.d.settle_codex_ask(b.seat, delivery, &Outcome::Refused, cause, None, held)
    }
    #[test]
    fn a_saved_crown_ask_allows_a_proven_turn_miss_to_retry() {
        let (mut b, ask, steer) = sent("saved-crown-ask");
        frame(&mut b);
        b.d.board.sessions[0].unsent = Some(mesimon_core::board::Unsent {
            text: "previously refused".into(),
            from_crown_ask: true,
            ..Default::default()
        });
        assert!(refused(&mut b, steer, Some(RefusalCause::TurnEndedBeforeWrite), false));
        idle(&mut b);
        sample(&mut b, "› ");
        assert!(b.d.drain_queue());
        assert!(matches!(frame(&mut b).action, Input::Start { text, .. } if text == WORDS));
        assert_eq!(b.d.owed[&b.seat].ask, Some(ask));
        assert!(b.d.board.sessions[0].unsent.as_ref().unwrap().from_crown_ask);
    }

    /// The crown's words to a helper it started go again on its say-so,
    /// whoever started the ticket's primary agent, or with none there
    /// (T-2032).
    #[test]
    fn a_helpers_missed_ask_is_sent_again_whoever_has_the_primary_seat() {
        for persons_primary in [false, true] {
            let name = format!("helper-retry-{}", persons_primary as u8);
            let (mut b, ask, steer) = sent_as(&name, Some("Review"));
            let helper = SeatKey::helper(b.worker, b.seat);
            if persons_primary {
                let mut rec = b.d.board.sessions[0].clone();
                rec.id = uuid::Uuid::from_u128(0x2032);
                rec.role = None;
                rec.kind = SessionKind::Claude;
                rec.started_by = None;
                rec.pane_key = Some("100:%2".into());
                codex_input::clear_dispatch(&mut rec);
                rec.state = SessionState::Idle { stop_reason: StopReason::EndTurn };
                b.d.board.sessions.push(rec);
            }
            assert!(!b.d.crown_watched.contains(&b.worker));
            frame(&mut b);
            assert!(refused(&mut b, steer, Some(RefusalCause::TurnEndedBeforeWrite), false));
            let waiting: Vec<_> = b.d.queued.iter().map(|q| (q.key(), q.sends)).collect();
            assert_eq!(waiting, [(helper, true)], "persons_primary: {persons_primary}");
            idle(&mut b);
            sample(&mut b, "› ");
            assert!(b.d.drain_queue());
            assert!(matches!(frame(&mut b).action, Input::Start { text, .. } if text == WORDS));
            assert_eq!(b.d.owed[&b.seat].ask, Some(ask));
            b.d.drain_queue();
            assert!(b.d.queued.is_empty() && !mailbox(&b).exists(), "sent once");
        }
    }

    #[test]
    fn codex_retry_r2_slot_and_recipient_at_each_writer_boundary() {
        for change in ["slot", "pane", "thread", "generation", "permission", "native"] {
            for edge in ["refusal", "queued", "save"] {
                let (mut b, ask, steer) = sent(&format!("r2{}{}", &change[..1], &edge[..1]));
                frame(&mut b);
                let alter = |b: &mut Bed| match change {
                    "slot" => {
                        b.d.board.sessions[0].unsent = Some(mesimon_core::board::Unsent {
                            text: " X\nβ ".into(),
                            brief: true,
                            ..Default::default()
                        })
                    }
                    "pane" => b.d.board.sessions[0].pane_key = Some("other:%1".into()),
                    "thread" => b.d.codex_bound.get_mut(&b.seat).unwrap().thread = "other".into(),
                    "generation" => b.d.board.sessions[0].codex_generation = Some(8),
                    "permission" => b.d.board.sessions[0].started_by = None,
                    _ => b.d.codex_bound.get_mut(&b.seat).unwrap().native_send = true,
                };
                if edge == "refusal" {
                    alter(&mut b);
                }
                assert!(refused(&mut b, steer, Some(RefusalCause::TurnEndedBeforeWrite), false));
                idle(&mut b);
                sample(&mut b, "› ");
                if edge == "queued" {
                    alter(&mut b);
                }
                b.d.drain_queue();
                if edge == "save" {
                    alter(&mut b);
                    b.d.sessions_saved(Ok(()));
                }
                let view = b.d.crown_asked_view(SeatKey::primary(b.worker)).unwrap();
                assert_eq!(view.ask, ask.to_string());
                assert_eq!(
                    (&*view.status, &*view.by),
                    ("dropped", "board"),
                    "{change} {edge} {view:?}"
                );
                assert!(b.d.owed.is_empty() && b.d.queued.is_empty());
                assert!(!mailbox(&b).exists());
                if change == "slot" {
                    let slot = b.d.board.sessions[0].unsent.as_ref().unwrap();
                    assert_eq!((&*slot.text, slot.brief), (" X\nβ ", true));
                    assert!(view.why.contains("unsent prompt"));
                }
            }
        }
    }

    #[test]
    fn codex_retry_r2_observer_loses_target_during_or_after_publication() {
        for (published, cause, expected) in [
            (false, None, "dropped"),
            (true, Some(RefusalCause::RejectedBeforeWrite), "dropped"),
            (true, None, "unknown"),
        ] {
            let (mut b, ask, steer) = sent("r2observer");
            frame(&mut b);
            refused(&mut b, steer, Some(RefusalCause::TurnEndedBeforeWrite), false);
            idle(&mut b);
            sample(&mut b, "› ");
            b.d.drain_queue();
            let receipt = published.then(|| dispatch::Receipt {
                id: frame(&mut b).id,
                outcome: Outcome::Refused,
                cause,
            });
            // Losing the runtime or switching threads abandons its dispatch
            // on the observer road, even while the save callback is pending.
            assert!(b.d.abandon_codex_dispatch(0, b.seat, receipt.as_ref()));
            while !b.d.session_saves.idle() {
                b.d.sessions_saved(Ok(()));
            }
            let view = b.d.crown_asked_view(SeatKey::primary(b.worker)).unwrap();
            assert_eq!(view.ask, ask.to_string());
            assert_eq!(view.status, expected);
            assert!(b.d.owed.is_empty() && b.d.queued.is_empty() && !mailbox(&b).exists());
        }
    }

    /// A helper's ask is its own seat's (T-2059): its pane lost before the
    /// retry was published reads `dropped` in the board's words, as the
    /// ticket's own agent's does, never `unknown` off the primary's asks.
    #[test]
    fn a_helpers_unpublished_retry_is_dropped_when_its_pane_is_lost() {
        let (mut b, ask, steer) = sent_as("r2observer-helper", Some("Review"));
        let helper = SeatKey::helper(b.worker, b.seat);
        frame(&mut b);
        refused(&mut b, steer, Some(RefusalCause::TurnEndedBeforeWrite), false);
        idle(&mut b);
        sample(&mut b, "› ");
        b.d.drain_queue();
        assert!(b.d.abandon_codex_dispatch(0, b.seat, None));
        while !b.d.session_saves.idle() {
            b.d.sessions_saved(Ok(()));
        }
        let view = b.d.crown_asked_view(helper).unwrap();
        assert_eq!(view.ask, ask.to_string());
        assert_eq!((&*view.status, &*view.by), ("dropped", "board"), "{view:?}");
        assert!(view.why.contains("no longer available"), "{view:?}");
        assert!(b.d.owed.is_empty() && b.d.queued.is_empty() && !mailbox(&b).exists());
    }

    #[test]
    fn codex_retry_r2_typist_draft_dialog_and_stale_sample_wait_once() {
        for hold in ["typing", "draft", "dialog", "stale"] {
            for during_save in [false, true] {
                let (mut b, ask, steer) = sent(&format!("r2h{}{}", &hold[..1], during_save as u8));
                frame(&mut b);
                refused(&mut b, steer, Some(RefusalCause::TurnEndedBeforeWrite), false);
                idle(&mut b);
                sample(&mut b, "› ");
                if during_save {
                    assert!(b.d.drain_queue());
                }
                let sid = b.d.board.sessions[0].sid16();
                let word = match hold {
                    "typing" => {
                        b.d.active_clients.insert(sid.clone(), crownwake::ClientHold::Recent);
                        "typing"
                    }
                    "draft" => {
                        sample(&mut b, "› my draft");
                        b.d.screens.get_mut(&sid).unwrap().1.cursor = Some((10, 0));
                        "draft"
                    }
                    "dialog" => {
                        b.d.board.sessions[0].state =
                            SessionState::RequiresAction { reason: Reason::Permission };
                        "dialog"
                    }
                    _ => {
                        b.d.attached_at = 0;
                        "fresh"
                    }
                };
                if during_save {
                    b.d.sessions_saved(Ok(()));
                }
                b.d.drain_queue();
                assert!(!mailbox(&b).exists(), "{hold} {during_save}");
                let v = b.d.crown_asked_view(SeatKey::primary(b.worker)).unwrap();
                assert_eq!(v.status, "queued", "{hold} {during_save} {v:?}");
                assert!(v.why.contains(word), "{hold} {during_save} {v:?}");
                b.d.active_clients.remove(&sid);
                idle(&mut b);
                sample(&mut b, "› ");
                assert!(b.d.drain_queue(), "{hold} {during_save}");
                let f = frame(&mut b);
                assert!(matches!(f.action, Input::Start { .. }));
                assert_eq!(b.d.owed[&b.seat].ask, Some(ask));
                assert_eq!(b.d.board.ticket(b.worker).unwrap().asks_sent, 1);
                assert!(!b.d.drain_queue());
            }
        }
    }

    /// Another agent in the checkout starts a turn, or is sent words, before
    /// the retry goes or while its save is out. Another ticket's is another
    /// writer: nothing reaches the mailbox until it is done. The ticket's own
    /// helper holds nothing (T-2114). Either way one send goes.
    #[test]
    fn a_retry_waits_for_another_tickets_agent_and_not_its_own_helper() {
        const OTHER: uuid::Uuid = uuid::Uuid::from_u128(0x2032);
        for (own, runs, during_save) in (0..8).map(|n| (n & 4 == 0, n & 2 == 0, n & 1 == 1)) {
            let case = format!("own helper {own}, runs {runs}, during save {during_save}");
            let name = format!("other{}{}{}", own as u8, runs as u8, during_save as u8);
            let (mut b, ask, steer) = sent(&name);
            let mut other = b.d.board.sessions[0].clone();
            (other.id, other.kind) = (OTHER, SessionKind::Claude);
            if own {
                other.role = Some("Review".into());
            } else {
                other.ticket = ulid::Ulid(3);
            }
            other.pane_key = Some("100:%9".into());
            other.codex_dispatch = None;
            other.pending_submit = false;
            other.state = SessionState::Idle { stop_reason: StopReason::EndTurn };
            let key = other.seat_key();
            b.d.board.sessions.push(other);
            frame(&mut b);
            refused(&mut b, steer, Some(RefusalCause::TurnEndedBeforeWrite), false);
            idle(&mut b);
            sample(&mut b, "› ");
            if during_save {
                assert!(b.d.drain_queue(), "the other is quiet: {case}");
            }
            if runs {
                b.d.board.sessions[1].state = SessionState::Running;
            } else {
                b.d.owed.insert(OTHER, Owed::pasted(key, Ack::PROMPT, now_ms()));
            }
            while !b.d.session_saves.idle() {
                b.d.sessions_saved(Ok(()));
            }
            // Words put back wait for a reading of their own; with it, only
            // the checkout holds them.
            sample(&mut b, "› ");
            if !own {
                b.d.drain_queue();
                assert!(!mailbox(&b).exists(), "{case}");
                let v = b.d.crown_asked_view(SeatKey::primary(b.worker)).unwrap();
                assert_eq!(v.status, "queued", "{case} {v:?}");
                assert!(v.why.contains("checkout is busy"), "{case} {v:?}");

                b.d.owed.remove(&OTHER);
                b.d.board.sessions[1].state =
                    SessionState::Idle { stop_reason: StopReason::EndTurn };
                sample(&mut b, "› ");
            }
            assert_eq!(b.d.drain_queue(), !(own && during_save), "{case}");
            assert!(matches!(frame(&mut b).action, Input::Start { text, .. } if text == WORDS));
            assert_eq!(b.d.owed[&b.seat].ask, Some(ask), "{case}");
            assert_eq!(b.d.board.ticket(b.worker).unwrap().asks_sent, 1, "{case}");
            assert!(!b.d.drain_queue() && !mailbox(&b).exists(), "sent once: {case}");
        }
    }

    #[test]
    fn codex_retry_r2_handover_and_ambiguous_start_never_replay() {
        for phase in ["waiting", "started", "accepted", "ambiguous", "unmatched"] {
            let (mut b, ask, steer) = sent(&format!("r2u{}", &phase[..1]));
            frame(&mut b);
            refused(&mut b, steer, Some(RefusalCause::TurnEndedBeforeWrite), false);
            idle(&mut b);
            sample(&mut b, "› ");
            let delivery = if phase != "waiting" {
                b.d.drain_queue();
                Some(frame(&mut b).id)
            } else {
                None
            };
            if phase == "accepted" {
                let id = delivery.unwrap();
                assert!(b.d.finish_codex_dispatch(
                    b.seat,
                    id,
                    Outcome::Started { turn: "next".into(), client_message: id }
                ));
            }
            let before = b.d.seat_before(SeatKey::primary(b.worker)).unwrap();
            assert_eq!(
                (before.queued, before.in_flight),
                if phase == "waiting" { (1, 0) } else { (0, 1) }
            );
            let kept = b.d.kept_crown_asks();
            assert!(!b.d.hand_over_owed());
            b.d.queued.clear();
            b.d.owed.clear();
            if phase == "unmatched" {
                b.d.board.sessions[0].codex_dispatch = None;
            }
            b.d.restore_crown_asks(kept);
            match phase {
                "waiting" => {
                    assert_eq!(
                        b.d.crown_asked_view(SeatKey::primary(b.worker)).unwrap().status,
                        "dropped"
                    );
                    let text = b.d.crown_wake_text();
                    assert!(
                        text.contains(&format!(
                            "ask {ask}: dropped — the board restarted before sending the words"
                        )),
                        "{text}"
                    );
                }
                "started" | "accepted" => {
                    let id = delivery.unwrap();
                    assert_eq!(b.d.owed[&b.seat].ask, Some(ask));
                    assert!(b.d.finish_codex_dispatch(
                        b.seat,
                        id,
                        Outcome::Started { turn: "next".into(), client_message: id }
                    ));
                    assert!(b.d.settle_prompt(b.seat, None, true));
                    assert_eq!(
                        b.d.crown_asked_view(SeatKey::primary(b.worker)).unwrap().status,
                        "handed"
                    );
                }
                "ambiguous" => {
                    assert!(refused(&mut b, delivery.unwrap(), None, false));
                    assert!(!refused(&mut b, delivery.unwrap(), None, false));
                    assert_eq!(
                        b.d.crown_asked_view(SeatKey::primary(b.worker)).unwrap().status,
                        "unknown"
                    );
                }
                _ => assert_eq!(
                    b.d.crown_asked_view(SeatKey::primary(b.worker)).unwrap().status,
                    "unknown"
                ),
            }
            let restored = b.d.seat_before(SeatKey::primary(b.worker)).unwrap();
            assert_eq!(restored.queued, 0);
            assert_eq!(restored.in_flight, usize::from(matches!(phase, "started" | "accepted")));
            if !matches!(phase, "started" | "accepted") {
                let before = b.d.crown_asked_view(SeatKey::primary(b.worker)).unwrap();
                b.d.crown_wakes.clear();
                let kept = b.d.kept_crown_asks();
                b.d.crown_asks.clear();
                b.d.restore_crown_asks(kept);
                let after = b.d.crown_asked_view(SeatKey::primary(b.worker)).unwrap();
                assert_eq!(
                    (before.ask, before.status, before.why),
                    (after.ask, after.status, after.why)
                );
                assert!(b.d.crown_wakes.is_empty());
            }
            assert!(!b.d.drain_queue() && !mailbox(&b).exists());
            assert!(b.d.board.sessions[0].unsent.is_none());
        }
    }

    #[test]
    fn codex_retry_r1_end_before_or_after_refusal_one_start_one_count() {
        for ended in [false, true] {
            for held in [false, true] {
                let (mut b, ask, steer) = sent(&format!("r1{}{}", ended as u8, held as u8));
                assert!(matches!(frame(&mut b).action, Input::Steer { .. }));
                if ended {
                    idle(&mut b);
                }
                assert!(refused(&mut b, steer, Some(RefusalCause::TurnEndedBeforeWrite), held));
                assert!(!refused(&mut b, steer, Some(RefusalCause::TurnEndedBeforeWrite), held));
                assert_eq!(b.d.queued.len(), 1);
                assert_eq!(b.d.board.sessions[0].observation_hold, held);
                if !ended {
                    b.d.drain_queue();
                    assert!(!mailbox(&b).exists());
                    idle(&mut b);
                }
                sample(&mut b, "› ");
                if held {
                    b.d.drain_queue();
                    assert_eq!(b.d.queued.len(), 1);
                    b.d.board.sessions[0].observation_hold = false;
                }
                assert!(
                    b.d.drain_queue(),
                    "{:?}",
                    b.d.crown_asked_view(SeatKey::primary(b.worker))
                );
                let req = frame(&mut b);
                assert!(matches!(req.action,Input::Start {ref text,..} if text==WORDS));
                assert_eq!(req.thread, "thread");
                assert_eq!(b.d.owed[&b.seat].ask, Some(ask));
                assert_eq!(b.d.board.ticket(b.worker).unwrap().asks_sent, 1);
                assert!(!refused(&mut b, steer, Some(RefusalCause::TurnEndedBeforeWrite), false));
                assert!(refused(&mut b, req.id, Some(RefusalCause::RejectedBeforeWrite), false));
                assert_eq!(
                    b.d.crown_asked_view(SeatKey::primary(b.worker)).unwrap().status,
                    "dropped"
                );
                assert!(!b.d.drain_queue());
                assert!(!mailbox(&b).exists());
                assert!(b.d.board.sessions[0].unsent.is_none());
            }
        }
    }

    #[test]
    fn codex_retry_r1_ambiguous_local_success_and_superseded_receipts() {
        for kind in ["legacy", "unknown", "auth", "save", "steered", "newer"] {
            let (mut b, ask, delivery) = sent(&format!("retry-{kind}"));
            if kind == "save" {
                b.d.sessions_saved(Err("could not save input".into()));
            } else {
                frame(&mut b);
                idle(&mut b);
                if kind == "newer" {
                    b.d.crown_ask_queued(SeatKey::primary(b.worker), b.crown);
                }
                let (outcome, cause, local) = match kind {
                    "auth" => (Outcome::Refused, None, Some("authorization changed")),
                    "newer" => (Outcome::Refused, Some(RefusalCause::TurnEndedBeforeWrite), None),
                    "steered" => (Outcome::Steered, None, None),
                    "unknown" => (Outcome::Unknown, None, None),
                    _ => (Outcome::Refused, None, None),
                };
                if !b.d.settle_codex_ask(b.seat, delivery, &outcome, cause, local, false) {
                    assert!(b.d.finish_codex_dispatch(b.seat, delivery, outcome));
                }
            }
            let stage = b.d.crown_asks[SeatKey::primary(b.worker)]
                .iter()
                .find(|a| a.id == ask)
                .unwrap()
                .stage
                .word();
            assert_eq!(
                stage,
                match kind {
                    "legacy" | "unknown" => "unknown",
                    "steered" => "handed",
                    _ => "dropped",
                },
                "{kind}"
            );
            assert!(b.d.queued.is_empty());
            assert!(!mailbox(&b).exists());
            assert!(b.d.board.sessions[0].unsent.is_none());
        }
    }
}
