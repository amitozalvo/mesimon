//! A parked crown's wake asks tmux nothing before its launch (T-1436): the
//! ownership guard's own-pane pid is the pane sampler's (T-857), not a
//! `list-panes` on the writer.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use mesimon_core::board::{SessionKind, SessionRecord, SessionState};
use mesimon_core::command::Response;

use crate::server::crownask::ledger_tests::bed;

/// Only the child sees the fake tmux and the fake Claude home; the other
/// tests in this binary keep their own.
const PROBE: &str = "MESIMON_TEST_OWN_PANE_DIR";

/// The facts a sample carries for one live pane.
fn live_pane(sid: &str, pid: i32) -> mesimon_backend_tmux::PaneFacts {
    mesimon_backend_tmux::PaneFacts {
        session_name: sid.to_string(),
        pane_pid: pid,
        pane_dead: false,
        reaped: false,
        server_pid: 1,
        pane_id: "%1".into(),
        current_command: "claude".into(),
        attached: false,
        activity: None,
        title: String::new(),
    }
}

/// The parked crown's wake in the child: its conversation's pid file names a
/// live process (this one), as Claude's keeps it while the sleep's exit hooks
/// run (T-381). `sampled` says whether the sampler last saw that process as
/// the crown's own pane. Returns the wake's answer and the tmux calls it made.
fn wake_parked_crown(dir: &Path, sampled: bool) -> (Response, String) {
    let mut b = bed(if sampled { "own-pane-sampled" } else { "own-pane-unsampled" });
    let id = uuid::Uuid::from_u128(1436);
    let cwd = b.d.paths.repo_root.display().to_string();
    let mut rec = SessionRecord::new(
        id,
        SessionKind::Claude,
        b.crown,
        vec!["claude".into()],
        cwd,
        SessionState::Sleeping,
    );
    rec.pane_key = Some("100:%2".into());
    let sid = rec.sid16();
    b.d.board.sessions.push(rec);
    let me = std::process::id() as i32;
    let sessions = dir.join("claude").join("sessions");
    fs::create_dir_all(&sessions).unwrap();
    fs::write(
        sessions.join(format!("{me}.json")),
        serde_json::json!({ "sessionId": id, "pid": me }).to_string(),
    )
    .unwrap();
    let facts = if sampled { vec![live_pane(&sid, me)] } else { Vec::new() };
    b.d.absorb_pane_pids(&facts);
    let calls = dir.join("calls");
    let _ = fs::remove_file(&calls);
    let response = b.d.resume_session(id, false);
    assert_eq!(
        b.d.board.ticket(b.crown).unwrap().last_agent_wake_at,
        None,
        "a refused wake or a failed spawn cannot restart the age"
    );
    (response, fs::read_to_string(&calls).unwrap_or_default())
}

#[test]
fn a_parked_crowns_wake_lists_no_pane_on_the_writer() {
    if let Some(dir) = std::env::var_os(PROBE) {
        let dir = PathBuf::from(dir);
        // The sampler saw the crown's dying pane: its own process is no
        // owner elsewhere, and the wake goes on to the launch.
        let (response, calls) = wake_parked_crown(&dir, true);
        assert!(
            !matches!(response, Response::NeedsConfirm { .. }),
            "the crown's own pane read as elsewhere: {response:?}"
        );
        assert!(calls.contains("new-session"), "the wake reached the launch: {calls}");
        assert!(!calls.contains("list-panes"), "the wake listed panes on the writer: {calls}");
        // No sample names that process: it is another owner, and the guard
        // still says so, without a tmux read.
        let (response, calls) = wake_parked_crown(&dir, false);
        assert!(
            matches!(response, Response::NeedsConfirm { .. }),
            "an owner elsewhere went unasked: {response:?}"
        );
        assert!(calls.is_empty(), "the refused wake forked tmux: {calls}");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let tmux = dir.path().join("tmux");
    // A real listener now backs the stub's answers. The launch itself
    // still fails so this tests the writer without launching an agent.
    let real = mesimon_backend_tmux::tmux_bin();
    if !real.is_file() {
        return;
    }
    std::os::unix::fs::symlink(real, dir.path().join("real")).unwrap();
    fs::write(
        &tmux,
        r#"#!/bin/sh
cd "$(dirname "$0")" || exit 1
echo "$*" >> calls
case " $* " in
  *" new-session "*) exit 1 ;;
esac
exec ./real "$@"
"#,
    )
    .unwrap();
    fs::set_permissions(&tmux, fs::Permissions::from_mode(0o700)).unwrap();
    let result = std::process::Command::new(mesimon_core::exe::current_exe().unwrap())
        .args(["--exact", std::thread::current().name().unwrap(), "--nocapture"])
        .env(PROBE, dir.path())
        .env("MESIMON_TMUX_BIN", tmux)
        .env("MESIMON_CLAUDE_HOME", dir.path().join("claude"))
        .output()
        .unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
}
