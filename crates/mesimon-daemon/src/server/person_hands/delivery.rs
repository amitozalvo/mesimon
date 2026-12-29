//! An accepted batch lives on the ticket. Only the writer advances its state.
//! The worker reads the pane before asking for permission to paste; a hand's link
//! is never read (T-1780).
use crate::server::mesophon::decisions::HandAuthority;
use crate::server::*;
use mesimon_core::person_hand::rule::{Act, Why};
use mesimon_core::person_hand::{
    AssistantHandOrigin, HandOperation, HandReceipt, HandResponse, HandStatus, Recipient,
};
use ulid::Ulid;
use uuid::Uuid;

#[derive(Clone)]
pub(in crate::server) struct Batch {
    ticket: Ulid,
    operation: Uuid,
    dest: Recipient,
    redirected: bool,
    pub(in crate::server) words: String,
    unsafe_input: bool,
    pane: Option<String>,
    origin: Option<mesimon_core::person_hand::PairedHandOrigin>,
    /// The words came through a connected assistant (T-2066): its answer's
    /// standing is read at every step, beside a phone's where a phone sent
    /// them again.
    assistant: Option<AssistantHandOrigin>,
}

/// An assistant's answer as it waits off its hand (T-2066): what one
/// writer step lays on the hand as the crown's session takes the words.
#[derive(Clone, Debug)]
pub(in crate::server) struct AssistantLay {
    pub(in crate::server) origin: AssistantHandOrigin,
    /// The operation the hand's response carries, minted by this Mac.
    pub(in crate::server) operation: Uuid,
    pub(in crate::server) ticket: Ulid,
    pub(in crate::server) session: Uuid,
    pub(in crate::server) hand: String,
    pub(in crate::server) revision: u64,
    pub(in crate::server) kind: String,
    pub(in crate::server) text: String,
    pub(in crate::server) note: Option<String>,
}

impl AssistantLay {
    fn response(&self, dest: Recipient, now: u64) -> HandResponse {
        HandResponse {
            paired: None,
            assistant: Some(self.origin.clone()),
            kind: self.kind.clone(),
            text: self.text.clone(),
            operation: self.operation,
            revision: self.revision,
            recipient: Some(dest),
            position: 0,
            queued_ms: now,
            frame: None,
            pane: None,
            note: self.note.clone(),
            wire_key: None,
            sent_ms: None,
        }
    }
}

/// Where the delivery moved an assistant's answer.
pub(in crate::server) enum AssistantMove {
    /// Laid on the hand and going in.
    Fly,
    /// Taken back whole before any of it was handed over: it waits again,
    /// on the hand's new revision.
    Wait(u64),
    Delivered,
    /// Handed over with no report of the words.
    Unknown,
    /// Over, for the reason given; empty reads the binding for one.
    End(String),
}

pub(in crate::server) struct HandPrompt {
    // Volatile proof of a paste. A restart may never mint a new retry.
    pasted: Option<submission::Target>,
    batch: Batch,
    sent: Instant,
    frame: Option<String>,
    /// Held while the answer's receipt is awaited: `follow_enqueue` ends
    /// with it.
    awaited: Arc<()>,
}

const ANSWER_WINDOW: Duration = Duration::from_secs(30);
/// How often a native seat's transcript is read for an answer's receipt.
const ENQUEUE_POLL: Duration = Duration::from_millis(200);

/// Only the writer transfers a live seat between these input stages.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::server) enum HandWorker {
    Probe(Uuid),
    Paste(Uuid),
}

/// Every background input job reports its terminal outcome, including during unwind.
struct AnswerReport(Sender<Msg>, Option<Msg>);

impl Drop for AnswerReport {
    fn drop(&mut self) {
        if let Some(message) = self.1.take() {
            let _ = self.0.send(message);
        }
    }
}

/// Report the answer once Claude Code's transcript has it queued (T-2080),
/// for as long as its receipt is awaited. Off the writer: the read is the
/// file's, five times a second.
fn follow_enqueue(
    mut queue: crate::agents::claude::tail::Enqueued,
    b: Batch,
    awaited: std::sync::Weak<()>,
    tx: Sender<Msg>,
) {
    let _ = std::thread::Builder::new().spawn(move || {
        while awaited.strong_count() > 0 {
            if queue.took(&b.words) {
                let _ = tx.send(Msg::AnswerEnqueued(b));
                return;
            }
            std::thread::sleep(ENQUEUE_POLL);
        }
    });
}

pub(in crate::server) fn answer_worker(
    tx: Sender<Msg>,
    failure: Msg,
    run: impl FnOnce() -> Msg + Send + 'static,
) {
    let mut report = AnswerReport(tx, Some(failure));
    let _ = std::thread::Builder::new().spawn(move || {
        let message = run();
        report.1 = Some(message);
        drop(report);
    });
}

fn key_permit(tx: &Sender<Msg>, ticket: Ulid, op: Uuid) -> Result<()> {
    let (permit, result) = std::sync::mpsc::sync_channel(1);
    tx.send(Msg::HandInputPermit(ticket, op, permit))
        .map_err(|_| anyhow::anyhow!("daemon unavailable"))?;
    anyhow::ensure!(result.recv_timeout(Duration::from_secs(2))?, "hand delivery refused");
    Ok(())
}

impl Daemon {
    pub(in crate::server) fn batch(&self, ticket: Ulid, operation: Uuid) -> Option<Batch> {
        let members: Vec<_> = self
            .board
            .ticket(ticket)?
            .open_hands
            .iter()
            .filter_map(|h| {
                let r = h.responses.last().filter(|r| r.operation == operation)?;
                Some((h, r))
            })
            .collect();
        let (_, first) = members.iter().min_by_key(|(_, r)| r.position)?;
        // Proposal questions are singletons. Resolve the body on the holder
        // for both the actual submission and its exact delivery evidence.
        let words = match members.as_slice() {
            [(h, r)] if mesimon_core::person_hand::is_change(h) && r.kind == "clarify" => {
                let p = self.question_body(ticket, h).ok()?;
                mesimon_core::person_hand::compose_with_proposal(h, r, Some(&p))
            }
            _ => mesimon_core::person_hand::compose_batch(members.iter().copied()),
        };
        Some(Batch {
            ticket,
            operation,
            dest: first.recipient.clone()?,
            redirected: members.iter().any(|(h, r)| h.redirected(r)),
            pane: first.pane.clone(),
            origin: first.paired.clone(),
            assistant: first.assistant.clone(),
            // Headers must not hide provider commands queued by older writers.
            unsafe_input: members.iter().any(|(_, r)| super::answers::command_input(&r.text)),
            words,
        })
    }

    /// The batch's hands at `from` move to `to`.
    fn set_batch(
        &mut self,
        b: &Batch,
        from: HandStatus,
        to: HandStatus,
        frame: Option<&str>,
    ) -> bool {
        self.move_batch(b, from, Some(to), frame)
    }

    /// The asker has the batch's words: a question back now waits on its
    /// agent, any other answer is delivered.
    fn batch_received(&mut self, b: &Batch) -> bool {
        self.move_batch(b, HandStatus::Sending, None, None)
    }

