//! A running Codex turn takes a paste only while its original pane and
//! receipt still belong to the send. The caller waits for the paste result.
use super::*;
use crate::agents::codex::{self, SteerSight};
use std::sync::mpsc::Receiver;

pub(super) struct Attempt {
    session: uuid::Uuid,
    receipt: ulid::Ulid,
    result: Sender<Result<(), String>>,
    bound: Option<codex::dispatch::Action>,
}

#[cfg(test)]
impl Attempt {
    /// A native steer's paste attempt, its caller's answer dropped.
    pub(super) fn for_test(session: uuid::Uuid, receipt: ulid::Ulid) -> Self {
        Attempt { session, receipt, result: channel().0, bound: None }
    }
}

/// Use tmux's immutable pane id for the keys, even when a wake reuses the
/// session name. Older session records learn the current key on the worker.
pub(super) fn target(
    backend: &TmuxBackend,
    sid: &str,
    expected: Option<&str>,
) -> Result<String, String> {
    let key = backend.pane_key(sid).map_err(|e| format!("could not deliver: {e}"))?;
    if expected.is_some_and(|prev| prev != key) {
        return Err("the pane changed before delivery".into());
    }
    key.split_once(':')
        .map(|(_, pane)| pane.to_owned())
        .filter(|s| s.starts_with('%'))
        .ok_or_else(|| "could not identify the pane for delivery".into())
}

pub(super) type AfterPaste = Box<dyn FnOnce(&mut Daemon, bool) + Send>;

/// Where a worker's look stands against its paste.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Look {
    /// No key follows it at once: a read, or a look before a dispatch the
    /// writer makes itself.
    Before,
    /// The last look before the paste (T-1674, Astra round 8 H4a): let go,
    /// the paste follows at once, so the phone's delivery is pasted from
    /// that moment, and whatever ends it after reads `unknown`.
    Paste,
    /// The words are in the box already (T-1672, Carbon B1): the delivery is
    /// pasted before it is judged.
    After,
}

/// Ask again after a slow read. A revoked phone grant or a new receipt
/// ends this dispatch even if its worker still has the old pane's screen.
/// `look`: where it stands against the paste, so a phone's delivery ended
/// once its paste was let go is `unknown`, never `rejected`.
pub(super) fn check(
    tx: &Sender<Msg>,
    id: uuid::Uuid,
    receipt: ulid::Ulid,
    look: Look,
) -> Result<(), String> {
    let (ask, permit) = channel();
    tx.send(Msg::SteerCheck(id, receipt, look, ask)).map_err(|_| "daemon gone".to_string())?;
    permit.recv().map_err(|_| "daemon gone".to_string())?
}

impl Daemon {
    pub(super) fn checking_steer(&self, seat: impl Into<SeatKey>) -> Option<ulid::Ulid> {
        let id = self.prompt_target(seat)?;
        let owed = self.owed.get(&id)?;
        let staged = owed.parked.is_none() && self.board.session(id)?.agy_startup.is_some();
        // A landed merge's notice down the mod is in once the mod reports it
        // or its turn begins (`notice_told`), not as its frame is queued.
        if owed.notice && owed.ack.landed && owed.frame.is_some() {
            return Some(owed.receipt_id);
        }
        (owed.sent_at.is_none()
            && (owed.reply_to.is_some()
                || owed.steer.is_some()
                || staged
                || (owed.notice && owed.parked.is_none())))
        .then_some(owed.receipt_id)
    }

    /// Success bookkeeping for a send accepted by the dispatch. A pending
    /// steer earns it only when its paste lands, as a synchronous send did.
    pub(super) fn after_paste(
        &mut self,
        seat: impl Into<SeatKey>,
        apply: impl FnOnce(&mut Daemon, bool) + Send + 'static,
    ) {
        if let Some(receipt) = self.checking_steer(seat) {
            self.steer_effects.entry(receipt).or_default().push(Box::new(apply));
        } else {
            apply(self, true);
        }
    }

    /// A steer's press worker finished (`Msg::SteerPressed`): the press is
    /// finished where the seat still owes that receipt.
    pub(super) fn steer_pressed(&mut self, id: uuid::Uuid, receipt: ulid::Ulid) {
        if !self.owed.get(&id).is_some_and(|o| o.receipt_id == receipt) {
            return;
        }
        // The worker's last look found the seat held (T-1672, Astra round 7
        // H4): no Enter went in, and none is spent; it is pressed once live.
        if self.owed_held(id) {
            if let Some(owed) = self.owed.get_mut(&id) {
                owed.next_press = Some(now_ms() + super::SUBMIT_RETRY_MS);
            }
            return;
        }
        if self.finish_steer_press(id, now_ms()) {
            self.persist_sessions();
            self.broadcast();
        }
    }

