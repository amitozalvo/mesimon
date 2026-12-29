//! The crown refuses a permission (T-2083): `deny_permission` on a prompt an
//! agent the crown started stopped on, with words the agent goes on with. A
//! person alone allows one, and nothing here can:
//!
//! - the call carries words and no decision (`Command::AgentDenyPermission`);
//! - on the hook road a Claude agent's held `mesimon approve` is written
//!   `PermissionReply::Deny`, a shape with no allow;
//! - in an agy or Codex pane the keys are `DenyKey`'s, each sent by the tmux
//!   server only while the pane still shows the prompt, and only after a
//!   fresh read whose lines hash to the handle the crown read. Escape is
//!   those prompts' own `No` (measured on agy 1.6.4 and Codex 0.177.3). An
//!   agy file edit ignores it, so there the cursor walks down to the `No` row
//!   and the server presses Enter only with the cursor on it. A layout the
//!   reader does not know gets no key.
//!
//! The person's answer wins: a prompt answered, replaced or redrawn answers
//! to no handle handed out before, a paired phone's answer refuses the call
//! or takes over its walk, and a person at the pane ends it.
//!
//! agy and Codex take no reason with a denial, so the words go into the
//! empty box after it: never before the prompt is seen gone, since the Enter
//! after words typed at an agy edit's prompt accepts the edit, and before the
//! interrupted turn settles, so they start the turn that goes on. A Claude
//! agent reads them as the denial's reason and its turn never ends.

use super::crownplan::CrownDialog;
use super::mesophon::PermissionScreen;
use super::*;
use mesimon_core::command::AgentPermissionView;

/// The most words a denial carries, in bytes: inside what `mesimon approve`
/// reads whatever JSON escapes.
const DENY_TEXT_MAX_BYTES: usize = 2 * 1024;
/// How much of each field `needs_you.permission` carries.
const FIELD_MAX_BYTES: usize = 2 * 1024;
const PROMPT_MAX_LINES: usize = 40;
/// How long after a key the pane is left to redraw, and takes no other byte:
/// closer, an Escape and the next can read as one key.
const KEY_REST_MS: u64 = 250;
/// The most rows a walk crosses; agy's prompts have at most four.
const MOVES_MAX: u8 = 4;
/// How long the prompt has to leave, and the box to empty, after a denial.
const DENY_CONFIRM_MS: u64 = 8_000;
/// How long the agent has to take the words.
const WORDS_CONFIRM_MS: u64 = 25_000;

const STILL_SHOWN: &str = "prompt_still_shown";

/// The state of an agent that stands at a permission.
const AT_PERMISSION: SessionState = SessionState::RequiresAction { reason: Reason::Permission };

/// The permission prompt an agent the crown started stands at.
pub(super) struct StandingPermission {
    /// What names it, where the board can tell which prompt it is.
    pub(super) handle: Option<String>,
    pub(super) view: AgentPermissionView,
    /// The next key that refuses it in the pane; none on the hook road.
    key: Option<mesimon_backend_tmux::DenyKey>,
}

/// What became of one key of a refusal.
enum Pressed {
    /// The key that refuses went in.
    Decided,
    /// The cursor moved toward `No`.
    Moved,
    /// The prompt, the pane or its being nobody's no longer held: no key.
    Held,
    Unreachable(String),
}

/// One refusal on its way, keyed by the worker's session.
pub(super) struct CrownDenial {
    crown: ulid::Ulid,
    session: uuid::Uuid,
    seat: SeatKey,
    handle: String,
    pane: Option<String>,
    text: String,
    reply: Option<Sender<ClientReply>>,
    step: Step,
    /// When `step` began, or its last key went in.
    at: u64,
    /// Keys that moved the cursor so far.
    moves: u8,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    /// The cursor is on its way to the prompt's `No`; nothing is decided.
    Walking,
    /// The denial with its words went down the hook road.
    Told,
    /// The deciding key went in; the words wait for the prompt to leave.
    Denied,
    /// The words went in after it.
    Redirecting,
}

