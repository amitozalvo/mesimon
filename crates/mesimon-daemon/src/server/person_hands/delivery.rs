//! An accepted batch lives on the ticket. Only the writer advances its state.
//! The worker reads the named forge and pane before asking for permission to paste.
use crate::server::*;
use mesimon_core::person_hand::{AnswerInput, AskSpec, HandOperation, HandReceipt, Recipient};
use ulid::Ulid;
use uuid::Uuid;

#[derive(Clone)]
pub(in crate::server) struct Batch {
    ticket: Ulid,
    operation: Uuid,
    dest: Recipient,
    words: String,
    checks: Vec<ForgeCheck>,
    pane: Option<String>,
}
impl Daemon {
    fn batch(&self, ticket: Ulid, operation: Uuid) -> Option<Batch> {
        let mut members: Vec<_> = self
            .board
            .ticket(ticket)?
            .open_hands
            .iter()
            .filter_map(|h| {
                let r = h.responses.last().filter(|r| r.operation == operation)?;
                Some((h, r))
            })
            .collect();
        members.sort_by_key(|(_, r)| r.position);
        let (_, first) = members.first()?;
        Some(Batch {
            ticket,
            operation,
            dest: first.recipient.clone()?,
            pane: first.pane.clone(),
            // A question back about a proposal quotes it from its file
            // (T-1573), the same bytes for the paste and for the evidence.
            words: members
                .iter()
                .map(|(h, r)| self.hand_answer_words(h, r))
                .collect::<Vec<_>>()
                .join("\n"),
            checks: members
                .iter()
                .filter_map(|(h, r)| forge_check(h.ask.as_ref()?, &r.kind, &r.text))
                .collect(),
        })
    }

    fn set_batch(&mut self, b: &Batch, from: &str, to: &str, frame: Option<&str>) -> bool {
        let Some(t) = self.board.ticket(b.ticket) else { return false };
        let mut hands = t.person_hands();
        let mut changed = false;
        for h in &mut hands.open_hands {
            if h.status != from {
                continue;
            }
            let Some(r) = h.details.responses.last_mut().filter(|r| r.operation == b.operation)
            else {
                continue;
            };
            if let Some(fid) = frame {
                r.frame = Some(fid.into());
            }
            h.details.status = if to == "received" {
                if r.kind == "clarify" {
                    "waiting"
                } else {
                    "delivered"
                }
            } else {
                to
            }
            .into();
            changed = true;
        }
        // The agent has the answer: the ask is done (T-1661).
        hands.close_answered(now_ms());
        changed && self.save_person_hands(b.ticket, hands).is_ok()
    }

    pub(in crate::server) fn recover_answers(&mut self) {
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
        for (t, op, _) in self.answer_operations("sending") {
            if let Some(b) = self.batch(t, op) {
                self.set_batch(&b, "sending", "delivery_unknown", None);
            }
        }
    }

