//! Why an agent exited (T-1975): the board keeps the status or the signal
//! and the pane's last rows, `get_ticket` and `daemon.log` say them, and the
//! crown hears of an idle worker's crash once. Real tmux, real `pane-died`,
//! real processes ended from outside.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;
use common::*;

use mesimon_core::board::{AgentProvider, ExitReason, SessionKind, SessionState};
use mesimon_core::command::{Command, Response};
use std::time::Duration;

/// Prints a line and stays up, writing down what is typed at it, until
/// `exit-<its ticket's key>` sits beside the stub: it leaves with the status
/// that file holds.
const STUB: &str = "#!/bin/sh\ncase \" $* \" in *\" --session-id \"*|*\" --resume \"*) ;; \
     *) exit 0 ;; esac\nd=\"$(dirname \"$0\")\"\nf=\"$d/exit-${MESIMON_TICKET:-none}\"\n\
     stty -icanon 2>/dev/null\necho \"last words of ${MESIMON_TICKET:-none}\"\n\
     exec 3<&0\n(while IFS= read -r line; do printf '%s\\n' \"$line\" >> \"$d/got.txt\"; done) <&3 &\n\
     while [ ! -f \"$f\" ]; do sleep 0.1; done\nexit \"$(cat \"$f\")\"\n";

const CRASHED: SessionState = SessionState::Exited { reason: ExitReason::Crashed };

fn signal_pane(h_sock: &std::path::Path, sid: uuid::Uuid, signal: &str) {
    let target = sid.simple().to_string();
    let out = tmux(h_sock)
        .args(["list-panes", "-t", &target[..16], "-F", "#{pane_pid}"])
        .output()
        .unwrap();
    let pid = String::from_utf8(out.stdout).unwrap().trim().to_string();
    assert!(pid.parse::<u32>().is_ok_and(|pid| pid > 1), "{pid:?}");
    assert!(std::process::Command::new("kill").args([signal, &pid]).status().unwrap().success());
}

#[test]
fn an_idle_worker_s_end_is_kept_logged_and_told_to_the_crown_once() {
    let Some(h) = Harness::boot_with_env("exitreason", Some(STUB), CROWN_ENV) else { return };
    let mut c = h.client("exitreason");
    init_repo(&h.repo, "a.txt", "hello\n");
    assert!(matches!(c.request(Command::SetCrownBudget { budget: 4 }), Response::Ok));
    let crown = c.create_ticket("coordinate");
    let seat = h.crown_idle(&mut c, crown);
    h.submit_stub_line(seat);

    let mut workers = Vec::new();
    for title in ["killed", "left with 7", "parked"] {
        let ticket = c.create_ticket(title);
        let key = c.key_of(ticket);
        assert!(matches!(c.crown_start(seat, &key, "worktree"), Response::AgentStarted { .. }));
        wait_until(Duration::from_secs(20), "the start to land", || {
            c.board().live_agent(ticket).is_some()
        });
        let sid = c.board().live_agent(ticket).unwrap().id;
        h.one_turn(&mut c, sid);
        workers.push((key, sid));
    }
    let [(killed, a), (left, b), (parked, p)] = &workers[..] else { unreachable!() };

    // The neighbour first: a park ends the process too, and is no crash.
    match c.crown_sleep(seat, parked) {
        Response::Err { message } => panic!("sleep_agent: {message}"),
        _ => c.await_state(*p, "asleep", |s| *s == SessionState::Sleeping),
    };

    signal_pane(&h.paths.tmux_sock(), *a, "-KILL");
    std::fs::write(h.dir.join(format!("exit-{left}")), "7").unwrap();
    for sid in [a, b] {
        assert_eq!(c.await_state(*sid, "exited", |s| !s.is_live()), CRASHED);
    }
    for (key, how) in [(killed, "signal SIGKILL"), (left, "status 7")] {
        let want = format!("crashed, {how}, 2 seats exited at once");
        let mut state = None;
        wait_until(Duration::from_secs(5), "how it went", || {
            state = c.agent_read(seat, key).unwrap().state;
            state.as_ref().is_some_and(|s| s.exited.as_ref() == Some(&want))
        });
        let state = state.unwrap();
        assert_eq!(state.state, "exited");
        assert!(state.since_secs.is_some_and(|s| s < 60), "{state:?}");
        assert!(
            state.exit_rows.iter().any(|r| r.contains(&format!("last words of {key}"))),
            "{state:?}"
        );
        assert!(!state.exit_rows.iter().any(|r| r.contains("Pane is dead")), "{state:?}");
    }

    let told = |key: &str, how: &str| {
        let title = if key == killed { "killed" } else { "left with 7" };
        format!("{key} \"{title}\" exited between turns (crashed, {how}, 2 seats exited at once")
    };
    let (first, second) = (told(killed, "signal SIGKILL"), told(left, "status 7"));
    wait_until(Duration::from_secs(20), "the crown to be told of both", || {
        let got = h.got();
        got.contains(&first) && got.contains(&second)
    });
    let line = h.got().lines().find(|l| l.contains(&first)).unwrap().to_string();
    assert!(line.contains(&second), "one sentence for both: {line}");

    // Past another delivery's reach: still once, and never of the park.
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(h.got().matches(" exited between turns (").count(), 2, "{}", h.got());
    let feed = h.feed();
    assert_eq!(feed.lines().filter(|l| l.contains("\"cause\":\"exited\"")).count(), 2, "{feed}");
    assert_eq!(c.record(*p).state, SessionState::Sleeping);
    assert_eq!(c.record(*p).exit, None);

    let log = std::fs::read_to_string(h.paths.daemon_log()).unwrap();
    assert!(log.contains(&format!("{killed} claude exited between turns: crashed, signal SIGKILL")));
    assert!(log.contains(&format!("{left} claude exited between turns: crashed, status 7")));
    assert!(log.contains("2 seats exited at once: "), "{log}");
    assert!(!log.contains("last words"), "the pane's rows are never logged");
    assert!(!log.contains(&format!("{parked} claude exited")), "a park is no exit: {log}");
}

