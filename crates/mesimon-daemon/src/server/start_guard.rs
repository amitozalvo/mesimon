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

/// The refusal's words. The crown's say what the board does and stop; a
/// person's also name the takeover, which is theirs alone.
pub(super) fn refusal(key: &str, host: &str, awake: bool, crown: bool) -> String {
    let state = crate::team::seat_plane::state_word(awake);
    let base = format!(
        "{key} is held on {host} ({state}): its session or worktree is on that computer, \
         and a start here would run a second agent for it. It starts or wakes on {host}."
    );
    if crown {
        base
    } else {
        format!("{base} Taking it over on this computer is a separate confirmation.")
    }
}

impl Daemon {
    /// Why a start of `ticket` here is refused: another of the person's
    /// computers holds it. `None` where nothing does, or where the person
    /// confirmed taking it over.
    pub(super) fn seat_start_refusal(
        &self,
        ticket: ulid::Ulid,
        started_by: Option<ulid::Ulid>,
    ) -> Option<String> {
        if self.seat_takeover_armed(ticket) {
            return None;
        }
        let (host, awake) =
            self.seat_remote_owner(ticket).or_else(|| self.seat_test_hold(ticket))?;
        let key = self.board.ticket(ticket).map(|t| t.short_key.clone()).unwrap_or_default();
        Some(refusal(&key, &host, awake, started_by.is_some()))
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
    /// another computer holds, here. That computer keeps what it has.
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
        self.seat_arm_takeover(Some(ticket));
        let answer = self.spawn_session(ticket, kind, submit_prompt, None, None, plan);
        self.seat_arm_takeover(None);
        if matches!(answer, Response::Spawned { .. }) {
            let detail = self.seat_remote_owner(ticket).map(|(h, _)| h).unwrap_or_default();
            self.feed.board_detail("person", "seat_takeover", "started", &detail);
        }
        answer
    }
}

#[cfg(test)]
mod tests {
    use super::refusal;

    #[test]
    fn the_refusal_names_the_computer_and_its_state_and_offers_no_road_to_the_crown() {
        let crown = refusal("T-7", "Studio", false, true);
        assert!(crown.starts_with("T-7 is held on Studio (asleep)"), "{crown}");
        assert!(!crown.contains("over"), "the crown is offered no takeover: {crown}");
        let person = refusal("T-7", "Studio", true, false);
        assert!(person.contains("(running)") && person.contains("Taking it over"), "{person}");
    }
}
