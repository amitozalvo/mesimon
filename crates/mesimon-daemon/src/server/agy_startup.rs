//! A fresh tools-enabled seat warms its own native registry before anyone
//! can attach. A plain start prefills its editable title while the pane is
//! private. Submitted prompts still belong to the writer after publication.
use super::*;
use crate::agents::claude::composer;
use mesimon_backend_tmux::agy_stage::{AgyStage, RegistryKey};
use std::path::PathBuf;
use uuid::Uuid;

pub(super) fn stage(id: Uuid, token: Uuid) -> AgyStage {
    AgyStage::new(&token.simple().to_string(), &id.simple().to_string()[..16])
}

#[derive(Debug, PartialEq)]
pub(super) enum Publication {
    Ready,
    Prefilled(String),
    Dialog,
    Unsent,
}

fn initialize(tm: &TmuxBackend, seat: &AgyStage) -> Result<Publication> {
    enum View {
        Composer,
        Command,
        Registry,
        Closing,
    }
    let mut view = View::Composer;
    let mut restored = false;
    let deadline = Instant::now() + Duration::from_millis(2500);
    while Instant::now() < deadline {
        let screen = seat.screen(tm)?;
        let lines = &screen.lines;
        let panel = lines.iter().any(|l| l.trim() == "MCP Servers");
        let footer = lines.iter().any(|l| l.contains("esc Exit"));
        if crate::trust_dialog::read(&screen).is_some()
            || crate::agents::agy::sign_in_screen(&screen)
        {
            return Ok(Publication::Dialog);
        }
        let empty = !panel && !footer && composer::empty_agy_input(&screen);
        match view {
            View::Composer if empty => {
                seat.key(tm, RegistryKey::List)?;
                view = View::Command;
            }
            View::Command if !panel && composer::holds_only_as(composer::AGY, &screen, "/mcp") => {
                seat.key(tm, RegistryKey::Enter)?;
                view = View::Registry;
            }
            View::Registry if panel && footer => {
                let listed = lines.iter().any(|line| {
                    let mut words = line.trim_start_matches([' ', '>']).split_whitespace();
                    words.next() == Some("✓")
                        && words.next() == Some("mesimon")
                        && words.next() == Some("Tools:")
                        && words.any(|w| w.trim_end_matches(',') == "get_ticket")
                });
                if listed {
                    seat.key(tm, RegistryKey::Close)?;
                    view = View::Closing;
                } else if lines.iter().any(|line| line.contains("✗ mesimon")) {
                    return Ok(Publication::Unsent);
                }
            }
            View::Closing if empty && restored => return Ok(Publication::Ready),
            View::Closing => restored = empty,
            _ => {}
        }
        std::thread::sleep(Duration::from_millis(24));
    }
    Ok(Publication::Unsent)
}

fn deliver_from_composer(
    tm: &TmuxBackend,
    seat: &AgyStage,
    words: &str,
    submit: bool,
    mut permit: impl FnMut(&mesimon_backend_tmux::InputScreen) -> Result<()>,
) -> Result<()> {
    let mut pasted = false;
    seat.deliver_checked(tm, words, submit, || {
        let screen = seat.public_screen(tm)?;
        if pasted {
            anyhow::ensure!(
                composer::agy_input_active(&screen),
                "the original composer changed after paste ∙ check the pane before resending"
            );
        } else {
            anyhow::ensure!(
                composer::empty_agy_input(&screen),
                "open the original empty composer, then send again"
            );
            pasted = true;
        }
        permit(&screen)
    })
}

const CHECK_DELIVERY: &str = "check delivery";
const RETRY_READY: &str = "ready to retry";