    /// `to` is the status to store, `None` for received (`batch_received`).
    fn move_batch(
        &mut self,
        b: &Batch,
        from: HandStatus,
        to: Option<HandStatus>,
        frame: Option<&str>,
    ) -> bool {
        // An assistant's answer never waits on the hand (T-2066): where the
        // person's would go back to `queued` or wait for its asker, the
        // assistant's comes off the hand and waits in its own record.
        if b.assistant.is_some()
            && matches!(to, Some(HandStatus::Queued | HandStatus::AskerUnavailable))
            && to.as_ref() != Some(&from)
        {
            return self.assistant_unlay(b, from, None);
        }
        let Some(t) = self.board.ticket(b.ticket) else { return false };
        let mut hands = t.person_hands();
        let mut changed = false;
        let mut expired_frame = None;
        for h in &mut hands.open_hands {
            if h.status != from {
                continue;
            }
            let Some(r) = h.details.responses.last_mut().filter(|r| r.operation == b.operation)
            else {
                continue;
            };
            if from == HandStatus::Sending
                && matches!(to, Some(HandStatus::Queued | HandStatus::DeliveryUnknown))
            {
                expired_frame.clone_from(&r.frame);
                if to == Some(HandStatus::Queued) {
                    r.frame = None;
                    r.pane = None;
                    r.sent_ms = None;
                    r.wire_key = None;
                }
            }
            if let Some(fid) = frame {
                r.frame = Some(fid.into());
            }
            h.details.status = match &to {
                Some(status) => status.clone(),
                None if r.kind == "clarify" => HandStatus::Waiting,
                None => HandStatus::Delivered,
            };
            changed = true;
        }
        // The agent has the answer: the ask is done (T-1661).
        hands.close_answered(now_ms());
        let saved = changed && self.save_person_hands(b.ticket, hands).is_ok();
        if let Some(id) = expired_frame {
            self.mod_unqueue(b.dest.session, &id);
        }
        if saved && from == HandStatus::Sending && to != Some(HandStatus::Sending) {
            self.journal.line(&format!(
                "hand {} delivery {:?}",
                b.operation,
                to.as_ref().unwrap_or(&HandStatus::Delivered)
            ));
            self.awaiting_hand_input.remove(&b.operation);
            if to.is_some() {
                self.hand_prompts.retain(|p| {
                    p.batch.operation != b.operation
                        || (to == Some(HandStatus::DeliveryUnknown) && p.pasted.is_some())
                });
            }
        }
        // The assistant's own record follows the hand (T-2066).
        if let Some(by) = b.assistant.as_ref().filter(|_| saved) {
            match to {
                None => {
                    self.assistant_hand_move(by, AssistantMove::Delivered);
                    self.assistant_hand_delivered(b, by);
                }
                Some(HandStatus::DeliveryUnknown) => {
                    self.assistant_hand_move(by, AssistantMove::Unknown);
                    // Where what it was taken under has ended, the hand is
                    // the person's again at once.
                    self.assistant_hands_release();
                }
                _ => {}
            }
        }
        saved
    }

    /// The crown's session has an answer an assistant passed on: the
    /// crown's own card says whose words they were.
    fn assistant_hand_delivered(&mut self, b: &Batch, by: &AssistantHandOrigin) {
        use mesimon_core::crownact::ASSISTANT_ANSWERED_HAND;
        if !self.board.is_crowned(b.ticket) {
            return;
        }
        let extra = ActExtra {
            detail: assistant_name(by).into(),
            words: Some(mesimon_core::crownact::words_key(&b.words)),
            ..ActExtra::default()
        };
        self.record_crown_act(b.ticket, b.ticket, ASSISTANT_ANSWERED_HAND, now_ms(), extra);
    }

    /// An assistant's response comes off its hand (T-2066): nothing of it
    /// was handed over, or the person's resend of it is taken back. A fresh
    /// answer leaves the hand open again at a new revision and waits in its
    /// own record, or with `end` is over; a resent one leaves the hand at
    /// the unknown delivery it was resent from.
    fn assistant_unlay(&mut self, b: &Batch, from: HandStatus, end: Option<&str>) -> bool {
        let Some(by) = b.assistant.clone() else { return false };
        let Some(t) = self.board.ticket(b.ticket) else { return false };
        let mut hands = t.person_hands();
        let Some(h) = hands.open_hands.iter_mut().find(|h| {
            h.status == from && h.responses.last().is_some_and(|r| r.operation == b.operation)
        }) else {
            return false;
        };
        let frame = h.responses.last().and_then(|r| r.frame.clone());
        let resend = matches!(h.responses.as_slice(), [.., previous, attempt]
            if previous.revision == attempt.revision && previous.assistant.is_some());
        h.details.responses.pop();
        h.details.revision += 1;
        let revision = h.details.revision;
        if let Some(op) = h.details.operations.iter_mut().find(|o| o.operation == b.operation) {
            op.receipt.status = "not_sent".into();
            op.receipt.revision = revision;
        }
        h.details.status = if resend { HandStatus::DeliveryUnknown } else { HandStatus::Open };
        if self.save_person_hands(b.ticket, hands).is_err() {
            return false;
        }
        if let Some(frame) = frame {
            self.mod_unqueue(b.dest.session, &frame);
        }
        self.awaiting_hand_input.remove(&b.operation);
        self.hand_prompts.retain(|p| p.batch.operation != b.operation);
        self.answer_attempts.remove(&b.operation);
        // No turn of the crown's is this assistant's now.
        let words = mesimon_core::crownact::words_key(&b.words);
        if self.crown_cause_owed.as_ref().is_some_and(|(key, _)| *key == words) {
            self.crown_cause_owed = None;
        }
        let to = match (resend, end) {
            (true, _) => AssistantMove::Unknown,
            (false, Some(why)) => AssistantMove::End(why.into()),
            (false, None) => AssistantMove::Wait(revision),
        };
        self.assistant_hand_move(&by, to);
        if resend {
            self.assistant_hands_release();
        }
        true
    }

    pub(in crate::server) fn recover_answers(&mut self) {
        self.recover_partial_questions();
        // An ask a build before T-1661 left open at `delivered` closes now.
        let stuck: Vec<Ulid> = self
            .board
            .tickets
            .iter()
            .filter(|t| t.person_hands().close_answered(0))
            .map(|t| t.id)
            .collect();
        for t in stuck {
            let mut hands =
                self.board.ticket(t).expect("ticket collected from the board").person_hands();
            hands.close_answered(now_ms());
            if let Err(e) = self.save_person_hands(t, hands) {
                self.journal.line(&format!("answered asks not closed: {e}"));
            }
        }
        for (t, op, _) in self.answer_operations(HandStatus::Sending) {
            if let Some(b) = self.batch(t, op) {
                if self.batch_authority(&b) != HandAuthority::Elsewhere {
                    self.set_batch(&b, HandStatus::Sending, HandStatus::DeliveryUnknown, None);
                }
            }
        }
    }

    /// Whether the batch's hands still stand at `status`.
    fn batch_at(&self, ticket: Ulid, op: Uuid, status: HandStatus) -> bool {
        self.board.ticket(ticket).is_some_and(|t| {
            t.open_hands.iter().any(|h| {
                h.status == status && h.responses.last().is_some_and(|r| r.operation == op)
            })
        })
    }

    /// The batch a parked Codex answer owes `id`, if any.
    fn owed_hand_op(&self, id: Uuid) -> Option<Uuid> {
        self.owed.get(&id)?.hand_answer.as_ref().map(|(op, _)| *op)
    }

    fn answer_operations(&self, status: HandStatus) -> Vec<(Ulid, Uuid, u64)> {
        let mut ops = Vec::new();
        for t in &self.board.tickets {
            for h in &t.open_hands {
                if h.status != status {
                    continue;
                }
                if let Some(r) = h.responses.last().filter(|r| r.position == 0) {
                    ops.push((t.id, r.operation, r.queued_ms));
                }
            }
        }
        ops.sort_by_key(|(_, _, ms)| *ms);
        ops
    }

    fn batch_authority(&self, b: &Batch) -> HandAuthority {
        // An assistant's words go on only while its answer stands (T-2066);
        // where a phone sent them again, the phone's grant as well.
        if let Some(by) = &b.assistant {
            if self.assistant_hand_authority(by) != HandAuthority::Allowed {
                return HandAuthority::Revoked;
            }
        }
        b.origin
            .as_ref()
            .map_or(HandAuthority::Allowed, |origin| self.paired_hand_authority(b.ticket, origin))
    }

    /// Whether a queued batch may go from here now. A revoked one is given
    /// back to the person (`revoke_hand_answer`); a held one, or another
    /// computer's, waits.
    fn queued_batch_allowed(&mut self, b: &Batch) -> bool {
        match self.batch_authority(b) {
            HandAuthority::Allowed => true,
            HandAuthority::Revoked => {
                self.revoke_hand_answer(b, HandStatus::Queued);
                false
            }
            HandAuthority::Held | HandAuthority::Elsewhere => false,
        }
    }

