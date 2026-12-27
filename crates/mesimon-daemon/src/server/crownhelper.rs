//! The crown's tools on one agent of a ticket (T-2036): `ask_agent`'s road,
//! which its primary and its helpers share, and `start_agent`, `sleep_agent`
//! and `sample_agent` for a helper.
//!
//! A helper is named by its name and, where a ticket has two of that name, its
//! tier (D1); behind both is its session, which every road from here goes by.
//! A helper answers to whoever started it (D3): the crown's tools start, park
//! and read its own, its words for a person's wait for that person's send, and
//! a watch, which hands over a ticket's primary, says nothing of a helper. The
//! crown's own ticket has helpers like any other.

use super::helper_start::behind_prompt;
use super::*;
use mesimon_core::command::{AgentHelperRow, AgentHelperView, AgentTicketChange, HelperAct};
use mesimon_core::helper::same_name;

/// What `ask_agent` was called with.
pub(super) struct Ask {
    pub(super) text: String,
    pub(super) plan: bool,
    pub(super) deliver: Deliver,
    pub(super) expect_secs: Option<u64>,
}

/// `A`, `A and B`, `A, B and C`.
fn listed(words: &[String]) -> String {
    match words {
        [] => String::new(),
        [one] => one.clone(),
        [head @ .., last] => format!("{} and {last}", head.join(", ")),
    }
}

impl Daemon {
    /// `ticket`'s helpers a word reaches: those holding a seat, then each
    /// slot's exited one, whose conversation a word resumes.
    pub(super) fn helpers_standing(
        &self,
        ticket: ulid::Ulid,
    ) -> impl Iterator<Item = &SessionRecord> {
        self.board.live_helpers(ticket).chain(self.board.helper_corpses(ticket))
    }

