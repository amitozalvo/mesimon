//! A startup helper and a person's bash command are both direct shell children.
//! Only the submitted command paints Claude's live block and moves the card.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common::*;
use mesimon_core::board::{SessionState, StopReason};
use mesimon_core::command::{Command, Response};
use std::time::Duration;

const STUB: &str = r#"#!/bin/sh
d=$(dirname "$0")
stty -echo
mkdir -p "$d/shell-snapshots"
: > "$d/shell-snapshots/fixture"
sh -c 'sleep 45; :' &
run_helper() {
  while [ ! -f "$d/$1" ]; do sleep 0.1; done
  sh -c 'sleep 4; :'
  touch "$d/$1-ended"
}
run_helper helper
while IFS= read -r line; do
  [ "$line" = '!sleep 6' ] || continue
  printf '\033[2J\033[H! sleep 6\r\n  ⎿  Running…\r\n────────────────────\r\n❯ \r\n────────────────────\r\n  esc to interrupt'
  bash -c "source '$d/shell-snapshots/fixture' 2>/dev/null || true && eval 'sleep 6'; :"
  printf '\033[2J\033[H! sleep 6\r\n  ⎿  (Bash completed with no output)\r\n────────────────────\r\n❯ \r\n────────────────────\r\n  ? for shortcuts'
  if [ ! -f "$d/after-stop-ended" ]; then run_helper after-stop; fi
done
"#;

fn replay(start: &str) {
    let Some(h) = Harness::boot("bashmode", Some(STUB)) else { return };
    let mut c = h.client("bashmode");
    let ticket = c.create_ticket("run it");
    if start == "REVIEW" {
        assert!(matches!(
            c.request(Command::MoveTicket { id: ticket, column: start.into(), before: None }),
            Response::Ok
        ));
    }
    let sid = c.spawn_claude(ticket);
    let hook = |event, body| hook_send(&h.paths.hook_sock(), &sid.to_string(), event, body);
    let seat = |c: &mut TestClient| c.record(sid);
    let column = |c: &mut TestClient| c.board().ticket(ticket).unwrap().column.clone();
    let moves = || h.feed().lines().filter(|l| l.contains("\"outcome\":\"moved\"")).count();

    hook("SessionStart", r#"{"source":"startup"}"#);
    c.await_state(sid, "idle", |s| *s == SessionState::Idle { stop_reason: StopReason::Unknown });
    assert_eq!(seat(&mut c).frames_by_mod(), test_road() == "mod");
    let helper = |c: &mut TestClient, marker: &str, expected_column: &str, before: usize| {
        // Age the idle spell so this direct child qualifies as a candidate.
        std::thread::sleep(Duration::from_secs(2));
        std::fs::write(h.dir.join(marker), "").unwrap();
        let ended = h.dir.join(format!("{marker}-ended"));
        wait_until(Duration::from_secs(12), "the bare helper to exit", || {
            let rec = seat(c);
            assert_eq!(rec.foreground, None, "{marker}: helper on the card");
            assert_ne!(rec.state_word(), "working");
            assert_eq!(column(c), expected_column);
            ended.exists()
        });
        // Let the sampler see the exit. The feed catches a move and return
        // even if both were between snapshot requests.
        std::thread::sleep(Duration::from_secs(2));
        assert_eq!(moves(), before);
    };
    helper(&mut c, "helper", start, 0);
    let target = seat(&mut c).sid16();
    let keys = |args: &[&str]| {
        assert!(tmux(&h.paths.tmux_sock())
            .args(["send-keys", "-t", &target])
            .args(args)
            .status()
            .unwrap()
            .success());
    };
    let command = |c: &mut TestClient, before: usize| {
        keys(&["C-u"]); // clear the launch's prefilled title
        keys(&["-l", "!sleep 6"]);
        keys(&["Enter"]);
        wait_until(Duration::from_secs(10), "confirmed shell", || {
            seat(c).foreground.as_deref() == Some("sleep 6")
        });
        assert!(matches!(seat(c).state, SessionState::Idle { .. }));
        assert_eq!(seat(c).state_word(), "working");
        assert_eq!(column(c), "IN PROGRESS");
        assert!(!std::fs::read_to_string(h.paths.sessions_file()).unwrap().contains("foreground"));
        wait_until(Duration::from_secs(12), "shell completion", || column(c) == "REVIEW");
        assert_eq!(seat(c).foreground, None);
        wait_until(Duration::from_secs(3), "both shell moves in the feed", || {
            moves() == before + 2
        });
    };
    command(&mut c, 0);
    hook("UserPromptSubmit", r#"{"prompt":"hello"}"#);
    c.await_state(sid, "running", |s| *s == SessionState::Running);
    hook("Stop", r#"{"stop_hook_active":false}"#);
    c.await_state(sid, "end turn", |s| {
        *s == SessionState::Idle { stop_reason: StopReason::EndTurn }
    });
    wait_until(Duration::from_secs(3), "both turn moves in the feed", || moves() == 4);
    helper(&mut c, "after-stop", "REVIEW", 4);
    command(&mut c, 4);
    assert!(matches!(c.request(Command::Shutdown), Response::Ok));
}

#[test]
fn a_startup_helper_from_todo_moves_nothing() {
    replay("TODO");
}

#[test]
fn a_startup_helper_from_review_moves_nothing() {
    replay("REVIEW");
}