impl Daemon {
    /// The prompt `id` stands at, for the crown: only an agent the crown
    /// started, and only while it stands at a permission. Reads an agy or
    /// Codex pane, so never on the tick.
    pub(super) fn standing_permission(&self, id: uuid::Uuid) -> Option<StandingPermission> {
        let rec = self.board.session(id)?;
        if rec.started_by.is_none() || !rec.kind.is_agent() || rec.state != AT_PERMISSION {
            return None;
        }
        let call = self.permission_call(id);
        let mut view =
            call.as_ref().map(|(_, tool, input)| permission_view(tool, input)).unwrap_or_default();
        let named = call.map(|(request, ..)| request);
        let mut key = None;
        let handle = if rec.kind == SessionKind::Claude {
            // The hook road names its prompt; a subagent's, or one the
            // daemon's restart let go of, has none.
            if named.is_none() {
                view.summary = rec.detail.as_deref().map(bounded);
            }
            named.map(|request| handle_of(id, &request, rec.waiting_since, ""))
        } else {
            self.permission_screen(id).map(|screen| {
                view.prompt = prompt_lines(&screen);
                key = Some(screen.deny);
                let request = named.unwrap_or_default();
                handle_of(id, &request, rec.waiting_since, &screen.text())
            })
        };
        Some(StandingPermission { handle, view, key })
    }

    /// The seat on `ticket` whose standing permission `handle` names.
    pub(super) fn permission_of_handle(&self, ticket: ulid::Ulid, handle: &str) -> Option<SeatKey> {
        let named =
            |s: &&SessionRecord| s.ticket == ticket && handle.starts_with(&handle_head(s.id));
        self.board.sessions.iter().find(named).map(SessionRecord::seat_key)
    }

    /// The crown's `deny_permission`, past the gates `handle_agent` runs
    /// first (the crown, never its own seat, the stamp, `authorize`). The
    /// denial goes out here, in the same writer turn as the read that found
    /// the prompt standing. `Ok` is the worker's session; the receipt waits
    /// (`crown_denial_park_reply`).
    pub(super) fn crown_deny_permission(
        &mut self,
        crown: ulid::Ulid,
        session: uuid::Uuid,
        dialog: &CrownDialog,
        text: &str,
    ) -> std::result::Result<uuid::Uuid, String> {
        let CrownDialog { seat, who, key, handle, .. } = dialog;
        let text = mesimon_core::text::scrub_lines(text).trim().to_string();
        if text.is_empty() {
            return Err("deny_permission needs text, the words the agent goes on with".into());
        }
        if text.len() > DENY_TEXT_MAX_BYTES {
            return Err(format!(
                "text is {} bytes; a denial carries at most {DENY_TEXT_MAX_BYTES}",
                text.len()
            ));
        }
        if text.starts_with(['/', '!']) {
            return Err("text is words for the agent: an agent's box runs a leading / or ! as a \
                        command"
                .into());
        }
        let Some(rec) = self.board.seat(*seat) else {
            return Err(format!("{key} has no agent, so no permission to deny"));
        };
        if rec.started_by.is_none() {
            return Err(format!(
                "a person started {who}, and its permissions are the person's, in the pane or \
                 from Remote Control"
            ));
        }
        let (id, kind, sid, pane) = (rec.id, rec.kind, rec.sid16(), rec.pane_key.clone());
        match rec.state {
            SessionState::RequiresAction { reason: Reason::Permission } => {}
            SessionState::RequiresAction { reason } => {
                return Err(format!(
                    "{who} is stopped on a {}, not a permission; deny_permission refuses the \
                     permission get_ticket shows in needs_you",
                    agent_reason_word(reason)
                ));
            }
            ref other => {
                return Err(format!(
                    "{who} is not stopped on a permission (it is {}); a person may have \
                     answered it",
                    agent_state_word(other)
                ));
            }
        }
        if self.crown_may_answer(crown, session, seat.ticket, id, Reason::Permission).is_none() {
            return Err(format!("{who}'s permission is not this session's to deny"));
        }
        if self.crown_denials.contains_key(&id) {
            return Err(format!("a denial for {who}'s permission is already on its way"));
        }
        if self.answer_claimed(id) {
            return Err(format!("the person's answer to {who}'s permission is already on its way"));
        }
        if self.person_at_pane(&sid) {
            return Err(format!(
                "a person has {who}'s pane open, and its permission is theirs while they do"
            ));
        }
        // Last, and nothing between it and the denial: the prompt now
        // standing is the one the crown read.
        let Some(standing) = self.standing_permission(id).and_then(|p| p.handle) else {
            return Err(format!(
                "the board cannot tell which permission prompt {who} shows, so only its pane \
                 answers it"
            ));
        };
        if standing != *handle {
            return Err("permission changed; read get_ticket again".into());
        }
        let step = if kind == SessionKind::Claude {
            if !self.deny_down_hook(id, &text) {
                return Err(format!(
                    "{who}'s permission is no longer waiting on the board; read get_ticket again"
                ));
            }
            // The turn that reads the denial goes on, so it is the crown's
            // from here.
            self.mark_turn(*seat, TurnAsk::Crown(crown));
            Step::Told
        } else {
            match self.press_deny(id, &sid, pane.as_deref(), handle) {
                Pressed::Decided => Step::Denied,
                Pressed::Moved => Step::Walking,
                Pressed::Held => {
                    return Err("permission changed; read get_ticket again".into());
                }
                Pressed::Unreachable(why) => {
                    return Err(format!("could not reach {who}'s pane: {why}"));
                }
            }
        };
        self.crown_denials.insert(
            id,
            CrownDenial {
                crown,
                session,
                seat: *seat,
                handle: handle.clone(),
                pane,
                text,
                reply: None,
                step,
                at: now_ms(),
                moves: 0,
            },
        );
        Ok(id)
    }

