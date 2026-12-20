//! T-1986: wait for Claude's editable box even for the short title (T-570).
use super::*;
use crate::agents::claude::composer::{self, Composer};
use uuid::Uuid;

pub(super) fn on_setup(rec: &SessionRecord) -> bool {
    rec.kind == SessionKind::Claude
        && rec.transcript_path.is_none()
        && rec.state == SessionState::RequiresAction { reason: Reason::StartupModal }
}

impl Daemon {
    pub(super) fn wait_for_claude_title(&mut self, id: Uuid, ticket: ulid::Ulid, now: u64) {
        let Some(title) = self
            .board
            .ticket(ticket)
            .map(|t| t.title.trim())
            .filter(|t| !t.is_empty() && !mesimon_core::board::shell_title(t))
            .map(str::to_owned)
        else {
            return;
        };
        if let Some(s) = self.board.sessions.iter_mut().find(|s| s.id == id) {
            s.claude_prefill = Some(ClaudePrefill::Waiting { title, since: now, local: true });
        }
    }

    pub(super) fn cancel_claude_prefill(&mut self, id: Uuid) {
        if let Some(s) = self.board.sessions.iter_mut().find(|s| s.id == id) {
            s.claude_prefill = None;
        }
    }

    pub(super) fn claude_title_pending(&self, id: Uuid) -> bool {
        self.board
            .session(id)
            .is_some_and(|s| matches!(s.claude_prefill, Some(ClaudePrefill::Waiting { .. })))
    }

    // Either the sampler or a command's live read can see the draft first.
    // Once seen, even deleting it must not invite a late plain prefill.
    pub(super) fn retire_plain_title_for_draft(&mut self, id: Uuid) -> bool {
        if self.owed.contains_key(&id) {
            return false;
        }
        let Some(rec) = self.board.sessions.iter_mut().find(|s| s.id == id) else { return false };
        if !matches!(rec.claude_prefill, Some(ClaudePrefill::Waiting { .. })) {
            return false;
        }
        rec.claude_prefill = Some(ClaudePrefill::Draft);
        true
    }

    pub(super) fn prefill_claude_titles(&mut self, now: u64) -> bool {
        let ids: Vec<_> = self
            .board
            .sessions
            .iter()
            .filter(|s| matches!(s.claude_prefill, Some(ClaudePrefill::Waiting { .. })))
            .map(|s| s.id)
            .collect();
        let mut changed = false;
        for id in ids {
            changed |= self.prefill_claude_title(id, now);
        }
        changed
    }

