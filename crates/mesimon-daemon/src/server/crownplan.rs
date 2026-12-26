//! The crown accepts a plan (T-582): `accept_plan` on a plan dialog an agent
//! the crown started stopped on. A
//! claude's plan rides the hook stream; a codex's is the runtime's plan item,
//! projected while its native dialog stands (T-846), and the press is
//! `plan_dialog::codex_at_default`'s.
//!
//! The press is the board's own accept (T-420, `press_plan`): Enter on the
//! dialog's default row, only once the screen shows the dialog with the
//! cursor there, and only while the worker's checkout is quiet (T-429) —
//! the crown's own ticket not counted, since its turn waits on this
//! receipt and writes nothing meanwhile. The receipt waits for the plan's
//! own hook edge, as `answer_agent`'s does (T-569): `accepted` only on the
//! `PostToolUse` that ends the projected `ExitPlanMode`, `input_sent` for an
//! Enter no edge followed inside `PLAN_ACCEPT_CONFIRM_MS`, `queued` when a
//! busy checkout still holds the press past `CROWN_PLAN_WAIT_MS` (the
//! press keeps its place and goes when the checkout is quiet), and
//! `unknown` with a reason when no Enter went: a person answered first,
//! the dialog never showed at its default row, or what allowed the call no
//! longer holds. mesimon reads no plan's words to decide anything.
//!
//! `accept_plan` with `change` sends a Claude or agy agent's plan back instead
//! (T-943, `AgentRevisePlan`): past the same gates (`crown_plan_check`), the
//! words go into Claude's `Tell Claude what to change` field or agy's guarded
//! reject-then-feedback walk (`mesophon::crown_plan_revise`), with no
//! checkout hold, since a plan sent back starts no edit.

use super::*;

/// How long the receipt waits for a press its checkout holds back before it
/// answers `queued` (T-582). The press itself keeps waiting.
pub(super) const CROWN_PLAN_WAIT_MS: u64 = 30_000;

/// The dialog a call of the crown's names (T-2036, `Daemon::dialog_target`).
pub(super) struct CrownDialog {
    /// The agent standing at it, or the ticket's own where the handle names no
    /// dialog standing on the ticket.
    pub(super) seat: SeatKey,
    /// The ticket's key, and the agent as a refusal names it.
    pub(super) key: String,
    pub(super) who: String,
    /// The provider's id of the dialog; `None` where the handle names none.
    pub(super) request: Option<String>,
    /// The handle itself. An answer that waits holds to it, not to the
    /// provider's id, which a later dialog with other words may carry too.
    pub(super) handle: String,
}

/// One crown accept on its way, keyed by the worker's session.
pub(super) struct CrownPlan {
    /// The crown's ticket, and the crown's session as the principal every
    /// step re-checks.
    crown: ulid::Ulid,
    session: uuid::Uuid,
    /// The worker's seat, and the plan dialog the call named.
    seat: SeatKey,
    request: String,
    /// `CrownDialog::handle`, read again before every key.
    handle: String,
    /// The call's reply, parked by the writer loop; `None` once a `queued`
    /// receipt answered it, or for a caller that is not the writer loop.
    reply: Option<Sender<ClientReply>>,
    asked_at: u64,
    /// The deciding key is on its way or in (T-2106), set before it goes: a
    /// person's answer no longer takes this accept's place.
    started: bool,
    /// The deadline for the hook edge, once the Enter went in.
    pressed: Option<u64>,
    agy: AgyWalk,
    agy_confirmed: bool,
    /// Passes that found no dialog to press, and the last reason.
    pub(super) tries: u8,
    miss: &'static str,
    /// What the worker's turn was asked for before the press marked it the
    /// crown's, given back when the Enter left the dialog standing.
    prior: Option<Option<TurnAsk>>,
}