    // Restore a queued, revoked decision to the person. Keep the old operation
    // as a terminal receipt so a replay can never queue its words again.
    fn revoke_hand_answer(&mut self, b: &Batch, from: HandStatus) {
        // An assistant's answer that ended comes off the hand whole
        // (T-2066): the hand is the person's again, and shows no agent the
        // words.
        if b.assistant.is_some() {
            self.assistant_unlay(b, from, Some(""));
            return;
        }
        let Some(t) = self.board.ticket(b.ticket) else { return };
        let mut hands = t.person_hands();
        let Some(h) = hands.open_hands.iter_mut().find(|h| {
            h.status == from && h.responses.last().is_some_and(|r| r.operation == b.operation)
        }) else {
            return;
        };
        // A fresh answer consumes a revision. Only a confirmed resend copies
        // the previous response at that same revision (resend_hand_operation).
        let resend = matches!(h.responses.as_slice(), [.., previous, attempt]
            if previous.revision == attempt.revision);
        let rev_now = h.revision;
        if let Some(op) = h.details.operations.iter_mut().find(|o| o.operation == b.operation) {
            op.receipt.status = "not_sent".into();
            op.receipt.revision = rev_now;
        }
        if crate::server::proposals::live(h) {
            crate::server::proposals::cancel_question(h);
        } else {
            h.details.status = if resend {
                // Keep the revoked operation's terminal receipt. The previous
                // response is again the one whose delivery needs confirmation.
                h.details.responses.pop();
                HandStatus::DeliveryUnknown
            } else if mesimon_core::person_hand::is_change(h) {
                // A proposal whose setup writes or rejection already committed on
                // the writer never reopens when a browser grant is later revoked.
                HandStatus::NotSent
            } else {
                HandStatus::Open
            };
        }
        h.details.revision += 1;
        if self.save_person_hands(b.ticket, hands).is_ok() {
            self.awaiting_hand_input.remove(&b.operation);
            self.hand_prompts.retain(|p| p.batch.operation != b.operation);
        }
    }
    fn answer_in_window(&self, op: Uuid) -> bool {
        self.answer_attempts.get(&op).is_some_and(|when| when.elapsed() < ANSWER_WINDOW)
    }

    pub(in crate::server) fn hand_input_allowed(&self, ticket: Ulid, op: Uuid) -> bool {
        let Some(b) = self.batch(ticket, op) else { return false };
        if self.pane_waits_on_you(b.dest.session)
            || !self.answer_in_window(op)
            || self.control_dialog_request(b.dest.session).is_some()
            || self.fill_pending(b.dest.session)
        {
            return false;
        }
        self.batch_at(ticket, op, HandStatus::Sending)
            && self.asker_available(&b)
            && self.board.session(b.dest.session).is_some_and(|s| s.pane_key == b.pane)
            && self.batch_authority(&b) == HandAuthority::Allowed
    }

    pub(in crate::server) fn paired_owed_hand(&self, session: Uuid) -> Option<(Ulid, Uuid)> {
        let owed = self.owed.get(&session)?;
        let (op, _) = owed.hand_answer.as_ref()?;
        let paired = self
            .board
            .ticket(owed.ticket)?
            .open_hands
            .iter()
            .filter_map(|h| h.responses.last())
            // A phone's words and an assistant's (T-2066) are both asked
            // for once more where they leave this Mac.
            .any(|r| r.operation == *op && (r.paired.is_some() || r.assistant.is_some()));
        paired.then_some((owed.ticket, *op))
    }

    pub(in crate::server) fn permit_hand_input(&mut self, ticket: Ulid, op: Uuid) -> bool {
        if !self.hand_input_allowed(ticket, op) {
            return false;
        }
        self.awaiting_hand_input.remove(&op);
        true
    }

    fn asker_available(&self, b: &Batch) -> bool {
        self.asker_seated(b)
            && self.board.session(b.dest.session).is_some_and(|s| s.state.has_pane())
    }

    fn asker_seated(&self, b: &Batch) -> bool {
        (!b.redirected || self.board.is_crowned(b.ticket))
            // A redirected reply is the crown's, its ticket's primary. Any
            // other is the asker's own, a helper as well as the primary.
            && (!b.redirected
                || self.board.live_agent(b.ticket).is_some_and(|s| s.id == b.dest.session))
            && self.board.session(b.dest.session).is_some_and(|s| {
                s.ticket == b.ticket
                    && s.state.is_live()
                    && !s.observe_only()
                    && ((b.origin.is_none() && b.assistant.is_none()) || s.holds_agent_seat())
            })
            && self.hand_recipient(b.dest.session).as_ref() == Some(&b.dest)
    }

    /// The worker can outlive its receipt or timeout. Conversely, a successful
    /// worker can finish before the provider confirms the words it received.
    pub(in crate::server) fn hand_input_reserved(&self, id: Uuid) -> bool {
        self.hand_workers.contains_key(&id)
            || self.board.session(id).and_then(|s| self.board.ticket(s.ticket)).is_some_and(|t| {
                t.open_hands.iter().any(|h| {
                    h.status == HandStatus::Sending
                        && h.responses.last().is_some_and(|r| {
                            r.recipient.as_ref().is_some_and(|dest| dest.session == id)
                                && self.answer_attempts.contains_key(&r.operation)
                        })
                })
            })
    }

    /// The asker is inside a turn that reads typed words at its next step
    /// (T-2076): a Claude seat the board reads running, at no dialog or
    /// question, whose Enter would answer it. Claude Code queues an Enter
    /// there and fires the prompt's hook at once, on the hook set and under
    /// a mod alike; on the native road the queue's own record is the receipt
    /// (`answer_enqueued`, T-2080). A Stop held for async hooks reads running
    /// too, its agent at the composer, and takes the same keys. Codex and agy
    /// give words into a running turn no receipt of their own, and take an
    /// answer at their idle as before.
    pub(in crate::server) fn answer_goes_mid_turn(&self, id: Uuid) -> bool {
        self.board
            .session(id)
            .is_some_and(|s| s.kind == SessionKind::Claude && s.state == SessionState::Running)
            && !self.pane_waits_on_you(id)
    }

    /// An answer for this seat goes down its mod's `submit`: only at a seat
    /// that takes words as a turn of its own. Into a running turn the
    /// engine holds a `submit` to that turn's end (T-934), past the
    /// answer's window, so there it goes by the pane (T-2076).
    pub(in crate::server) fn answers_by_submit(&self, id: Uuid) -> bool {
        self.submits_here(id) && !self.answer_goes_mid_turn(id)
    }

    /// The asker takes these words now, by the wider test a queued ask and
    /// the crown's wake read (`session_takes_words`, T-599): idle at its
    /// composer while background tasks run counts (T-1659), a limit does
    /// not, and the mod's bridge is waited for. Or it is inside a turn that
    /// reads them at its next step (`answer_goes_mid_turn`, T-2076): an
    /// answer waited for an idle a busy seat never gave, behind words that
    /// went into the turn. An ask queued for that seat's idle is no claim
    /// on a composer mid-turn, and the answer does not wait behind it.
    fn ready_for_answer(&self, b: &Batch) -> bool {
        let id = b.dest.session;
        let mid_turn = self.answer_goes_mid_turn(id);
        self.asker_available(b)
            && !self.hand_input_reserved(id)
            && !(self.wake_sample == Some(id) && !self.crown_wakes.is_empty())
            && !self.crown_review_pending(id)
            && (mid_turn || self.session_takes_words(id))
            && !self.owed.contains_key(&id)
            && self.board.session(id).is_some_and(|s| {
                !s.pending_submit
                    && !s.pending_prefill
                    && !s.codex_plan_owed
                    && !s.observation_hold
                    && s.agy_review_count == 0
                    && s.agy_parked_review.is_none()
                    && !s.agy_starting()
                    && !s.on_agy_sign_in()
            })
            && (mid_turn
                || self
                    .queued
                    .iter()
                    .find(|q| q.key() == self.seat_key_of(id, b.ticket))
                    .is_none_or(|head| {
                        (head.by.is_some() || head.from_board.is_some()) && head.held_for_person()
                    }))
            && self.control_dialog_request(id).is_none()
    }

    /// The answers a person gave this seat's hands that it does not have
    /// yet (T-2076): queued or going in. Counted with the seat's waiting
    /// words wherever the board says how many wait.
    pub(in crate::server) fn answers_waiting(&self, seat: SeatKey) -> usize {
        self.board.ticket(seat.ticket).map_or(0, |t| {
            t.open_hands
                .iter()
                .filter(|h| matches!(h.status, HandStatus::Queued | HandStatus::Sending))
                .filter_map(|h| h.responses.last()?.recipient.as_ref())
                .filter(|to| self.seat_on(seat.ticket, to.session) == Some(seat))
                .count()
        })
    }

