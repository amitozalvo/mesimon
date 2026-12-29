//! Lost and busy private listeners. Every process belongs to a disposable board.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::common::*;
use mesimon_core::board::SessionKind;
use mesimon_core::command::{Command, Response};
use std::time::Duration;

fn shell(c: &mut TestClient) -> uuid::Uuid {
    let ticket = c.create_ticket("persistent");
    let r = c.request(Command::SpawnSession {
        ticket,
        kind: SessionKind::Bash,
        submit_prompt: false,
        plan: false,
    });
    let Response::Spawned { id, .. } = r else { panic!("{r:?}") };
    id
}

#[test]
fn losing_the_lock_name_does_not_replace_the_daemon() {
    use std::os::unix::fs::MetadataExt;
    if !require_tmux() {
        return;
    }
    let f = TestFixture::new("lost-lock");
    let repo = f.dir.join("repo");
    std::fs::create_dir(&repo).unwrap();
    let paths = f.paths(&repo);
    let _first = f.daemon(&repo);
    wait_until(Duration::from_secs(5), "daemon", || paths.orch_sock().exists());
    let ino = || paths.orch_sock().metadata().unwrap().ino();
    let original = ino();
    std::fs::remove_file(paths.lock_file()).unwrap();
    f.daemon(&repo).join().unwrap();
    assert_eq!(ino(), original);
    let _ = board_of(TestClient::connect(&paths.orch_sock()).request(Command::Snapshot));
}

#[cfg(target_os = "macos")]
#[test]
fn full_accept_queue_is_not_server_death() {
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::net::UnixStream;
    let Some(h) =
        Harness::boot_with_env("full-queue", None, &[("MESIMON_SERVER_GUARD_TICKS", "1")])
    else {
        return;
    };
    let mut c = h.client("full");
    let id = shell(&mut c);
    let ticket = c.create_ticket("must wait");
    let path = h.paths.tmux_sock();
    let ino = path.metadata().unwrap().ino();
    let pid = mesimon_backend_tmux::server_pid(&path).unwrap() as i32;
    fn signal(pid: i32, name: &str) -> bool {
        std::process::Command::new("/bin/kill")
            .arg(name)
            .arg(pid.to_string())
            .status()
            .is_ok_and(|s| s.success())
    }
    struct Resume(i32);
    impl Drop for Resume {
        fn drop(&mut self) {
            let _ = signal(self.0, "-CONT");
        }
    }
    // Only this fixture's server. Always continue it before teardown.
    assert!(pid > 1 && signal(pid, "-STOP"));
    let resume = Resume(pid);
    let mut held = Vec::new();
    loop {
        match UnixStream::connect(&path) {
            Ok(stream) => held.push(stream),
            Err(e) => {
                assert_eq!(e.kind(), std::io::ErrorKind::ConnectionRefused);
                break;
            }
        }
        assert!(held.len() <= 256);
    }
    assert!(!mesimon_backend_tmux::listener_absent(&path).unwrap());
    let focus = Command::FocusStart { session: id };
    let r = c.send_capable(mesimon_core::principal::Principal::Local, focus.clone(), true).unwrap();
    assert!(matches!(r, Response::FocusUnavailable { .. }), "{r:?}");
    let Response::Err { message } = c.request(focus) else { panic!("legacy reader") };
    for word in ["tmux", "socket", "exit code"] {
        assert!(!message.contains(word));
    }
    let r = c.request(Command::SpawnSession {
        ticket,
        kind: SessionKind::Bash,
        submit_prompt: false,
        plan: false,
    });
    assert!(matches!(r, Response::Err { .. }), "{r:?}");
    std::thread::sleep(Duration::from_millis(750));
    assert_eq!(path.metadata().unwrap().ino(), ino);
    let board = board_of(c.request(Command::Snapshot));
    assert_eq!(board.session(id).unwrap().state, mesimon_core::board::SessionState::Running);
    drop(held);
    drop(resume);
    assert_eq!(mesimon_backend_tmux::server_pid(&path), Some(pid as u32));
}

#[test]
fn detached_restart_restores_the_same_server() {
    let Some(h) = Harness::boot_with_env("rebind", None, &[("MESIMON_DETACHED", "1")]) else {
        return;
    };
    let mut c = h.client("before");
    let id = shell(&mut c);
    let path = h.paths.tmux_sock();
    let original = mesimon_backend_tmux::server_pid(&path).unwrap();
    let rescue = path.with_extension("rescue");
    h.restart_after(|| std::fs::rename(&path, &rescue).unwrap());
    let mut c = h.client("after");
    let board = board_of(c.request(Command::Snapshot));
    if !path.exists() {
        std::fs::rename(rescue, &path).unwrap();
        panic!("no rebind: {:?}", std::fs::read_to_string(h.paths.daemon_log()));
    }
    assert_eq!(mesimon_backend_tmux::server_pid(&path), Some(original));
    assert_eq!(board.session(id).unwrap().state, mesimon_core::board::SessionState::Running);
}

#[test]
fn focus_recovers_before_grant() {
    let Some(h) = Harness::boot_with_env("focus-repair", None, &[]) else { return };
    let mut c = h.client("focus");
    let id = shell(&mut c);
    let path = h.paths.tmux_sock();
    let pid = mesimon_backend_tmux::server_pid(&path).unwrap();
    let before = board_of(c.request(Command::Snapshot));
    std::fs::remove_file(&path).unwrap();
    let r = c.request(Command::FocusStart { session: id });
    let Response::Attach { argv } = r else { panic!("{r:?}") };
    assert_eq!(argv[1], "-N");
    assert_eq!(mesimon_backend_tmux::server_pid(&path), Some(pid));
    let after = board_of(c.request(Command::Snapshot));
    assert_eq!(before.session(id).unwrap().pane_key, after.session(id).unwrap().pane_key);
}

#[test]
fn poll_recovers_without_a_focus_request() {
    let Some(h) =
        Harness::boot_with_env("poll-repair", None, &[("MESIMON_SERVER_GUARD_TICKS", "1")])
    else {
        return;
    };
    let mut c = h.client("poll");
    let id = shell(&mut c);
    let path = h.paths.tmux_sock();
    let pid = mesimon_backend_tmux::server_pid(&path).unwrap();
    let backup = path.with_extension("rescue");
    std::fs::rename(&path, &backup).unwrap();
    wait_until(Duration::from_secs(8), "poll to recover the server", || path.exists());
    assert_eq!(mesimon_backend_tmux::server_pid(&path), Some(pid));
    assert!(board_of(c.request(Command::Snapshot)).session(id).unwrap().state.has_pane());
}

#[test]
fn unrelated_listener_is_never_signalled() {
    let Some(h) = Harness::boot_with_env("foreign", None, &[]) else { return };
    let mut c = h.client("foreign");
    let path = h.paths.tmux_sock();
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    let ticket = c.create_ticket("foreign");
    let r = c.request(Command::SpawnSession {
        ticket,
        kind: SessionKind::Bash,
        submit_prompt: false,
        plan: false,
    });
    assert!(matches!(r, Response::Err { .. }), "{r:?}");
    assert!(!path.exists());
    drop(listener);
}
