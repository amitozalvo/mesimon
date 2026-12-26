//! Board-side admission and settlement for the stock Codex relay.

use super::*;
use crate::agents::codex::{self, dispatch};
use dispatch::{Action as Input, Outcome};

pub(super) const RETURN_TO_CODEX: &str = "return to the main Codex pane and pause typing";

#[derive(Default)]
pub(super) struct Seat {
    pub generation: u64,
    pub thread: String,
    pub turn: Option<String>,
    pub answer: Option<(String, uuid::Uuid)>,
    pub native_plan: bool,
    pub native_answer: bool,
    pub native_send: bool,
    pub runtime_hold: bool,
    pub paired_hand_permit: bool,
}

pub(super) fn has_dispatch(rec: &SessionRecord) -> bool {
    rec.codex_dispatch.is_some()
        || rec.codex_dispatch_start
        || rec.codex_dispatch_since != 0
        || rec.codex_dispatch_turn.is_some()
        || rec.codex_plan_required
}

/// The outcome is the runtime's receipt of exactly this delivery.
pub(super) fn confirms_delivery(delivery: uuid::Uuid, start: bool, outcome: &Outcome) -> bool {
    if start {
        matches!(outcome, Outcome::Started { client_message, .. } if *client_message == delivery)
    } else {
        *outcome == Outcome::Steered
    }
}

/// Forget the outstanding delivery id; the turn and submit facts stay.
pub(super) fn release_dispatch(rec: &mut SessionRecord) {
    rec.codex_dispatch = None;
    rec.codex_dispatch_start = false;
    rec.codex_dispatch_since = 0;
}

pub(super) fn clear_dispatch(rec: &mut SessionRecord) {
    if !has_dispatch(rec) {
        return;
    }
    release_dispatch(rec);
    rec.codex_dispatch_turn = None;
    rec.codex_plan_required = false;
    rec.pending_submit = false;
    rec.codex_submit_sent = false;
    rec.codex_board_submit = false;
    rec.codex_plan_owed = false;
}

impl Daemon {
    pub(super) fn abandon_codex_dispatch(
        &mut self,
        at: usize,
        id: uuid::Uuid,
        receipt: Option<&dispatch::Receipt>,
    ) -> bool {
        self.codex_bound.remove(&id);
        if !has_dispatch(&self.board.sessions[at]) {
            return false;
        }
        if let Some(dispatch) = self.board.sessions[at].codex_dispatch {
            // A final snapshot can carry the exact reply just as the pane stops
            // or switches threads. Consume its offer before retiring the target.
            let rec = &mut self.board.sessions[at];
            if receipt.is_some_and(|r| {
                r.id == dispatch
                    && confirms_delivery(dispatch, rec.codex_dispatch_start, &r.outcome)
            }) {
                rec.unsent.take_if(|u| u.codex_resend == Some(dispatch));
            }
            // The session's own seat (T-2059): a helper's ask is under its.
            let seat = rec.seat_key();
            let unpublished = self.crown_asks.get(seat).is_some_and(|asks| {
                asks.iter().any(|a| a.target.as_ref().and_then(|t| t.unpublished) == Some(dispatch))
            });
            let refused_before_write = receipt.is_some_and(|r| {
                r.id == dispatch && dispatch::refused_before_write(&r.outcome, r.cause)
            });
            let why = (unpublished || refused_before_write)
                .then_some("the addressed Codex pane or thread is no longer available");
            self.settle_codex_ask(id, dispatch, &Outcome::Unknown, None, why, true);
        }
        clear_dispatch(&mut self.board.sessions[at]);
        // A person's typed answer is the outbox's: unknown, never unsent words.
        self.fail_parked_answer(id);
        let owned = self.control_owns(id);
        self.owed.remove(&id);
        self.codex_input_due.remove(&id);
        if owned {
            self.control_cancel(id);
        }
        self.control_codex_answer_result(id, Outcome::Unknown);
        true
    }

    pub(super) fn codex_input_seat(&self, id: uuid::Uuid) -> Option<&Seat> {
        let rec = self.board.session(id)?;
        self.codex_bound.get(&id).filter(|seat| Some(seat.generation) == rec.codex_generation)
    }

