//! The duplicate-agent guard across the person's computers (T-1612 D2).
//!
//! A ticket another computer of the seat holds, by a session record or a
//! worktree there, is that computer's, awake or with its lid closed: a quiet
//! presence still holds it, until a newer one releases it or the computer
//! leaves the seat. A start here is refused for every road (a person, a
//! phone, a column rule, the crown), naming that computer and whether it
//! reads running or asleep. Only the person at this computer's keyboard
//! takes a ticket over (`SpawnSessionTakeover`, `Action::Seat`, allowed to
//! `Principal::Local` alone): no agent, rule or phone can ask for it.
use super::*;

/// The refusal's words: what the board does, and where the ticket starts.
pub(super) fn refusal(key: &str, host: &str, awake: bool) -> String {
    let state = crate::team::seat_plane::state_word(awake);
    format!(
        "{key} is held on {host} ({state}): its session or worktree is on that computer, \
         and a start here would run a second agent for it. It starts or wakes on {host}."
    )
}

/// The refusal where a sibling's presence overflowed: it may hold the ticket.
pub(super) fn overflow_refusal(key: &str, host: &str) -> String {
    format!(
        "{key} may be held on {host}: it holds more tickets than its presence lists, \
         and a start here could run a second agent for one. It starts once {host} \
         holds fewer."
    )
}

impl Daemon {
    /// Why a start of `ticket` here is refused: another of the person's
    /// computers holds it. `None` where nothing does, or where the person
    /// confirmed taking it over.
    pub(super) fn seat_start_refusal(&self, ticket: ulid::Ulid) -> Option<String> {
        if self.seat_takeover_armed(ticket) {
            return None;
        }
        let key = self.board.ticket(ticket).map(|t| t.short_key.clone()).unwrap_or_default();
        let Some((host, awake)) =
            self.seat_remote_owner(ticket).or_else(|| self.seat_test_hold(ticket))
        else {
            // A sibling holding more than its presence lists may hold this
            // one too (T-1627): refused until it lists them all.
            return self.seat_overflowing().map(|host| overflow_refusal(&key, &host));
        };
        Some(refusal(&key, &host, awake))
    }

    /// `MESIMON_TEST_SEAT_HOLD` (the rig's SG1): a JSON file naming tickets,
    /// by ULID or key, that another computer of the seat holds,
    /// `{"T-5": {"host": "Studio", "awake": false}}`, so a crown on a board
    /// with no second computer meets the refusal a linked one would give.
    fn seat_test_hold(&self, ticket: ulid::Ulid) -> Option<(String, bool)> {
        let path = std::env::var_os("MESIMON_TEST_SEAT_HOLD")?;
        let held: serde_json::Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        let t = self.board.ticket(ticket)?;
        let entry = held.get(t.id.to_string()).or_else(|| held.get(&t.short_key))?;
        let host = mesimon_core::text::scrub_text(entry.get("host")?.as_str()?);
        Some((host, entry.get("awake").and_then(serde_json::Value::as_bool).unwrap_or(false)))
    }

    /// `Command::SpawnSessionTakeover`: the person's start of a ticket
    /// another computer holds, here: this computer resumes its own parked or
    /// exited agent, or starts one on an empty ticket. From then this computer is its latest
    /// holder, so the other refuses its own wake.
    pub(super) fn spawn_session_takeover(
        &mut self,
        ticket: ulid::Ulid,
        kind: SessionKind,
        submit_prompt: bool,
        plan: bool,
    ) -> Response {
        let kind = if kind.is_agent() {
            self.tier_book().start_provider(ticket).session_kind()
        } else {
            kind
        };
        let from = self.seat_remote_owner(ticket).map(|(h, _)| h).unwrap_or_default();
        let resume = self
            .board
            .agent_or_corpse(ticket)
            .filter(|s| {
                kind.is_agent()
                    && matches!(s.state, SessionState::Sleeping | SessionState::Exited { .. })
            })
            .map(|s| s.id);
        self.seat_arm_takeover(Some(ticket));
        let answer = match resume {
            Some(id) => self.resume_session_in(id, false, plan),
            None => {
                self.spawn_session(ticket, kind, submit_prompt, None, SpawnSource::Ordinary, plan)
            }
        };
        self.seat_arm_takeover(None);
        if matches!(answer, Response::Spawned { .. } | Response::Provisioning) {
            if let Some(id) = resume {
                self.cancel_pending_takeover(id);
            }
            self.seat_took_over(ticket);
            self.feed.board_detail("person", "seat_takeover", "started", &from);
        }
        answer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unresumable_agent_can_be_dismissed_and_restarted() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _rx) = queued_person_push_tests::daemon(dir.path());
        d.queued.clear();
        let Response::Created { id: ticket } = d.create_ticket(
            &Principal::Local,
            "TODO".into(),
            "lost directory".into(),
            Some(WorkspaceStrategy::SharedCheckout),
            None,
        ) else {
            panic!("ticket");
        };
        let s = &mut d.board.sessions[0];
        let id = s.id;
        s.ticket = ticket;
        s.cwd = dir.path().join("gone").display().to_string();
        s.set_state(SessionState::Exited { reason: ExitReason::Crashed });
        let refused = d.resume_session_in(id, true, false);
        assert!(
            matches!(&refused, Response::Err { message } if message.contains("cannot resume")),
            "{refused:?}"
        );

        // Hold the new launch at provisioning to observe acceptance without a pane.
        d.board.ticket_mut(ticket).unwrap().workspace = Some(WorkspaceStrategy::Worktree);
        d.tearing_down.insert(ticket);
        let spawn = |d: &mut Daemon| {
            d.spawn_session(ticket, SessionKind::Codex, false, None, SpawnSource::Ordinary, false)
        };
        assert!(matches!(spawn(&mut d), Response::Err { .. }));
        assert!(d.pending_spawns.is_empty());
        assert!(matches!(d.kill_session(id), Response::Ok));
        assert!(matches!(spawn(&mut d), Response::Provisioning));
        assert_eq!(d.pending_spawns.len(), 1);

        // A late snapshot cannot let that ordinary request replace a newly
        // visible exited agent when the wait ends.
        d.board.sessions[0].set_state(SessionState::Exited { reason: ExitReason::Crashed });
        d.replay_worktree_waiters(ticket);
        assert!(d.pending_spawns.is_empty());
        assert_eq!(d.board.dead_agent(ticket).unwrap().id, id);
    }

    #[test]
    fn the_refusal_names_the_computer_and_its_state_and_offers_no_takeover() {
        let asleep = refusal("T-7", "Studio", false);
        assert!(asleep.starts_with("T-7 is held on Studio (asleep)"), "{asleep}");
        assert!(!asleep.contains("over"), "no road past it is offered: {asleep}");
        assert!(refusal("T-7", "Studio", true).contains("(running)"));
        let overflow = super::overflow_refusal("T-7", "Studio");
        assert!(overflow.starts_with("T-7 may be held on Studio"), "{overflow}");
    }
}
