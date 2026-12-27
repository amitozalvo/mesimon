//! Starting and waking a helper (T-2033), and the folder one runs in.
//!
//! A helper works in its ticket's folder. Once the ticket's worktree was
//! freed its branch has usually landed, so a helper there reads the main
//! checkout instead of having the tree cut again, and waits its turn for that
//! checkout as any other agent on it does.

use super::*;
use mesimon_core::command::{BOUND_SESSION_ENDED, BOUND_SESSION_GONE};
use mesimon_core::helper::HelperDef;

/// `words` behind the helper's own prompt, where `def` is the one its
/// conversation never took.
pub(super) fn behind_prompt(
    def: Option<&HelperDef>,
    words: Option<String>,
) -> Result<Option<String>, String> {
    match def {
        Some(def) => mesimon_core::command::sanitize_prompt(
            &def.first_prompt(words.as_deref().unwrap_or_default()),
        ),
        None => Ok(words),
    }
}

impl Daemon {
    /// Whether a helper of `ticket` runs on the main checkout because the
    /// ticket's own worktree was freed. A removal still under way is waited
    /// for (`resolve_spawn_cwd`).
    pub(super) fn helper_on_root(&self, ticket: ulid::Ulid) -> bool {
        self.worktrees.get(&ticket).is_some_and(|b| b.status == BindingStatus::Evicted)
            && !self.tree_busy(&ticket)
    }

    /// The seat words bound to `session` go to (T-2034), while it is still the
    /// one there: the agent that has the seat, or the one that ended in it
    /// with nobody in its place where the sender knew it had (`resume`).
    pub(super) fn bound_seat(
        &self,
        ticket: ulid::Ulid,
        session: uuid::Uuid,
        resume: bool,
    ) -> Result<SeatKey, String> {
        match self.board.bound_session(ticket, session) {
            None => Err(BOUND_SESSION_GONE.to_string()),
            Some(s) if !resume && !s.state.is_live() => Err(BOUND_SESSION_ENDED.to_string()),
            Some(s) => Ok(s.seat_key()),
        }
    }

    /// Words for helper `id` wait in the queue rather than go now: it is still
    /// starting, is owed other words, or waits for the main checkout.
    pub(super) fn helper_words_wait(&self, id: uuid::Uuid) -> bool {
        let Some(rec) = self.board.session(id) else { return false };
        (rec.state.has_pane()
            && (matches!(rec.state, SessionState::Spawning)
                || rec.agy_starting()
                || self.owed.contains_key(&id)
                || (self.tier_owed(id) && !self.session_at_rest(id))))
            || self.waits_for_root(id)
    }

    /// The definition whose text helper `id` was never given.
    pub(super) fn helper_first_prompt(&self, id: uuid::Uuid) -> Option<HelperDef> {
        let rec = self.board.session(id)?;
        let def = self.board.helper_named(rec.role.as_deref()?)?;
        self.first_prompt_owed(rec).then(|| def.clone())
    }

    /// The folder `rec`'s next wake runs in.
    pub(super) fn wake_cwd(&self, rec: &SessionRecord) -> String {
        if rec.role.is_some() && self.helper_on_root(rec.ticket) {
            self.paths.repo_root.display().to_string()
        } else {
            rec.cwd.clone()
        }
    }

    /// A worktree freed since a helper's wake was queued moves the wait to the
    /// main checkout.
    pub(super) fn follow_freed_worktrees(&mut self) {
        for i in 0..self.queued.len() {
            let QueuedSeat::Wake(id) = self.queued[i].seat else { continue };
            let Some(rec) = self.board.session(id).filter(|s| s.role.is_some()) else { continue };
            let cwd = self.wake_cwd(rec);
            self.queued[i].cwd = cwd;
        }
    }

    /// No agent works on the main checkout, as the ask queue reads it.
    pub(super) fn root_quiet(&self) -> bool {
        let root = self.paths.repo_root.to_string_lossy();
        self.checkout_holders(&root).is_empty() && !self.checkout_unresolved(&root)
    }

    /// Whether words or a wake for helper `id` wait for the main checkout
    /// (T-2033): it runs there because its ticket's worktree was freed, and
    /// another agent is at work on it or cannot be proved quiet. A helper of a
    /// ticket set to the shared checkout is the person's to send to, as that
    /// ticket's primary is.
    pub(super) fn waits_for_root(&self, id: uuid::Uuid) -> bool {
        let Some(rec) = self.board.session(id).filter(|s| s.role.is_some()) else { return false };
        let cwd = if rec.state.has_pane() { rec.cwd.clone() } else { self.wake_cwd(rec) };
        std::path::Path::new(&cwd) == self.paths.repo_root
            && !self.shared_checkout(rec.ticket)
            && (self.others_work_on(&cwd, id)
                || self.board.sessions.iter().any(|s| {
                    s.id != id
                        && s.cwd == cwd
                        && s.kind.is_agent()
                        && s.state.has_pane()
                        && matches!(s.state, SessionState::Unknown { .. })
                }))
    }