/// Mesimon's Codex supervisor catches a signal to clean up after itself, and
/// left with 0: a seat somebody killed read as one a person had quit.
#[test]
fn a_codex_supervisor_ended_from_outside_reads_crashed_not_quit() {
    if !require_tmux() {
        return;
    }
    let fixture = TestFixture::new("codex-exit-reason");
    let repo = fixture.dir.join("repo");
    init_repo(&repo, "README.md", "Synthetic.\n");
    // An app-server that never listens: the supervisor waits on it.
    let native = fixture.dir.join("codex");
    let up = fixture.dir.join("app-server-up");
    std::fs::write(
        &native,
        format!(
            "#!/bin/sh\ncase \" $* \" in *\" app-server \"*) : > '{}'; exec sleep 60 ;; esac\n",
            up.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&native, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    fixture.set_env("MESIMON_CODEX_BIN", &native);
    fixture.set_env("MESIMON_HOOK_BIN", env!("CARGO_BIN_EXE_mesimon"));
    let paths = fixture.paths(&repo);
    let _daemon = fixture.daemon(&repo);
    let mut c = TestClient::connect(&paths.orch_sock());
    assert!(matches!(
        c.request(Command::SetAgentProvider { provider: AgentProvider::Codex }),
        Response::Ok
    ));
    let ticket = c.create_ticket("a codex seat");
    let id = match c.request(Command::SpawnSession {
        ticket,
        kind: SessionKind::Claude,
        submit_prompt: false,
        plan: false,
    }) {
        Response::Spawned { id, .. } => id,
        response => panic!("spawn: {response:?}"),
    };
    wait_until(Duration::from_secs(10), "the supervisor to wait on its server", || up.exists());
    signal_pane(&paths.tmux_sock(), id, "-TERM");
    assert_eq!(c.await_state(id, "exited", |s| !s.is_live()), CRASHED);
    wait_until(Duration::from_secs(5), "the status", || {
        c.record(id).exit_words().as_deref() == Some("crashed, status 143 SIGTERM")
    });
}