    /// `after_paste`'s feed line: `sent` once the paste lands, `failed`
    /// when it does not.
    pub(super) fn feed_after_paste(
        &mut self,
        ticket: ulid::Ulid,
        by: &'static str,
        sent: &'static str,
        failed: &'static str,
    ) {
        self.after_paste(SeatKey::primary(ticket), move |d, pasted| {
            d.feed.board(by, if pasted { sent } else { failed }, Some(ticket));
        });
    }

    pub(super) fn prompt_asking_session(
        &mut self,
        ticket: ulid::Ulid,
        dest: &mesimon_core::person_hand::Recipient,
        text: &str,
    ) -> Response {
        use mesimon_core::command::ASKER_UNAVAILABLE;
        // A recipient on another ticket is not this one's to answer.
        let Some(seat) = self.seat_on(ticket, dest.session) else {
            return Response::Err { message: ASKER_UNAVAILABLE.into() };
        };
        let Some(key) = self.pane_of_seat(seat).and_then(|r| r.pane_key.clone()) else {
            return Response::Err { message: ASKER_UNAVAILABLE.into() };
        };
        let asker = (dest.clone(), key.clone());
        let Some(rec) = self.bound_asker(seat, &asker) else {
            return Response::Err { message: ASKER_UNAVAILABLE.into() };
        };
        let id = rec.id;
        if self.asker_engaged(id, rec)
            || rec.agy_starting()
            || self.owed.contains_key(&id)
            || self.hand_input_reserved(id)
            || self.queued.iter().any(|q| q.key() == seat)
            || self.fill_pending(id)
        {
            return Response::Err {
                message: "The original agent is busy. Your reply stays here.".into(),
            };
        }
        let words = match mesimon_core::command::sanitize_prompt(text) {
            Ok(Some(words)) => words,
            Ok(None) => return Response::Err { message: "nothing to send".into() },
            Err(message) => return Response::Err { message },
        };
        let (sid, kind) = (rec.sid16(), rec.kind);
        let owed = Owed {
            reply_to: Some(asker.clone()),
            sent_at: None,
            ..Owed::pasted(seat, Ack::PROMPT, now_ms())
        };
        let receipt = owed.receipt_id;
        self.owed.insert(id, owed);
        let (result, wait) = channel();
        if let Some(calls) = &mut self.steer_calls {
            calls.push(wait);
        }
        let backend = self.backend.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let outcome = backend
                .reply_to_pane(&sid, &key, &words, |pane, pasted| {
                    // Codex detects a bracketed paste asynchronously. Submit only after
                    // its composer shows the paste, and never automatically retry Enter.
                    if pasted && kind == SessionKind::Codex {
                        std::thread::sleep(Duration::from_millis(codex::STEER_READ_GAP_MS));
                    }
                    let screen = backend.capture_input_screen(pane)?;
                    let ready =
                        person_hands::delivery::reply_box_ready(kind, &screen, &words, pasted);
                    anyhow::ensure!(ready, "check the original agent’s composer before sending");
                    let look = if pasted { Look::After } else { Look::Paste };
                    check(&tx, id, receipt, look).map_err(anyhow::Error::msg)
                })
                .map_err(|e| e.to_string());
            let _ = tx.send(Msg::AskerReplied(
                Attempt { session: id, receipt, result, bound: None },
                seat,
                asker,
                outcome,
            ));
        });
        Response::Ok
    }

    /// The seat of `ticket` that session `id` has; `None` for one that is gone
    /// or on another ticket.
    pub(super) fn seat_on(&self, ticket: ulid::Ulid, id: uuid::Uuid) -> Option<SeatKey> {
        self.board.session(id).filter(|r| r.ticket == ticket).map(SessionRecord::seat_key)
    }

    /// The agent a direct reply is bound to, while the seat it was sent to
    /// still has that conversation in that pane.
    fn bound_asker(
        &self,
        seat: SeatKey,
        (dest, key): &(mesimon_core::person_hand::Recipient, String),
    ) -> Option<&SessionRecord> {
        self.pane_of_seat(seat).filter(|r| {
            r.prompt_recipient().as_ref() == Some(dest)
                && r.pane_key.as_ref() == Some(key)
                && !r.observe_only()
        })
    }

    /// The asker's seat is at something a reply to it would cut into: not
    /// idle, signing in, a plan under review or a dialog drawn.
    fn asker_engaged(&self, id: uuid::Uuid, rec: &SessionRecord) -> bool {
        !self.session_idle(id)
            || rec.on_agy_sign_in()
            || rec.agy_review_count > 0
            || rec.agy_parked_review.is_some()
            || self.control_dialog_request(id).is_some()
    }

    pub(super) fn asker_replied(
        &mut self,
        job: Attempt,
        seat: SeatKey,
        asker: (mesimon_core::person_hand::Recipient, String),
        mut result: Result<(), String>,
    ) {
        // Enter is already finished. Its native receipt can reach the writer
        // before the worker's completion. Neither ordering owes another key.
        if let Some(owed) = self.owed.get_mut(&job.session).filter(|o| o.receipt_id == job.receipt)
        {
            if result.is_ok() {
                owed.mark_sent(now_ms());
            } else {
                self.drop_owed(job.session);
            }
        }
        if result.is_err() && self.bound_asker(seat, &asker).is_none() {
            result = Err(mesimon_core::command::ASKER_UNAVAILABLE.into());
        }
        for apply in self.steer_effects.remove(&job.receipt).unwrap_or_default() {
            apply(self, result.is_ok());
        }
        let _ = job.result.send(result);
        self.broadcast();
    }

    pub(super) fn codex_steer(
        &mut self,
        id: uuid::Uuid,
        ticket: ulid::Ulid,
        text: &str,
        ack: Ack,
        from: u64,
    ) -> Result<(), String> {
        let rec = self
            .board
            .session(id)
            .ok_or("no live agent session on this ticket — start or wake one first")?;
        let sid = rec.sid16();
        let key = rec.pane_key.clone();
        let has_side_chats = rec.codex_has_side_chats;
        let bound = if self.codex_input_seat(id).is_some_and(|s| !s.native_send)
            && !super::is_slash(text)
        {
            let turn = rec.codex_turn_id.clone().ok_or("Codex turn identity is unavailable")?;
            if let Some(command) = text.strip_prefix('!') {
                if ack.board_authored {
                    return Err(road::SHELL_LINE_REFUSED.into());
                }
                Some(codex::dispatch::Action::Shell { turn: Some(turn), command: command.into() })
            } else {
                Some(codex::dispatch::Action::Steer { turn, text: text.into() })
            }
        } else {
            None
        };
        let now = now_ms();
        let owed = Owed {
            presses: SUBMIT_ATTEMPTS,
            expires: None,
            sent_at: None,
            steer: Some(from),
            sent: Some(Parked { text: text.to_owned(), brief: false, title: false }),
            ..Owed::pasted(self.seat_key_of(id, ticket), ack, now)
        };
        let receipt = owed.receipt_id;
        self.owed.insert(id, owed);
        let (result, rx) = channel();
        if let Some(calls) = &mut self.steer_calls {
            calls.push(rx);
        }
        let job = Attempt { session: id, receipt, result, bound };
        let backend = self.backend.clone();
        let tx = self.tx.clone();
        let words = text.to_owned();
        std::thread::spawn(move || {
            let outcome = (|| {
                let pane = target(&backend, &sid, key.as_deref())?;
                if job.bound.is_some() && !ack.board_authored && !road::is_shell(&words) {
                    let screen = backend
                        .capture_input_screen(&pane)
                        .map_err(|e| format!("could not deliver: {e}"))?;
                    if codex::dialog_shown(&screen) {
                        return Err(mesimon_core::command::ANSWER_IN_PANE_FIRST.into());
                    }
                    // The relay checks the current turn and open requests.
                    // Plain prose never needs to take the visible composer.
                    // The writer dispatches it, after this look.
                    return check(&tx, id, receipt, Look::Before);
                }
                let sight = codex::steer_sight(|i| {
                    if i > 0 {
                        std::thread::sleep(Duration::from_millis(codex::STEER_READ_GAP_MS));
                    }
                    check(&tx, id, receipt, Look::Before)?;
                    let screen = backend
                        .capture_input_screen(&pane)
                        .map_err(|e| format!("could not deliver: {e}"))?;
                    let screen = codex::selected_view(&screen, has_side_chats)
                        .ok_or(codex_input::RETURN_TO_CODEX)?
                        .into_owned();
                    if ack.board_authored && codex::composer_holds_text(&screen) {
                        return Err(COMPOSER_NOT_OURS.to_owned());
                    }
                    if road::is_command(&words) && codex::composer_holds_text(&screen) {
                        let what =
                            if road::is_shell(&words) { "a `!` line" } else { "a `/` command" };
                        return Err(format!(
                            "the prompt box holds text ∙ {what} runs only from an empty box"
                        ));
                    }
                    Ok(screen)
                })?;
                match sight {
                    SteerSight::Composer => {
                        if target(&backend, &sid, key.as_deref())? != pane {
                            return Err("the pane changed before delivery".into());
                        }
                        // A bound steer is dispatched by the writer, after
                        // this look.
                        if job.bound.is_some() {
                            return check(&tx, id, receipt, Look::Before);
                        }
                        if has_side_chats {
                            let activities = backend
                                .client_activities(&format!("={sid}"))
                                .map_err(|_| codex_input::RETURN_TO_CODEX)?;
                            if PaneClients::of(&activities, now_ms(), crownwake::person_idle_ms())
                                == PaneClients::Here
                            {
                                return Err(codex_input::RETURN_TO_CODEX.into());
                            }
                        }
                        // The last step before the paste (T-1674, Carbon m2):
                        // let go here, the paste follows at once.
                        check(&tx, id, receipt, Look::Paste)?;
                        let pasted = match words.strip_prefix('!') {
                            Some(body) => backend.paste_after_literal(&pane, "!", body),
                            None => backend.paste_input(&pane, &words),
                        };
                        pasted.map_err(|e| format!("could not deliver: {e}"))
                    }
                    SteerSight::Dialog => Err(mesimon_core::command::ANSWER_IN_PANE_FIRST.into()),
                    SteerSight::Unseen => Err(mesimon_core::command::COMPOSER_NOT_FOUND.into()),
                }
            })();
            let _ = tx.send(Msg::SteerPasted(job, outcome));
        });
        Ok(())
    }

    /// A worker's look (`Msg::SteerCheck`): a look after the paste marks
    /// the phone's delivery pasted first (T-1672, Carbon B1), and the last
    /// look before it marks it once it lets the paste go (T-1674, Astra
    /// round 8 H4a), so whatever ends it from then settles `unknown`. A
    /// refusal before the paste leaves it unpasted: `rejected`.
    pub(super) fn steer_check(
        &mut self,
        id: uuid::Uuid,
        receipt: ulid::Ulid,
        look: Look,
    ) -> Result<(), String> {
        if look == Look::After
            && self.owed.get(&id).is_some_and(|o| o.receipt_id == receipt)
            && self.control_owns(id)
        {
            self.control_pasted(id);
        }
        let allowed = self.steer_allowed(id, receipt);
        if look == Look::Paste && allowed.is_ok() {
            self.supersede_claude_command(id);
            if self.control_owns(id) {
                self.control_pasted(id);
            }
        }
        allowed
    }

    pub(super) fn steer_allowed(
        &mut self,
        id: uuid::Uuid,
        receipt: ulid::Ulid,
    ) -> Result<(), String> {
        let owes = self.owed.get(&id).is_some_and(|o| o.receipt_id == receipt);
        // A worker's last look before a key (T-1672, Astra round 7 H4): a
        // hold that began after it started stops it here, the words kept.
        if owes && self.owed_held(id) {
            return Err(super::REMOTE_CONTROL_HELD.into());
        }
        if !owes || !self.owed_allowed(id) {
            return Err("the prompt is no longer pending for this pane".into());
        }
        let rec = self
            .board
            .session(id)
            .filter(|r| r.state.has_pane() && !r.codex_stopping)
            .ok_or("the pane changed before delivery")?;
        let reply = self.owed.get(&id).and_then(|o| Some((o.seat, o.reply_to.as_ref()?)));
        if let Some((seat, asker)) = reply {
            if self.bound_asker(seat, asker).is_none_or(|r| r.id != id) {
                return Err(mesimon_core::command::ASKER_UNAVAILABLE.into());
            }
            if self.asker_engaged(id, rec) {
                return Err("the original agent is busy".into());
            }
        }
        if let Some(stamp) = self.owed.get(&id).and_then(|o| o.staged_queue) {
            if self.pending_staged_dispatch(rec, stamp).is_none() {
                return Err("the original queued message or its destination changed".into());
            }
            if !self.session_idle(id) {
                return Err("original agent is busy ∙ the words stay queued".into());
            }
        }
        if matches!(rec.state, SessionState::RequiresAction { .. }) {
            return Err(mesimon_core::command::ANSWER_IN_PANE_FIRST.into());
        }
        Ok(())
    }

    pub(super) fn steer_pasted(&mut self, job: Attempt, result: Result<(), String>) {
        let id = job.session;
        let effects = self.steer_effects.remove(&job.receipt).unwrap_or_default();
        let Some(owed) = self.owed.get_mut(&id).filter(|o| o.receipt_id == job.receipt) else {
            // A physical paste can land after another prompt took the seat.
            // There is no Enter owed for these words. Release held resources.
            for apply in effects {
                apply(self, false);
            }
            let _ = job
                .result
                .send(result.and(Err("the prompt is no longer pending for this pane".into())));
            return;
        };
        let mut result = result;
        if let (true, Some(bound)) = (result.is_ok(), job.bound) {
            owed.mark_sent(now_ms());
            // The exact receipt, not the general steer counter, settles this delivery.
            owed.steer = None;
            owed.next_press = None;
            if !self.dispatch_codex(id, bound) {
                result = Err("Codex input is already pending or its seat changed".into());
                if self.control_owns(id) {
                    self.control_unsent(id);
                }
                if let Some(o) = self.drop_owed(id) {
                    if let Some(ask) = o.ask.filter(|ask| {
                        self.crown_asks.get(o.seat).is_some_and(|list| {
                            list.iter().any(|a| a.id == *ask && a.codex.is_some())
                        })
                    }) {
                        self.crown_ask_dropped(
                            o.seat,
                            Some(ask),
                            "board",
                            "bound Codex input was unavailable before dispatch",
                        );
                    }
                }
            }
            for apply in effects {
                apply(self, result.is_ok());
            }
            self.broadcast();
            let _ = job.result.send(result);
            return;
        }
        match &result {
            Ok(()) => {
                let now = now_ms();
                owed.mark_sent(now);
                owed.screen_after = now;
                owed.next_press = Some(now + SUBMIT_RETRY_MS);
                if self.control_owns(id) {
                    self.control_pasted(id);
                }
            }
            // Held before the paste (both of the worker's looks come first,
            // T-1672, Astra round 7 H4): nothing went in. The words are
            // parked, as a deferred Codex input's are, and the seat's idle
            // input sends them once it may; the phone's delivery is kept.
            Err(message) if message == super::REMOTE_CONTROL_HELD => {
                owed.repark();
                owed.steer = None;
                owed.next_press = None;
                if let Some(rec) = self.board.sessions.iter_mut().find(|r| r.id == id) {
                    rec.pending_submit = true;
                }
            }
            Err(message) => {
                let (ticket, owed_seat) = (owed.ticket, owed.seat);
                if let Some(ask) = owed.ask {
                    self.crown_ask_lost(owed_seat, Some(ask), message);
                }
                if self.control_owns(id) {
                    self.control_unsent(id);
                }
                self.drop_owed(id);
                self.feed.board_outcome("daemon", "prompt_not_sent", Some(ticket), message);
            }
        }
        for apply in effects {
            apply(self, result.is_ok());
        }
        self.broadcast();
        let _ = job.result.send(result);
    }
}