/// A recovered writer can already show idle while agy is painting the end
/// of its turn. Wait only on the worker and only while the box stays empty.
fn wait_for_idle_footer(
    tm: &TmuxBackend,
    seat: &AgyStage,
    first: &mesimon_backend_tmux::InputScreen,
) -> Result<()> {
    if composer::agy_idle_footer(first) {
        return Ok(());
    }
    let deadline = Instant::now() + Duration::from_millis(500);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(24));
        let screen = seat.public_screen(tm)?;
        if !composer::empty_agy_input(&screen) {
            break;
        }
        if composer::agy_idle_footer(&screen) {
            return Ok(());
        }
    }
    anyhow::bail!("waiting for the original agent's idle composer ∙ the words stay queued")
}

impl crate::askqueue::Recipient {
    fn matches(&self, rec: &SessionRecord) -> bool {
        rec.pane_key.as_ref() == Some(&self.pane)
            && self
                .conversation
                .as_ref()
                .is_none_or(|c| rec.agy_conversation_id.as_ref() == Some(c))
    }
}

impl Daemon {
    pub(super) fn pending_staged_dispatch(&self, rec: &SessionRecord, stamp: u64) -> Option<usize> {
        self.queued.iter().position(|q| {
            q.ticket == rec.ticket
                && matches!(q.seat, QueuedSeat::Pane(id) if id == rec.id)
                && q.staged_at == rec.launched_at
                && q.queued_at == stamp
                && q.held == Some(CHECK_DELIVERY)
                && q.recipient.as_ref().is_some_and(|dest| dest.matches(rec))
        })
    }

    /// The acknowledged queue entry remains in queue.json until the original
    /// agent reports these words. After a handover it opens held for review.
    pub(super) fn dispatch_staged_queue(&mut self, i: usize, id: Uuid) -> Response {
        let q = &self.queued[i];
        let ticket = q.ticket;
        let Some(rec) = self.board.pane_target(ticket).filter(|r| {
            r.id == id
                && r.kind == SessionKind::Agy
                && r.launched_at == q.staged_at
                && !r.agy_starting()
        }) else {
            return Response::Err {
                message: "original launch unavailable ∙ take the queued words back".into(),
            };
        };
        if self.owed.contains_key(&id)
            || !self.session_takes_words(id)
            || self.relaunches(id, q.plan)
            || rec.on_agy_sign_in()
            || rec.agy_review_count > 0
        {
            return Response::Err {
                message: "original agent is busy ∙ the words stay queued".into(),
            };
        }
        let Some(pane) = rec.pane_key.clone() else {
            return Response::Err {
                message: "original pane unavailable ∙ the words stay queued".into(),
            };
        };
        let text = q.text.clone();
        let sid = rec.sid16();
        let mut owed = Owed::pasted(ticket, q.ack(Ack::QUEUED), now_ms());
        owed.staged_queue = Some(q.queued_at);
        let receipt = owed.receipt_id;
        if q.recipient.as_ref().is_some_and(|original| !original.matches(rec)) {
            return Response::Err {
                message: "original recipient changed ∙ take the queued words back".into(),
            };
        }
        let recipient = crate::askqueue::Recipient {
            pane: pane.clone(),
            conversation: rec.agy_conversation_id.clone(),
            dispatch: None,
        };
        if q.recipient.is_some() {
            self.read_staged_receipt(id);
            return Response::Err {
                message:
                    "delivery unconfirmed ∙ check the original conversation or take back the words"
                        .into(),
            };
        }
        let previous = q.clone();
        self.queued[i].held = Some(CHECK_DELIVERY);
        self.queued[i].recipient = Some(recipient);
        if let Err(error) = self.save_queue() {
            self.queued[i] = previous;
            return Response::Err {
                message: format!("could not checkpoint the queued words: {error}"),
            };
        }
        self.owed.insert(id, owed);
        let tm = self.backend.clone();
        let tx = self.tx.clone();
        let (result, wait) = channel();
        if let Some(calls) = &mut self.steer_calls {
            calls.push(wait);
        }
        std::thread::spawn(move || {
            let send = || -> Result<()> {
                let seat = AgyStage::from_public(&tm, &sid, &pane)?;
                let mut before_paste = true;
                deliver_from_composer(&tm, &seat, &text, true, |screen| {
                    if before_paste {
                        wait_for_idle_footer(&tm, &seat, screen)?;
                        // Stop can identify an interrupted first turn while the
                        // worker waits for its idle footer. Read its history now.
                        let (reply, history) = channel();
                        tx.send(Msg::AgyQueueHistory(id, reply))
                            .map_err(|_| anyhow::anyhow!("daemon stopped"))?;
                        let transcript = history.recv()?.map_err(anyhow::Error::msg)?;
                        let boundary = transcript
                            .as_deref()
                            .map(|p| {
                                crate::askqueue::TranscriptBoundary::at_end(std::path::Path::new(p))
                            })
                            .transpose()?;
                        let (reply, permit) = channel();
                        tx.send(Msg::AgyQueuePrepared(id, receipt, transcript, boundary, reply))
                            .map_err(|_| anyhow::anyhow!("daemon stopped"))?;
                        permit.recv()?.map_err(anyhow::Error::msg)?;
                        before_paste = false;
                    }
                    steer::check(&tx, id, receipt).map_err(anyhow::Error::msg)
                })
            };
            let sent = send().map_err(|e| e.to_string());
            let _ = tx.send(Msg::AgyQueueSent(id, receipt, sent, result));
        });
        self.broadcast();
        Response::Ok
    }