    /// The next key that refuses the prompt `handle` names, read off the pane
    /// now and pressed only while it still stands there.
    fn press_deny(&self, id: uuid::Uuid, sid: &str, pane: Option<&str>, handle: &str) -> Pressed {
        use mesimon_backend_tmux::DenyKey;
        let Some(standing) = self.standing_permission(id) else { return Pressed::Held };
        let (Some(key), Some(pane)) = (standing.key, pane) else { return Pressed::Held };
        if standing.handle.as_deref() != Some(handle) {
            return Pressed::Held;
        }
        match self.backend.deny_key(sid, pane, key) {
            Ok(true) if key == DenyKey::Down => Pressed::Moved,
            Ok(true) => Pressed::Decided,
            Ok(false) => Pressed::Held,
            Err(e) => Pressed::Unreachable(e.to_string()),
        }
    }

    /// Whether the crown's denial on its way to `id` has decided; `None` with
    /// none on its way. Its deciding key goes in the writer turn that marks
    /// it, so no answer comes between the two.
    pub(super) fn crown_denial_decided(&self, id: uuid::Uuid) -> Option<bool> {
        self.crown_denials.get(&id).map(|d| d.step != Step::Walking)
    }

    /// A person answers `id`'s permission: a walk that decided nothing ends.
    pub(super) fn crown_denial_yields(&mut self, id: uuid::Uuid) {
        if self.crown_denial_decided(id) != Some(false) {
            return;
        }
        if let Some(denial) = self.crown_denials.remove(&id) {
            let why = Some("a_person_answered".into());
            self.crown_denial_settled(id, denial, "unknown", why);
        }
    }

    /// The writer's reply for the call that denied `id`'s permission, kept
    /// until it settles. Handed back when there is no such denial.
    pub(super) fn crown_denial_park_reply(
        &mut self,
        id: uuid::Uuid,
        reply: Sender<ClientReply>,
    ) -> Option<Sender<ClientReply>> {
        crownplan::park_in(self.crown_denials.get_mut(&id).map(|d| &mut d.reply), reply)
    }

    /// A refusal of the crown's is on its way into `id`'s pane.
    pub(super) fn crown_denying(&self, id: uuid::Uuid) -> bool {
        self.crown_denials.contains_key(&id)
    }

    /// Take each denial its next step, every tick while there is one.
    pub(super) fn drive_crown_denials(&mut self) -> bool {
        if self.crown_denials.is_empty() {
            return false;
        }
        let now = now_ms();
        let ids: Vec<_> = self.crown_denials.keys().copied().collect();
        let mut changed = false;
        for id in ids {
            let Some(mut denial) = self.crown_denials.remove(&id) else { continue };
            match self.denial_step(id, &mut denial, now) {
                None => _ = self.crown_denials.insert(id, denial),
                Some((status, reason)) => {
                    self.crown_denial_settled(id, denial, status, reason);
                    changed = true;
                }
            }
        }
        changed
    }