impl Daemon {
    /// The dialog `request` (a `dialog_handle`) names on `key`'s ticket, and
    /// the receipt's witness (T-2036). Whose dialog it is comes first: a
    /// helper's is answered on the crown's own ticket too and against the
    /// helper's own stamp, and the caller then asks who started that agent.
    /// `tail` ends the refusal of the crown's own dialog.
    pub(super) fn dialog_target(
        &self,
        own: ulid::Ulid,
        session: uuid::Uuid,
        key: &str,
        seen: Option<&str>,
        request: &str,
        tail: &str,
    ) -> std::result::Result<(CrownDialog, crownreceipt::Write), String> {
        let target = self.crown_target(own, key, false)?;
        let handle = request.trim();
        let named = self.dialog_of_handle(target, handle).map(|(seat, raw)| (seat, Some(raw)));
        let named =
            named.or_else(|| self.permission_of_handle(target, handle).map(|seat| (seat, None)));
        let (seat, write) = match &named {
            Some((seat, _)) if !seat.is_primary() && self.session_is_crown(session) => {
                self.check_seen(*seat, seen)?;
                let by = Principal::Agent { session };
                if let Decision::Deny { reason } =
                    authorize(&by, &Action::Mutate, &Resource::Ticket { id: target })
                {
                    return Err(format!("denied: {reason}"));
                }
                (*seat, self.receipt_write(*seat, seen))
            }
            _ => {
                let (target, write) = self.other_target(own, session, key, seen, tail)?;
                (SeatKey::primary(target), write)
            }
        };
        let key = self.board.ticket(target).map_or(key.into(), |t| t.short_key.clone());
        let who = self.seat_name(seat, &key);
        let (request, handle) = (named.and_then(|(_, raw)| raw), handle.to_string());
        Ok((CrownDialog { seat, key, who, request, handle }, write))
    }

    /// The crown's `accept_plan` (T-582), past the gates `handle_agent` runs
    /// first (the crown, the crown's own ticket, the stamp, `authorize`):
    /// the agent, its provenance and kind, the stop,
    /// the dialog, and a press already on its way, each refused in words.
    /// `Ok` is the worker's session; the receipt waits for the press to
    /// settle (`crown_plan_park_reply`).
    pub(super) fn crown_accept_plan(
        &mut self,
        crown: ulid::Ulid,
        session: uuid::Uuid,
        dialog: &CrownDialog,
    ) -> std::result::Result<uuid::Uuid, String> {
        let (id, request) = self.crown_plan_check(dialog)?;
        if self.answer_blocked(id).is_some() {
            return Err(mesophon::words_left(&dialog.who));
        }
        self.crown_plans.insert(
            id,
            CrownPlan {
                crown,
                session,
                seat: dialog.seat,
                request,
                handle: dialog.handle.clone(),
                reply: None,
                asked_at: now_ms(),
                started: false,
                pressed: None,
                agy: AgyWalk::default(),
                agy_confirmed: false,
                tries: 0,
                miss: "",
                prior: None,
            },
        );
        // The dialog is up: press now where the checkout lets it, rather
        // than a second from now.
        self.service_crown_plans();
        Ok(id)
    }

    /// What `accept_plan` asks of a plan, with or without a change (T-582,
    /// T-943): the agent, its provenance and kind, the
    /// stop, the dialog `request` names, and nothing already on its way for
    /// it, each refused in words. `Ok` is the worker's session.
    pub(super) fn crown_plan_check(
        &self,
        dialog: &CrownDialog,
    ) -> std::result::Result<(uuid::Uuid, String), String> {
        let CrownDialog { seat, who, key, request, handle } = dialog;
        let Some(rec) = self.board.seat(*seat) else {
            return Err(format!("{key} has no agent, so no plan to accept"));
        };
        // T-539's line, as `answer_agent` draws it: the one who started an
        // agent is the one who accepts its plan.
        if rec.started_by.is_none() {
            return Err(format!(
                "a person started {who}, and the one who started it accepts its plan, in \
                 the pane, on the board or from Remote Control"
            ));
        }
        let id = rec.id;
        match rec.state {
            SessionState::RequiresAction { reason: Reason::Plan } => {}
            SessionState::RequiresAction { reason: Reason::Question } => {
                return Err(format!(
                    "{who} is stopped on a question, not a plan; answer_agent answers a \
                     question"
                ));
            }
            SessionState::RequiresAction { reason } => {
                let word = agent_reason_word(reason);
                return Err(format!(
                    "{who} is stopped on a {word}, not a plan; a {word} is never the \
                     crown's to answer: a person answers it, in the pane or from Remote Control"
                ));
            }
            ref other => {
                return Err(format!(
                    "{who} is not stopped on a plan (it is {}); accept_plan accepts the \
                     plan get_ticket shows in needs_you",
                    agent_state_word(other)
                ));
            }
        }
        if !rec.kind.is_agent() {
            return Err(format!(
                "{key}'s seat is a shell, not an agent; the board accepts an agent's plan for the \
                 crown"
            ));
        }
        // A person's answer always wins: a plan the hook stream ended, or
        // one replaced by another, refuses the crown's accept.
        let Some(request) = request
            .as_ref()
            .filter(|r| self.control_plan(id).is_some_and(|(current, _)| current == r.as_str()))
            .filter(|_| self.dialog_stands(id, handle))
        else {
            return Err("plan changed; read get_ticket again".into());
        };
        let queued = self.queued.iter().any(|q| {
            matches!(q.seat, QueuedSeat::Pane(s) if s == id) && (q.accept_plan || q.send_on_accept)
        });
        if self.crown_plans.contains_key(&id) || self.plan_accept.contains_key(&id) || queued {
            return Err(format!("an accept for {who}'s plan is already on its way"));
        }
        if self.answer_claimed(id) {
            return Err(format!("an answer to {who}'s plan is already on its way"));
        }
        Ok((id, request.clone()))
    }