    pub(super) fn codex_view<'a>(
        &self,
        id: uuid::Uuid,
        screen: &'a mesimon_backend_tmux::InputScreen,
    ) -> Option<std::borrow::Cow<'a, mesimon_backend_tmux::InputScreen>> {
        let has_side_chats = self.board.session(id).is_some_and(|s| s.codex_has_side_chats);
        codex::selected_view(screen, has_side_chats)
    }

    pub(super) fn codex_local_allowed(
        &self,
        id: uuid::Uuid,
        sid: &str,
        screen: &mesimon_backend_tmux::InputScreen,
    ) -> bool {
        self.codex_local_with(id, || self.clients_at_pane(sid), screen)
    }

    /// `codex_local_allowed`, the pane's clients read by the caller.
    pub(super) fn codex_local_with(
        &self,
        id: uuid::Uuid,
        clients: impl FnOnce() -> PaneClients,
        screen: &mesimon_backend_tmux::InputScreen,
    ) -> bool {
        let has_side_chats = self.board.session(id).is_some_and(|s| s.codex_has_side_chats);
        self.codex_view(id, screen).is_some()
            && (!has_side_chats
                || (clients() != PaneClients::Here
                    && (screen.cursor.is_some() || codex::split_column(screen) == Some(None))))
    }

    pub(super) fn observe_codex_target(&mut self, id: uuid::Uuid, s: &codex::Snapshot) {
        if s.stopped || !s.bound_input {
            self.codex_bound.remove(&id);
        } else if let Some(thread) = &s.thread_id {
            let seat = self.codex_bound.entry(id).or_default();
            if seat.generation != s.generation || seat.thread != *thread {
                *seat =
                    Seat { generation: s.generation, thread: thread.clone(), ..Seat::default() };
            }
            seat.runtime_hold = s.observation_hold || s.side_work_hold;
            seat.paired_hand_permit = s.paired_hand_permit;
            seat.turn.clone_from(&s.turn_id);
            seat.answer =
                s.request.as_ref().zip(s.answer_offer).map(|(ask, offer)| (ask.id.clone(), offer));
        }
    }

    fn codex_resend_composer_ready(&self, rec: &SessionRecord) -> bool {
        let Ok(pane) = steer::target(&self.backend, &rec.sid16(), rec.pane_key.as_deref()) else {
            return false;
        };
        let Ok(screen) = self.backend.capture_input_screen(&pane) else { return false };
        self.codex_view(rec.id, &screen)
            .is_some_and(|v| codex::input_ready(&v) && !codex::composer_holds_text(&v))
    }

    fn codex_resend_still_addressed(
        &self,
        id: uuid::Uuid,
        delivery: uuid::Uuid,
        thread: &str,
        action: &Input,
    ) -> bool {
        let Some(rec) = self.board.session(id) else { return false };
        let Some(seat) = self.codex_input_seat(id) else { return false };
        if seat.native_send
            || seat.thread != thread
            || rec.unsent.as_ref().and_then(|u| u.codex_resend) != Some(delivery)
        {
            return false;
        }
        let addressed = match action {
            Input::Start { expected_turn, .. } => {
                &seat.turn == expected_turn
                    && matches!(rec.state, SessionState::Idle { .. })
                    && self.codex_ready.contains(&id)
            }
            Input::Steer { turn, .. } => {
                seat.turn.as_ref() == Some(turn) && rec.state == SessionState::Running
            }
            _ => false,
        };
        addressed && self.codex_resend_composer_ready(rec)
    }

    /// Shift+Enter authorizes one bound request on the current seat. Parking
    /// it would let a later idle or empty composer send the words unsolicited.
    pub(super) fn resend_codex_prompt(
        &mut self,
        id: uuid::Uuid,
        ticket: ulid::Ulid,
        parked: Parked,
        words: String,
    ) -> Response {
        let rec = self.board.session(id).expect("resend has a pane target");
        let Some(seat) = self.codex_input_seat(id).filter(|s| {
            !s.native_send
                && rec.codex_thread_id.as_ref() == Some(&s.thread)
                && rec.codex_turn_id == s.turn
        }) else {
            return Response::Err {
                message: "bound Codex input is unavailable ∙ prompt kept for resend".into(),
            };
        };
        let text = mesimon_core::text::scrub_lines(&words);
        let action = match (&rec.state, &seat.turn) {
            (SessionState::Idle { .. }, _) if self.codex_ready.contains(&id) => {
                Input::Start { text, expected_turn: seat.turn.clone(), plan: false }
            }
            (SessionState::Running, Some(turn)) => Input::Steer { text, turn: turn.clone() },
            _ => {
                return Response::Err {
                    message: "no ready Codex target ∙ prompt kept for resend".into(),
                }
            }
        };
        if !self.codex_resend_composer_ready(rec) {
            return Response::Err {
                message: "Codex needs a visible empty composer ∙ prompt kept for resend".into(),
            };
        }
        let mut owed = Owed::pasted(self.seat_key_of(id, ticket), Ack::PROMPT, now_ms());
        owed.expires = None;
        owed.sent = Some(parked);
        owed.resend_words = Some(words);
        self.owed.insert(id, owed);
        if !self.publish_codex_input(id, action, true) {
            self.owed.remove(&id);
            return Response::Err {
                message: "Codex input is already pending or its seat changed".into(),
            };
        }
        self.feed.board("local", "prompt_resent", Some(ticket));
        Response::Ok
    }

    /// After the intent is durable, publish once to this generation's
    /// mailbox. The runtime's retained receipt rides the existing observer.
    pub(super) fn dispatch_codex(&mut self, id: uuid::Uuid, action: Input) -> bool {
        self.publish_codex_input(id, action, false)
    }

    fn publish_codex_input(&mut self, id: uuid::Uuid, action: Input, resend: bool) -> bool {
        // `/plan` ahead of the notice, or a dialog's answer, is not its words.
        let words = !matches!(action, Input::Plan | Input::Answer { .. });
        if words && !self.owed_notice_leaves(id) {
            return false;
        }
        // Codex's receipt can be a turn away, and another delivery to this
        // seat is refused at once until it comes: nothing waits for it here.
        if let Some(receipt) = self.owed.get(&id).filter(|o| words && o.notice) {
            self.merges.notice_arrived(receipt.receipt_id);
        }
        let Some(seat) = self.codex_input_seat(id) else { return false };
        let thread = seat.thread.clone();
        let generation = seat.generation;
        let delivery = uuid::Uuid::new_v4();
        let receipt = self.owed.get(&id).map(|o| o.receipt_id);
        let Some(rec) = self.board.sessions.iter_mut().find(|rec| rec.id == id) else {
            return false;
        };
        if rec.codex_dispatch.is_some() || rec.codex_stopping || !rec.state.has_pane() {
            return false;
        }
        let plan = matches!(action, Input::Plan);
        let answer = matches!(action, Input::Answer { .. });
        let dismissed_plan = rec.codex_plan_dismissed_turn.clone();
        if resend {
            let Some(slot) = rec.unsent.as_mut() else { return false };
            slot.codex_resend = Some(delivery);
        }
        rec.codex_dispatch = Some(delivery);
        if let Some(o) = self.owed.get_mut(&id) {
            o.codex_dispatch = Some(delivery);
        }
        rec.codex_dispatch_start = matches!(action, Input::Start { .. });
        if rec.codex_dispatch_start {
            // The relay can correlate this start to the crown's exact ask.
            if let Some(owed) = self.owed.get_mut(&id).filter(|owed| owed.ask.is_some()) {
                owed.ack.board_authored = true;
            }
        }
        rec.codex_dispatch_since = now_ms();
        if !plan && !answer {
            rec.pending_submit = true;
            rec.observation_hold = true;
        }
        let path = dispatch::mailbox(&codex::snapshot_path(&self.paths, id), generation);
        let ask = self.bind_codex_ask(id, &action, delivery);
        let ordinary = self
            .owed
            .get(&id)
            .filter(|_| ask.is_none() && !plan && !answer)
            .and_then(|o| o.ask.map(|ask| (o.seat, ask)));
        self.persist_sessions();
        self.after_session_save(true, move |d, result| {
            let current = d.board.session(id).is_some_and(|s| {
                s.codex_dispatch == Some(delivery)
                    && Some(generation) == s.codex_generation
                    && !s.codex_stopping
                    && s.state.has_pane()
            });
            // A failed publication belongs to the ask admitted before the save, even
            // if the current seat or owed entry has changed in the meantime.
            let before_write = |d: &mut Daemon, why: &str, held| {
                if let Some((ticket, ask)) = ordinary {
                    d.crown_ask_dropped(ticket, Some(ask), "board", why);
                    return false;
                }
                d.settle_codex_ask(id, delivery, &Outcome::Refused, None, Some(why), held)
            };
            if !current {
                before_write(d, "the addressed Codex pane changed before publication", true);
                return;
            }
            // A phone's words the seat holds now (T-1669, Carbon R3) wait in
            // the parked entry, nothing having crossed: deferred, not refused.
            if !matches!(action, Input::Answer { .. }) && d.owed_held(id) {
                d.finish_codex_dispatch(id, delivery, Outcome::Deferred);
                d.persist_and_notify();
                return;
            }
            let allowed = if let Input::Answer { request, .. } = action {
                d.control_codex_answer_allowed(id, request)
            } else {
                d.codex_answer_dispatch_allowed(id)
                    && d.owed_allowed(id)
                    && d.owed.get(&id).map(|o| o.receipt_id) == receipt
            };
            if ask.is_some() {
                d.persist_crown();
            }
            if result.is_ok() && allowed {
                if let Some((ticket, ask_id)) = ask {
                    if d.hold_unpublished_start(id, ticket, ask_id, delivery) {
                        d.persist_and_notify();
                        return;
                    }
                }
            }
            let result = result.and_then(|()| {
                if let Some((ticket, ask)) = ask {
                    if let Some(why) = d.codex_ask_publication_error(ticket, ask) {
                        return Err(why.into());
                    }
                }
                if resend && !d.codex_resend_still_addressed(id, delivery, &thread, &action) {
                    return Err("Codex resend target changed".into());
                }
                if !allowed {
                    return Err("Codex input authorization or delivery changed".into());
                }
                let action = match action {
                    Input::Start { text, plan, expected_turn }
                        if d.paired_owed_hand(id).is_some() =>
                    {
                        Input::PairedStart { text, plan, expected_turn }
                    }
                    other => other,
                };
                let request = dispatch::Request {
                    id: delivery,
                    session: id,
                    generation,
                    thread,
                    expires: now_ms() + 5_000,
                    dismissed_plan,
                    action,
                };
                codex::write_json(&path, &request).map_err(|e| format!("Codex input: {e}"))
            });
            if let Err(error) = result {
                d.journal.line(&error);
                if !before_write(d, &error, false) {
                    d.finish_codex_dispatch(id, delivery, Outcome::Refused);
                }
                d.persist_and_notify();
            } else if let Some((ticket, ask_id)) = ask {
                if let Some(target) =
                    d.crown_ask_mut(ticket, ask_id).and_then(|a| a.target.as_mut())
                {
                    target.unpublished = None;
                }
            }
        });
        true
    }

    pub(super) fn codex_receipt(&mut self, id: uuid::Uuid, s: &codex::Snapshot) -> bool {
        let Some(rec) = self.board.session(id) else { return false };
        let Some(outstanding) = rec.codex_dispatch else { return false };
        let settled = s
            .receipt
            .as_ref()
            .filter(|r| r.id == outstanding)
            .filter(|r| r.outcome != Outcome::Pending);
        if let Some(r) = settled {
            if self.settle_codex_ask(id, outstanding, &r.outcome, r.cause, None, s.observation_hold)
            {
                return true;
            }
            return self.finish_codex_dispatch(id, outstanding, r.outcome.clone());
        }
        let runtime_has_it = s.receipt.as_ref().is_some_and(|r| r.id == outstanding);
        if !runtime_has_it && now_ms().saturating_sub(rec.codex_dispatch_since) >= 30_000 {
            return self.settle_codex_ask(
                id,
                outstanding,
                &Outcome::Unknown,
                None,
                None,
                s.observation_hold,
            ) || self.finish_codex_dispatch(id, outstanding, Outcome::Unknown);
        }
        false
    }

    pub(super) fn finish_codex_dispatch(
        &mut self,
        id: uuid::Uuid,
        delivery: uuid::Uuid,
        outcome: Outcome,
    ) -> bool {
        let card_answer = self.control_has_codex_answer(id);
        // Only the entry carrying a phone's words settles them (T-1679, B1-R2b).
        let owned = self.control_owns(id);
        let board_authored = self.owed.get(&id).is_some_and(|o| o.ack.board_authored);
        let Some(rec) = self
            .board
            .sessions
            .iter_mut()
            .find(|s| s.id == id && s.codex_dispatch == Some(delivery))
        else {
            return false;
        };
        let (ticket, seat) = (rec.ticket, rec.seat_key());
        let start = rec.codex_dispatch_start;
        let plan = rec.codex_plan_owed;
        // Nothing crossed the relay, so the words are still the seat's.
        let unwritten =
            matches!(outcome, Outcome::Refused | Outcome::Unsupported | Outcome::Deferred);
        release_dispatch(rec);
        let resend = rec.unsent.as_ref().is_some_and(|u| u.codex_resend == Some(delivery));
        if resend {
            if confirms_delivery(delivery, start, &outcome) {
                rec.unsent = None;
            } else {
                rec.pending_submit = false;
                if self.owed.get(&id).is_some_and(|o| o.codex_dispatch == Some(delivery)) {
                    self.owed.remove(&id);
                }
                self.feed.board_outcome(
                    "daemon",
                    if unwritten { "prompt_submit_refused" } else { "prompt_submit_unreceived" },
                    Some(ticket),
                    if unwritten {
                        "Codex did not receive the prompt ∙ resend available"
                    } else {
                        "delivery unconfirmed ∙ check the Codex pane before resending"
                    },
                );
                return true;
            }
        } else if matches!(outcome, Outcome::ShellCompleted { .. })
            || (outcome == Outcome::Planning && !plan)
        {
            if let Some(owed) = self.owed.get(&id).filter(|o| o.codex_dispatch == Some(delivery)) {
                rec.unsent.take_if(|u| owed.resends(u));
            }
        }
        match outcome {
            Outcome::Started { turn, client_message } if client_message == delivery && start => {
                rec.codex_dispatch_turn = Some(turn);
                rec.codex_submit_sent = true;
                rec.codex_board_submit = board_authored;
                rec.pending_prefill = false;
                if self.crown_wake_owed(id) {
                    self.wake_entered(id);
                }
                if owned {
                    self.control_submitted(id);
                }
            }
            Outcome::Steered => {
                if owned {
                    self.control_submitted(id);
                }
                self.feed.board("daemon", "codex_steered", Some(ticket));
                let board_prompt = self.owed.get(&id).is_some_and(|o| o.ack.board_authored);
                self.settle_prompt(id, None, board_prompt);
                if !board_prompt {
                    self.person_prompted(seat);
                }
            }
            Outcome::ShellCompleted { .. } => {
                rec.pending_prefill = false;
                rec.pending_submit = false;
                self.drop_owed(id);
                if owned {
                    self.control_submitted(id);
                }
                self.person_prompted(seat);
                self.feed.board("daemon", "shell_sent", Some(ticket));
            }
            Outcome::Planning if plan => {
                rec.codex_plan_required = true;
                rec.codex_plan_owed = false;
                self.feed.board("automation", "codex_plan_mode", Some(ticket));
            }
            Outcome::Planning => {
                self.drop_owed(id);
                if owned {
                    self.control_submitted(id);
                }
                self.feed.board("daemon", "command_sent", Some(ticket));
            }
            Outcome::Answered => self.control_codex_answer_result(id, outcome),
            Outcome::Deferred if card_answer => {
                self.control_codex_answer_result(id, outcome);
            }
            Outcome::Deferred
                if self.owed.get(&id).is_some_and(|o| o.parked.is_some() || o.sent.is_some()) =>
            {
                // Nothing crossed the relay. Retain the original parked
                // entry, including its queue and crown receipt. A bound
                // steer's words, never parked, are parked now (T-1669, Carbon
                // B3), so the seat's idle input sends them once it may.
                rec.observation_hold = false;
                if let Some(owed) = self.owed.get_mut(&id) {
                    owed.repark();
                    owed.steer = None;
                    owed.next_press = None;
                }
            }
            Outcome::Unsupported
                if plan
                    || self
                        .owed
                        .get(&id)
                        .and_then(|o| o.parked.as_ref())
                        .is_some_and(|p| p.text.trim() == "/plan") =>
            {
                if let Some(seat) = self.codex_bound.get_mut(&id) {
                    seat.native_plan = true;
                }
            }
            Outcome::Unsupported if card_answer => {
                if let Some(seat) = self.codex_bound.get_mut(&id) {
                    seat.native_answer = true;
                }
                self.control_codex_answer_fallback(id);
            }
            Outcome::Unsupported if self.owed.get(&id).is_some_and(|o| o.parked.is_some()) => {
                if let Some(seat) = self.codex_bound.get_mut(&id) {
                    seat.native_send = true;
                }
            }
            _ => {
                if card_answer {
                    self.control_codex_answer_result(id, outcome);
                    return true;
                }
                rec.pending_prefill = false;
                rec.codex_plan_owed = false;
                rec.codex_plan_required = false;
                rec.pending_submit = false;
                rec.codex_submit_sent = false;
                // A typed answer (a forge grant included) never lands in the
                // seat's unsent words: its batch reads unknown, for an
                // explicit resend.
                if self.fail_parked_answer(id) {
                    return true;
                }
                let owed = self.drop_owed(id);
                if unwritten {
                    if let Some(o) = owed {
                        self.mark_unsent(
                            id,
                            o.unsent_source(),
                            o.parked.or(o.sent),
                            "its box never took it",
                        );
                    }
                    self.wake_not_entered(id);
                    if owned {
                        self.control_unsent(id);
                    }
                } else {
                    // A possible write never turns into a second send.
                    if owned {
                        self.control_cancel(id);
                    }
                    if self.crown_wake_entering.as_ref().is_some_and(|e| e.session == id) {
                        self.crown_wake_entering.take();
                    }
                }
                self.feed.board(
                    "daemon",
                    if unwritten { "prompt_submit_refused" } else { "prompt_submit_unreceived" },
                    Some(ticket),
                );
            }
        }
        true
    }
}