    pub(in crate::server) fn drain_hand_answers(&mut self) {
        if self.shutting_down {
            return;
        }
        self.hand_prompts.retain(|p| {
            p.sent.elapsed() < if p.pasted.is_some() { ANSWER_WINDOW * 2 } else { ANSWER_WINDOW }
                && self
                    .board
                    .session(p.batch.dest.session)
                    .is_some_and(|s| s.pane_key == p.batch.pane)
        });
        let mut occupied = std::collections::HashSet::new();
        for (t, op, _) in self.answer_operations(HandStatus::Sending) {
            let Some(b) = self.batch(t, op) else { continue };
            let expired = !self.answer_in_window(op);
            let authority = self.batch_authority(&b);
            if matches!(authority, HandAuthority::Elsewhere | HandAuthority::Held) {
                // A held remote operation keeps its durable status. Once the
                // permit expires it can no longer send on this host.
                if expired {
                    self.answer_attempts.remove(&op);
                }
                if authority == HandAuthority::Held {
                    occupied.insert(b.dest.session);
                }
                continue;
            }
            let frame = self
                .board
                .ticket(t)
                .and_then(|t| {
                    t.open_hands
                        .iter()
                        .filter_map(|h| h.responses.last())
                        .find(|r| r.operation == op)
                })
                .and_then(|r| r.frame.clone());
            if authority == HandAuthority::Revoked {
                if let Some(frame) = frame {
                    self.mod_unqueue(b.dest.session, &frame);
                }
                self.cancel_codex_answer(&b);
                if self.awaiting_hand_input.contains(&op) {
                    self.revoke_hand_answer(&b, HandStatus::Sending);
                } else {
                    self.set_batch(&b, HandStatus::Sending, HandStatus::DeliveryUnknown, None);
                }
                self.answer_attempts.remove(&op);
                continue;
            }
            // A `submit` its bridge has not taken, at a seat that began a
            // turn since (T-2076): the engine would hold it to that turn's
            // end. It is taken back whole and goes by the pane below.
            if frame.is_some_and(|f| !self.mod_frame_handed(b.dest.session, &f))
                && self.answer_goes_mid_turn(b.dest.session)
                && self.set_batch(&b, HandStatus::Sending, HandStatus::Queued, None)
            {
                self.answer_attempts.remove(&op);
                continue;
            }
            if expired
                || !self.asker_available(&b)
                || self.board.session(b.dest.session).is_some_and(|s| s.pane_key != b.pane)
            {
                self.cancel_codex_answer(&b);
                self.set_batch(&b, HandStatus::Sending, HandStatus::DeliveryUnknown, None);
                self.answer_attempts.remove(&op);
            } else {
                occupied.insert(b.dest.session);
            }
        }
        for (t, op, _) in self.answer_operations(HandStatus::Queued) {
            let Some(b) = self.batch(t, op) else { continue };
            // It goes when the ticket's merge is over, behind its notice.
            if self.merging(t) || !self.queued_batch_allowed(&b) {
                continue;
            }
            // The asker runs on another of the person's computers (T-1612
            // D2): the answer is that computer's to deliver.
            if self.board.session(b.dest.session).is_none() && self.seat_remote_owner(t).is_some() {
                continue;
            }
            if !self.asker_seated(&b) {
                self.set_batch(&b, HandStatus::Queued, HandStatus::AskerUnavailable, None);
                continue;
            }
            if !occupied.insert(b.dest.session) {
                continue;
            }
            if !self.ready_for_answer(&b) {
                if self.wake_for_answer(b.dest.session).is_err() {
                    self.set_batch(&b, HandStatus::Queued, HandStatus::AskerUnavailable, None);
                }
                continue;
            }
            // Words start a turn there (T-2033).
            if self.waits_for_root(b.dest.session) {
                continue;
            }
            if b.unsafe_input || super::answers::command_input(&b.words) {
                self.set_batch(&b, HandStatus::Queued, HandStatus::UnsafeInput, None);
                continue;
            }
            self.probe_answer(b);
        }
        self.drain_assistant_answers(&mut occupied);
    }

    /// The batch an assistant's waiting answer would be, were it laid on
    /// its hand now: `None` where the hand is not open at the revision the
    /// answer stands on, or its asker cannot be addressed.
    fn assistant_batch(&self, lay: &AssistantLay) -> Option<Batch> {
        let t = self.board.ticket(lay.ticket)?;
        let h = t.open_hands.iter().find(|h| {
            h.id == lay.hand
                && h.revision == lay.revision
                && h.status == HandStatus::Open
                && mesimon_core::person_hand::is_author(&h.by, lay.session)
        })?;
        let dest = self.answer_recipient(lay.ticket, h, false)?;
        let r = lay.response(dest.clone(), 0);
        Some(Batch {
            ticket: lay.ticket,
            operation: lay.operation,
            redirected: h.redirected(&r),
            words: mesimon_core::person_hand::compose_batch([(h, &r)]),
            unsafe_input: super::answers::command_input(&r.text),
            dest,
            pane: None,
            origin: None,
            assistant: Some(lay.origin.clone()),
        })
    }

    /// The answers assistants gave the crown's hands, each still off its
    /// hand (T-2066): everything one was taken under is read again, and
    /// where the crown's session takes words now it is probed, as a
    /// person's queued answer is. The hand stays open until the probe's
    /// answer lays it (`answer_probed`).
    fn drain_assistant_answers(&mut self, occupied: &mut std::collections::HashSet<Uuid>) {
        for lay in self.assistant_lays() {
            if let Some(why) = self.assistant_lay_refusal(&lay.origin, false) {
                self.assistant_lay_end(&lay.origin, why);
                continue;
            }
            if let Some(why) = self.assistant_lay_stale(&lay) {
                self.assistant_lay_end(&lay.origin, why);
                continue;
            }
            if self.merging(lay.ticket) {
                continue;
            }
            // Its agent sleeps or has exited: woken once, as the
            // assistant's own start.
            if self.board.session(lay.session).is_none_or(|s| !s.state.has_pane()) {
                self.assistant_hand_wake(&lay);
                continue;
            }
            let Some(b) = self.assistant_batch(&lay) else { continue };
            if !self.asker_seated(&b) || !occupied.insert(b.dest.session) {
                continue;
            }
            if !self.ready_for_answer(&b) || self.waits_for_root(b.dest.session) {
                continue;
            }
            if b.unsafe_input || super::answers::command_input(&b.words) {
                self.assistant_lay_end(&lay.origin, "the words would run a command");
                continue;
            }
            self.probe_answer(b);
        }
    }

    /// The crown's session reported `words` as its prompt, and they are an
    /// assistant's answer whose delivery was unknown: it is delivered.
    pub(in crate::server) fn assistant_unknown_heard(&mut self, lay: &AssistantLay, words: &str) {
        let Some(b) = self.batch(lay.ticket, lay.operation) else { return };
        let heard = mesimon_core::crownact::words_key(words);
        let pasted = pasted_content(words).map(mesimon_core::crownact::words_key);
        let key = mesimon_core::crownact::words_key(&b.words);
        if b.dest.session != lay.session
            || (heard != key && pasted != Some(key))
            || !self.batch_at(lay.ticket, lay.operation, HandStatus::DeliveryUnknown)
        {
            return;
        }
        self.move_batch(&b, HandStatus::DeliveryUnknown, None, None);
    }

    /// Nothing of operation `op` is this Mac's to send, permit or wait
    /// for any longer.
    pub(in crate::server) fn forget_hand_delivery(&mut self, op: Uuid) {
        self.awaiting_hand_input.remove(&op);
        self.hand_prompts.retain(|p| p.batch.operation != op);
        self.answer_attempts.remove(&op);
    }

