//! A Claude shell can appear at any prompt, including a plugin's startup
//! helper. Only a shell paired with a submitted bash line owns column edges.

use std::collections::HashMap;

use mesimon_backend_tmux::{InputScreen, PaneFacts};
use mesimon_core::board::{
    bash_mode_candidates, ProcRow, SessionKind, SessionRecord, SessionState, StopReason,
};
use mesimon_core::text::squeeze;
use uuid::Uuid;

use super::{idle_at_prompt, INFLIGHT_MS};
use crate::agents::claude::composer;
use crate::panes::Query;

pub(super) struct Confirmed {
    pane: i32,
    child: i32,
    pub label: String,
}

#[derive(Default)]
pub(super) struct Tracker {
    pub active: HashMap<Uuid, Confirmed>,
    // One recent paste per seat, consumed once. It can outlive the empty
    // composer's receipt, which often arrives before the next process poll.
    sent: HashMap<Uuid, (u64, String)>,
}

impl Tracker {
    pub fn delivered(&mut self, id: Uuid, kind: SessionKind, text: &str, at: u64) {
        if kind == SessionKind::Claude {
            self.sent.remove(&id);
            if let Some(words) = text.strip_prefix('!') {
                self.sent.insert(id, (at, words.trim().into()));
            }
        }
    }

    pub fn forget(&mut self, id: Uuid) {
        self.active.remove(&id);
        self.sent.remove(&id);
    }