    fn prefill_claude_title(&mut self, id: Uuid, now: u64) -> bool {
        let held = self.owed_held(id);
        if !held && !self.owed_allowed(id) {
            self.cancel_claude_prefill(id);
            return true;
        }
        let Some(rec) = self.board.sessions.iter_mut().find(|s| s.id == id) else { return false };
        let sid = rec.sid16();
        let ticket = rec.ticket;
        let setup = rec.on_trust_dialog() || on_setup(rec);
        if !rec.state.has_pane() || rec.kind != SessionKind::Claude {
            rec.claude_prefill = None;
            return true;
        }
        self.pane_due.screen(&sid);
        let Some(ClaudePrefill::Waiting { title, since, local }) = &mut rec.claude_prefill else {
            return false;
        };
        if held || setup {
            *since = now;
            return false;
        }
        let (title, since, local) = (title.clone(), *since, *local);
        let owed = self.owed.get(&id);
        let deadline = owed.and_then(|o| o.ready_by).unwrap_or(since + composer_wait_ms());
        let sample = self.screen_since(&sid, since);
        let status = sample.map_or(Composer::Absent, composer::read);
        // A sample alone cannot authorize typing over an intervening draft.
        // A person can be attached throughout sign-in and edit the plain
        // prefill. Submission retains its own client guard in settle_owed.
        let mut why = BOX_NOT_READY;
        let mut failed = false;
        if status != Composer::Absent && now <= deadline {
            // T-857: a sampled draft needs no live tmux reads. Only an
            // exact title after handover could be ours to adopt.
            let can_adopt = !local && sample.is_some_and(|s| composer::holds_only(s, &title));
            if status == Composer::Holding && !can_adopt {
                why = COMPOSER_NOT_OURS;
            } else if owed.is_some() && self.clients_at_pane(&sid) == PaneClients::Here {
                why = A_PERSON_ATTACHED;
            } else if let Ok(screen) = self.backend.capture_input_screen(&sid) {
                let current = composer::read(&screen);
                // A handover can land after the keys but before the save.
                // Never claim a person's identical draft on the original run.
                let adopted = !local && composer::holds_only(&screen, &title);
                if adopted || (status == Composer::Empty && current == Composer::Empty) {
                    if adopted || self.backend.send_text(&sid, &format!("{title} ")).is_ok() {
                        self.title_typed(id, &title);
                        self.cancel_claude_prefill(id);
                        if let Some(o) = self.owed.get_mut(&id) {
                            o.typed = Some(title);
                            // Let Ink finish painting. Never paste on this
                            // same sample or arm a launch before SessionStart.
                            o.screen_after = now_ms();
                            if let Some(at) = &mut o.next_press {
                                *at = (*at).max(now + SUBMIT_RETRY_MS);
                            }
                        }
                        return true;
                    }
                    failed = true;
                } else if current == Composer::Holding {
                    why = COMPOSER_NOT_OURS;
                }
            }
            if why == COMPOSER_NOT_OURS && owed.is_none() {
                return self.retire_plain_title_for_draft(id);
            }
        }
        if !failed && now < deadline {
            if let Some(o) = self.owed.get_mut(&id).filter(|o| !o.held && why != BOX_NOT_READY) {
                o.held = true;
                self.feed.board_outcome("daemon", "composer_held", Some(ticket), why);
            }
            return false;
        }
        if owed.is_some() {
            let owned = self.control_owns(id);
            let Some(o) = self.drop_owed(id) else { return false };
            let source = o.unsent_source();
            self.mark_unsent(id, source, o.parked);
            if owned {
                self.control_unsent(id);
            }
            self.feed.board("daemon", "prompt_submit_not_ready", Some(ticket));
        } else if let Some(s) = self.board.sessions.iter_mut().find(|s| s.id == id) {
            s.claude_prefill = Some(ClaudePrefill::Failed);
            self.feed.board("daemon", "title_not_inserted", Some(ticket));
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::queued_person_push_tests::{daemon, worker_ticket};
    use mesimon_backend_tmux::InputScreen;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    fn composer_screen(text: &str) -> InputScreen {
        let rule = "─".repeat(20);
        InputScreen {
            lines: vec![rule.clone(), format!("❯ {text}"), rule],
            cursor: Some((2 + text.len(), 1)),
        }
    }

    // As in own_pane_tests, only the child sees this tmux. Record every
    // fork and control the live box independently of the sampler.
    fn with_pane(test: impl FnOnce(&Path)) {
        const PROBE: &str = "MESIMON_TEST_CLAUDE_PREFILL_DIR";
        if let Some(dir) = std::env::var_os(PROBE) {
            return test(Path::new(&dir));
        }
        let dir = tempfile::tempdir().unwrap();
        let tmux = dir.path().join("tmux");
        fs::write(
            &tmux,
            r#"#!/bin/sh
cd "${0%/*}" || exit 1
printf '%s\n' "$*" >> calls
case " $* " in
  *" capture-pane "*) cat live ;;
esac
"#,
        )
        .unwrap();
        fs::set_permissions(&tmux, fs::Permissions::from_mode(0o700)).unwrap();
        let result = std::process::Command::new(mesimon_core::exe::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap(), "--nocapture"])
            .env(PROBE, dir.path())
            .env("MESIMON_TMUX_BIN", tmux)
            .output()
            .unwrap();
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
        assert!(dir.path().join("calls").exists(), "the child did not run the probe");
    }

    fn live(dir: &Path, text: &str) {
        let screen = composer_screen(text);
        let (x, y) = screen.cursor.unwrap();
        fs::write(dir.join("live"), format!("{}\n1|{x}|{y}|0|0\n", screen.lines.join("\n")))
            .unwrap();
    }