    fn probe_answer(&mut self, b: Batch) {
        let rec = self.board.session(b.dest.session).expect("ready answer has a session");
        let sid = rec.sid16();
        let key = rec.pane_key.clone();
        let kind = rec.kind;
        let crown = (kind == SessionKind::Agy
            && self.board.crown_holder().is_some_and(|t| t.id == b.ticket))
        .then(|| rec.clone());
        let native = self.answers_by_submit(rec.id);
        let tx = self.tx.clone();
        let backend = self.backend.clone();
        self.hand_workers.insert(b.dest.session, HandWorker::Probe(b.operation));
        answer_worker(tx, Msg::AnswerProbed(b.clone(), key.clone(), Probe::Busy), move || {
            let result = if native {
                Probe::Native
            } else {
                let pane = steer::target(&backend, &sid, key.as_deref()).ok();
                match pane {
                    Some(pane) if backend.has_clients(&format!("={sid}")).ok() == Some(false) => {
                        match backend.capture_input_screen(&pane) {
                            Ok(s)
                                if crown.is_some()
                                    && crate::plan_dialog::survey_on_screen(
                                        &s.lines.join("\n"),
                                    ) =>
                            {
                                Probe::Survey
                            }
                            Ok(s)
                                if answer_box_empty(kind, &s)
                                    && !crown.as_ref().is_some_and(|r| {
                                        crate::agents::agy::artifacts::holds_input(r, &s)
                                    }) =>
                            {
                                Probe::Pane(pane)
                            }
                            _ => Probe::Busy,
                        }
                    }
                    _ => Probe::Busy,
                }
            };
            Msg::AnswerProbed(b, key, result)
        });
    }

    pub(in crate::server) fn finish_answer_probe(
        &mut self,
        b: Batch,
        key: Option<String>,
        probe: Probe,
    ) {
        let id = b.dest.session;
        if self.hand_workers.get(&id) != Some(&HandWorker::Probe(b.operation)) {
            return;
        }
        self.hand_workers.remove(&id);
        if self.shutting_down {
            return;
        }
        // A bridge can appear, refuse Submit or be interrupted while probing,
        // and a turn can begin or end.
        if matches!(probe, Probe::Native) == self.answers_by_submit(id) {
            self.answer_probed(b, key, probe);
        }
        if !self.crown_wakes.is_empty() && !self.hand_input_reserved(id) {
            self.drain_crown_wakes(None);
        }
    }

    pub(in crate::server) fn answer_probed(
        &mut self,
        mut b: Batch,
        key: Option<String>,
        probe: Probe,
    ) {
        let id = b.dest.session;
        // An assistant's answer is still off its hand (T-2066): everything
        // it was taken under and the hand itself are read again, and it is
        // laid below in the same save that sends it.
        let laying = match b.assistant.as_ref().map(|by| self.assistant_lay(by)) {
            Some(Ok(Some(lay))) => Some(lay),
            Some(Err(why)) => {
                let by = b.assistant.clone().expect("matched above");
                self.assistant_lay_end(&by, why);
                return;
            }
            Some(Ok(None)) | None => None,
        };
        if let Some(lay) = &laying {
            let fresh = self.assistant_batch(lay);
            if fresh.is_none_or(|f| f.words != b.words || f.dest != b.dest) {
                return;
            }
        } else {
            if !self.batch_at(b.ticket, b.operation, HandStatus::Queued) {
                return;
            }
            if !self.queued_batch_allowed(&b) {
                return;
            }
        }
        if !self.ready_for_answer(&b) || self.board.session(id).is_none_or(|s| s.pane_key != key) {
            return;
        }
        match probe {
            Probe::Busy => return,
            Probe::Survey => {
                if self.board.crown_holder().is_some_and(|t| t.id == b.ticket) {
                    self.skip_agy_survey(id);
                }
                return;
            }
            Probe::Pane(_) => self.agy_survey_gone(id),
            _ => {}
        }
        let mut hands =
            self.board.ticket(b.ticket).expect("ready answer has a ticket").person_hands();
        // One message has one dispatch time. delivered_to sorts by that
        // time before position, even when the clock ticks between members.
        let sent_ms = now_ms();
        let wire_key = mesimon_core::crownact::words_key(&b.words);
        let mut count = 0;
        if let Some(lay) = &laying {
            let Some(h) = hands.open_hands.iter_mut().find(|h| {
                h.id == lay.hand && h.revision == lay.revision && h.status == HandStatus::Open
            }) else {
                return;
            };
            h.details.responses.push(lay.response(b.dest.clone(), sent_ms));
            h.details.operations.push(HandOperation {
                operation: lay.operation,
                request: assistant_request(&lay.origin, &lay.hand),
                receipt: HandReceipt {
                    status: "queued".into(),
                    route: "person".into(),
                    ..Default::default()
                },
            });
            h.details.revision += 1;
            h.details.status = HandStatus::Queued;
            // Going in from here: said in its own record before the hand's,
            // so a stop in between leaves an answer that is over, never a
            // response no record stands behind.
            self.assistant_hand_move(&lay.origin, AssistantMove::Fly);
        }
        for h in &mut hands.open_hands {
            if h.status != HandStatus::Queued {
                continue;
            }
            let Some(r) = h.details.responses.last_mut().filter(|r| r.operation == b.operation)
            else {
                continue;
            };
            r.pane = key.clone();
            r.wire_key = Some(wire_key);
            r.sent_ms = Some(sent_ms);
            h.details.status = HandStatus::Sending;
            count += 1;
        }
        if count == 0 || self.save_person_hands(b.ticket, hands).is_err() {
            if let Some(lay) = &laying {
                self.assistant_hand_move(&lay.origin, AssistantMove::Wait(lay.revision));
            }
            return;
        }
        let sent = Instant::now();
        self.answer_attempts.insert(b.operation, sent);
        b.pane.clone_from(&key);
        if b.origin.is_some() || b.assistant.is_some() {
            self.awaiting_hand_input.insert(b.operation);
        }
        // The turn these words begin on the crown is the assistant's
        // passing on, never read as the person's own typing (T-2066).
        if let Some(by) = b.assistant.as_ref().filter(|_| self.board.is_crowned(b.ticket)) {
            let cause = mesimon_core::crownact::Cause::Assistant {
                assistant: assistant_name(by).into(),
                hand: true,
            };
            self.crown_cause_owed = Some((wire_key, cause));
        }
        let rec = self.board.session(id).expect("probed session matched its pane");
        if matches!(probe, Probe::Native) {
            let guard = Some((b.ticket, b.operation));
            let frame =
                self.mod_enqueue_guarded(id, ModCommand::Submit { text: b.words.clone() }, guard);
            if !self.set_batch(&b, HandStatus::Sending, HandStatus::Sending, Some(&frame)) {
                self.mod_unqueue(id, &frame);
            } else {
                self.hand_prompts.push(HandPrompt {
                    pasted: None,
                    batch: b,
                    sent,
                    frame: Some(frame),
                    awaited: Arc::default(),
                });
            }
        } else if rec.kind == SessionKind::Codex {
            let Probe::Pane(pane) = probe else { unreachable!() };
            if self.codex_park(id, b.ticket, &b.words, Ack::HAND_ANSWER, false).is_ok() {
                self.owed.get_mut(&id).expect("parked Codex words").hand_answer =
                    Some((b.operation, pane));
            } else {
                self.set_batch(&b, HandStatus::Sending, HandStatus::DeliveryUnknown, None);
            }
        } else if let Probe::Pane(_) = probe {
            let backend = self.backend.clone();
            let tx = self.tx.clone();
            let target = submission::Target::new(rec);
            self.hand_prompts.retain(|p| p.batch.dest.session != id || p.pasted.is_none());
            let prompt = HandPrompt {
                pasted: None,
                batch: b.clone(),
                sent,
                frame: None,
                awaited: Arc::default(),
            };
            let receipt = Arc::downgrade(&prompt.awaited);
            // The native road says nothing of words a running turn takes
            // (T-2077): there the transcript's queue is their receipt. The
            // other roads' hook is, and is never read ahead of.
            let native = rec
                .native
                .then(|| (rec.transcript_path.clone(), rec.claude_session_id.unwrap_or(rec.id)));
            self.hand_prompts.push(prompt);
            self.supersede_claude_command(id);
            self.hand_workers.insert(id, HandWorker::Paste(b.operation));
            answer_worker(tx.clone(), Msg::AnswerPasted(b.clone(), false), move || {
                // Opened before the words go in.
                let queue = native.and_then(|(path, identity)| {
                    path.map(Into::into)
                        .or_else(|| crate::agents::claude::locate_transcript(identity))
                        .map(crate::agents::claude::tail::Enqueued::from_end)
                });
                let permit = || key_permit(&tx, b.ticket, b.operation);
                let result = target.paste(&backend, &b.words, permit).and_then(|()| {
                    let op = b.operation;
                    let pasted = target.clone();
                    let _ = tx.send(Msg::Submission(Box::new(move |d| {
                        d.journal.line(&format!("hand {op} pasted"));
                        if let Some(p) = d.hand_prompts.iter_mut().find(|p| p.batch.operation == op)
                        {
                            p.pasted = Some(pasted);
                        }
                    })));
                    target.submit(
                        &backend,
                        &b.words,
                        false,
                        |retry, sent| submission::record_key(&tx, id, retry, sent),
                        |retry| {
                            let op = b.operation;
                            let _ = tx.send(Msg::Submission(Box::new(move |d| {
                                d.journal.line(&format!(
                                    "hand {op} paste visible, submit retry={retry}"
                                ));
                            })));
                            permit()
                        },
                    )
                });
                if let Some(queue) = queue.filter(|_| result.is_ok()) {
                    follow_enqueue(queue, b.clone(), receipt, tx);
                }
                Msg::AnswerPasted(b, result.is_ok())
            });
        }
    }