    /// The writer's reply for the `accept_plan` call that registered the
    /// press for `id` (T-582): kept with it, answered when it settles.
    /// Handed back when there is no such press, to be sent now.
    pub(super) fn crown_plan_park_reply(
        &mut self,
        id: uuid::Uuid,
        reply: Sender<ClientReply>,
    ) -> Option<Sender<ClientReply>> {
        park_in(self.crown_plans.get_mut(&id).map(|p| &mut p.reply), reply)
    }

    /// A parked reply sent at last: the feed flushed first, so what it says
    /// is on disk before a reader of it looks, and the crown's rules ride it
    /// (T-930).
    pub(super) fn send_parked(
        &mut self,
        reply: Sender<ClientReply>,
        session: uuid::Uuid,
        response: Response,
    ) {
        let _ = self.feed.flush();
        let changes_session = matches!(
            response,
            Response::AgentAnswered { .. }
                | Response::AgentPlanAccepted { .. }
                | Response::AgentPermissionDenied { .. }
        );
        if changes_session {
            self.persist_sessions();
        }
        let (response, told) = self.with_crown_rules(session, response, None);
        self.session_reply(reply, response, told, changes_session);
    }

    pub(super) fn crown_agy_approved(&mut self, id: uuid::Uuid, request: &str) {
        if let Some(p) =
            self.crown_plans.get_mut(&id).filter(|p| p.pressed.is_some() && p.request == request)
        {
            p.agy_confirmed = true;
        }
    }

    /// Whether the crown's press may still go (T-582): what allowed it at
    /// the call holds — the crown on its ticket, a
    /// claude the crown started on that ticket at its plan, and the crown's
    /// `Mutate` on it.
    fn crown_plan_allowed(&self, plan: &CrownPlan, id: uuid::Uuid) -> bool {
        self.crown_may_answer(plan.crown, plan.session, plan.seat.ticket, id, Reason::Plan)
            .is_some_and(|rec| rec.kind.is_agent())
    }

