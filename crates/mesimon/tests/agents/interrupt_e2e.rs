//! The Esc-interrupt catch, end to end (spike S-E): a user interrupt fires no
//! hook and may write nothing to the transcript, so the pane-activity probe is
//! the only thing standing between the board and "working" forever. Real tmux,
//! in-process daemon, a stub agent that paints for a while and then goes
//! silent — exactly the byte signature of a turn that was interrupted.

// Integration-test crate: `allow-unwrap-in-tests` only reaches items marked
// #[test], not the helpers beside them, so the D26 exemption is stated here.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;
use common::*;

use std::time::{Duration, Instant};

use mesimon_core::board::{Confidence, SessionKind, SessionState, StopReason};
use mesimon_core::command::{Command, Response};

#[test]
fn interrupted_turn_demotes_to_idle_without_any_hook() {
    if !common::require_tmux() {
        return;
    }
    let fixture = common::TestFixture::new("intr");
    let dir = fixture.dir.clone();
    std::fs::create_dir_all(&dir).unwrap();
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();

    let paths = fixture.paths(&repo);
    let sock = paths.orch_sock();
    let hook_sock = paths.hook_sock();

    // "Working, then interrupted": paint continuously in-process (no per-tick
    // `/bin/sleep` fork/exec that parallel load can stall across tmux's 1 s
    // `window_activity` boundary, and gated on `quiet` rather than a wall-clock
    // loop count racing `SpawnSession` + `hook_send`).
    let painting = dir.join("painting");
    let quiet = dir.join("quiet");
    let stub = dir.join("claude-stub.py");
    std::fs::write(
        &stub,
        format!(
            "#!/usr/bin/env python3\n\
             import os, pathlib, signal, time\n\
             signal.signal(signal.SIGTERM, lambda *_: os._exit(0))\n\
             painting = pathlib.Path({painting:?})\n\
             quiet = pathlib.Path({quiet:?})\n\
             os.write(1, b'tick\\n')\n\
             painting.write_text('ok')\n\
             while not quiet.exists():\n\
             \x20   os.write(1, b'tick\\n')\n\
             \x20   time.sleep(0.05)\n\
             while True:\n\
             \x20   time.sleep(1.0)\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();

    fixture.set_env("MESIMON_HOOK_BIN", env!("CARGO_BIN_EXE_mesimon"));
    fixture.set_env("MESIMON_CLAUDE_BIN", &stub);
    // Real threshold is 60 s; the e2e can't spend that per verdict.
    fixture.set_env("MESIMON_PANE_QUIET_MS", "1500");

    let daemon_repo = repo.clone();
    let daemon = fixture.daemon(&daemon_repo);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !sock.exists() {
        assert!(Instant::now() < deadline, "daemon socket never appeared");
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut c = TestClient::connect(&sock);
    assert!(matches!(
        c.request(Command::Hello {
            version: mesimon_core::command::PROTOCOL_VERSION,
            client: "intr".into()
        }),
        Response::Hello { .. }
    ));
    let _ = c.request(Command::CreateTicket {
        column: "TODO".into(),
        title: "intr".into(),
        workspace: None,
        tier: None,
    });
    let ticket = board_of(c.request(Command::Snapshot)).tickets[0].id;

    let sid = match c.request(Command::SpawnSession {
        ticket,
        kind: SessionKind::Claude,
        submit_prompt: false,
        plan: false,
    }) {
        Response::Spawned { id, .. } => id,
        other => panic!("spawn failed: {other:?}"),
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    while !painting.exists() {
        assert!(Instant::now() < deadline, "stub painter never started");
        std::thread::sleep(Duration::from_millis(25));
    }
    // The hooks a real session would fire: started, then a submitted prompt.
    hook_send(&hook_sock, &sid.to_string(), "SessionStart", r#"{"session_id":"x"}"#);
    hook_send(&hook_sock, &sid.to_string(), "UserPromptSubmit", r#"{"session_id":"x"}"#);
    let rec = |c: &mut TestClient| {
        board_of(c.request(Command::Snapshot))
            .sessions
            .iter()
            .find(|s| s.id == sid)
            .expect("session")
            .clone()
    };
    // Hook transport is one-way: child exit proves the frame was written,
    // not that the daemon's asynchronous hook reader has applied it.
    c.await_state(sid, "submitted prompt hook applied", |state| *state == SessionState::Running);

    // While the pane paints, quiet never trips: still Running 3 s in.
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(rec(&mut c).state, SessionState::Running, "painting pane must hold Running");

    // The paint stops (the "Esc"); no hook will ever fire. The probe must
    // demote within quiet (1.5 s seam) + settle (1.5 s) + cadence slack.
    std::fs::write(&quiet, "").unwrap();
    let deadline = Instant::now() + Duration::from_secs(12);
    let final_rec = loop {
        let r = rec(&mut c);
        if r.state != SessionState::Running {
            break r;
        }
        assert!(Instant::now() < deadline, "never left Running after the pane went quiet");
        std::thread::sleep(Duration::from_millis(250));
    };
    assert_eq!(
        final_rec.state,
        SessionState::Idle { stop_reason: StopReason::Interrupted },
        "quiet Running pane must read idle, not working"
    );
    assert_eq!(final_rec.confidence, Confidence::Medium, "byte silence is inference");

    let _ = c.request(Command::KillSession { id: sid });
    assert!(matches!(c.request(Command::Shutdown), Response::Ok));
    daemon.join().unwrap();
}