    #[test]
    fn a_draft_arriving_after_the_empty_sample_retires_a_plain_title_without_keys() {
        with_pane(|dir| {
            let (mut d, sid, _rx) = daemon(dir);
            let (id, ticket) = (d.board.sessions[0].id, d.board.sessions[0].ticket);
            d.board.tickets.push(worker_ticket(ticket, "TODO", "a"));
            let now = now_ms();
            d.wait_for_claude_title(id, ticket, now);
            d.screens.insert(sid, (now, composer_screen("")));
            live(dir, "my draft");
            assert!(d.prefill_claude_titles(now));
            let calls = fs::read_to_string(dir.join("calls")).unwrap();
            assert!(calls.contains("capture-pane") && !calls.contains("send-keys"), "{calls}");
            assert!(matches!(d.board.sessions[0].claude_prefill, Some(ClaudePrefill::Draft)));
            assert!(d.board.sessions[0].typed_title.is_none());
        });
    }

    #[test]
    fn a_sampled_draft_holds_owed_words_without_forks_then_an_empty_box_gets_one_title() {
        with_pane(|dir| {
            let (mut d, sid, _rx) = daemon(dir);
            let (id, ticket) = (d.board.sessions[0].id, d.board.sessions[0].ticket);
            d.board.tickets.push(worker_ticket(ticket, "TODO", "a"));
            let now = now_ms();
            d.wait_for_claude_title(id, ticket, now);
            let words = Parked { text: "first ask".into(), brief: true, title: false };
            d.owed.insert(id, Owed::launch(ticket, words, Ack::PROMPT));
            d.board.sessions[0].pending_submit = true;
            let calls = dir.join("calls");
            fs::write(&calls, "").unwrap();
            live(dir, "my draft");
            d.screens.insert(sid.clone(), (now, composer_screen("my draft")));
            for tick in 0..4 {
                assert!(!d.prefill_claude_titles(now + tick * 250));
            }
            assert_eq!(fs::read_to_string(&calls).unwrap(), "");
            assert!(d.owed[&id].held && d.claude_title_pending(id));

            d.screens.insert(sid, (now + 1000, composer_screen("")));
            assert!(!d.prefill_claude_titles(now + 1000));
            assert!(d.owed[&id].typed.is_none() && d.claude_title_pending(id));
            assert!(!fs::read_to_string(&calls).unwrap().contains("send-keys"));

            live(dir, "");
            assert!(d.prefill_claude_titles(now + 1250));
            assert!(!d.prefill_claude_titles(now + 1500));
            let log = fs::read_to_string(calls).unwrap();
            assert_eq!(log.matches("send-keys").count(), 1, "{log}");
            assert!(log.contains("-l -- worker \n"), "{log}");
            assert_eq!(d.owed[&id].typed.as_deref(), Some("worker"));
        });
    }

    #[test]
    fn setup_spends_neither_wait_and_an_absent_box_afterwards_keeps_the_words() {
        for submitted in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let (mut d, _, _rx) = daemon(dir.path());
            let (id, ticket) = (d.board.sessions[0].id, d.board.sessions[0].ticket);
            d.board.tickets.push(worker_ticket(ticket, "TODO", "a"));
            let mut now = now_ms();
            d.wait_for_claude_title(id, ticket, now);
            if submitted {
                let words = Parked { text: "first ask".into(), brief: true, title: false };
                d.owed.insert(id, Owed::launch(ticket, words, Ack::PROMPT));
                d.board.sessions[0].pending_submit = true;
                d.arm_owed(id, now);
            }
            for reason in [Reason::Trust, Reason::StartupModal] {
                d.board.sessions[0].set_state(SessionState::RequiresAction { reason });
                now += 2 * composer_wait_ms();
                d.prefill_claude_titles(now);
                d.settle_owed(now);
                assert!(d.claude_title_pending(id));
                assert_eq!(d.owed.contains_key(&id), submitted);
                assert!(d.board.sessions[0].unsent.is_none());
            }
            d.board.sessions[0].set_state(SessionState::Idle { stop_reason: StopReason::Unknown });
            d.prefill_claude_titles(now + 1);
            assert!(d.claude_title_pending(id));
            assert!(d.prefill_claude_titles(now + composer_wait_ms() + 1));
            let rec = &d.board.sessions[0];
            assert!(!rec.pending_submit && rec.typed_title.is_none());
            if submitted {
                let saved = rec.unsent.as_ref().unwrap();
                assert!(saved.brief);
                assert_eq!(saved.text, "first ask");
            } else {
                assert!(matches!(rec.claude_prefill, Some(ClaudePrefill::Failed)));
            }
        }
    }
}