    pub fn sample(
        &mut self,
        sessions: &[SessionRecord],
        facts: &[PaneFacts],
        rows: Option<&[ProcRow]>,
        screens: &HashMap<String, InputScreen>,
        at: u64,
        due: &mut Query,
    ) -> Vec<(ulid::Ulid, Uuid, SessionState)> {
        let mut previous = std::mem::take(&mut self.active);
        let mut edges = Vec::new();
        self.sent.retain(|_, (sent_at, _)| at.saturating_sub(*sent_at) <= INFLIGHT_MS);
        for rec in sessions.iter().filter(|r| {
            r.kind == SessionKind::Claude
                && idle_at_prompt(&r.state)
                && r.launched_at.is_none_or(|born| born <= at)
        }) {
            let sid = rec.sid16();
            let Some(pane) =
                facts.iter().find(|f| f.session_name == sid && !f.pane_dead && f.pane_pid > 0)
            else {
                continue;
            };
            let prior = previous.remove(&rec.id).filter(|p| p.pane == pane.pane_pid);
            let Some(rows) = rows.filter(|r| !r.is_empty()) else {
                if let Some(pair) = prior {
                    self.active.insert(rec.id, pair);
                }
                continue;
            };
            let spell = at.saturating_sub(rec.state_changed_at.unwrap_or(at)) / 1000;
            let mut candidates = bash_mode_candidates(pane.pane_pid, spell, rows)
                .filter(|r| r.has_claude_snapshot())
                .peekable();
            if let Some(pair) = prior {
                if rows.iter().any(|r| r.ppid == pair.pane && r.pid == pair.child) {
                    self.active.insert(rec.id, pair);
                    continue;
                }
                edges.push((
                    rec.ticket,
                    rec.id,
                    SessionState::Idle { stop_reason: StopReason::EndTurn },
                ));
            }
            if candidates.peek().is_none() {
                continue;
            }
            let screen = screens.get(&sid);
            let line = screen.and_then(composer::live_bash_line).map(|words| squeeze(&words));
            let sent = self.sent.get(&rec.id).filter(|(sent_at, _)| *sent_at <= at);
            let matched = candidates.find(|shell| {
                // A wrapped pane loses word boundaries. Board deliveries keep the exact words.
                line.as_ref()
                    .is_some_and(|line| shell.runs_bash_line(rows, |cmd| squeeze(cmd) == *line))
                    || sent.is_some_and(|(sent_at, words)| {
                        // ps reports whole wall seconds. Its fork can cross one more
                        // boundary after the sampler timestamps the read.
                        let max_age = at / 1000 - sent_at / 1000 + 1;
                        shell.age_secs <= max_age && shell.runs_bash_line(rows, |cmd| cmd == words)
                    })
            });
            if let Some(child) = matched {
                self.sent.remove(&rec.id);
                self.active.insert(
                    rec.id,
                    Confirmed {
                        pane: pane.pane_pid,
                        child: child.pid,
                        label: child.bash_mode_label(rows),
                    },
                );
                edges.push((rec.ticket, rec.id, SessionState::Running));
            } else if screen.is_none() {
                // Recheck the process and this pane's block in the SAME
                // next sample. A screen alone would wait another 2 s for ps.
                due.facts = true;
                due.rows = true;
                due.screen(&sid);
            }
        }
        edges
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{
        queued_person_push_tests::{daemon, worker_ticket},
        Change, Confidence, Daemon,
    };

    const LINE: &str = "echo starting && sleep 1.5";
    const LIVE: &str = "! echo starting && sleep 1.5\n  ⎿  starting\n     (1s)\n                        ◐ medium · /effort\n────────────────────\n❯\n────────────────────\n  auto mode on · esc to interrupt";

    fn row(pid: i32, ppid: i32, args: &str) -> ProcRow {
        ProcRow { pid, ppid, age_secs: 0, args: args.into() }
    }

    fn shell() -> ProcRow {
        row(
            23,
            10,
            &format!("bash -c source /tmp/shell-snapshots/session || true && eval '{LINE}'"),
        )
    }

    fn screen(text: &str) -> InputScreen {
        InputScreen { lines: text.lines().map(str::to_owned).collect(), cursor: None }
    }

    struct Fixture {
        d: Daemon,
        _dir: tempfile::TempDir,
        fact: PaneFacts,
        id: Uuid,
    }

    impl Fixture {
        fn new(reason: StopReason, column: &str) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let (mut d, sid, _) = daemon(dir.path());
            let seat = &mut d.board.sessions[0];
            let (id, ticket) = (seat.id, seat.ticket);
            seat.set_state(SessionState::Idle { stop_reason: reason });
            seat.state_changed_at = Some(1_000);
            d.board.tickets.push(worker_ticket(ticket, column, "a"));
            let fact = PaneFacts {
                session_name: sid,
                pane_pid: 10,
                pane_dead: false,
                reaped: false,
                server_pid: 1,
                pane_id: "%1".into(),
                current_command: "claude".into(),
                attached: false,
                activity: None,
                title: String::new(),
            };
            Self { d, _dir: dir, fact, id }
        }

        fn sample(&mut self, rows: Option<&[ProcRow]>, frame: Option<&str>, at: u64) {
            let screens =
                frame.map(|f| (self.fact.session_name.clone(), screen(f))).into_iter().collect();
            self.d.absorb_panes(std::slice::from_ref(&self.fact), rows, &screens, at);
        }

        fn state(&mut self, to: SessionState) {
            let change = Change {
                from: self.d.board.sessions[0].state.clone(),
                to,
                confidence: Confidence::High,
                attention_added: false,
                automatic_prompt: false,
            };
            self.d.apply_change(self.id, &change, None, None);
        }

        fn moves(&mut self) -> Vec<String> {
            self.d.feed.flush().unwrap();
            std::fs::read_to_string(self.d.paths.activity_log())
                .unwrap()
                .lines()
                .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
                .filter(|r| r["outcome"] == "moved")
                .map(|r| r["destination"].as_str().unwrap().to_owned())
                .collect()
        }

        fn column(&self) -> &str {
            &self.d.board.tickets[0].column
        }
    }