    /// The initiating client may spend the unused recovery key. Neither a
    /// restart nor an ambiguous receipt gives it a new paste or a new budget.
    pub(in crate::server) fn retry_hand_delivery(&mut self, ticket: Ulid, op: Uuid) -> Response {
        let unavailable = || Response::Err {
            message: "Open the agent’s pane to check the message. No keys were sent.".into(),
        };
        let Some(b) = self.batch(ticket, op) else { return unavailable() };
        let id = b.dest.session;
        let Some(target) = self
            .hand_prompts
            .iter()
            .find(|p| {
                p.sent.elapsed() < ANSWER_WINDOW
                    && p.batch.operation == op
                    && p.batch.dest == b.dest
                    && p.batch.pane == b.pane
                    && p.batch.words == b.words
            })
            .and_then(|p| p.pasted.clone())
            .filter(|t| t.can_retry())
        else {
            return unavailable();
        };
        if !self.batch_at(ticket, op, HandStatus::DeliveryUnknown)
            || self.batch_authority(&b) != HandAuthority::Allowed
            || b.assistant.is_some()
            || !self.ready_for_answer(&b)
            || self.pane_of(id) != b.pane
            || !self.set_batch(&b, HandStatus::DeliveryUnknown, HandStatus::Sending, None)
        {
            return unavailable();
        }
        let sent = Instant::now();
        self.answer_attempts.insert(op, sent);
        self.hand_workers.insert(id, HandWorker::Paste(op));
        let tx = self.tx.clone();
        let tm = self.backend.clone();
        self.journal.line(&format!("hand {op} manual recovery requested"));
        answer_worker(tx.clone(), Msg::AnswerPasted(b.clone(), false), move || {
            let result = target.submit(
                &tm,
                &b.words,
                false,
                |retry, sent| submission::record_key(&tx, id, retry, sent),
                |_| key_permit(&tx, ticket, op),
            );
            Msg::AnswerPasted(b, result.is_ok())
        });
        Response::Ok
    }

    pub(in crate::server) fn answer_pasted(&mut self, b: Batch, sent: bool) {
        if self.hand_workers.get(&b.dest.session) == Some(&HandWorker::Paste(b.operation)) {
            self.hand_workers.remove(&b.dest.session);
            self.journal
                .line(&format!("hand {} submission finished, left box={sent}", b.operation));
            if self.board.crown == Some(b.ticket) {
                self.crown_hand_sample = Some((b.dest.session, self.pane_gen));
            }
            if !sent {
                self.answer_attempts.remove(&b.operation);
                self.answer_unknown(b);
            }
        }
    }

    /// Claude Code's queue has this answer (T-2080): the receipt its prompt
    /// hook is on the other roads. A running turn reads the words at its
    /// next tool step and says nothing more of them; where no step is left
    /// they begin the next turn, whose prompt frame is then this answer's
    /// and no second prompt.
    pub(in crate::server) fn answer_enqueued(&mut self, b: &Batch) {
        let id = b.dest.session;
        if self.pane_of(id) != b.pane
            || !self.asker_available(b)
            || self.awaiting_hand_input.contains(&b.operation)
        {
            return;
        }
        let Some(i) = self.hand_prompts.iter().position(|p| p.batch.operation == b.operation)
        else {
            return;
        };
        self.hand_prompts.remove(i);
        if !self.batch_at(b.ticket, b.operation, HandStatus::Sending) || !self.batch_received(b) {
            return;
        }
        self.answer_attempts.remove(&b.operation);
        // The crown's turn answers these words from here, as at the hook
        // (`crown_prompted`). An assistant's cause stays owed for the turn
        // they may still begin.
        if self.board.crown_holder().is_some_and(|t| t.id == b.ticket)
            && self.board.session(id).is_some_and(|s| s.seat_key().is_primary())
        {
            let key = mesimon_core::crownact::words_key(&b.words);
            let owed = self.crown_cause_owed.as_ref().filter(|(words, _)| *words == key);
            self.crown_cause =
                Some(owed.map_or(mesimon_core::crownact::Cause::Person, |(_, c)| c.clone()));
        }
        let words = Some(mesimon_core::text::fnv1a(b.words.bytes()));
        self.remember_board_prompt(id, Ulid::new(), words, None);
        self.journal.line(&format!("session {id}: no prompt hook; its queue took the answer"));
        self.persist_and_notify();
    }

    fn cancel_codex_answer(&mut self, b: &Batch) {
        let id = b.dest.session;
        if self.owed_hand_op(id) == Some(b.operation) {
            self.codex_input_due.remove(&id);
            self.drop_owed(id);
            if let Some(s) = self.board.sessions.iter_mut().find(|s| s.id == id) {
                crate::server::codex_input::clear_dispatch(s);
                s.codex_submit_sent = false;
                s.codex_board_submit = false;
                s.observation_hold = false;
            }
        }
    }

    /// The dispatch probe precedes Codex's paste *and* delayed Enter. Bind each
    /// of those input edges to the same durable operation and native thread.
    pub(in crate::server) fn codex_answer_dispatch_allowed(&mut self, id: Uuid) -> bool {
        let Some((ticket, op)) =
            self.owed.get(&id).and_then(|o| Some((o.ticket, o.hand_answer.as_ref()?.0)))
        else {
            return true;
        };
        let Some(b) = self.batch(ticket, op) else {
            self.codex_input_due.remove(&id);
            self.drop_owed(id);
            return false;
        };
        let authority = self.batch_authority(&b);
        if authority == HandAuthority::Held {
            return false;
        }
        if authority == HandAuthority::Revoked && self.awaiting_hand_input.contains(&op) {
            self.cancel_codex_answer(&b);
            self.revoke_hand_answer(&b, HandStatus::Sending);
            self.answer_attempts.remove(&op);
            return false;
        }
        if authority == HandAuthority::Allowed
            && self.asker_available(&b)
            && self.board.session(id).is_some_and(|s| s.pane_key == b.pane)
            && self.answer_in_window(op)
        {
            return true;
        }
        self.cancel_codex_answer(&b);
        self.set_batch(&b, HandStatus::Sending, HandStatus::DeliveryUnknown, None);
        self.answer_attempts.remove(&op);
        false
    }

    pub(in crate::server) fn fail_parked_answer(&mut self, id: Uuid) -> bool {
        let Some(op) = self.owed_hand_op(id) else { return false };
        let Some(b) = self.owed.get(&id).and_then(|o| self.batch(o.ticket, op)) else {
            return false;
        };
        self.cancel_codex_answer(&b);
        self.answer_unknown(b);
        self.answer_attempts.remove(&op);
        true
    }