    /// What became of `denial`, or `None` while it is still on its way.
    fn denial_step(
        &mut self,
        id: uuid::Uuid,
        denial: &mut CrownDenial,
        now: u64,
    ) -> Option<(&'static str, Option<String>)> {
        let waited = now.saturating_sub(denial.at);
        let settled = |status, reason: &str| Some((status, Some(reason.to_string())));
        let pane = self.board.session(id).filter(|s| s.state.has_pane());
        let Some(rec) = pane.filter(|s| s.pane_key == denial.pane) else {
            let status = match denial.step {
                Step::Walking => "unknown",
                Step::Told => "input_sent",
                Step::Denied | Step::Redirecting => "denied",
            };
            return settled(status, "session_ended");
        };
        let (kind, sid) = (rec.kind, rec.sid16());
        match denial.step {
            Step::Walking => {
                if waited < KEY_REST_MS {
                    return None;
                }
                let CrownDenial { crown, session, seat, .. } = *denial;
                if self
                    .crown_may_answer(crown, session, seat.ticket, id, Reason::Permission)
                    .is_none()
                {
                    return settled("unknown", "state_changed");
                }
                if self.person_at_pane(&sid) {
                    return settled("unknown", A_PERSON_ATTACHED);
                }
                match self.press_deny(id, &sid, denial.pane.as_deref(), &denial.handle) {
                    Pressed::Decided => {
                        (denial.step, denial.at) = (Step::Denied, now);
                        if seat.helper.is_some() {
                            self.control_changed();
                        }
                    }
                    Pressed::Moved if denial.moves < MOVES_MAX => {
                        (denial.moves, denial.at) = (denial.moves + 1, now);
                    }
                    Pressed::Moved | Pressed::Held => {
                        return settled("unknown", "permission_changed");
                    }
                    Pressed::Unreachable(_) => return settled("unknown", "pane_unreachable"),
                }
                None
            }
            Step::Told => {
                // The wait went with the denial: one there now is the next
                // permission, asked before the first settled away.
                if rec.state != AT_PERMISSION || self.permission_call(id).is_some() {
                    return Some(("redirected", None));
                }
                (waited >= DENY_CONFIRM_MS).then_some(("input_sent", None))
            }
            Step::Denied => {
                if waited < KEY_REST_MS {
                    return None;
                }
                let late = waited >= DENY_CONFIRM_MS;
                // Read off the pane whatever the record says by now: words
                // go to no prompt.
                if self.permission_screen(id).is_some() {
                    let standing = self.standing_permission(id).and_then(|p| p.handle);
                    if standing.is_some_and(|handle| handle != denial.handle) {
                        return settled("denied", "another_permission_stands");
                    }
                    // One deciding key, never a second: whatever keeps the prompt
                    // up is the person's to see.
                    return late.then_some(("input_sent", Some(STILL_SHOWN.into())));
                }
                if !self.crown_may_redirect(denial) {
                    return settled("denied", "not_the_crown_s_now");
                }
                if self.person_at_pane(&sid) {
                    return settled("denied", A_PERSON_ATTACHED);
                }
                let empty =
                    crate::panes::composer_screen(&self.backend, &sid, kind == SessionKind::Claude)
                        .is_ok_and(|s| {
                            use crate::agents::{claude::composer::Composer, codex, read_box};
                            match kind {
                                SessionKind::Codex => {
                                    codex::input_ready(&s) && !codex::composer_holds_text(&s)
                                }
                                _ => read_box(kind, &s) == Composer::Empty,
                            }
                        });
                if !empty {
                    return late.then_some(("denied", Some("box_not_empty".into())));
                }
                // Before the attention machine settles the interrupted turn,
                // so the agent reads as going on and not as finished.
                let ack = Ack { by: "agent", ..Ack::PROMPT };
                if let Err(why) = self.paste_at(denial.seat, &denial.text, ack, false) {
                    return Some(("denied", Some(why)));
                }
                if let Some(owed) = self.owed.get_mut(&id) {
                    owed.asked = Some(TurnAsk::Crown(denial.crown));
                }
                self.mark_turn(denial.seat, TurnAsk::Crown(denial.crown));
                (denial.step, denial.at) = (Step::Redirecting, now);
                None
            }
            Step::Redirecting => {
                if rec.unsent.is_some() {
                    return settled("denied", "words_unsent");
                }
                if !self.owed.contains_key(&id) && !rec.pending_submit {
                    return Some(("redirected", None));
                }
                (waited >= WORDS_CONFIRM_MS)
                    .then_some(("input_sent", Some("words_unconfirmed".into())))
            }
        }
    }

    // The refusal has already closed the permission screen. The state
    // machine can still be waiting for the follow-up to resume the turn.
    pub(super) fn redirecting_after_denial(&self, id: uuid::Uuid) -> bool {
        self.crown_denials.get(&id).is_some_and(|denial| {
            matches!(denial.step, Step::Redirecting)
                && self.crown_may_redirect(denial)
                && self.permission_call(id).is_none()
        })
    }