    /// Those of them named `name`: one for each tier it is on.
    pub(super) fn helpers_named<'a>(
        &'a self,
        ticket: ulid::Ulid,
        name: &'a str,
    ) -> impl Iterator<Item = &'a SessionRecord> {
        self.helpers_standing(ticket)
            .filter(move |s| s.role.as_deref().is_some_and(|r| same_name(r, name)))
    }

    /// `reviewer ∙ astra`: a helper as every road to the crown names it.
    /// `None` for a primary's seat.
    pub(super) fn seat_helper(&self, seat: SeatKey) -> Option<String> {
        let words = self.helper_words(seat);
        Some(words.trim_start().to_string()).filter(|w| !w.is_empty())
    }

    /// `T-5's agent`, or `T-5's reviewer ∙ astra`.
    pub(super) fn seat_name(&self, seat: SeatKey, key: &str) -> String {
        match self.seat_helper(seat) {
            Some(name) => format!("{key}'s {name}"),
            None => format!("{key}'s agent"),
        }
    }

    /// `seat_of` for either kind of seat.
    fn seat_at(&self, seat: SeatKey) -> QueuedSeat {
        if seat.is_primary() {
            return self.seat_of(seat.ticket);
        }
        if let Some(id) = self.prompt_target(seat) {
            return QueuedSeat::Pane(id);
        }
        match self.board.seat_or_corpse(seat) {
            Some(rec) => QueuedSeat::Wake(rec.id),
            None => QueuedSeat::Start(self.tier_book().start_provider(seat.ticket), None),
        }
    }

    /// `checkout_reaping` for the agent an ask would wake: its ticket's
    /// primary by the checkout, a helper by its own last pane.
    fn seat_reaping(&self, seat: SeatKey) -> bool {
        match seat.helper {
            None => self.checkout_reaping(seat.ticket),
            Some(id) => self
                .board
                .session(id)
                .is_some_and(|rec| rec.codex_stopping || self.reaping.contains_key(&rec.sid16())),
        }
    }

    fn tier_name(&self, id: &str) -> String {
        let name = self.tier_book().get(id).map_or_else(|| id.to_string(), |t| t.name);
        mesimon_core::text::scrub_text(&name)
    }

    /// The board's helpers as a refusal lists them.
    fn helpers_here(&self) -> String {
        let names = self.board_helper_names();
        if names.is_empty() {
            "this board has no helpers; a person adds one in Settings, or propose_change does"
                .into()
        } else {
            format!("this board's helpers: {}", listed(&names))
        }
    }

    /// The helper `name` on `target` that `tier` (an id or a name) picks:
    /// `Ok(None)` where the ticket has none such, and a refusal where it has
    /// two and no tier says which. With no tier the ones holding a seat are
    /// asked first, then the exited.
    fn crown_helper(
        &self,
        target: ulid::Ulid,
        key: &str,
        name: &str,
        tier: Option<&str>,
    ) -> std::result::Result<Option<uuid::Uuid>, String> {
        let here: Vec<&SessionRecord> = self.helpers_named(target, name).collect();
        let found: Vec<&SessionRecord> = match tier {
            Some(tier) => {
                let named = |s: &&&SessionRecord| {
                    let id = s.tier_id();
                    id == tier || self.tier_name(id).eq_ignore_ascii_case(tier.trim())
                };
                here.iter().filter(named).copied().collect()
            }
            None => {
                let seated: Vec<_> =
                    here.iter().filter(|s| s.holds_agent_seat()).copied().collect();
                if seated.is_empty() {
                    here
                } else {
                    seated
                }
            }
        };
        match found.as_slice() {
            [] => Ok(None),
            [one] => Ok(Some(one.id)),
            many => {
                let mut tiers: Vec<String> =
                    many.iter().map(|s| self.tier_name(s.tier_id())).collect();
                tiers.sort();
                Err(format!(
                    "{key} has two or more helpers named {} (on {}): tier says which",
                    mesimon_core::text::scrub_text(name),
                    listed(&tiers)
                ))
            }
        }
    }

    /// Why no helper `name` answers on `target`: it is still starting, is on
    /// another tier, was never started there, or is no helper of the board's.
    fn no_helper(&self, target: ulid::Ulid, key: &str, name: &str, tier: Option<&str>) -> String {
        let said = mesimon_core::text::scrub_text(name);
        if self.helper_starting(target, name) {
            return format!(
                "{key}'s {said} is still starting; get_ticket's helpers say when it is up"
            );
        }
        let tiers: Vec<String> =
            self.helpers_named(target, name).map(|s| self.tier_name(s.tier_id())).collect();
        if let (Some(tier), false) = (tier, tiers.is_empty()) {
            return format!(
                "{key}'s {said} is on {}, not on {}; start_agent first",
                listed(&tiers),
                mesimon_core::text::scrub_text(tier)
            );
        }
        if self.board.helper_named(name).is_some() {
            format!("{key} has no {said} on it; start_agent first, with helper {said}")
        } else {
            format!("no helper named {said}; {}", self.helpers_here())
        }
    }

    /// A start of helper `name` on `ticket` accepted and not on the board yet:
    /// it waits for a worktree, a key or the main checkout.
    fn helper_starting(&self, ticket: ulid::Ulid, name: &str) -> bool {
        let spawning = self.pending_spawns.iter().filter(|s| s.ticket == ticket);
        let queued = self
            .queued
            .iter()
            .filter(|q| q.ticket == ticket && matches!(q.seat, QueuedSeat::Start(..)));
        spawning
            .filter_map(|s| s.helper.as_ref())
            .chain(queued.filter_map(|q| q.helper.as_ref()))
            .chain(self.team_key_helpers_on(ticket))
            .any(|slot| same_name(&slot.role, name))
    }

    /// The helpers this board has, by name, for `list_board`.
    pub(super) fn board_helper_names(&self) -> Vec<String> {
        let names = self.board.valid_helpers();
        names.iter().map(|h| mesimon_core::text::scrub_text(&h.name)).collect()
    }

    /// The same with each one's prompt, for the crown's `full` read.
    pub(super) fn board_helper_views(&self) -> Vec<mesimon_core::command::AgentHelperDefView> {
        let defs = self.board.valid_helpers();
        defs.iter()
            .map(|h| mesimon_core::command::AgentHelperDefView {
                name: mesimon_core::text::scrub_text(&h.name),
                text: mesimon_core::text::scrub_lines(&h.text),
            })
            .collect()
    }

    /// Who else is on `ticket`: each helper by name, tier and one state word.
    pub(super) fn helper_rows(&self, ticket: ulid::Ulid) -> Vec<AgentHelperRow> {
        self.helpers_standing(ticket)
            .map(|s| AgentHelperRow {
                name: mesimon_core::text::scrub_text(s.role.as_deref().unwrap_or_default()),
                tier: self.tier_name(s.tier_id()),
                state: s.state_word().into(),
            })
            .collect()
    }

    /// `ticket`'s helpers as the crown reads them: each its own hand, dialog,
    /// words, turn and notes, as the ticket's fields say its primary's. A plan
    /// it waits on is whole with `plan`, as its primary's is (T-991).
    pub(super) fn helper_views(&self, ticket: ulid::Ulid, plan: bool) -> Vec<AgentHelperView> {
        let crown = self.board.crown;
        let now = now_ms();
        let views = self.helpers_standing(ticket).zip(self.helper_rows(ticket));
        views
            .map(|(s, AgentHelperRow { name, tier, state })| {
                let seat = s.seat_key();
                let t = self.board.ticket(ticket);
                let mine = Principal::Agent { session: s.id }.note_author();
                let asks = self.crown_asks.get(seat);
                let expected = self.worker_expectation(seat, s.id);
                let running = crownexpect::turn_open(&s.state) && s.state.has_pane();
                let began = expected
                    .map(|(at, _)| at)
                    .or_else(|| self.turn_since.get(&s.id).copied().filter(|_| running));
                AgentHelperView {
                    name,
                    tier,
                    state,
                    exited: s.exit_words(),
                    exit_rows: self.exit_rows_for_crown(Some(s)),
                    provider: Some(s.kind.word().into()),
                    started_by: Some(
                        if s.started_by.is_some() { "crown" } else { "person" }.to_string(),
                    ),
                    hand: t
                        .and_then(|t| t.mark_of(seat))
                        .map(|m| mesimon_core::text::scrub_text(&m.reason)),
                    told_hand: crown.and_then(|crown| self.told_hand_view(crown, seat)),
                    needs_you: self.agent_needs_you(seat, plan),
                    asked: self.crown_asked_view(seat),
                    asks_sent: asks.map(|a| a.len()).filter(|n| *n > 0),
                    queued: Some(self.words_waiting(seat)).filter(|n| *n > 0),
                    in_flight: Some(self.blocking_asks(seat)).filter(|n| *n > 0),
                    background: self.agent_background(seat),
                    turn_secs: began.map(|at| now.saturating_sub(at) / 1000),
                    expected_secs: expected.map(|(_, secs)| secs),
                    overrun: self.overrun_view(seat),
                    notes: t
                        .map(|t| t.notes.iter().filter(|n| n.created_by == mine))
                        .into_iter()
                        .flatten()
                        .map(|n| mesimon_core::command::AgentHelperNoteView {
                            id: n.id,
                            name: mesimon_core::text::scrub_text(&n.name),
                        })
                        .collect(),
                }
            })
            .collect()
    }

    /// `Command::AgentHelper`: `start_agent`, `ask_agent`, `sleep_agent` or
    /// `sample_agent` with `helper`, from the crown's session on ticket `own`.
    pub(super) fn agent_helper(
        &mut self,
        own: ulid::Ulid,
        session: uuid::Uuid,
        call: HelperCall,
    ) -> Response {
        self.try_agent_helper(own, session, call)
            .unwrap_or_else(|message| Response::Err { message })
    }

    fn try_agent_helper(
        &mut self,
        own: ulid::Ulid,
        session: uuid::Uuid,
        call: HelperCall,
    ) -> std::result::Result<Response, String> {
        let HelperCall { key, helper, tier, seen, act } = call;
        // On the crown's own ticket too, so the crown is asked for here:
        // `crown_target` lets any session name its own key.
        if !self.session_is_crown(session) {
            return Err(self.crown_refusal(own, &format!("a helper ({key})")));
        }
        let target = self.crown_target(own, &key, false)?;
        let by = Principal::Agent { session };
        if act != HelperAct::Sample {
            if let Decision::Deny { reason } =
                authorize(&by, &Action::Mutate, &Resource::Ticket { id: target })
            {
                return Err(format!("denied: {reason}"));
            }
        }
        let key = self.board.ticket(target).map_or(key, |t| t.short_key.clone());
        let tier = tier.as_deref();
        let found = self.crown_helper(target, &key, &helper, tier)?;
        let Some(id) = found else {
            let HelperAct::Start { text, expect_secs } = act else {
                return Err(self.no_helper(target, &key, &helper, tier));
            };
            // Nothing of a helper was there to be read; the ticket was.
            if target != own {
                self.check_seen(SeatKey::primary(target), seen.as_deref())?;
            }
            let start = FreshStart { target, key, name: helper, seen, text, expect_secs };
            return self.start_fresh_helper(own, tier, start);
        };
        let seat = SeatKey::helper(target, id);
        if act != HelperAct::Sample {
            self.check_seen(seat, seen.as_deref())?;
        }
        let write = self.receipt_write(seat, seen.as_deref());
        match act {
            HelperAct::Start { text, expect_secs } => {
                self.start_seated_helper(own, seat, &key, write, &text, expect_secs)
            }
            HelperAct::Ask { text, plan, deliver, expect_secs } => {
                let text = self.with_first_prompt(id, &text)?.unwrap_or_default();
                Ok(self.send_crown_ask(
                    own,
                    seat,
                    &key,
                    write,
                    Ask { text, plan, deliver, expect_secs },
                ))
            }
            HelperAct::Sleep => self.sleep_helper(own, seat, &key, write),
            HelperAct::Sample => Ok(self.agent_sample(session, own, &key, Some(id))),
        }
    }

    /// `text` behind the helper's own prompt, where its conversation never
    /// took it (`helper_first_prompt`).
    fn with_first_prompt(
        &self,
        id: uuid::Uuid,
        text: &str,
    ) -> std::result::Result<Option<String>, String> {
        let words = mesimon_core::command::sanitize_prompt(text)?;
        behind_prompt(self.helper_first_prompt(id).as_ref(), words)
    }

    /// Why the crown neither parks nor wakes helper `rec`: a person started
    /// it, and it is theirs.
    fn persons_helper(&self, seat: SeatKey, key: &str, theirs: &str) -> Option<String> {
        let rec = self.board.session(seat.helper?)?;
        rec.started_by.is_none().then(|| {
            format!(
                "a person started {}, and {theirs}; a helper answers to the one who started it",
                self.seat_name(seat, key)
            )
        })
    }

    /// A helper not on the ticket yet: its own prompt, then `text`.
    fn start_fresh_helper(
        &mut self,
        own: ulid::Ulid,
        tier: Option<&str>,
        start: FreshStart,
    ) -> std::result::Result<Response, String> {
        let FreshStart { target, key, name, seen, text, expect_secs } = start;
        self.helper_tools_on(target).map_err(|why| format!("{key}: {why}"))?;
        let Some(def) = self.board.helper_named(&name).cloned() else {
            return Err(self.no_helper(target, &key, &name, None));
        };
        let book = self.tier_book();
        let tier = match tier {
            Some(word) => book.resolve_offered(word)?,
            None => book.default_tier(),
        };
        let words = mesimon_core::command::sanitize_prompt(&text)?;
        let prompt = behind_prompt(Some(&def), words)?;
        let slot = HelperSlot {
            session: uuid::Uuid::new_v4(),
            role: def.name,
            tier: tier.id,
            def: Some(def.id),
        };
        let seat = HelperSlot::key(target, Some(&slot));
        if self.helper_slot_reserved(target, &slot.role, &slot.tier, slot.session) {
            return Err(self.no_helper(target, &key, &name, None));
        }
        if let Some(message) = self.crown_budget_refusal(seat) {
            return Err(message);
        }
        // Asked for its ticket's worktree, and it would run on the checkout
        // (T-2134): behind whoever is there, as the crown's start is.
        if self.start_falls_back(target) {
            if let Some(who) = self.checkout_held(&[own, target]) {
                return Err(format!(
                    "{who}, where this helper would run: no worktree can be cut here before the \
                     folder has a git repository with a commit"
                ));
            }
        }
        let write = self.receipt_write(seat, seen.as_deref());
        let kind = tier.provider.session_kind();
        let source = SpawnSource::Crown(own);
        let started =
            match self.spawn_in_seat(target, Some(slot), kind, true, prompt, source, false) {
                Response::Spawned { .. } => true,
                Response::Provisioning => false,
                Response::Err { message } => return Err(format!("{key}: {message}")),
                other => return Err(format!("unexpected spawn answer: {other:?}")),
            };
        Ok(self.helper_started(
            own,
            seat,
            key,
            write,
            started,
            false,
            StartPrompt::Brief,
            expect_secs,
        ))
    }

    /// `start_agent` for a helper already on the ticket: woken if it is
    /// parked or exited, and told `text`.
    fn start_seated_helper(
        &mut self,
        own: ulid::Ulid,
        seat: SeatKey,
        key: &str,
        write: crownreceipt::Write,
        text: &str,
        expect_secs: Option<u64>,
    ) -> std::result::Result<Response, String> {
        let who = self.seat_name(seat, key);
        let Some(id) = seat.helper else { return Err(format!("{who} is no helper")) };
        if let Some(why) = self.persons_helper(seat, key, "a person wakes it (c on its row)") {
            return Err(why);
        }
        self.helper_tools_on(seat.ticket).map_err(|why| format!("{key}: {why}"))?;
        let asleep = self.board.session(id).is_none_or(|rec| !rec.state.has_pane());
        let words = self.with_first_prompt(id, text)?;
        if !asleep && words.is_none() {
            return Err(format!(
                "{who} is awake already; ask_agent, or text here, gives it its next words"
            ));
        }
        if asleep {
            if let Some(message) = self.crown_start_refusal(seat.ticket) {
                return Err(message);
            }
            if self.pending_resumes.iter().any(|r| r.session == id) {
                return Err(format!("{who} already has a wake pending"));
            }
            if self.seat_reaping(seat) {
                return Err(format!(
                    "{who}: its previous pane is still stopping; wait for cleanup"
                ));
            }
            if let Some(message) = self.crown_budget_refusal(seat) {
                return Err(message);
            }
            if let Some(message) = self.seat_start_refusal(seat.ticket) {
                return Err(message);
            }
            if self.helper_on_root(seat.ticket) {
                if let Some(message) = self.root_held(own) {
                    return Err(message);
                }
            }
        }
        if let Some(text) = words {
            let ask = Ask { text, plan: false, deliver: Deliver::Idle, expect_secs };
            let reply = self.send_crown_ask(own, seat, key, write, ask);
            let Response::AgentAsked { seen, held_for_person, .. } = reply else {
                return Ok(reply);
            };
            let up = self.board.session(id).is_some_and(|rec| rec.state.has_pane());
            let queued = self.queued.iter().any(|q| q.key() == seat);
            let prompt = match (held_for_person, queued) {
                (true, _) => StartPrompt::HeldForPerson,
                (false, true) => StartPrompt::Queued,
                (false, false) => StartPrompt::Sent,
            };
            return Ok(self.helper_receipt(seat, key.into(), up, asleep, prompt, seen));
        }
        let reply = self
            .waking_for(own, id, |d| d.resume_session_for(id, false, false, d.resume_cause(id)));
        self.persist_and_notify();
        let started = match reply {
            Response::Spawned { .. } => true,
            Response::Provisioning => false,
            Response::Err { message } => return Err(format!("{key}: {message}")),
            other => return Err(format!("unexpected wake answer: {other:?}")),
        };
        let prompt = self.words_waiting_for(seat, id);
        Ok(self.helper_started(own, seat, key.into(), write, started, true, prompt, expect_secs))
    }

    /// The record and the receipt of a helper started or, with `woken`, woken.
    #[allow(clippy::too_many_arguments)]
    fn helper_started(
        &mut self,
        own: ulid::Ulid,
        seat: SeatKey,
        key: String,
        write: crownreceipt::Write,
        started: bool,
        woken: bool,
        prompt: StartPrompt,
        expect_secs: Option<u64>,
    ) -> Response {
        if let Some(secs) = expect_secs {
            self.arm_expect(seat, None, secs);
        }
        self.feed.board("agent", "start_agent", Some(seat.ticket));
        let detail = self.seat_helper(seat).unwrap_or_default();
        let (touch, word) =
            if woken { ("woken", None) } else { ("started", Some("started helper")) };
        self.crown_mark_with(
            own,
            seat.ticket,
            touch,
            ActExtra { word, detail, ..ActExtra::default() },
        );
        let seen = self.receipt_seen(seat, Some(write));
        if prompt == StartPrompt::Brief {
            self.allow_receipt_prompt(seat, crownreceipt::Prompt::Launch { crown: own });
        }
        self.helper_receipt(seat, key, started, woken, prompt, Some(seen))
    }

    fn helper_receipt(
        &self,
        seat: SeatKey,
        key: String,
        session_started: bool,
        woken: bool,
        prompt: StartPrompt,
        seen: Option<String>,
    ) -> Response {
        let (budget_left, budget_about) = self.crown_budget_left();
        let slot = seat.helper.and_then(|id| self.helper_slot(id));
        Response::AgentStarted {
            key,
            helper: self.seat_helper(seat),
            session_started,
            budget_left,
            budget_about,
            tier: slot.map(|s| self.tier_name(&s.tier)).unwrap_or_default(),
            woken,
            // It works in its ticket's own folder, which the crown chose
            // with the ticket.
            workspace: String::new(),
            prompt: Some(prompt),
            seen,
        }
    }

    /// What the crown's budget has left, and at none who holds it.
    pub(super) fn crown_budget_left(&self) -> (u8, Option<String>) {
        let (held, _) = self.crown_seats();
        let left = self.board.crown_budget.saturating_sub(held.len() as u8);
        let about = (left == 0).then(|| {
            format!(
                "Crown-started agents are awake ({}). A seat frees when its agent sleeps \
                 (sleep_agent parks an idle one) or exits.",
                held.join(", ")
            )
        });
        (left, about)
    }

    /// `sleep_agent` for a helper: that session alone.
    fn sleep_helper(
        &mut self,
        own: ulid::Ulid,
        seat: SeatKey,
        key: &str,
        write: crownreceipt::Write,
    ) -> std::result::Result<Response, String> {
        let who = self.seat_name(seat, key);
        if let Some(why) = self.persons_helper(seat, key, "a person parks it (x on its row)") {
            return Err(why);
        }
        let Some(rec) = self.board.seat(seat) else {
            return Err(format!("{who} has exited; there is nothing to park"));
        };
        if !rec.state.has_pane() {
            return Err(format!("{who} is already asleep"));
        }
        let (id, kind) = (rec.id, rec.kind);
        self.sleep_one(id, false, Park::Crown)
            .map_err(|why| format!("{who}: {}", mesimon_core::quiet::still_awake(kind, &why)))?;
        self.persist_sessions();
        self.feed.board("agent", "sleep_agent", Some(seat.ticket));
        let detail = self.seat_helper(seat).unwrap_or_default();
        self.crown_mark_with(
            own,
            seat.ticket,
            "parked",
            ActExtra { detail: detail.clone(), ..ActExtra::default() },
        );
        self.crown_parked(seat);
        let seen = self.receipt_seen(seat, Some(write));
        self.broadcast();
        let state = self.board.seat(seat).map(|s| s.state_word().to_string()).unwrap_or_default();
        Ok(Response::AgentTicketUpdated {
            key: key.into(),
            seen,
            change: AgentTicketChange::HelperSleep { helper: detail, state },
        })
    }

    /// `ask_agent`, past its caller's gates (the crown, the key, the stamp):
    /// `target` is the ticket's primary, or one of its helpers.
    pub(super) fn send_crown_ask(
        &mut self,
        ticket: ulid::Ulid,
        target: SeatKey,
        key: &str,
        write: crownreceipt::Write,
        ask: Ask,
    ) -> Response {
        let Ask { text, plan, deliver, expect_secs } = ask;
        let key = self.board.ticket(target.ticket).map_or(key.to_string(), |t| t.short_key.clone());
        let who = self.seat_name(target, &key);
        // A seat to receive the words: a pane or a parked agent. An
        // empty seat is `start_agent`'s (T-412), never a start on
        // the crown's words — the title is the person's prompt.
        let seat = self.seat_at(target);
        // Words to a seat with no pane start or wake its agent, which a
        // ticket whose words came from outside keeps for the person (T-1954).
        if !matches!(seat, QueuedSeat::Pane(_)) {
            if let Some(message) = self.crown_start_refusal(target.ticket) {
                return Response::Err { message };
            }
        }
        if matches!(seat, QueuedSeat::Start(..)) {
            return Response::Err {
                message: format!("{key} has no agent to receive the words; start_agent first"),
            };
        }
        let seat_before = self.seat_before(target);
        let refuse = |message| seat_facts::refusal(message, seat_before.as_ref());
        if self.board.seat(target).is_some_and(|rec| rec.observe_only()) {
            return refuse(format!("{who} is external; a person resumes it first"));
        }
        // A question stands (T-566): words queued now could only wait
        // behind its answer, and the answer is a person's. Refused,
        // so the crown reads the question rather than guessing.
        if self.board.seat(target).is_some_and(|rec| rec.state.question_stop()) {
            return refuse(format!(
                "{who} is asking a question; a person answers it in the pane \
                     or from Remote Control, or answer_agent if the crown started the \
                     worker. The crown reads it with get_ticket (needs_you). \
                     Words queued now would wait behind the answer."
            ));
        }
        // A plan stands (T-582): words queued now would wait behind
        // it and the turn it starts. The crown accepts it, or sends it
        // back with words (T-943). An agy review with no request to name
        // (`agy_pane_review`) stays the person's to decide, but the crown may
        // leave it behind with the whole conversation, on a seat it started:
        // `/clear`, and no other words (T-2070).
        let clears_review = !plan
            && text.trim() == "/clear"
            && matches!(seat, QueuedSeat::Pane(_))
            && self
                .board
                .seat(target)
                .is_some_and(|rec| rec.agy_pane_review() && rec.started_by.is_some());
        if let Some(rec) = self
            .board
            .seat(target)
            .filter(|_| !clears_review)
            .filter(|rec| rec.state == SessionState::RequiresAction { reason: Reason::Plan })
        {
            if rec.agy_pane_review() {
                let clear = if rec.started_by.is_some() {
                    "; /clear from ask_agent is taken there, and ends the conversation with \
                     its review undecided"
                } else {
                    ""
                };
                return refuse(format!(
                    "{who} has an unreviewed artifact in its pane that \
                         only a person can review; raise_hand on the crown's own ticket \
                         reaches the person{clear}"
                ));
            }
            return refuse(format!(
                    "{who} stopped on a plan; accept_plan accepts it if the \
                     crown started the worker, and get_ticket shows the plan \
                     (needs_you, its head; with plan, whole), or with change submits words through its feedback row \
                     instead; a plan past the brief is a person's. Words queued now would \
                     wait behind the plan and the turn it starts."
                ));
        }
        // Sanitized by subtraction alone, as the person's own words
        // are: nothing is added, and blank words queue nothing. Words
        // past the cap are refused with the count (T-896), never
        // cut: the crown can write a note and ask in a line.
        let text = match mesimon_core::command::sanitize_prompt(&text) {
            Ok(Some(text)) => text,
            Ok(None) => return Response::Err { message: "nothing to send".into() },
            Err(why) => {
                return Response::Err {
                    message: format!(
                        "{why} ∙ words past it are a note: write_note holds them, and \
                         a shorter ask names it"
                    ),
                }
            }
        };
        // A shell line is a person's alone (T-876): in the worker's
        // pane it would run with no permission check, the crown's
        // own included.
        if road::is_shell(&text) {
            return Response::Err { message: road::SHELL_LINE_REFUSED.into() };
        }
        // Slash commands have a composer receipt at idle. A steer count
        // cannot acknowledge them in a running Codex turn.
        let deliver = if deliver == Deliver::Now && self.running_codex_slash(&seat, &text) {
            Deliver::Idle
        } else {
            deliver
        };
        // Sent at once or not at all: left queued, it would wait out the
        // review and clear the work a person's decision started.
        let deliver = if clears_review { Deliver::Now } else { deliver };
        if clears_review && self.tree_held(target.ticket) {
            return refuse(format!("{who}: {WORKTREE_BUSY}"));
        }
        // `now` and `immediately` (T-600, T-601) are the person's
        // sends, refused where theirs are: at a dialog, whose keys a
        // paste would answer; with plan mode mid-turn, which starts
        // only at an idle (a Claude relaunch, a Codex `/plan`, T-847);
        // and `immediately` at an agent with no send-now.
        if let (true, QueuedSeat::Pane(id)) = (deliver.at_once(), &seat) {
            let level = deliver.word();
            if !clears_review && self.pane_waits_on_you(*id) {
                return refuse(format!(
                    "{who} is at a dialog; words sent {level} would land in \
                         it. A person answers it in the pane, and ask_agent with deliver \
                         idle queues the words for its idle."
                ));
            }
            if plan && !self.session_idle(*id) {
                return refuse(format!(
                    "{who} is mid-turn, and plan mode starts only at its \
                         idle; ask_agent with deliver idle queues the words for it."
                ));
            }
        }
        // Idle delivery waits for teardown through queued_target_ready.
        // An explicit send bypasses that queue check, so refuse it
        // before replacing any already queued words.
        if deliver != Deliver::Idle
            && matches!(seat, QueuedSeat::Wake(_))
            && self.seat_reaping(target)
        {
            return refuse(format!("{who}: the previous pane is still stopping; wait for cleanup"));
        }
        if deliver == Deliver::Immediately {
            if let Some(why) = self.immediate_refusal(target) {
                return refuse(format!(
                    "{who} {why}; ask_agent with deliver now sends the words \
                         at once without it."
                ));
            }
        }
        // A watch or a crown-started seat permits sends within the wake limits.
        let held_because = self.crown_ask_hold(ticket, target, &seat);
        let sends = held_because.is_none();
        if sends
            && deliver.at_once()
            && matches!(seat, QueuedSeat::Pane(id) if self.merge_input_out(id))
        {
            return Response::Err { message: PROMPT_WAITING.into() };
        }
        // A second ask while the first is out with the agent (T-938):
        // refused, naming it, so a resend never puts a second copy in
        // behind the board's back. One still on the queue is replaced.
        // A steer is not a resend (T-974): `now` or `immediately` into
        // a turn observed running, of an agent the crown sends to, is
        // a person's send-now on its say-so, admitted beside the ask
        // still out as its own (`steer`).
        let steer = self.steer(&seat, deliver, sends);
        if steer != crownask::Steer::Admits {
            let unseen = steer == crownask::Steer::Unseen;
            if let Some(message) = self.crown_ask_blocks(target, &who, unseen) {
                return refuse(message);
            }
        }
        let replaced = self.queued.iter().any(|q| q.key() == target && q.by.is_some());
        let asleep = match seat {
            QueuedSeat::Wake(id) => Some(id),
            _ => None,
        };
        let words = mesimon_core::crownact::words_key(&text);
        if let Err(message) = self.park_ask(target, seat, text, Asker::Agent(ticket), false, plan) {
            return refuse(message);
        }
        // The turn these words begin is the one `expect_secs` times
        // (T-973), by the ask `park_ask` just minted.
        if let Some(secs) = expect_secs {
            let ask = self.crown_asks.get(target).and_then(|l| l.last()).map(|a| a.id);
            self.arm_expect(target, ask, secs);
        }
        let mut held_for_person = !sends;
        if let Some(q) = self.queued.iter_mut().find(|q| q.key() == target) {
            q.sends = sends;
            q.deliver = deliver;
            // Its agent is on a question (T-565): `park_ask` held
            // the words, and the send stays a person's — after the
            // answer, which may change them.
            held_for_person = q.held_for_person();
        }
        let held_because =
            held_because.or_else(|| held_for_person.then(|| QUESTION_HOLD.to_string()));
        let road = match (held_for_person, deliver) {
            (true, _) => AskRoad::HeldForPerson,
            (false, _) if self.tree_held(target.ticket) => AskRoad::Queued,
            (false, Deliver::Now) => AskRoad::SentNow,
            (false, Deliver::Immediately) => AskRoad::SentImmediately,
            (false, Deliver::Idle) => AskRoad::Queued,
        };
        self.feed.board_outcome(
            "agent",
            if replaced { "ask_agent_replaced" } else { "ask_agent" },
            Some(target.ticket),
            road.word(),
        );
        // The act is the record; the bolt waits for the words to go
        // in (T-1486): a queued or held ask lights nothing, and its
        // ticket's page counts it instead.
        self.crown_act(
            ticket,
            target.ticket,
            "asked",
            ActExtra {
                words: Some(words),
                detail: self.seat_helper(target).unwrap_or_default(),
                ..ActExtra::default()
            },
        );
        match road {
            // Sent now (T-600): the person's `^y` on the parked words,
            // made by the board on the crown's say-so — a pane takes
            // them mid-turn (the mod's `submit`, or the composer's
            // paste), a parked agent is woken with them. The turn
            // that takes them is the crown's answer, as after `^y`.
            // Immediately (T-601) is the same send with Claude Code's
            // send-now over the words (`send_queued_ask` reads the
            // entry's level).
            AskRoad::SentNow | AskRoad::SentImmediately => {
                if let Response::Err { message } = self.dispatch_queued_ask(target, None) {
                    if clears_review {
                        self.take_queued_where(target, |q| q.by == Some(ticket), "board");
                        self.persist_queue();
                        let why = message.split(" ∙ the words stay queued").next();
                        let why = why.unwrap_or(&message);
                        return refuse(format!("{who}: {why} ∙ /clear was not sent"));
                    }
                    return refuse(message);
                }
                if deliver == Deliver::Now {
                    self.arm_codex_retry(target);
                }
                // The ask by its id, and any still out beside it
                // (T-974): the feed says which record went.
                let ask = self.crown_ask_sent_id(target);
                let beside = self.crown_asks_beside(target);
                self.feed.board_ask(
                    "agent",
                    "ask_agent_sent",
                    Some(target.ticket),
                    Some(deliver.word()),
                    ask,
                    &beside,
                );
            }
            // An idle agent takes the words now, and the card lights
            // `sent`; a busy one when its turn ends, as a person's
            // queued ask would.
            AskRoad::Queued => {
                self.drain_queue();
            }
            AskRoad::HeldForPerson => {}
        }
        // A parked agent's words are its wake (T-880): gone from the
        // queue and the seat no longer asleep (or its resume waiting
        // on the worktree) is woken; still queued wakes it when sent.
        // A wake that failed says neither, and the feed has it.
        let wake = asleep.and_then(|id| {
            if self.queued.iter().any(|q| q.key() == target && q.by == Some(ticket)) {
                Some(AskWake::WhenSent)
            } else if !matches!(self.seat_at(target), QueuedSeat::Wake(_))
                || self.pending_resumes.iter().any(|p| p.session == id)
            {
                Some(AskWake::Woken)
            } else {
                None
            }
        });
        // The stamp is read after: a wake moves the agent's state,
        // which the stamp covers.
        self.broadcast();
        let seen = self.receipt_seen(target, Some(write));
        if let Some(ask) = self.crown_asks.get(target).and_then(|l| l.last()) {
            self.allow_receipt_prompt(target, crownreceipt::Prompt::Ask(ask.id));
        }
        Response::AgentAsked {
            key,
            helper: self.seat_helper(target),
            replaced,
            seat_before,
            seen: Some(seen),
            held_for_person,
            held_because,
            road: Some(road),
            wake,
            asked: self.crown_asked_view(target),
        }
    }
}

/// `Command::AgentHelper`'s fields.
pub(super) struct HelperCall {
    pub(super) key: String,
    pub(super) helper: String,
    pub(super) tier: Option<String>,
    pub(super) seen: Option<String>,
    pub(super) act: HelperAct,
}

/// A start of a helper the ticket does not have yet.
struct FreshStart {
    target: ulid::Ulid,
    key: String,
    name: String,
    seen: Option<String>,
    text: String,
    expect_secs: Option<u64>,
}