    pub(in crate::server) fn answer_unknown(&mut self, b: Batch) {
        if self.awaiting_hand_input.contains(&b.operation) {
            match self.batch_authority(&b) {
                HandAuthority::Revoked => {
                    self.revoke_hand_answer(&b, HandStatus::Sending);
                    return;
                }
                HandAuthority::Held => {
                    self.set_batch(&b, HandStatus::Sending, HandStatus::Queued, None);
                    return;
                }
                HandAuthority::Allowed => {
                    let next = if self.asker_seated(&b) {
                        HandStatus::Queued
                    } else {
                        HandStatus::AskerUnavailable
                    };
                    self.set_batch(&b, HandStatus::Sending, next, None);
                    return;
                }
                HandAuthority::Elsewhere => return,
            }
        }
        self.set_batch(&b, HandStatus::Sending, HandStatus::DeliveryUnknown, None);
    }

    /// A terminal report belongs only to the active Submit in its original pane.
    /// A known refusal can retry through the normal composer and authority checks.
    pub(in crate::server) fn hand_submit_failed(
        &mut self,
        id: Uuid,
        frame: &str,
        refused: bool,
    ) -> bool {
        let Some(s) = self.board.session(id) else { return false };
        let Some(op) = self.board.ticket(s.ticket).and_then(|t| {
            t.open_hands
                .iter()
                .filter(|h| h.status == HandStatus::Sending)
                .filter_map(|h| h.responses.last())
                .find(|r| r.frame.as_deref() == Some(frame))
                .map(|r| r.operation)
        }) else {
            return false;
        };
        let Some(b) = self.batch(s.ticket, op) else { return false };
        if b.dest.session != id
            || b.pane != s.pane_key
            || !self.asker_available(&b)
            || !self.answer_attempts.contains_key(&op)
            || !self.mod_frame_handed(id, frame)
        {
            return false;
        }
        if refused {
            self.crown_submit_refused.insert(id);
        }
        let status = if refused { HandStatus::Queued } else { HandStatus::DeliveryUnknown };
        if self.set_batch(&b, HandStatus::Sending, status, None) {
            self.answer_attempts.remove(&op);
        }
        true
    }

    /// A ModSubmit report and its independent prompt hook can arrive in either order.
    /// After entered, only prompt attribution remains. The next identical manual
    /// prompt must be heard as the person's once this receipt has been consumed.
    pub(in crate::server) fn take_hand_prompt(&mut self, id: Uuid, frame: &HookFrame) -> bool {
        if frame.pane != self.pane_of(id) {
            return false;
        }
        let words = match frame.event.as_str() {
            "UserPromptSubmit" => frame.payload["prompt"].as_str(),
            crate::agents::agy::PRE_INVOCATION
                if frame.pane.is_some()
                    && frame.payload["invocationNum"].as_u64() == Some(0)
                    && crate::agents::agy::frame_conversation(frame).is_some_and(|c| {
                        self.board.session(id).and_then(|s| s.agy_conversation_id.as_deref())
                            == Some(c)
                    }) =>
            {
                frame.payload["lastUserInput"].as_str()
            }
            _ => None,
        };
        let Some(words) = words else { return false };
        let pasted =
            (self.session_kind(id) == SessionKind::Claude).then(|| pasted_content(words)).flatten();
        let Some(i) = self.hand_prompts.iter().position(|p| {
            let b = &p.batch;
            b.dest.session == id
                && b.pane == frame.pane
                && (p.sent.elapsed() < ANSWER_WINDOW
                    || (p.pasted.is_some() && p.sent.elapsed() < ANSWER_WINDOW * 2))
                && (words == b.words || pasted == Some(b.words.as_str()))
                && self.asker_available(b)
                && !self.awaiting_hand_input.contains(&b.operation)
                && p.frame.as_ref().is_none_or(|fid| self.mod_frame_handed(id, fid))
        }) else {
            return false;
        };
        let prompt = self.hand_prompts.remove(i);
        let b = prompt.batch;
        if prompt.pasted.is_some()
            && self.batch_at(b.ticket, b.operation, HandStatus::DeliveryUnknown)
        {
            self.journal.line(&format!("hand {} late receipt", b.operation));
            return self.move_batch(&b, HandStatus::DeliveryUnknown, None, None);
        }
        if self.batch_at(b.ticket, b.operation, HandStatus::Sending) && self.batch_received(&b) {
            self.answer_attempts.remove(&b.operation);
        }
        true
    }

    pub(in crate::server) fn answer_evidence(
        &mut self,
        id: Uuid,
        words: Option<&str>,
        frame: Option<&str>,
        codex: bool,
    ) {
        for (t, op, _) in self.answer_operations(HandStatus::Sending) {
            let Some(b) = self.batch(t, op) else { continue };
            if self.awaiting_hand_input.contains(&op)
                || b.dest.session != id
                || !self.asker_available(&b)
                || self.board.session(id).is_none_or(|s| s.pane_key != b.pane)
            {
                continue;
            }
            let exact = words == Some(&b.words)
                || frame.is_some_and(|fid| {
                    self.board
                        .ticket(t)
                        .expect("batch belongs to this ticket")
                        .open_hands
                        .iter()
                        .any(|h| {
                            h.responses.last().is_some_and(|r| {
                                r.operation == op && r.frame.as_deref() == Some(fid)
                            })
                        })
                });
            if exact || (codex && self.owed_hand_op(id) == Some(op)) {
                self.batch_received(&b);
                self.answer_attempts.remove(&op);
            }
        }
    }

    pub(in crate::server) fn cancel_undelivered_answers(
        &mut self,
        ticket: Ulid,
        operation: Uuid,
    ) -> Response {
        let Some(t) = self.board.ticket(ticket) else {
            return super::answers::error("ticket unavailable");
        };
        let mut hands = t.person_hands();
        let members: Vec<_> = hands
            .open_hands
            .iter()
            .enumerate()
            .filter(|(_, h)| h.responses.last().is_some_and(|r| r.operation == operation))
            .map(|(i, _)| i)
            .collect();
        if members.is_empty() {
            return if hands.open_hands.iter().any(|h| {
                h.operations
                    .iter()
                    .any(|op| op.operation == operation && op.receipt.status == "cancelled")
            }) || hands.closed_hands.iter().any(|c| {
                c.hand.status == HandStatus::Cancelled
                    && c.hand.responses.last().is_some_and(|r| r.operation == operation)
            }) {
                Response::Ok
            } else {
                super::answers::error("undelivered answers unavailable")
            };
        }
        if let [i] = members.as_slice() {
            let h = &mut hands.open_hands[*i];
            if crate::server::proposals::live(h)
                && h.responses.last().is_some_and(|r| r.kind == "clarify")
            {
                if let Some(op) = h.details.operations.iter_mut().find(|o| o.operation == operation)
                {
                    if op.receipt.status == "cancelled" {
                        return Response::Ok;
                    }
                    if h.details.status == HandStatus::AskerUnavailable {
                        h.details.revision += 1;
                        op.receipt.status = "cancelled".into();
                        op.receipt.revision = h.details.revision;
                        crate::server::proposals::cancel_question(h);
                        return match self.save_person_hands(ticket, hands) {
                            Ok(()) => Response::Ok,
                            Err(e) => super::answers::error(e),
                        };
                    }
                }
            }
        }
        // The hand rule says which undelivered words the desk cancels.
        let refused: Vec<Why> = members
            .iter()
            .filter_map(|&i| self.hand_rule(ticket, &hands.open_hands[i]).desk_refusal(Act::Cancel))
            .collect();
        if refused.iter().any(|why| *why != Why::Decided) {
            return super::answers::error("only undelivered answers can be cancelled");
        }
        if !refused.is_empty() {
            return super::answers::error(
                "dismiss the completed proposal on its originating computer",
            );
        }
        for i in members.into_iter().rev() {
            hands.open_hands[i].details.status = HandStatus::Cancelled;
            hands.close(i, "local".into(), now_ms());
        }
        match self.save_person_hands(ticket, hands) {
            Ok(()) => Response::Ok,
            Err(e) => super::answers::error(e),
        }
    }

    pub(in crate::server) fn resend_answers(
        &mut self,
        t: Ulid,
        old: Uuid,
        op: Uuid,
        accept: bool,
    ) -> Response {
        self.resend_hand_operation(
            t,
            old,
            op,
            accept,
            serde_json::json!(["resend", old, accept]).to_string(),
            None,
        )
    }