    /// Whether the crown that denied may still speak to that agent.
    fn crown_may_redirect(&self, denial: &CrownDenial) -> bool {
        let by = Principal::Agent { session: denial.session };
        self.board.is_crowned(denial.crown)
            && !authorize(&by, &Action::Mutate, &Resource::Ticket { id: denial.seat.ticket })
                .denied()
            && self.board.seat(denial.seat).is_some_and(|rec| rec.started_by.is_some())
    }

    /// Everyone sees the refusal: the feed's `deny_permission` with its
    /// outcome, `♛ denied permission` on the card, and the agent's line with
    /// the words until the next state edge.
    fn crown_denial_settled(
        &mut self,
        id: uuid::Uuid,
        denial: CrownDenial,
        status: &'static str,
        reason: Option<String>,
    ) {
        let CrownDenial { crown, session, seat, text, reply, .. } = denial;
        if seat.helper.is_some() {
            self.control_changed();
        }
        self.feed.board_outcome("agent", "deny_permission", Some(seat.ticket), status);
        let by = self.board.ticket(crown).map(|t| t.short_key.clone()).unwrap_or_default();
        let said = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let line = format!("permission denied by {by}: {}", capped(said, 160));
        // A prompt that stands was denied by nobody.
        if status != "unknown" && reason.as_deref() != Some(STILL_SHOWN) {
            if let Some(rec) = self.board.sessions.iter_mut().find(|s| s.id == id) {
                rec.detail = Some(line.clone());
                self.crown_answer_lines.insert(id, line);
                self.persist_sessions();
            }
            let extra = ActExtra { detail: text.clone(), ..Default::default() };
            self.crown_mark_with(crown, seat.ticket, "denied permission", extra);
            self.crown_said(seat.ticket, &text);
            self.broadcast();
        }
        let Some(reply) = reply else { return };
        let key = self.board.ticket(seat.ticket).map(|t| t.short_key.clone()).unwrap_or_default();
        let response = Response::AgentPermissionDenied {
            key,
            outcome: status.into(),
            reason,
            seen: Some(self.receipt_seen(seat, None)),
        };
        self.send_parked(reply, session, response);
    }

    /// A permission's wake still owed when the prompt is gone goes unsaid:
    /// the person answered it, and it left nothing to read. The news it was
    /// folded over is said instead.
    pub(super) fn drop_passed_permissions(&mut self) -> bool {
        let stands =
            |seat: SeatKey| self.board.seat(seat).is_some_and(|s| s.state == AT_PERMISSION);
        // Asked before it is written: a `&mut` marks the ledger (T-839).
        let passed =
            |w: &CrownWake| w.cause == crownwake::WakeCause::Permission && !stands(w.worker);
        if !self.crown_wakes.iter().any(passed) {
            return false;
        }
        let mut wakes = std::mem::take(&mut *self.crown_wakes);
        wakes.retain_mut(|w| stands(w.worker) || w.forget_permission());
        *self.crown_wakes = wakes;
        if self.crown_wakes.is_empty() {
            self.crown_wake_unheld();
        }
        true
    }

    /// A permission that replaced the one the crown was woken for, with no
    /// state edge between them: a denied agent can ask again inside the
    /// attention settle, and a person's answer can uncover the next call's.
    /// Heard by the provider's own id of the call, so a redraw is not news.
    pub(super) fn hear_permissions(&mut self) -> bool {
        let standing: Vec<(uuid::Uuid, SeatKey, SessionKind)> = (self.board.sessions.iter())
            .filter(|s| s.started_by.is_some() && s.state == AT_PERMISSION)
            .map(|s| (s.id, s.seat_key(), s.kind))
            .collect();
        self.permissions_told.retain(|id, _| standing.iter().any(|(s, ..)| s == id));
        let mut woke = false;
        for (id, seat, kind) in standing {
            let Some((request, ..)) = self.permission_call(id) else { continue };
            let told = self.permissions_told.insert(id, request.clone());
            if told.is_some_and(|told| told != request) {
                if let Some(cause) = crownwake::stop_cause(kind, &AT_PERMISSION) {
                    self.note_crown_wake(seat, cause, None, None);
                    woke = true;
                }
            }
        }
        woke
    }
}