    pub(super) fn staged_history(&self, id: Uuid) -> Result<Option<String>, String> {
        let rec = self.board.session(id).ok_or("original session unavailable")?;
        if rec.agy_conversation_id.is_some() && rec.transcript_path.is_none() {
            return Err("waiting for the original conversation history".into());
        }
        Ok(rec.transcript_path.clone())
    }

    pub(super) fn prepare_staged_queue(
        &mut self,
        id: Uuid,
        op: ulid::Ulid,
        path: Option<&str>,
        transcript: Option<crate::askqueue::TranscriptBoundary>,
    ) -> Result<(), String> {
        self.steer_allowed(id, op)?;
        if self.staged_history(id)?.as_deref() != path {
            return Err("the original conversation history changed before delivery".into());
        }
        let conversation = self.board.session(id).and_then(|r| r.agy_conversation_id.clone());
        let i = self
            .queued
            .iter()
            .position(|q| {
                matches!(q.seat, QueuedSeat::Pane(s) if s == id) && q.held == Some(CHECK_DELIVERY)
            })
            .ok_or("queued dispatch was withdrawn")?;
        let dest = self.queued[i].recipient.as_mut().ok_or("original recipient unavailable")?;
        dest.conversation = conversation;
        dest.dispatch =
            Some(crate::askqueue::Dispatch { id: op, from_idle: true, transcript, entered: false });
        if let Err(error) = self.save_queue() {
            if let Some(dest) = &mut self.queued[i].recipient {
                dest.dispatch = None;
            }
            return Err(error.to_string());
        }
        Ok(())
    }

    pub(super) fn staged_queue_sent(
        &mut self,
        id: Uuid,
        op: ulid::Ulid,
        sent: Result<(), String>,
    ) -> Result<(), String> {
        let current = self.owed.get(&id).is_some_and(|o| o.receipt_id == op);
        if sent.is_err() && current {
            self.drop_owed(id);
        }
        if let Some(q) =
            self.queued.iter_mut().find(|q| matches!(q.seat, QueuedSeat::Pane(s) if s == id))
        {
            if let Some(attempt) =
                q.recipient.as_mut().and_then(|r| r.dispatch.as_mut()).filter(|d| d.id == op)
            {
                if sent.is_ok() {
                    attempt.entered = true;
                    self.save_queue().map_err(|e| e.to_string())?;
                    self.read_staged_receipt(id);
                }
            } else if current && sent.is_err() {
                // The checkpoint worker refused before releasing a key.
                // On restart this is still an original, unattempted launch ask.
                q.held = Some(RETRY_READY);
                q.recipient = None;
                self.save_queue().map_err(|e| e.to_string())?;
            }
        }
        self.broadcast();
        sent
    }