    fn answer_operations(&self, status: &str) -> Vec<(Ulid, Uuid, u64)> {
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

    fn asker_available(&self, b: &Batch) -> bool {
        self.board
            .session(b.dest.session)
            .is_some_and(|s| s.ticket == b.ticket && s.state.is_live() && !s.observe_only())
            && self.hand_recipient(b.dest.session).as_ref() == Some(&b.dest)
    }

    /// The asker takes these words now, by the wider test a queued ask and
    /// the crown's wake read (`session_takes_words`, T-599): idle at its
    /// composer while background tasks run counts (T-1659), a limit does
    /// not, and the mod's bridge is waited for.
    fn ready_for_answer(&self, b: &Batch) -> bool {
        let id = b.dest.session;
        self.asker_available(b)
            && !self.crown_review_pending(id)
            && self.session_takes_words(id)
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
            && !self.queued.iter().any(|q| q.ticket == b.ticket)
            && self.control_dialog_request(id).is_none()
    }

    pub(in crate::server) fn drain_hand_answers(&mut self) {
        let mut occupied = std::collections::HashSet::new();
        for (t, op, _) in self.answer_operations("sending") {
            let Some(b) = self.batch(t, op) else { continue };
            let expired = self
                .answer_attempts
                .get(&op)
                .is_none_or(|when| when.elapsed() >= Duration::from_secs(30));
            if expired
                || !self.asker_available(&b)
                || self.board.session(b.dest.session).is_some_and(|s| s.pane_key != b.pane)
            {
                self.cancel_codex_answer(&b);
                self.set_batch(&b, "sending", "delivery_unknown", None);
                self.answer_attempts.remove(&op);
            } else {
                occupied.insert(b.dest.session);
            }
        }
        for (t, op, _) in self.answer_operations("queued") {
            let Some(b) = self.batch(t, op) else { continue };
            // The asker runs on another of the person's computers (T-1612
            // D2): the answer is that computer's to deliver.
            if self.board.session(b.dest.session).is_none() && self.seat_remote_owner(t).is_some() {
                continue;
            }
            if !self.asker_available(&b) {
                self.set_batch(&b, "queued", "asker_unavailable", None);
                continue;
            }
            if !occupied.insert(b.dest.session)
                || !self.ready_for_answer(&b)
                || self.answer_probes.contains(&op)
            {
                continue;
            }
            if super::answers::command_input(&b.words) {
                self.set_batch(&b, "queued", "unsafe_input", None);
                continue;
            }
            let rec = self.board.session(b.dest.session).expect("ready answer has a session");
            let sid = rec.sid16();
            let key = rec.pane_key.clone();
            let kind = rec.kind;
            let crown = (kind == SessionKind::Agy
                && self.board.crown_holder().is_some_and(|t| t.id == b.ticket))
            .then(|| rec.clone());
            let native = self.mod_speaks(rec.id, "submit");
            let tx = self.tx.clone();
            let backend = self.backend.clone();
            let repo = self.paths.repo_root.clone();
            let cli_path = self.shell_env.path.clone();
            self.answer_probes.insert(op);
            std::thread::spawn(move || {
                let result = if !check_targets(&repo, cli_path.as_deref(), &b.checks) {
                    Probe::Stale
                } else if native {
                    Probe::Native
                } else {
                    let pane = steer::target(&backend, &sid, key.as_deref()).ok();
                    match pane {
                        Some(pane)
                            if backend.has_clients(&format!("={sid}")).ok() == Some(false) =>
                        {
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
                let _ = tx.send(Msg::AnswerProbed(b, key, result));
            });
        }
    }

    pub(in crate::server) fn answer_probed(&mut self, b: Batch, key: Option<String>, probe: Probe) {
        self.answer_probes.remove(&b.operation);
        let id = b.dest.session;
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
            Probe::Stale => {
                self.set_batch(&b, "queued", "stale", None);
                return;
            }
            _ => {}
        }
        let mut hands =
            self.board.ticket(b.ticket).expect("ready answer has a ticket").person_hands();
        let mut count = 0;
        for h in &mut hands.open_hands {
            if h.status != "queued" {
                continue;
            }
            let Some(r) = h.details.responses.last_mut().filter(|r| r.operation == b.operation)
            else {
                continue;
            };
            r.pane = key.clone();
            // Stamped on every road at dispatch: the words an agent is sent.
            r.wire_key = Some(mesimon_core::crownact::words_key(&b.words));
            r.sent_ms = Some(now_ms());
            h.details.status = "sending".into();
            count += 1;
        }
        if count == 0 || self.save_person_hands(b.ticket, hands).is_err() {
            return;
        }
        self.answer_attempts.insert(b.operation, Instant::now());
        let rec = self.board.session(id).expect("probed session matched its pane");
        if matches!(probe, Probe::Native) {
            let frame = self.mod_enqueue(id, ModCommand::Submit { text: b.words.clone() });
            self.set_batch(&b, "sending", "sending", Some(&frame));
        } else if rec.kind == SessionKind::Codex {
            let Probe::Pane(pane) = probe else { unreachable!() };
            if self.codex_park(id, b.ticket, &b.words, Ack::HAND_ANSWER, false).is_ok() {
                self.owed.get_mut(&id).expect("parked Codex words").hand_answer =
                    Some((b.operation, pane));
            } else {
                self.set_batch(&b, "sending", "delivery_unknown", None);
            }
        } else if let Probe::Pane(pane) = probe {
            let backend = self.backend.clone();
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                if backend.paste_text(&pane, &b.words).is_err() {
                    let _ = tx.send(Msg::AnswerUnknown(b));
                }
            });
        }
    }

    fn cancel_codex_answer(&mut self, b: &Batch) {
        let id = b.dest.session;
        if self.owed.get(&id).and_then(|o| o.hand_answer.as_ref().map(|(op, _)| *op))
            == Some(b.operation)
        {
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
        if self.asker_available(&b)
            && self.board.session(id).is_some_and(|s| s.pane_key == b.pane)
            && self
                .answer_attempts
                .get(&op)
                .is_some_and(|when| when.elapsed() < Duration::from_secs(30))
        {
            return true;
        }
        self.cancel_codex_answer(&b);
        self.set_batch(&b, "sending", "delivery_unknown", None);
        self.answer_attempts.remove(&op);
        false
    }

    pub(in crate::server) fn fail_parked_answer(&mut self, id: Uuid) -> bool {
        let Some(op) = self.owed.get(&id).and_then(|o| o.hand_answer.as_ref().map(|(op, _)| *op))
        else {
            return false;
        };
        let Some(b) = self.owed.get(&id).and_then(|o| self.batch(o.ticket, op)) else {
            return false;
        };
        self.cancel_codex_answer(&b);
        self.set_batch(&b, "sending", "delivery_unknown", None);
        self.answer_attempts.remove(&op);
        true
    }

    pub(in crate::server) fn answer_unknown(&mut self, b: Batch) {
        self.set_batch(&b, "sending", "delivery_unknown", None);
    }

    pub(in crate::server) fn answer_evidence(
        &mut self,
        id: Uuid,
        words: Option<&str>,
        frame: Option<&str>,
        codex: bool,
    ) {
        for (t, op, _) in self.answer_operations("sending") {
            let Some(b) = self.batch(t, op) else { continue };
            if b.dest.session != id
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
            if exact
                || (codex
                    && self.owed.get(&id).and_then(|o| o.hand_answer.as_ref().map(|(op, _)| *op))
                        == Some(op))
            {
                self.set_batch(&b, "sending", "received", None);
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
            return if hands.closed_hands.iter().any(|c| {
                c.hand.status == "cancelled"
                    && c.hand.responses.last().is_some_and(|r| r.operation == operation)
            }) {
                Response::Ok
            } else {
                super::answers::error("undelivered answers unavailable")
            };
        }
        if members.iter().any(|&i| hands.open_hands[i].status != "asker_unavailable") {
            return super::answers::error("only undelivered answers can be cancelled");
        }
        for i in members.into_iter().rev() {
            hands.open_hands[i].details.status = "cancelled".into();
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
        let request = serde_json::json!(["resend", old, accept]).to_string();
        let Some(ticket) = self.board.ticket(t) else { return no_such_ticket() };
        let mut hands = ticket.person_hands();
        if let Some(r) = super::answers::replay(&hands, op, &request) {
            return r;
        }
        let Some(b) = self.batch(t, old) else {
            return super::answers::error("previous operation unavailable");
        };
        // The asker on another of the person's computers (T-1621 review):
        // the resend waits in the hands for that computer, as a send does.
        let remote = self.seat_remote_recipient(t, b.dest.session, &b.dest.conversation).is_some();
        if !accept || !(self.asker_available(&b) || remote) {
            return super::answers::error(
                "resend requires duplicate confirmation and the original asker",
            );
        }
        let receipt =
            HandReceipt { status: "queued".into(), route: "person".into(), ..Default::default() };
        let mut changed = false;
        for h in &mut hands.open_hands {
            let Some(r) = h.responses.last().filter(|r| r.operation == old) else { continue };
            if h.status != "delivery_unknown" {
                return super::answers::error("only an unknown delivery may be resent");
            }
            let mut r = r.clone();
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
            h.details.status = "queued".into();
            changed = true;
        }
        if !changed {
            return super::answers::error("previous operation unavailable");
        }
        match self.save_person_hands(t, hands) {
            Ok(()) => Response::HandReceipt { receipt },
            Err(e) => super::answers::error(e),
        }
    }
    pub(in crate::server) fn answer_targets(
        &self,
        t: Ulid,
        op: Uuid,
        answers: &[AnswerInput],
    ) -> Vec<ForgeCheck> {
        let Some(ticket) = self.board.ticket(t) else { return Vec::new() };
        let hands = ticket.person_hands();
        let mut answers = answers.to_vec();
        mesimon_core::person_hand::normalise_notes(&mut answers);
        if super::answers::replay(&hands, op, &serde_json::json!(["send", answers]).to_string())
            .is_some()
        {
            return Vec::new();
        }
        answers
            .iter()
            .filter_map(|a| forge_check(hands.open(&a.id)?.ask.as_ref()?, &a.kind, &a.text))
            .collect()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(in crate::server) struct ForgeCheck {
    ask: AskSpec,
    grant: Option<String>,
}
impl ForgeCheck {
    fn bound(&self) -> bool {
        self.ask.forge_target.is_some()
            && self.grant.as_ref().is_none_or(|words| permitted_choice(&self.ask, words))
    }
}

pub(super) fn forge_check(a: &AskSpec, kind: &str, words: &str) -> Option<ForgeCheck> {
    if kind != "done" && !(kind == "answer" && a.kind == "decision") {
        return None;
    }
    let resource = a.url.as_deref().map(mesimon_core::forge::permission_resource);
    if a.forge_target.is_none()
        && matches!(resource, None | Some(Err(mesimon_core::forge::ResourceError::OrdinaryLink)))
    {
        return None;
    }
    if kind == "answer" {
        if let Some(grant) = a.forge_target.as_ref().and_then(|f| f.grant.as_deref()) {
            if words != grant {
                return None;
            }
        } else if denial(a, words) {
            return None;
        }
    }
    Some(ForgeCheck { ask: a.clone(), grant: (kind == "answer").then(|| words.to_owned()) })
}
// These complete refusal forms carry no authority. Never classify a grant
// by its prose, option position, or a commit mentioned by a different option.
pub(super) fn denial(a: &AskSpec, words: &str) -> bool {
    let n = a
        .url
        .as_deref()
        .and_then(mesimon_core::forge::ask_resource_url)
        .filter(|(_, _, _, run)| !run)
        .map(|(_, _, n, _)| n);
    matches!(
        words.trim_end_matches('.'),
        "Hold"
            | "Deny"
            | "No"
            | "Hold the review"
            | "Do not merge"
            | "Do not release"
            | "Do not post the review"
    ) || n.is_some_and(|n| words == format!("Hold MR !{n}.") || words == format!("Hold PR #{n}."))
        || a.forge_target.as_ref().and_then(|f| f.environment.as_ref()).is_some_and(|e| {
            e.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b))
                && words == format!("Hold {e}")
        })
}
pub(super) fn permitted_choice(a: &AskSpec, words: &str) -> bool {
    if let Some(f) = &a.forge_target {
        if let Some(grant) = &f.grant {
            return words != grant || names_head(words, f);
        }
        if names_head(words, f) {
            return true;
        }
    }
    denial(a, words)
}

pub(super) fn names_head(words: &str, f: &mesimon_core::person_hand::ForgeTarget) -> bool {
    !f.head_oid.is_empty()
        && words.split(|c: char| !c.is_ascii_alphanumeric()).any(|token| token == f.head_oid)
}

pub(in crate::server) fn check_targets(
    repo: &std::path::Path,
    path: Option<&str>,
    asks: &[ForgeCheck],
) -> bool {
    asks.iter().all(|check| check.bound() && crate::forge::verify_ask(repo, path, &check.ask))
}
pub(in crate::server) enum Probe {
    Survey,
    Busy,
    Stale,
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
                && !crate::agents::codex::composer_holds_text(screen)
        }
        // agy's idle box, as the reply road reads it (`steer.rs`).
        SessionKind::Agy => crate::agents::claude::composer::empty_agy_input(screen),
        _ => {
            crate::agents::read_box(kind, screen)
                == crate::agents::claude::composer::Composer::Empty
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
        assert!(!answer_box_empty(SessionKind::Codex, &screen("Allow this command?", 2)));
    }
}

#[cfg(test)]
#[path = "review_delivery.rs"]
mod review_delivery;