    #[test]
    fn every_idle_prompt_distinguishes_helper_command_and_turn() {
        let parent = row(10, 1, "claude");
        let helper = row(44, 10, "sh -c sleep 4; :");
        let overlap = [parent.clone(), helper.clone(), shell()];
        let helper_only = [parent.clone(), helper];
        let gone = std::slice::from_ref(&parent);
        for reason in [
            StopReason::Unknown,
            StopReason::EndTurn,
            StopReason::Interrupted,
            StopReason::Monitoring,
        ] {
            // A helper starting in the working column cannot synthesize even a done edge.
            for column in ["TODO", "REVIEW", "IN PROGRESS"] {
                let mut f = Fixture::new(reason, column);
                f.sample(Some(&helper_only), Some(LIVE), 8_000);
                assert!(!f.d.foregrounds.contains_key(&f.id));
                f.sample(Some(gone), None, 9_000);
                assert_eq!(f.column(), column);
                assert!(f.moves().is_empty());
                assert!(!std::fs::read_to_string(f.d.paths.activity_log())
                    .unwrap()
                    .contains("movement_decision"));
            }

            let mut f = Fixture::new(reason, "REVIEW");
            f.d.screens.insert(f.fact.session_name.clone(), (7_999, screen(LIVE)));
            f.sample(Some(&overlap), None, 8_000);
            assert!(f.d.pane_due.facts && f.d.pane_due.rows);
            assert_eq!(f.d.pane_due.screens, [f.fact.session_name.clone()]);
            assert!(!f.d.foregrounds.contains_key(&f.id));

            // The combined follow-up arrives before the short command exits.
            f.sample(Some(&overlap), Some(LIVE), 8_250);
            assert_eq!(f.d.foregrounds[&f.id], LINE);
            f.sample(None, None, 8_500);
            f.sample(Some(&[]), None, 8_750);
            f.sample(Some(&overlap), None, 9_000);
            assert_eq!(f.d.foregrounds[&f.id], LINE);
            f.sample(Some(&helper_only), Some(LIVE), 9_500);
            f.sample(Some(gone), None, 10_000);
            assert_eq!(f.moves(), ["IN PROGRESS", "REVIEW"]);

            // The turn may start and Stop entirely between process samples.
            // Try both an unconfirmed helper and a confirmed shell at submit.
            for children in [&helper_only[..], &overlap[..]] {
                let mut f = Fixture::new(reason, "TODO");
                f.sample(Some(children), Some(LIVE), 8_000);
                f.state(SessionState::Running);
                assert!(!f.d.foregrounds.contains_key(&f.id));
                f.state(SessionState::Idle { stop_reason: StopReason::EndTurn });
                f.sample(Some(gone), None, 10_000);
                assert_eq!(f.moves(), ["IN PROGRESS", "REVIEW"]);
                // A duplicate done could be denied in REVIEW and leave the
                // same move count. The Stop must be the last decision.
                assert!(!std::fs::read_to_string(f.d.paths.activity_log())
                    .unwrap()
                    .lines()
                    .any(|l| l.contains("\"from\":\"REVIEW\"") && l.contains("movement_decision")));
            }
        }
    }

    #[test]
    fn a_delivery_is_one_command_and_a_replaced_pane_owes_no_completion() {
        let mut f = Fixture::new(StopReason::Unknown, "TODO");
        f.d.bash_mode.delivered(f.id, SessionKind::Claude, &format!("!{LINE}"), 7_950);
        let helper = [row(12, 10, "sh -c true && eval 'echo starting && sleep 1.5'")];
        f.sample(Some(&helper), None, 8_000);
        assert_eq!(f.column(), "TODO");
        // Sent at 7.950 s, forked at 7.980 s, sampled at 8.250 s:
        // ps can already report a full second for this shell.
        let older = ProcRow { age_secs: 3, ..shell() };
        f.sample(Some(&[older]), None, 8_125);
        assert!(f.d.foregrounds.is_empty());
        let child = ProcRow { age_secs: 1, ..shell() };
        f.sample(Some(&[child]), None, 8_250);
        assert_eq!(f.d.foregrounds[&f.id], LINE);
        f.fact.pane_pid = 11;
        f.sample(None, None, 8_500);
        f.sample(Some(&[row(31, 11, &shell().args)]), None, 8_750);
        assert!(!f.d.foregrounds.contains_key(&f.id));
        assert_eq!(f.moves(), ["IN PROGRESS"]);
    }