    /// A wake with no words for a parked helper that has to wait for the main
    /// checkout: queued behind the agent there, or behind the words already
    /// queued for it. `None` wakes it now.
    pub(super) fn bare_wake_waits(&mut self, id: uuid::Uuid) -> Option<Response> {
        let rec = self.board.session(id)?;
        if rec.state.has_pane() || rec.codex_stopping || !self.waits_for_root(id) {
            return None;
        }
        let key = rec.seat_key();
        if self.queued.iter().any(|q| q.key() == key) {
            // The person asks for the wake that waits there: theirs now.
            for q in self.queued.iter_mut().filter(|q| q.key() == key) {
                q.wakes_for = None;
            }
            return Some(self.drain_ask_and_reply(key, "wake", false));
        }
        Some(self.enqueue_ask(key, QueuedSeat::Wake(id), String::new(), false, false))
    }

    /// What a helper's start on the main checkout meets there: a person's
    /// waits in the queue behind the agent at work, any other is refused with
    /// who holds it. `None` starts it now.
    pub(super) fn root_start_waits(
        &mut self,
        ticket: ulid::Ulid,
        slot: &HelperSlot,
        kind: SessionKind,
        prompt: &Option<String>,
        source: SpawnSource,
        plan: bool,
    ) -> Option<Response> {
        if let Some(crown) = source.started_by() {
            return self.root_held(crown).map(|message| Response::Err { message });
        }
        if self.root_quiet() {
            return None;
        }
        let seat = QueuedSeat::Start(kind.provider()?, Some(slot.clone()));
        let key = HelperSlot::key(ticket, Some(slot));
        Some(self.enqueue_ask(key, seat, prompt.clone().unwrap_or_default(), false, plan))
    }

    /// Why the crown on `crown` starts or wakes no helper on the main checkout
    /// of a freed worktree's ticket now: another agent holds it.
    pub(super) fn root_held(&self, crown: ulid::Ulid) -> Option<String> {
        self.checkout_held(&[crown]).map(|who| {
            format!("{who}, where this helper would run: its ticket's worktree was freed")
        })
    }

    /// Who works on the main checkout besides `besides`, as a clause.
    pub(super) fn checkout_held(&self, besides: &[ulid::Ulid]) -> Option<String> {
        let root = self.paths.repo_root.to_string_lossy();
        let reserved = self.crown_checkout_reservations();
        let holders = mesimon_core::crown::checkout_holders(&self.board, &root, besides, &reserved);
        let by = Principal::Automation { rule: "helper_start".into() };
        mesimon_core::crown::checkout_refusal(&by, &holders)
    }

    /// The tree a start or a wake waited on is gone. A primary agent has it
    /// cut again, and its helpers go with it; helpers alone run on the main
    /// checkout.
    pub(super) fn after_tree_gone(&mut self, ticket: ulid::Ulid) {
        let spawns = self.pending_spawns.iter().filter(|s| s.ticket == ticket).map(|s| s.key());
        let resumes = self
            .pending_resumes
            .iter()
            .filter(|r| r.ticket == ticket)
            .map(|r| self.seat_key_of(r.session, ticket));
        let waiting: Vec<SeatKey> = spawns.chain(resumes).collect();
        if waiting.is_empty() {
            return;
        }
        if self.helper_on_root(ticket) && !waiting.iter().any(|k| k.is_primary()) {
            self.replay_worktree_waiters(ticket);
        } else {
            self.queue_provision(ticket);
        }
    }

    /// `Command::StartHelper`: the helper `name` on `ticket` at `tier`, told
    /// `text`. One already there on that tier takes the words, woken if it is
    /// parked; a definition is needed only for a new one.
    pub(super) fn start_helper(
        &mut self,
        ticket: ulid::Ulid,
        name: &str,
        tier: Option<String>,
        text: &str,
    ) -> Response {
        self.try_start_helper(ticket, name, tier, text)
            .unwrap_or_else(|message| Response::Err { message })
    }

    fn try_start_helper(
        &mut self,
        ticket: ulid::Ulid,
        name: &str,
        tier: Option<String>,
        text: &str,
    ) -> Result<Response, String> {
        self.open_ticket(ticket).map_err(str::to_string)?;
        self.helper_tools_on(ticket)?;
        let words = mesimon_core::command::sanitize_prompt(text)?;
        let def = self.board.helper_named(name).cloned();
        let tier = match tier {
            Some(id) => id,
            None => self.helper_tier_here(ticket, name)?,
        };
        if let Some(id) = self.board.helper_in_slot(ticket, name, &tier).map(|s| s.id) {
            return self.tell_helper(id, words);
        }
        let Some(def) = def else {
            return Err(format!(
                "no helper {} on this board",
                mesimon_core::text::scrub_text(name)
            ));
        };
        let kind = self
            .tier_book()
            .get(&tier)
            .ok_or_else(|| {
                format!("no tier {} on this machine", mesimon_core::text::scrub_text(&tier))
            })?
            .provider
            .session_kind();
        let prompt = behind_prompt(Some(&def), words)?;
        let slot =
            HelperSlot { session: uuid::Uuid::new_v4(), role: def.name, tier, def: Some(def.id) };
        Ok(self.spawn_in_seat(ticket, Some(slot), kind, true, prompt, SpawnSource::Ordinary, false))
    }