    /// Press every crown accept whose worker's checkout is quiet (T-582),
    /// one per checkout per pass, after the board's own flagged asks
    /// (`service_plan_accepts`) — a press of theirs in flight holds the
    /// checkout here too (`accept_holders`). The crown's own ticket is no
    /// holder: its turn is waiting on this receipt. A press the screen does
    /// not show at its default row is retried on the next pass, up to
    /// `PLAN_ACCEPT_TRIES`, and never blind.
    pub(super) fn service_crown_plans(&mut self) -> bool {
        let mut seen: Vec<String> = Vec::new();
        let mut due: Vec<uuid::Uuid> = Vec::new();
        for (id, plan) in &self.crown_plans {
            if plan.started
                || plan.miss == PANE_IN_MODE
                || plan.miss == A_PERSON_ATTACHED
                || self.plan_accept.contains_key(id)
            {
                continue;
            }
            if !self.crown_plan_allowed(plan, *id) || !self.dialog_stands(*id, &plan.handle) {
                continue;
            }
            let Some(cwd) = self.board.session(*id).map(|s| s.cwd.clone()) else {
                continue;
            };
            if seen.contains(&cwd) || !self.crown_plan_quiet(plan.crown, &cwd) {
                continue;
            }
            seen.push(cwd);
            due.push(*id);
        }
        let mut changed = false;
        for id in due {
            let (request, mut agy) = {
                let plan = &self.crown_plans[&id];
                (plan.request.clone(), plan.agy)
            };
            let was = agy;
            let side = mesophon::answerclaim::Side::Crown;
            let pressed = self.press_plan_with(id, side, Some(&request), Some(&mut agy));
            let Some(plan) = self.crown_plans.get_mut(&id) else { continue };
            let seat = plan.seat;
            plan.agy = agy;
            match pressed {
                Ok(_) => {
                    plan.pressed = Some(now_ms() + PLAN_ACCEPT_CONFIRM_MS);
                    // The accepted plan's turn is the crown's from here: its
                    // end wakes the crown, as the turn that takes an answer
                    // does (T-569).
                    let crown = plan.crown;
                    let prior = self.turn_asks.get(seat).copied();
                    if let Some(plan) = self.crown_plans.get_mut(&id) {
                        plan.prior = Some(prior);
                    }
                    self.mark_turn(seat, TurnAsk::Crown(crown));
                    changed = true;
                }
                Err(why) => {
                    // A pass that pressed a key on the way to the review
                    // (opened the panel, skipped the survey) is no miss.
                    let opened = why == "opening artifact review" && !was.opened && agy.opened;
                    let skipped =
                        why == SKIPPED_SURVEY && !was.survey_skipped && agy.survey_skipped;
                    if !(opened || skipped) {
                        plan.tries = plan.tries.saturating_add(1);
                    }
                    plan.miss = why;
                }
            }
        }
        changed
    }

    /// Whether the crown's accept of `id`'s plan has started; `None` with none
    /// on its way.
    pub(super) fn crown_plan_started(&self, id: uuid::Uuid) -> Option<bool> {
        self.crown_plans.get(&id).map(|p| p.started)
    }

    /// Mark the crown's accept of `id`'s plan started, or not after all where
    /// its key is known not to have gone.
    pub(super) fn crown_plan_start(&mut self, id: uuid::Uuid, started: bool) {
        if let Some(plan) = self.crown_plans.get_mut(&id) {
            plan.started = started;
            if plan.seat.helper.is_some() {
                self.control_changed();
            }
        }
    }

    /// A person answers `id`'s plan: an accept that has not started ends.
    pub(super) fn crown_plan_yields(&mut self, id: uuid::Uuid) {
        if self.crown_plan_started(id) != Some(false) {
            return;
        }
        if let Some(plan) = self.crown_plans.remove(&id) {
            let stands = self.dialog_stands(id, &plan.handle);
            let why = if stands { "a_person_answered" } else { "state_changed" };
            self.crown_plan_settled(id, plan, "unknown", Some(why.into()));
        }
    }

    /// Whether `cwd` is quiet for the crown's press: nothing working there
    /// against a plan accept but the crown itself, and the checkout known.
    fn crown_plan_quiet(&self, crown: ulid::Ulid, cwd: &str) -> bool {
        self.crown_plan_holders(crown, cwd).is_empty() && !self.checkout_unresolved(cwd)
    }

    fn crown_plan_holders(&self, crown: ulid::Ulid, cwd: &str) -> Vec<ulid::Ulid> {
        self.accept_holders(cwd).into_iter().filter(|t| *t != crown).collect()
    }