    /// A native receipt can outlive the transient paste window and the
    /// writer. Read only the original transcript, from this dispatch's own
    /// checkpoint, and revalidate the operation after the worker returns.
    fn staged_attempt(&self, id: Uuid) -> Option<(usize, &crate::askqueue::Dispatch)> {
        let rec = self.board.session(id).filter(|r| r.state.has_pane())?;
        let (i, q) = self.queued.iter().enumerate().find(|(_, q)| {
            matches!(q.seat, QueuedSeat::Pane(s) if s == id)
                && q.ticket == rec.ticket
                && q.staged_at == rec.launched_at
        })?;
        let dest = q.recipient.as_ref().filter(|r| r.matches(rec))?;
        Some((i, dest.dispatch.as_ref().filter(|d| d.from_idle && d.entered)?))
    }

    /// The first turn may establish the original process's conversation.
    /// Only its lead prompt hook, from that pane with those exact words,
    /// can fill a previously unknown recipient.
    pub(super) fn native_staged_receipt(&mut self, id: Uuid, words: &str) {
        let Some(rec) = self.board.session(id) else { return };
        let Some(lead) = rec.agy_conversation_id.clone() else { return };
        let Some(q) = self.queued.iter_mut().find(|q| {
            matches!(q.seat, QueuedSeat::Pane(s) if s == id)
                && q.staged_at == rec.launched_at
                && q.text == words
        }) else {
            return;
        };
        let Some(dest) = q.recipient.as_mut().filter(|r| r.matches(rec) && r.dispatch.is_some())
        else {
            return;
        };
        if dest.conversation.is_none() {
            dest.conversation = Some(lead);
            self.persist_queue();
        }
        self.read_staged_receipt(id);
    }