    /// A helper works through the board's tools, so it starts only where the
    /// ticket has them.
    pub(super) fn helper_tools_on(&self, ticket: ulid::Ulid) -> Result<(), String> {
        if self.agent_tools_for(ticket) != AgentTools::Off {
            return Ok(());
        }
        Err(if self.board.mcp_tools {
            "agent tools are off in this column, so no helper starts here".into()
        } else {
            "agent tools are off on this board, so no helper starts here".into()
        })
    }

    /// The tier meant by a start that names none: the one the helper is on
    /// here, else the board's default.
    fn helper_tier_here(&self, ticket: ulid::Ulid, name: &str) -> Result<String, String> {
        let on_ticket = |seated: bool| {
            let mut tiers: Vec<String> = self
                .helpers_named(ticket, name)
                .filter(|s| s.holds_agent_seat() == seated)
                .map(|s| s.tier_id().to_string())
                .collect();
            tiers.sort();
            tiers.dedup();
            tiers
        };
        let mut tiers = on_ticket(true);
        if tiers.is_empty() {
            tiers = on_ticket(false);
        }
        match tiers.as_slice() {
            [] => Ok(self.tier_book().default_tier().id),
            [one] => Ok(one.clone()),
            many => {
                let book = self.tier_book();
                let names: Vec<String> =
                    many.iter().map(|t| book.get(t).map_or(t.clone(), |t| t.name)).collect();
                Err(format!(
                    "{} is on this ticket on {}: name the tier",
                    mesimon_core::text::scrub_text(name),
                    names.join(" and ")
                ))
            }
        }
    }

    /// New words for a helper already on its ticket, or none: its pane as it
    /// stands, or a plain wake.
    pub(super) fn tell_helper(
        &mut self,
        id: uuid::Uuid,
        words: Option<String>,
    ) -> Result<Response, String> {
        let rec = self.board.session(id).ok_or("no such session")?;
        let (key, paned) = (rec.seat_key(), rec.state.has_pane());
        // A conversation that never took its first prompt is still owed it.
        let words = behind_prompt(self.helper_first_prompt(id).as_ref(), words)?;
        let Some(text) = words else {
            if paned {
                return Ok(Response::Spawned { id, fresh: false });
            }
            let reply = self.bare_wake_waits(id).unwrap_or_else(|| {
                self.resume_session_for(id, false, false, self.resume_cause(id))
            });
            self.person_woke(Some(id), &reply);
            return Ok(reply);
        };
        let seat = if paned { QueuedSeat::Pane(id) } else { QueuedSeat::Wake(id) };
        let reply = if self.helper_words_wait(id) {
            self.enqueue_ask(key, seat, text, false, false)
        } else {
            self.ahead_of_queue(key, "queued_ask_dropped", "local", |d| {
                d.deliver(key, seat, text, Ack::PROMPT, false, false)
            })
        };
        // Ownership follows the person's wake even when the checkout
        // won't be free until another crown is worn.
        if !paned {
            self.person_woke(Some(id), &reply);
        }
        Ok(reply)
    }

    /// No prompt ever reached this conversation, and none is on its way.
    fn first_prompt_owed(&self, rec: &SessionRecord) -> bool {
        if self.owed.contains_key(&rec.id) || rec.agy_starting() || rec.claude_has_prompted {
            return false;
        }
        if rec.kind == SessionKind::Codex {
            return !rec.codex_has_run_turn
                && crate::agents::codex::parked_on_empty_thread(&self.paths, rec);
        }
        crate::agents::adapter(rec.kind).is_some_and(|a| a.history_missing(rec))
    }

    /// A person's answer waits for a parked helper (T-2033): wake it, once its
    /// checkout is free. The answer stays queued and goes in when the woken
    /// agent takes words. `Err` says it cannot be woken.
    pub(super) fn wake_for_answer(&mut self, id: uuid::Uuid) -> Result<(), String> {
        let Some(rec) = self.board.session(id) else { return Ok(()) };
        let on_root = std::path::Path::new(&self.wake_cwd(rec)) == self.paths.repo_root;
        if rec.role.is_none()
            || !matches!(rec.state, SessionState::Sleeping)
            || rec.codex_stopping
            || self.reaping.contains_key(&rec.sid16())
            || self.pending_resumes.iter().any(|r| r.session == id)
            || self.queued.iter().any(|q| q.key() == rec.seat_key())
            || (on_root && !self.root_quiet())
        {
            return Ok(());
        }
        let ticket = rec.ticket;
        match self.resume_session_for(id, false, false, ResumeCause::ParkedWake) {
            Response::Err { message } | Response::NeedsConfirm { message } => {
                self.feed.board_outcome("daemon", "helper_wake_failed", Some(ticket), &message);
                Err(message)
            }
            _ => {
                self.feed.board("daemon", "helper_woken_for_answer", Some(ticket));
                Ok(())
            }
        }
    }
}