fn handle_head(session: uuid::Uuid) -> String {
    format!("permission:{:016x}-", mesimon_core::text::fnv1a(session.to_string().bytes()))
}

/// The handle of one prompt: the session, the provider's id of the call, the
/// stop it stands in, and what the pane shows of it. Two prompts alike in
/// every word differ by the call or the stop.
fn handle_of(session: uuid::Uuid, request: &str, since: Option<u64>, shown: &str) -> String {
    let named = format!("{request}\u{0}{}\u{0}{shown}", since.unwrap_or_default());
    format!("{}{:016x}", handle_head(session), mesimon_core::text::fnv1a(named.bytes()))
}

fn bounded(s: &str) -> String {
    capped(mesimon_core::text::scrub_lines(s), FIELD_MAX_BYTES)
}

/// The first `max` bytes of `s`, marked `…` where there was more.
fn capped(s: String, max: usize) -> String {
    let head = mesimon_core::text::cap_bytes(&s, max);
    if head.len() < s.len() {
        format!("{head}…")
    } else {
        s
    }
}

fn prompt_lines(screen: &PermissionScreen) -> Vec<String> {
    screen
        .asks
        .iter()
        .take(PROMPT_MAX_LINES)
        .map(|l| mesimon_core::text::scrub_text(l).trim_end().to_string())
        .collect()
}

/// A tool call's fields as `needs_you.permission` carries them, by the names
/// the three providers give them.
fn permission_view(tool: &str, input: &serde_json::Value) -> AgentPermissionView {
    let first = |keys: &[&str]| {
        keys.iter().find_map(|k| input[*k].as_str()).filter(|s| !s.trim().is_empty()).map(bounded)
    };
    let command = first(&["command", "CommandLine"]);
    let path = first(&[
        "file_path",
        "notebook_path",
        "TargetFile",
        "target_file",
        "AbsolutePath",
        "path",
        "Path",
        "File",
        "url",
        "Url",
    ]);
    let summary = first(&["description", "reason", "Reason", "Description"]).or_else(|| {
        (command.is_none() && path.is_none() && input.as_object().is_some_and(|o| !o.is_empty()))
            .then(|| bounded(&input.to_string()))
    });
    AgentPermissionView { tool: Some(bounded(tool)), command, path, summary, prompt: Vec::new() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_handle_names_the_session_the_call_the_stop_and_the_words() {
        let (a, b) = (uuid::Uuid::from_u128(1), uuid::Uuid::from_u128(2));
        let base = handle_of(a, "call-1", Some(5), "touch x");
        assert_eq!(base, handle_of(a, "call-1", Some(5), "touch x"));
        assert!(base.starts_with(&handle_head(a)) && !base.starts_with(&handle_head(b)));
        for other in [
            handle_of(b, "call-1", Some(5), "touch x"),
            handle_of(a, "call-2", Some(5), "touch x"),
            handle_of(a, "call-1", Some(6), "touch x"),
            handle_of(a, "call-1", Some(5), "touch y"),
        ] {
            assert_ne!(base, other);
        }
    }

    #[test]
    fn a_call_s_fields_read_by_each_provider_s_names() {
        let read = |tool: &str, input| permission_view(tool, &input);
        let claude =
            read("Bash", serde_json::json!({"command": "rm -rf x", "description": "Clean"}));
        assert_eq!(claude.command.as_deref(), Some("rm -rf x"));
        assert_eq!(claude.summary.as_deref(), Some("Clean"));
        let agy = read("run_command", serde_json::json!({"CommandLine": "touch x", "Cwd": "/w"}));
        assert_eq!(agy.command.as_deref(), Some("touch x"));
        let file = read("view_file", serde_json::json!({"AbsolutePath": "/etc/hosts"}));
        assert_eq!(file.path.as_deref(), Some("/etc/hosts"));
        assert_eq!(file.summary, None);
        let mcp = read("mcp__x__y", serde_json::json!({"id": 7}));
        assert_eq!(mcp.summary.as_deref(), Some(r#"{"id":7}"#));
        let odd = read("Bash", serde_json::json!({"command": "a\u{1b}[2Jb"}));
        assert_eq!(odd.command.as_deref(), Some("a[2Jb"), "scrubbed on its way to the crown");
        let long = read("Bash", serde_json::json!({"command": "x".repeat(9000)}));
        assert!(long.command.unwrap().len() <= FIELD_MAX_BYTES + '…'.len_utf8());
    }
}