    pub(super) fn read_staged_receipt(&self, id: Uuid) {
        let Some((i, attempt)) = self.staged_attempt(id) else { return };
        if self.queued[i].recipient.as_ref().and_then(|r| r.conversation.as_ref()).is_none() {
            return;
        }
        let Some(path) = self.board.session(id).and_then(|r| r.transcript_path.clone()) else {
            return;
        };
        let (op, boundary) = (attempt.id, attempt.transcript.clone());
        let text = self.queued[i].text.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            if crate::agents::agy::confirms_dispatch(
                std::path::Path::new(&path),
                boundary.as_ref(),
                &text,
            ) {
                let _ = tx.send(Msg::AgyQueueConfirmed(id, op));
            }
        });
    }

    pub(super) fn confirm_staged_queue(&mut self, id: Uuid, op: ulid::Ulid) {
        if let Some((i, attempt)) = self.staged_attempt(id) {
            if attempt.id == op {
                self.queued.remove(i);
                self.persist_queue();
                self.broadcast();
            }
        }
    }

    pub(super) fn staged_queue_received(
        &mut self,
        id: Uuid,
        pane: Option<&str>,
        words: Option<&str>,
    ) -> bool {
        let Some(stamp) = self.owed.get(&id).and_then(|o| o.staged_queue) else { return false };
        let Some(rec) = self.board.session(id) else { return false };
        let Some(i) = self.pending_staged_dispatch(rec, stamp) else { return false };
        rec.pane_key.as_deref() == pane && Some(self.queued[i].text.as_str()) == words
    }

    pub(super) fn start_agy_staged(
        &mut self,
        mut rec: SessionRecord,
        cwd: PathBuf,
        launch: Vec<String>,
        submit: bool,
        prompt: Option<String>,
    ) -> Response {
        let id = rec.id;
        let ticket = rec.ticket;
        let token = Uuid::new_v4();
        let now = now_ms();
        rec.agy_startup = Some(token);
        rec.launched_at = Some(now);
        rec.unsent =
            Some(mesimon_core::board::Unsent { text: prompt.unwrap_or_default(), brief: true });
        rec.pending_submit = submit;
        rec.detail = Some("agy is starting".into());
        self.machines.insert(id, Machine::new(rec.state.clone(), now));
        self.board.sessions.push(rec);
        self.stamp_tier(id);
        self.picked_by_agent(ticket);
        self.lock_worktree(ticket, id);
        self.persist_and_notify();
        let title = self
            .board
            .ticket(ticket)
            .filter(|_| !submit)
            .map(|t| t.title.trim().to_owned())
            .filter(|s| !s.is_empty());
        self.after_session_save(true, move |d, saved| {
            if d.board.session(id).and_then(|r| r.agy_startup) != Some(token) {
                return;
            }
            if let Err(error) = saved {
                d.agy_published(id, token, Err(error));
                return;
            }
            let tm = d.backend.clone();
            let tx = d.tx.clone();
            std::thread::spawn(move || {
                let seat = stage(id, token);
                let launch = || -> Result<_> {
                    let pane = seat.spawn(&tm, &cwd, &launch)?;
                    let outcome = initialize(&tm, &seat).unwrap_or(Publication::Unsent);
                    let outcome = match (outcome, title) {
                        (Publication::Ready, Some(title)) => {
                            if seat.screen(&tm).is_ok_and(|s| composer::empty_agy_input(&s))
                                && seat.prefill(&tm, &title).is_ok()
                            {
                                // The provider's repaint, rather than a tmux paste receipt,
                                // is the frame the attaching client should first see.
                                let by = Instant::now() + Duration::from_millis(500);
                                loop {
                                    if seat.screen(&tm).is_ok_and(|s| {
                                        composer::holds_only_as(composer::AGY, &s, &title)
                                    }) {
                                        break Publication::Prefilled(title);
                                    }
                                    if Instant::now() >= by {
                                        break Publication::Unsent;
                                    }
                                    std::thread::sleep(Duration::from_millis(24));
                                }
                            } else {
                                Publication::Unsent
                            }
                        }
                        (outcome, _) => outcome,
                    };
                    seat.publish(&tm)?;
                    Ok((pane, outcome))
                };
                let result = launch().map_err(|e| e.to_string());
                if result.is_err() {
                    seat.discard_private(&tm);
                }
                let _ = tx.send(Msg::AgyPublished(id, token, result));
            });
        });
        Response::Spawned { id, fresh: false }
    }

    /// The ordinary launch ledger releases the original title or prompt once.
    /// A fresh worker read closes the gap since the sampler saw the composer.
    pub(super) fn agy_launch_input(
        &mut self,
        id: Uuid,
        token: Uuid,
        words: String,
        title: Option<String>,
    ) {
        let tm = self.backend.clone();
        let tx = self.tx.clone();
        let receipt = self.owed.get(&id).map(|o| o.receipt_id);
        let (result, wait) = channel();
        if let Some(calls) = &mut self.steer_calls {
            calls.push(wait);
        }
        std::thread::spawn(move || {
            let seat = stage(id, token);
            let sent = deliver_from_composer(&tm, &seat, &words, title.is_none(), |_| {
                if let Some(receipt) = receipt {
                    steer::check(&tx, id, receipt).map_err(anyhow::Error::msg)?;
                }
                Ok(())
            })
            .map_err(|e| e.to_string());
            let _ = tx.send(Msg::AgyLaunchInput(id, token, receipt, title, sent.is_ok()));
            let _ = result.send(sent);
        });
    }

    pub(super) fn agy_launch_input_done(
        &mut self,
        id: Uuid,
        token: Uuid,
        receipt: Option<ulid::Ulid>,
        title: Option<String>,
        sent: bool,
    ) {
        if let Some(effects) = receipt.and_then(|op| self.steer_effects.remove(&op)) {
            for apply in effects {
                apply(self, sent);
            }
        }
        if receipt.is_some_and(|r| self.owed.get(&id).is_none_or(|o| o.receipt_id != r)) {
            return;
        }
        let Some(rec) =
            self.board.sessions.iter_mut().find(|r| r.id == id && r.agy_startup == Some(token))
        else {
            return;
        };
        if let Some(title) = title {
            if sent {
                rec.agy_startup = None;
                rec.unsent = None;
                self.title_typed(id, &title);
            }
        } else if sent {
            if let Some(owed) = self.owed.get_mut(&id) {
                owed.sent_at = Some(now_ms());
                if owed.sent.as_ref().is_some_and(|p| p.brief) {
                    rec.ticket_read = true;
                }
            }
        } else {
            rec.detail =
                Some("launch interrupted ∙ check the original pane before resending".into());
            self.drop_owed(id);
        }
        self.persist_and_notify();
    }

    pub(super) fn agy_published(
        &mut self,
        id: Uuid,
        token: Uuid,
        result: Result<(String, Publication), String>,
    ) {
        // The worker can finish after cancellation. A repeated receipt for
        // the already-published pane owns neither another submit nor a reap.
        if self.board.session(id).is_some_and(|r| {
            r.state.has_pane()
                && result.as_ref().is_ok_and(|(pane, _)| r.pane_key.as_ref() == Some(pane))
        }) {
            return;
        }
        let Some(rec) =
            self.board.sessions.iter_mut().find(|r| r.id == id && r.agy_startup == Some(token))
        else {
            let tm = self.backend.clone();
            std::thread::spawn(move || stage(id, token).discard(&tm));
            return;
        };
        let submit = std::mem::take(&mut rec.pending_submit);
        match result {
            Ok((pane, outcome)) => {
                rec.pane_key = Some(pane);
                let ticket = rec.ticket;
                if rec.detail.as_deref() == Some("agy is starting") {
                    rec.detail = None;
                }
                if let Publication::Prefilled(title) = outcome {
                    rec.agy_startup = None;
                    if rec.unsent.take().is_some() {
                        rec.typed_title = Some(title);
                    }
                } else if outcome != Publication::Unsent && rec.state.has_pane() {
                    match rec.unsent.as_ref() {
                        None => rec.agy_startup = None, // A native prompt already won the handoff.
                        Some(prompt) if submit => {
                            let parked =
                                Parked { text: prompt.text.clone(), brief: true, title: true };
                            self.park(id, ticket, parked, Ack::PROMPT);
                        }
                        Some(_) => {
                            if let Some(t) = self.board.ticket(ticket) {
                                self.agy_prefills.insert(id, (t.title.trim().to_owned(), now_ms()));
                            }
                        }
                    }
                } else {
                    rec.detail = Some("agy tools unavailable ∙ launch unsent".into());
                }
            }
            Err(error) => {
                rec.agy_startup = None;
                rec.detail = Some(format!("agy startup failed ∙ {error}"));
                rec.set_state(SessionState::Exited { reason: ExitReason::Crashed });
                self.machines.insert(id, Machine::new(rec.state.clone(), now_ms()));
            }
        }
        self.persist_and_notify();
    }
}