impl Daemon {
    /// A reply that waits for the session save and for the pastes its command
    /// had checked off the writer, saying what became of them.
    pub(super) fn reply_after_steers(
        &mut self,
        reply: Sender<ClientReply>,
        response: Response,
        told: Option<crownrules::Delivery>,
        wait: bool,
        steers: Vec<Receiver<Result<(), String>>>,
        reviews: Vec<Receiver<ClientReply>>,
    ) {
        if steers.is_empty() && reviews.is_empty() {
            self.session_reply(reply, response, told, wait);
            return;
        }
        self.after_session_save(wait, move |_, saved| {
            reply_after_pastes(steers, reviews, saved, response, told, reply);
        });
    }
}

fn reply_after_pastes(
    calls: Vec<Receiver<Result<(), String>>>,
    reviews: Vec<Receiver<ClientReply>>,
    saved: Result<(), String>,
    mut response: Response,
    told: Option<crownrules::Delivery>,
    reply: Sender<ClientReply>,
) {
    std::thread::spawn(move || {
        if let Response::Asked { accepts, failed, .. } = &mut response {
            for review in reviews {
                if review.recv().is_ok_and(|reply| matches!(reply.response, Response::Ok)) {
                    *accepts += 1;
                } else {
                    *failed += 1;
                }
            }
        }
        for call in calls {
            if let Err(message) = call.recv().unwrap_or_else(|_| Err("daemon gone".into())) {
                let body = match &mut response {
                    Response::CrownRules { inner, .. } => inner.as_mut(),
                    body => body,
                };
                match body {
                    Response::AgentMerged { notice, .. } => *notice = "failed".into(),
                    Response::Merge { notified, .. } => *notified = false,
                    Response::Asked { sent, failed, .. } => {
                        *sent = sent.saturating_sub(1);
                        *failed += 1;
                    }
                    _ => *body = Response::Err { message },
                }
            }
        }
        let _ = reply.send(session_saves::saved_reply(saved, response, told));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bound_reply_rechecks_native_conversation_before_input_on_the_same_session() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _) = super::super::queued_person_push_tests::daemon(dir.path());
        let rec = &mut d.board.sessions[0];
        rec.kind = SessionKind::Agy;
        rec.agy_conversation_id = Some("original".into());
        let dest = rec.prompt_recipient().unwrap();
        let id = rec.id;
        let ticket = rec.ticket;
        let key = String::from("123:%1");
        rec.pane_key = Some(key.clone());
        let owed = Owed {
            reply_to: Some((dest.clone(), key.clone())),
            ..Owed::pasted(SeatKey::primary(ticket), Ack::PROMPT, now_ms())
        };
        let receipt = owed.receipt_id;
        d.owed.insert(id, owed);
        assert!(d.steer_allowed(id, receipt).is_ok());
        d.board.sessions[0].pane_key = Some("123:%2".into());
        assert_eq!(
            d.steer_allowed(id, receipt).unwrap_err(),
            mesimon_core::command::ASKER_UNAVAILABLE
        );
        d.board.sessions[0].pane_key = Some(key);
        d.board.sessions[0].agy_conversation_id = Some("replacement".into());
        assert_eq!(
            d.steer_allowed(id, receipt).unwrap_err(),
            mesimon_core::command::ASKER_UNAVAILABLE
        );
        assert!(
            matches!(d.prompt_asking_session(ticket, &dest, "original only"), Response::Err { message } if message == mesimon_core::command::ASKER_UNAVAILABLE)
        );
    }

    #[test]
    fn a_persons_prompt_drops_the_pending_crown_ask_even_if_its_paste_later_succeeds() {
        let mut b = crownask::ledger_tests::bed("steer-race");
        let rec = &mut b.d.board.sessions[0];
        rec.kind = SessionKind::Codex;
        let id = rec.id;
        let owed = Owed {
            steer: Some(1),
            sent_at: None,
            ..Owed::pasted(SeatKey::primary(b.worker), Ack::PROMPT, now_ms())
        };
        let receipt = owed.receipt_id;
        b.d.owed.insert(id, owed);
        b.d.crown_ask_queued(SeatKey::primary(b.worker), b.crown);
        b.d.crown_ask_sent(SeatKey::primary(b.worker), id, true, Some("review it".into()));
        let ask = b.d.owed[&id].ask.unwrap();
        let (effect, applied) = channel();
        b.d.after_paste(SeatKey::primary(b.worker), move |_, pasted| effect.send(pasted).unwrap());

        assert!(b.d.ack_owed(id, None));
        assert!(!b.d.owed.contains_key(&id));
        let recorded = b.d.crown_ask_latest_clone(SeatKey::primary(b.worker)).unwrap();
        assert_eq!(recorded.id, ask);
        assert_eq!(
            recorded.stage,
            crownask::Stage::Dropped { by: "person", why: PROMPT_AHEAD_OF_ASK.into() }
        );
        b.d.feed.flush().unwrap();
        let feed = std::fs::read_to_string(b.d.paths.activity_log()).unwrap();
        assert!(feed
            .lines()
            .any(|l| l.contains("crown_ask_dropped_by_hand") && l.contains(&ask.to_string())));
        assert!(feed.contains("prompt_not_sent"));
        assert!(!feed.contains(Ack::PROMPT.word));

        let next = Owed::pasted(SeatKey::primary(b.worker), Ack::PROMPT, now_ms());
        let next_receipt = next.receipt_id;
        b.d.owed.insert(id, next);
        let (result, reported) = channel();
        b.d.steer_pasted(Attempt { session: id, receipt, result, bound: None }, Ok(()));
        assert!(!applied.recv().unwrap());
        assert!(reported.recv().unwrap().is_err());
        assert_eq!(b.d.owed[&id].receipt_id, next_receipt);
        assert!(b.d.owed[&id].next_press.is_none());
    }
}