    #[test]
    fn ps_can_cross_a_second_after_the_sample_stamp() {
        let mut f = Fixture::new(StopReason::Unknown, "TODO");
        f.d.bash_mode.delivered(f.id, SessionKind::Claude, &format!("!{LINE}"), 7_950);
        // The sample starts just before 9 s and ps reads just after it.
        let child = ProcRow { age_secs: 2, ..shell() };
        f.sample(Some(&[child]), None, 8_990);
        assert_eq!(f.d.foregrounds.get(&f.id).map(String::as_str), Some(LINE));
    }

    #[test]
    fn truncated_eval_needs_the_matching_child_before_using_its_basename() {
        let mut f = Fixture::new(StopReason::EndTurn, "REVIEW");
        let cut = row(23, 10, "sh -c source /tmp/shell-snapshots/current && eval 'sleep");
        let frame = LIVE.replace(LINE, "sleep 6");
        f.sample(Some(&[cut.clone(), row(31, 23, "sleep 60")]), Some(&frame), 8_000);
        assert!(f.d.foregrounds.is_empty());
        f.sample(Some(&[cut, row(31, 23, "sleep    6")]), Some(&frame), 8_250);
        assert_eq!(f.d.foregrounds[&f.id], "sleep");
        assert_eq!(f.moves(), ["IN PROGRESS"]);
    }

    #[test]
    fn an_80_column_command_wrap_preserves_the_original_shell_words() {
        let words = "python3 -B ci/test-run.py -- cargo test -p mesimon --test agents bash_mode_e2e::a_startup_helper";
        let (head, tail) = words.split_at(78); // the first two cells are "! "
        let drawn = format!("{head}\n  {tail}");
        for command in [words.to_owned(), format!("{head}   {tail}")] {
            let child = row(23, 10, &shell().args.replace(LINE, &command));
            let mut f = Fixture::new(StopReason::EndTurn, "REVIEW");
            f.sample(Some(&[child]), Some(&LIVE.replace(LINE, &drawn)), 8_000);
            assert_eq!(f.d.foregrounds.get(&f.id), Some(&command));
        }
    }

    #[test]
    fn an_80_column_wrap_inside_the_interrupt_hint_keeps_the_bash_block_live() {
        let footer = format!("{:>80}\n  t", "auto mode on · esc to interrup");
        let frame = LIVE.replace("  auto mode on · esc to interrupt", &footer);
        assert_eq!(composer::live_bash_line(&screen(&frame)).as_deref(), Some(LINE));
    }

    #[test]
    fn only_the_live_bottom_block_can_match_a_wrapper() {
        assert_eq!(composer::live_bash_line(&screen(LIVE)).as_deref(), Some(LINE));
        let footer_only =
            format!("! {LINE}\n  ⎿  starting\n     (ctrl+b twice to run in background)");
        assert_eq!(composer::live_bash_line(&screen(&footer_only)).as_deref(), Some(LINE));
        for stale in [
            LIVE.replace("  ⎿  starting", "  ⎿  (Bash completed with no output)"),
            LIVE.replace("     (1s)", "❯ later prompt"),
            LIVE.replace("     (1s)", "✻ Thinking…"),
            LIVE.replace("esc to interrupt", "? for shortcuts"),
            LIVE.replace("! echo", "  ! echo"),
            "────────────────────\n! sleep 6\n────────────────────\n  ! for shell mode".into(),
        ] {
            assert_eq!(composer::live_bash_line(&screen(&stale)), None, "{stale}");
        }
    }
}