    pub(in crate::server) fn resend_hand_operation(
        &mut self,
        t: Ulid,
        old: Uuid,
        op: Uuid,
        accept: bool,
        request: String,
        origin: Option<mesimon_core::person_hand::PairedHandOrigin>,
    ) -> Response {
        let Some(ticket) = self.board.ticket(t) else { return no_such_ticket() };
        let mut hands = ticket.person_hands();
        if let Some(r) = super::answers::replay(&hands, op, &request) {
            return r;
        }
        // An assistant's answer goes again only while everything it was
        // taken under still stands (T-2066); otherwise the hand is the
        // person's to answer themselves. A daemon just started cannot say
        // which yet, and ends nothing on that.
        let assistants = hands.open_hands.iter().any(|h| {
            h.responses.last().is_some_and(|r| r.operation == old && r.assistant.is_some())
        });
        if assistants && !self.assistant_bindings_read() {
            return super::answers::error(
                "This Mac has just started and has not yet read which assistants are connected. \
                 Send it again in a moment.",
            );
        }
        let over = hands.open_hands.iter().find_map(|h| {
            let by = h.responses.last().filter(|r| r.operation == old)?.assistant.as_ref()?;
            (!self.assistant_hand_resendable(by)).then(|| assistant_name(by).to_owned())
        });
        if let Some(name) = over {
            // What it was taken under ended: the hand is given back.
            self.assistant_hands_release();
            return super::answers::error(format!(
                "{name} no longer answers the crown's hands, so its answer is not sent again; \
                 the crown may already have it. The hand is open for your own answer."
            ));
        }
        // The desk's own resend is the hand rule's to admit, in the words
        // of the checks below: those find the batch and its asker, for the
        // desk and a phone alike.
        if accept && origin.is_none() {
            let order = |why: &Why| match why {
                Why::Unsent => 0,
                Why::Moved => 1,
                Why::NoAsker => 2,
                _ => 3,
            };
            let refusal = hands
                .open_hands
                .iter()
                .filter(|h| h.responses.last().is_some_and(|r| r.operation == old))
                .filter_map(|h| self.hand_rule(t, h).desk_refusal(Act::Resend))
                .min_by_key(order);
            if let Some(why) = refusal {
                return super::answers::error(match why {
                    Why::Unsent => "previous operation unavailable",
                    Why::Moved => "resend requires the original asker or the same crown session",
                    Why::NoAsker => "resend requires duplicate confirmation and the original asker",
                    _ => "only an unknown delivery may be resent",
                });
            }
        }
        let Some(b) = self.batch(t, old) else {
            return super::answers::error("previous operation unavailable");
        };
        // The asker on another of the person's computers (T-1621 review):
        // the resend waits in the hands for that computer, as a send does.
        let remote = origin.is_none()
            && b.origin.is_none()
            && b.assistant.is_none()
            && self.seat_remote_recipient(t, b.dest.session, &b.dest.conversation).is_some();
        // Only the person's explicit resend can pick a new conversation.
        // Every member must still address the same live session.
        let mut resend = b.clone();
        if accept && !remote {
            if let Some(now) = self.hand_recipient(b.dest.session).filter(|now| now != &b.dest) {
                for h in hands
                    .open_hands
                    .iter()
                    .filter(|h| h.responses.last().is_some_and(|r| r.operation == old))
                {
                    if mesimon_core::person_hand::crown_recipient(&self.board, t, h).as_ref()
                        != Some(&now)
                    {
                        return super::answers::error(
                            "resend requires the original asker or the same crown session",
                        );
                    }
                }
                resend.dest = now;
            }
        }
        if !accept || !(self.asker_available(&resend) || remote) {
            return super::answers::error(
                "resend requires duplicate confirmation and the original asker",
            );
        }
        let receipt =
            HandReceipt { status: "queued".into(), route: "person".into(), ..Default::default() };
        // Lower may have removed any member, including the first. Keep the
        // person's order, but give the new operation its own position zero
        // for the drain and the replay receipt. Leave the old attempt intact.
        let mut members: Vec<_> = hands
            .open_hands
            .iter_mut()
            .filter_map(|h| {
                let r = h.responses.last().filter(|r| r.operation == old)?.clone();
                Some((h, r))
            })
            .collect();
        members.sort_by_key(|(_, r)| r.position);
        for (position, (h, mut r)) in members.into_iter().enumerate() {
            if h.status != HandStatus::DeliveryUnknown {
                return super::answers::error("only an unknown delivery may be resent");
            }
            r.position = position;
            if let Some(by) = &origin {
                r.paired = Some(by.clone());
            }
            r.recipient = Some(resend.dest.clone());
            r.operation = op;
            r.frame = None;
            r.pane = None;
            r.wire_key = None;
            r.sent_ms = None;
            r.queued_ms = now_ms();
            if r.position == 0 {
                h.details.operations.push(HandOperation {
                    operation: op,
                    receipt: receipt.clone(),
                    request: request.clone(),
                });
            }
            h.details.responses.push(r);
            h.details.status = HandStatus::Queued;
        }
        match self.save_person_hands(t, hands) {
            Ok(()) => {
                // Going in again, as the assistant's still.
                if let Some(by) = &b.assistant {
                    self.assistant_hand_move(by, AssistantMove::Fly);
                }
                Response::HandReceipt { receipt }
            }
            Err(e) => super::answers::error(e),
        }
    }
}
/// The record an assistant's answer leaves on its hand: what the hand
/// rule reads as an answer to that hand alone (`sole_open_answer`).
pub(in crate::server) fn assistant_request(by: &AssistantHandOrigin, hand: &str) -> String {
    serde_json::json!([
        mesimon_core::person_hand::rule::ASSISTANT_HAND,
        by.grant,
        by.operation,
        { "id": hand }
    ])
    .to_string()
}

/// The assistant an answer came through, as a sentence names it.
pub(in crate::server) fn assistant_name(by: &AssistantHandOrigin) -> &str {
    let name = by.name.trim();
    if name.is_empty() {
        "an assistant"
    } else {
        name
    }
}

pub(in crate::server) enum Probe {
    Survey,
    Busy,
    Native,
    Pane(String),
}

pub(in crate::server) fn answer_box_empty(
    kind: SessionKind,
    screen: &mesimon_backend_tmux::InputScreen,
) -> bool {
    match kind {
        SessionKind::Codex => {
            crate::agents::codex::input_ready(screen)
                && screen.cursor.is_some_and(|(x, y)| {
                    x == 2
                        && screen.lines.get(y).is_some_and(|row| {
                            matches!(row.trim_end(), "›" | "› Ask Codex to do anything")
                        })
                        && !screen.lines.get(y + 1).is_some_and(|r| r.starts_with("  "))
                })
        }
        // agy's idle box, as the reply road reads it (`steer.rs`).
        SessionKind::Agy => {
            use crate::agents::claude::composer;
            composer::empty_agy_input(screen)
                && composer::agy_composer_bounds(screen)
                    .is_some_and(|(top, bottom)| bottom == top + 2)
        }
        _ => {
            crate::agents::read_box(kind, screen)
                == crate::agents::claude::composer::Composer::Empty
                && screen.lines.iter().rev().find(|r| r.trim_start().starts_with('❯')).is_some_and(
                    |row| {
                        let row = row.trim();
                        row == "❯" || (row.starts_with("❯ Try \"") && row.ends_with('"'))
                    },
                )
        }
    }
}

#[cfg(test)]
mod review {
    use super::*;

    #[test]
    fn codex_idle_is_ready_but_a_draft_or_a_dialog_is_not() {
        let screen = |words: &str, x| mesimon_backend_tmux::InputScreen {
            lines: vec![words.into()],
            cursor: Some((x, 0)),
        };
        let idle = screen("› Ask Codex to do anything", 2);
        assert_ne!(
            crate::agents::read_box(SessionKind::Codex, &idle),
            crate::agents::claude::composer::Composer::Empty
        );
        assert!(answer_box_empty(SessionKind::Codex, &idle));
        assert!(!answer_box_empty(SessionKind::Codex, &screen("› my draft", 10)));
        assert!(!answer_box_empty(SessionKind::Codex, &screen("› my draft", 2)));
        assert!(!answer_box_empty(SessionKind::Codex, &screen("Allow this command?", 2)));
    }
}

#[cfg(test)]
#[path = "review_delivery.rs"]
mod review_delivery;