/// A restarted writer never replays registry or prompt keys. Publish the
/// marked physical pane before the ordinary sid16 reconciliation, retaining
/// the original launch words in the session's existing unsent field.
pub(super) fn recover(tm: &TmuxBackend, board: &mut Board) -> Vec<String> {
    let mut unowned = Vec::new();
    for rec in &mut board.sessions {
        let Some(token) = rec.agy_startup else { continue };
        let seat = stage(rec.id, token);
        if seat.publish(tm).is_ok() || seat.published(tm) {
            rec.pane_key = tm.pane_key(&rec.sid16()).ok();
        } else {
            rec.agy_startup = None;
            // Never claim a replacement merely because it has our public name.
            seat.discard_private(tm);
            unowned.push(rec.sid16());
            rec.set_state(SessionState::Exited { reason: ExitReason::Crashed });
            rec.pane_key = None;
        }
        rec.pending_submit = false;
        rec.detail =
            Some("agy startup interrupted ∙ check the original pane before resending".into());
    }
    unowned
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_receipt_checks_its_durable_dispatch_after_the_owed_window_or_restart() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, rx) = super::super::queued_person_push_tests::daemon(dir.path());
        let path = dir.path().join("transcript.jsonl");
        let rec = &mut d.board.sessions[0];
        let (id, ticket) = (rec.id, rec.ticket);
        rec.kind = SessionKind::Agy;
        rec.launched_at = Some(7);
        rec.pane_key = Some("123:%2".into());
        let q = &mut d.queued[0];
        q.staged_at = Some(7);
        q.held = Some(CHECK_DELIVERY);
        q.recipient = Some(crate::askqueue::Recipient {
            pane: "123:%2".into(),
            conversation: None,
            dispatch: None,
        });
        let mut owed = Owed::pasted(ticket, Ack::QUEUED, now_ms());
        owed.staged_queue = Some(q.queued_at);
        let op = owed.receipt_id;
        d.owed.insert(id, owed);

        // The replacement writer learned the conversation from Stop while
        // the dispatch was waiting for the first turn's idle composer.
        let old = d.staged_history(id).unwrap();
        assert!(old.is_none());
        d.board.sessions[0].agy_conversation_id = Some("a111".into());
        d.board.sessions[0].transcript_path = Some(path.display().to_string());
        let step = |index, words: &str| {
            serde_json::json!({
                "step_index": index, "source": "USER_EXPLICIT", "type": "USER_INPUT", "content": words
            })
        };
        std::fs::write(&path, format!("{}\n", step(5, "first turn"))).unwrap();
        assert!(d.prepare_staged_queue(id, op, old.as_deref(), None).is_err());
        let boundary = crate::askqueue::TranscriptBoundary::at_end(&path).unwrap();
        d.prepare_staged_queue(id, op, path.to_str(), Some(boundary)).unwrap();
        let q = &mut d.queued[0];
        let recipient = q.recipient.as_mut().unwrap();
        assert_eq!(recipient.conversation.as_deref(), Some("a111"));
        recipient.dispatch.as_mut().unwrap().entered = true;
        q.held = Some("review delivery after restart");
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(file, "{}", step(7, &q.text)).unwrap();
        d.owed.remove(&id);
        d.save_queue().unwrap();
        assert!(d.owed.is_empty());
        d.read_staged_receipt(id);
        let Msg::AgyQueueConfirmed(_, proof) = rx.recv_timeout(Duration::from_secs(2)).unwrap()
        else {
            panic!("missing native proof")
        };
        assert_eq!(proof, op);
        d.confirm_staged_queue(id, ulid::Ulid::new());
        assert_eq!(d.queued.len(), 1);
        d.board.sessions[0].pane_key = Some("123:%3".into());
        d.confirm_staged_queue(id, proof);
        assert_eq!(d.queued.len(), 1);
        d.board.sessions[0].pane_key = Some("123:%2".into());
        let attempt = d.queued[0].recipient.as_mut().unwrap().dispatch.as_mut().unwrap();
        // A pending dispatch from a previous build could be behind native
        // pane input. Its entered flag alone never assigns it this occurrence.
        let mut legacy = serde_json::to_value(&*attempt).unwrap();
        legacy.as_object_mut().unwrap().remove("from_idle");
        *attempt = serde_json::from_value(legacy).unwrap();
        d.confirm_staged_queue(id, proof);
        assert_eq!(d.queued.len(), 1);
        let attempt = d.queued[0].recipient.as_mut().unwrap().dispatch.as_mut().unwrap();
        attempt.from_idle = true;
        attempt.entered = false;
        d.confirm_staged_queue(id, proof);
        assert_eq!(d.queued.len(), 1); // A pre-Enter crash is still uncertain.
        d.queued[0].recipient.as_mut().unwrap().dispatch.as_mut().unwrap().entered = true;
        d.confirm_staged_queue(id, proof);
        d.confirm_staged_queue(id, proof);
        assert!(d.queued.is_empty());
        assert!(crate::askqueue::load_or_recover(&d.paths).0.is_empty());
    }

    #[test]
    fn interrupted_queue_checks_the_recipient_and_retires_only_on_its_native_words() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _rx) = super::super::queued_person_push_tests::daemon(dir.path());
        let rec = &mut d.board.sessions[0];
        let (ticket, id) = (rec.ticket, rec.id);
        rec.kind = SessionKind::Agy;
        rec.launched_at = Some(7);
        rec.pane_key = Some("123:%2".into());
        rec.agy_conversation_id = Some("b222".into());
        let q = &mut d.queued[0];
        q.staged_at = Some(7);
        q.held = Some(CHECK_DELIVERY);
        q.recipient = Some(crate::askqueue::Recipient {
            pane: "123:%2".into(),
            conversation: Some("a111".into()),
            dispatch: None,
        });
        let words = q.text.clone();
        let stamp = q.queued_at;
        d.save_queue().unwrap();
        assert!(matches!(d.send_queued_ask(ticket), Response::Err { .. }));
        assert_eq!(d.queued[0].text, words);
        d.board.sessions[0].agy_conversation_id = Some("a111".into());
        let mut owed = Owed::pasted(ticket, Ack::QUEUED, now_ms());
        owed.staged_queue = Some(stamp);
        d.owed.insert(id, owed);
        let mut frame =
            super::super::queued_person_push_tests::prompt_frame(id, Road::Hooks, &words);
        frame.event = crate::agents::agy::PRE_INVOCATION.into();
        frame.payload =
            serde_json::json!({"conversationId":"a111", "invocationNum":0, "lastUserInput":words});
        frame.pane = Some("123:%3".into());
        d.ack_prompt_hook(ticket, id, &frame);
        assert_eq!(d.queued.len(), 1);
        frame.pane = Some("123:%2".into());
        frame.payload["conversationId"] = "b222".into();
        d.ack_prompt_hook(ticket, id, &frame);
        assert_eq!(d.queued.len(), 1);
        frame.payload["conversationId"] = "a111".into();
        frame.payload["invocationNum"] = 1.into();
        d.ack_prompt_hook(ticket, id, &frame);
        assert_eq!(d.queued.len(), 1);
        frame.payload["invocationNum"] = 0.into();
        frame.payload["lastUserInput"] = "other words".into();
        d.ack_prompt_hook(ticket, id, &frame);
        assert!(!d.owed.contains_key(&id));
        let (entries, _, _) = crate::askqueue::load_or_recover(&d.paths);
        assert_eq!(entries[0].text, words);
        assert!(matches!(&entries[0].seat, crate::askqueue::PersistedSeat::Staged {
            recipient: Some(original), .. } if original.pane == "123:%2" && original.conversation.as_deref() == Some("a111")));
    }

    #[test]
    fn publication_is_idempotent_and_a_prompt_winning_the_handoff_is_never_replayed() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _rx) = super::super::queued_person_push_tests::daemon(dir.path());
        let rec = &mut d.board.sessions[0];
        let id = rec.id;
        let token = Uuid::new_v4();
        rec.kind = SessionKind::Agy;
        rec.agy_startup = Some(token);
        rec.pending_submit = true;
        rec.pane_key = None;
        rec.unsent = None; // A real UserPromptSubmit consumed the checkpoint before publication.
        let pane = "357:%2";
        d.agy_published(id, token, Ok((pane.into(), Publication::Ready)));
        assert!(d.owed.get(&id).is_none());
        assert!(d.board.session(id).unwrap().agy_startup.is_none());

        d.agy_published(id, token, Ok((pane.into(), Publication::Ready)));
        assert!(d.owed.get(&id).is_none());
        assert_eq!(d.board.session(id).unwrap().pane_key.as_deref(), Some(pane));
    }
}