    /// Settle every crown accept that has its answer (T-582), each tick:
    /// the plan's own hook edge after the press is `accepted`, an Enter
    /// with no edge by the deadline (or a dialog that left another way) is
    /// `input_sent`, and before any press a person's answer, a dialog never
    /// shown at its default row, or a call no longer allowed is `unknown`.
    /// A press its checkout still holds past `CROWN_PLAN_WAIT_MS` answers
    /// `queued` and keeps waiting.
    pub(super) fn settle_crown_plans(&mut self) -> bool {
        if self.crown_plans.is_empty() {
            return false;
        }
        let now = now_ms();
        let mut settled: Vec<(uuid::Uuid, &'static str, Option<String>)> = Vec::new();
        let mut queued: Vec<(uuid::Uuid, String)> = Vec::new();
        for (id, plan) in &self.crown_plans {
            let at_plan = self.session_at_plan(*id);
            let edge = self.control_dialog_edge(*id, &plan.request);
            if let Some(deadline) = plan.pressed {
                if self.session_kind(*id) == SessionKind::Agy {
                    if plan.agy_confirmed {
                        settled.push((*id, "accepted", None));
                    } else if edge.is_some() || now >= deadline {
                        settled.push((
                            *id,
                            "unknown",
                            Some("agy did not confirm the plan decision".into()),
                        ));
                    }
                    continue;
                }
                match edge {
                    Some(mesophon::DialogEdge::Answered) => settled.push((*id, "accepted", None)),
                    Some(_) => settled.push((*id, "input_sent", None)),
                    // No edge by the deadline with the record still at its
                    // plan: the dialog stands (`crown_plan_settled`).
                    None if !at_plan || now >= deadline => settled.push((*id, "input_sent", None)),
                    None => {}
                }
                continue;
            }
            if edge == Some(mesophon::DialogEdge::Answered) {
                settled.push((*id, "unknown", Some("a_person_answered".into())));
            } else if !at_plan
                || edge.is_some()
                || !self.crown_plan_allowed(plan, *id)
                || !self.dialog_stands(*id, &plan.handle)
            {
                settled.push((*id, "unknown", Some("state_changed".into())));
            } else if plan.started {
                // Its Enter may have gone and the send failed: never again.
                settled.push((*id, "unknown", Some(miss_word(plan.miss).into())));
            } else if self.person_claims(*id) {
                settled.push((*id, "unknown", Some("a_person_answered".into())));
            } else if plan.miss == PANE_IN_MODE {
                settled.push((*id, "unknown", Some(PANE_IN_MODE.into())));
            } else if plan.miss == A_PERSON_ATTACHED {
                settled.push((*id, "unknown", Some(A_PERSON_ATTACHED.into())));
            } else if plan.tries >= PLAN_ACCEPT_TRIES {
                settled.push((*id, "unknown", Some(miss_word(plan.miss).into())));
            } else if plan.reply.is_some() && now >= plan.asked_at + CROWN_PLAN_WAIT_MS {
                let cwd = self.board.session(*id).map(|s| s.cwd.clone());
                let holders = cwd.map(|c| self.crown_plan_holders(plan.crown, &c));
                let keys = self.keys_of(&holders.unwrap_or_default());
                let why = if keys.is_empty() {
                    "checkout_unresolved".to_string()
                } else {
                    format!("after {}", keys.join(", "))
                };
                queued.push((*id, why));
            }
        }
        for (id, why) in queued {
            let Some(plan) = self.crown_plans.get_mut(&id) else { continue };
            let (seat, session, reply) = (plan.seat, plan.session, plan.reply.take());
            self.crown_plan_reply(reply, session, seat, "queued", Some(why));
        }
        let changed = !settled.is_empty();
        for (id, status, reason) in settled {
            if let Some(plan) = self.crown_plans.remove(&id) {
                self.crown_plan_settled(id, plan, status, reason);
            }
        }
        changed
    }

    pub(super) fn park_crown_plan(&mut self, id: uuid::Uuid) {
        if let Some(plan) = self.crown_plans.remove(&id) {
            self.crown_plan_settled(id, plan, "unknown", Some("state_changed".into()));
        }
    }

    /// Everyone sees the crown's accept (T-582): the feed's `accept_plan`
    /// with its outcome, and once the Enter went in and the dialog did not
    /// stay standing, `♛ accepted plan` on the card and the claude's line
    /// `plan accepted by T-411` until the next state edge. An Enter that
    /// left the dialog standing gives the turn its mark back; an accept no
    /// Enter carried shows nothing but its feed line.
    fn crown_plan_settled(
        &mut self,
        id: uuid::Uuid,
        plan: CrownPlan,
        status: &'static str,
        reason: Option<String>,
    ) {
        if plan.started && plan.seat.helper.is_some() {
            self.control_changed();
        }
        self.feed.board_outcome("agent", "accept_plan", Some(plan.seat.ticket), status);
        // Standing is judged by the edge, not the state: a record leaving
        // its plan still reads `Plan` through the attention settle (1.5 s)
        // after the `PostToolUse` that accepted it.
        let edge = self.control_dialog_edge(id, &plan.request);
        let standing = edge.is_none() && self.session_at_plan(id);
        if plan.pressed.is_some() && (standing || status == "unknown") {
            if let Some(prior) = plan.prior {
                match prior {
                    Some(ask) => self.turn_asks.insert(plan.seat, ask),
                    None => self.turn_asks.remove(plan.seat),
                };
            }
        } else if plan.pressed.is_some() {
            let by = self.board.ticket(plan.crown).map(|t| t.short_key.clone()).unwrap_or_default();
            let line = format!("plan accepted by {by}");
            if let Some(rec) = self.board.sessions.iter_mut().find(|s| s.id == id) {
                rec.detail = Some(line.clone());
                self.crown_answer_lines.insert(id, line);
                self.persist_sessions();
            }
            self.crown_mark(plan.crown, plan.seat.ticket, "accepted plan");
            self.broadcast();
        }
        self.crown_plan_reply(plan.reply, plan.session, plan.seat, status, reason);
    }

    fn crown_plan_reply(
        &mut self,
        reply: Option<Sender<ClientReply>>,
        session: uuid::Uuid,
        seat: SeatKey,
        outcome: &str,
        reason: Option<String>,
    ) {
        let Some(reply) = reply else { return };
        let key = self.board.ticket(seat.ticket).map(|t| t.short_key.clone()).unwrap_or_default();
        let response = Response::AgentPlanAccepted {
            key,
            outcome: outcome.into(),
            reason,
            seen: Some(self.receipt_seen(seat, None)),
        };
        // The receipt goes mid-tick, before the tick's own flush. The reply
        // the crown reads is this one, not the call's own (T-930).
        self.send_parked(reply, session, response);
    }
}

/// A call's reply parked in `slot` while its slot is empty; handed back,
/// to be sent now, when there is no slot or it is taken.
pub(super) fn park_in(
    slot: Option<&mut Option<Sender<ClientReply>>>,
    reply: Sender<ClientReply>,
) -> Option<Sender<ClientReply>> {
    match slot {
        Some(slot) if slot.is_none() => {
            *slot = Some(reply);
            None
        }
        _ => Some(reply),
    }
}

/// How far a crown accept's walk through agy's artifact review got (T-582,
/// T-1593): the panel opened, and the feedback survey over it skipped, each
/// a key pressed once.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct AgyWalk {
    pub opened: bool,
    pub survey_skipped: bool,
}

/// `press_plan`'s refusal while agy's feedback survey stands over the
/// review (T-1593): its `0` went in on the first such pass, never again.
pub(super) const SKIPPED_SURVEY: &str = "skipped agy's feedback survey";

/// `press_plan`'s refusal when the Enter's own send failed: it may be in.
pub(super) const PLAN_KEY_UNSURE: &str = "could not send plan decision";

/// `press_plan`'s refusal as the receipt's reason word.
fn miss_word(miss: &str) -> &'static str {
    if miss == SKIPPED_SURVEY {
        super::mesophon::AGY_SURVEY_OPEN
    } else if miss == crate::plan_dialog::NOT_AT_DEFAULT {
        "not_at_default"
    } else if miss == crate::plan_dialog::NOT_RECOGNISED
        || miss == "opening artifact review"
        || miss.is_empty()
    {
        "shape_unrecognised"
    } else if miss == PLAN_KEY_UNSURE {
        "pane_unreachable"
    } else if miss == A_PERSON_ATTACHED {
        A_PERSON_ATTACHED
    } else {
        "state_changed"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The receipt's reason words for a press that never went (T-582).
    #[test]
    fn a_miss_is_named_in_a_word() {
        assert_eq!(miss_word(crate::plan_dialog::NOT_AT_DEFAULT), "not_at_default");
        assert_eq!(miss_word(crate::plan_dialog::NOT_RECOGNISED), "shape_unrecognised");
        assert_eq!(miss_word("opening artifact review"), "shape_unrecognised");
        assert_eq!(miss_word(""), "shape_unrecognised");
        assert_eq!(miss_word(SKIPPED_SURVEY), "agy_survey_open");
        assert_eq!(miss_word(PLAN_KEY_UNSURE), "pane_unreachable");
        assert_eq!(miss_word(A_PERSON_ATTACHED), A_PERSON_ATTACHED);
        assert_eq!(miss_word("no plan waiting"), "state_changed");
    }
}
