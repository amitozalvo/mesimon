//! Lost and busy private listeners. Every process belongs to a disposable board.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::common::*;
use mesimon_backend_tmux::server_pid;
use mesimon_core::board::{SessionKind, SessionState};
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
    assert!(
        matches!(
            r,
            Response::FocusUnavailable {
                reason: mesimon_core::command::FocusUnavailableReason::TryAgain
            }
        ),
        "{r:?}"
    );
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
    assert_eq!(mesimon_backend_tmux::inspect_servers(&path, &h.paths.state_dir).unwrap().len(), 1);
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
fn a_server_outlives_its_removed_keg() {
    use mesimon_backend_tmux::{running_panes, server_pid, tmux_bin};
    let Some(h) = Harness::boot_staged("old-keg", None, &[], |f, repo| {
        init_repo(repo, "a.txt", "hello");
        let keg = f.dir.join("old-version");
        std::fs::create_dir(&keg).unwrap();
        let binary = keg.join("mesimon-tmux");
        std::fs::copy(tmux_bin(), &binary).unwrap();
        f.set_env("MESIMON_TMUX_BIN", binary);
    }) else {
        return;
    };
    let id = shell(&mut h.client("old"));
    let path = h.paths.tmux_sock();
    let pid = server_pid(&path).unwrap();
    let panes = running_panes(&path).unwrap();
    let rescue = path.with_extension("rescue");
    h.restart_after(|| {
        h.set_env("MESIMON_TMUX_BIN", tmux_bin());
        std::fs::remove_file(h.dir.join("old-version/mesimon-tmux")).unwrap();
        std::fs::rename(&path, &rescue).unwrap();
    });
    let mut c = h.client("upgraded");
    if !path.exists() {
        std::fs::rename(rescue, &path).unwrap();
        panic!("no rebind after upgrade: {:?}", std::fs::read_to_string(h.paths.daemon_log()));
    }
    assert_eq!(server_pid(&path), Some(pid));
    assert_eq!(running_panes(&path).unwrap(), panes);
    let Response::Attach { argv } = c.request(Command::FocusStart { session: id }) else {
        panic!("upgraded client could not open the original session")
    };
    assert_attaches(&argv);
    c.request(Command::FocusEnd { session: id });
    assert!(h.command(&["clean", "--dry-run"]).output().unwrap().status.success());
}

#[test]
fn focus_recovers_before_grant() {
    let Some(h) =
        Harness::boot_with_env("focus-repair", None, &[("MESIMON_SERVER_GUARD_TICKS", "6000")])
    else {
        return;
    };
    let mut c = h.client("focus");
    let id = shell(&mut c);
    let path = h.paths.tmux_sock();
    let pid = mesimon_backend_tmux::server_pid(&path).unwrap();
    let others = [shell(&mut c), shell(&mut c)];
    let processes = mesimon_backend_tmux::running_panes(&path).unwrap();
    assert_eq!(processes.len(), 3);
    let before = board_of(c.request(Command::Snapshot));
    std::fs::remove_file(&path).unwrap();
    use std::io::BufRead;
    let r = c
        .send_capable(mesimon_core::Principal::Local, Command::FocusStart { session: id }, true)
        .unwrap();
    assert!(matches!(r, Response::FocusRepairing), "{r:?}");
    let mut line = String::new();
    c.read.read_line(&mut line).unwrap();
    let Response::Attach { argv } = serde_json::from_str(&line).unwrap() else { panic!("{line}") };
    assert_eq!(argv[1], "-N");
    assert_eq!(mesimon_backend_tmux::server_pid(&path), Some(pid));
    c.request(Command::FocusEnd { session: id });
    // Lost again between grant and exec. A failed client must leave no name,
    // then the same command from the same peer must recover all three panes.
    std::fs::remove_file(&path).unwrap();
    let failed = std::process::Command::new(&argv[0]).args(&argv[1..]).output().unwrap();
    assert!(!failed.status.success() && !path.exists());
    for session in [id, others[0], others[1]] {
        let Response::Attach { argv } = c.request(Command::FocusStart { session }) else {
            panic!("retry")
        };
        assert_attaches(&argv);
        c.request(Command::FocusEnd { session });
    }
    assert_eq!(mesimon_backend_tmux::running_panes(&path).unwrap(), processes);
    let after = board_of(c.request(Command::Snapshot));
    assert_eq!(before.session(id).unwrap().pane_key, after.session(id).unwrap().pane_key);
}

fn assert_attaches(argv: &[String]) {
    use std::io::Write;
    use std::process::{Command as Process, Stdio};
    let mut child = Process::new(&argv[0])
        .arg("-C")
        .args(&argv[1..])
        .env_remove("TMUX")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"detach-client\n").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success() && String::from_utf8_lossy(&out.stdout).contains("%session-changed"),
        "{out:?}"
    );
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

#[test]
fn an_unverifiable_neighbour_cannot_block_a_verified_session_or_permit_a_start() {
    use mesimon_backend_tmux::{running_panes, server_pid};
    let Some(h) = Harness::boot_staged("neighbour", None, &[], |_, repo| {
        init_repo(repo, "a.txt", "hello");
    }) else {
        return;
    };
    let path = h.paths.tmux_sock();
    let mut c = h.client("before");
    let id = shell(&mut c);
    assert!(matches!(c.request(Command::OpenTerminal { ticket: None }), Response::Attach { .. }));
    c.request(Command::TerminalEnd);
    let pid = server_pid(&path).unwrap();
    let panes = running_panes(&path).unwrap();
    // This test process predates the server and holds an unrelated listener
    // bound to the exact address. Only its launch identity distinguishes it.
    let mut unrelated = None;
    h.restart_after(|| {
        let backup = path.with_extension("backup");
        std::fs::rename(&path, &backup).unwrap();
        unrelated = Some(std::os::unix::net::UnixListener::bind(&path).unwrap());
        std::fs::remove_file(&path).unwrap();
        std::fs::rename(backup, &path).unwrap();
    });
    let mut c = h.client("partial");
    let ticket = c.create_ticket("must wait");
    let reply = c.request(Command::SpawnSession {
        ticket,
        kind: SessionKind::Bash,
        submit_prompt: false,
        plan: false,
    });
    assert!(matches!(reply, Response::Err { .. }), "{reply:?}");
    let preview = h.command(&["clean", "--dry-run"]).output().unwrap();
    assert!(!preview.status.success());
    assert!(
        String::from_utf8_lossy(&preview.stderr).contains("cannot verify live listener"),
        "{preview:?}"
    );
    for (open, close) in [
        (Command::FocusStart { session: id }, Command::FocusEnd { session: id }),
        (Command::OpenTerminal { ticket: None }, Command::TerminalEnd),
    ] {
        let reply = c.request(open);
        let Response::Attach { argv } = reply else { panic!("{reply:?}") };
        assert_attaches(&argv);
        c.request(close);
    }
    assert_eq!(server_pid(&path), Some(pid));
    assert_eq!(running_panes(&path).unwrap(), panes);
    assert!(!path.with_file_name("tmux-alt.sock").exists());
    drop(unrelated);
    assert!(h.command(&["clean", "--dry-run"]).output().unwrap().status.success());
    shell(&mut c);
}

#[test]
fn empty_second_exits_by_itself() {
    split(false);
}

#[test]
fn occupied_second_keeps_its_pane_across_restart() {
    split(true);
}

// Keep the original reachable for fixture teardown even on test failure.
struct SecondServer(std::path::PathBuf, std::path::PathBuf, Option<std::process::Child>);
impl Drop for SecondServer {
    fn drop(&mut self) {
        if let Some(mut child) = self.2.take() {
            if child.try_wait().unwrap().is_none() {
                for p in [&self.0, &self.0.with_file_name("tmux-alt.sock")] {
                    if server_pid(p) == Some(child.id()) {
                        let _ = mesimon_backend_tmux::stop_server(p);
                    }
                }
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        let _ = mesimon_backend_tmux::stop_server(&self.1);
    }
}

fn start_second(h: &Harness, cleanup: &mut SecondServer) -> u32 {
    let path = h.paths.tmux_sock();
    let backup = path.with_extension("rescue");
    std::fs::rename(&path, &backup).unwrap();
    let child =
        tmux(&path).arg("-f").arg(h.paths.state_dir.join("tmux.conf")).arg("-D").spawn().unwrap();
    let b = child.id();
    cleanup.2 = Some(child);
    wait_until(Duration::from_secs(5), "second server", || server_pid(&path) == Some(b));
    b
}

fn split(occupied: bool) {
    use mesimon_backend_tmux::{inspect_servers, running_panes, server_pid, socket_for_pane};
    let Some(h) =
        Harness::boot_staged("split", None, &[], |_, repo| init_repo(repo, "a.txt", "hello"))
    else {
        return;
    };
    let mut c = h.client("first");
    let id = shell(&mut c);
    let path = h.paths.tmux_sock();
    let alt = path.with_file_name("tmux-alt.sock");
    let backup = path.with_extension("rescue");
    let a = server_pid(&path).unwrap();
    let mut cleanup = SecondServer(path.clone(), backup.clone(), None);
    h.restart_after(|| {
        let b = start_second(&h, &mut cleanup);
        if occupied {
            assert!(tmux(&path)
                .args(["new-session", "-d", "-s", "msmn-term", "/bin/sh"])
                .status()
                .unwrap()
                .success());
        }
        assert!(inspect_servers(&path, &h.paths.state_dir).is_err());
        assert_eq!(server_pid(&path), Some(b));
        assert!(!alt.exists());
    });
    let mut c = h.client("after");
    assert_eq!(server_pid(&path), Some(a), "{:?}", std::fs::read_to_string(h.paths.daemon_log()));
    assert!(matches!(c.request(Command::FocusStart { session: id }), Response::Attach { .. }));
    c.request(Command::FocusEnd { session: id });
    let second = cleanup.2.as_mut().unwrap();
    if !occupied {
        assert!(second.wait().unwrap().success());
        assert!(!alt.exists());
        return;
    }
    let b = second.id();
    let before = running_panes(&alt).unwrap();
    assert_eq!(before.len(), 1);
    for _ in 0..2 {
        assert_eq!(server_pid(&alt), Some(b));
        assert_eq!(inspect_servers(&path, &h.paths.state_dir).unwrap().len(), 2);
        assert_eq!(socket_for_pane(&path, &format!("{b}:%0")), Some(alt.clone()));
        let Response::Attach { argv } = c.request(Command::OpenTerminal { ticket: None }) else {
            panic!("open second")
        };
        assert!(argv.contains(&alt.display().to_string()), "{argv:?}");
        assert_attaches(&argv);
        c.request(Command::TerminalEnd);
        h.restart_after(|| {});
        c = h.client("again");
        assert_eq!(server_pid(&path), Some(a));
        assert_eq!(running_panes(&alt).unwrap(), before);
    }
    let tm =
        mesimon_backend_tmux::TmuxBackend::new(path.clone(), &h.paths.state_dir, None).unwrap();
    assert!(tm.resolve().unwrap());
    let key = tm.pane_key("msmn-term").unwrap();
    tm.paste_input(&key, "echo route-marker").unwrap();
    wait_until(Duration::from_secs(3), "alternate input", || {
        tm.capture_shell(&key).unwrap().0.contains("route-marker")
    });
    let original =
        board_of(c.request(Command::Snapshot)).session(id).unwrap().pane_key.clone().unwrap();
    assert!(!tm.capture_shell(&original).unwrap().0.contains("route-marker"));
    let hidden = alt.with_extension("hidden");
    std::fs::rename(&alt, &hidden).unwrap();
    let refused = tm.resolve().is_err() && inspect_servers(&path, &h.paths.state_dir).is_err();
    let partial = tm.pane_facts().is_err()
        && tm.capture_shell(&original).is_ok()
        && tm.capture_shell(&key).is_err()
        && tm.panes_for_open("msmn-term").is_err();
    std::fs::rename(hidden, &alt).unwrap();
    assert!(refused);
    assert!(partial, "only the verified original remains accessible");
    assert_eq!(server_pid(&path), Some(a));
    assert_eq!(server_pid(&alt), Some(b));
    // Crash after the exclusive move and before the original rebind.
    h.restart_after(|| {
        std::fs::rename(&path, &backup).unwrap();
        let output = h
            .command(&["doctor", "multiplexer"])
            .env("MESIMON_CLAUDE_BIN", h.dir.join("no-claude"))
            .output()
            .unwrap();
        let report = String::from_utf8_lossy(&output.stdout);
        assert!(report.contains("lost its name"), "{report}");
        assert!(!path.exists());
        assert!(!h.command(&["clean", "--dry-run"]).output().unwrap().status.success());
        assert!(!path.exists());
        assert_eq!(server_pid(&alt), Some(b));
    });
    let _client = h.client("recover moved");
    assert_eq!(server_pid(&path), Some(a));
    assert_eq!(running_panes(&alt).unwrap(), before);
    std::fs::remove_file(&backup).unwrap();
    let check = h.command(&["clean", "--dry-run"]).output().unwrap();
    assert!(check.status.success(), "{check:?}");
    assert_eq!(server_pid(&alt), Some(b));
    let clean = h.command(&["clean", "--yes"]).output().unwrap();
    assert!(clean.status.success(), "{clean:?}");
    assert!(!mesimon_backend_tmux::listening(&path));
    assert!(!mesimon_backend_tmux::listening(&alt));
}

#[test]
fn a_silent_server_cannot_hold_an_open_past_three_seconds() {
    use mesimon_core::command::FocusUnavailableReason;
    let Some(h) =
        Harness::boot_with_env("open-budget", None, &[("MESIMON_SERVER_GUARD_TICKS", "6000")])
    else {
        return;
    };
    let mut c = h.client("deadline");
    let id = shell(&mut c);
    let pid = mesimon_backend_tmux::server_pid(&h.paths.tmux_sock()).unwrap() as i32;
    assert!(pid > 1 && signal(pid, "-STOP"));
    let resume = Resume(pid);
    // An older board's first question never waits on the server (T-2162).
    let start = std::time::Instant::now();
    assert!(matches!(c.request(Command::GateStatus), Response::Gate { passed: true, .. }));
    assert!(start.elapsed() < Duration::from_secs(1), "{:?}", start.elapsed());
    for command in [Command::OpenTerminal { ticket: None }, Command::FocusStart { session: id }] {
        let start = std::time::Instant::now();
        let reply = c.send_capable(mesimon_core::Principal::Local, command, true).unwrap();
        assert!(start.elapsed() <= Duration::from_secs(3), "{:?}", start.elapsed());
        assert!(
            matches!(
                reply,
                Response::FocusUnavailable { reason: FocusUnavailableReason::TryAgain }
            ),
            "{reply:?}"
        );
    }
    drop(resume);
    let reply = c
        .send_capable(mesimon_core::Principal::Local, Command::FocusStart { session: id }, true)
        .unwrap();
    assert!(matches!(reply, Response::Attach { .. }), "{reply:?}");
}

fn checked_tmux(sock: &std::path::Path, args: &[&str]) -> String {
    let out = tmux(sock).args(args).output().unwrap();
    assert!(out.status.success(), "{args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn focus_on(c: &mut TestClient, id: uuid::Uuid, path: &std::path::Path) {
    let reply = c.request(Command::FocusStart { session: id });
    let Response::Attach { argv } = reply else { panic!("{reply:?}") };
    assert!(argv.contains(&path.display().to_string()), "{argv:?}");
    assert_attaches(&argv);
    c.request(Command::FocusEnd { session: id });
}

#[test]
fn a_split_reaps_dead_duplicates_and_isolates_live_collisions() {
    use mesimon_backend_tmux::{inspect_servers, TmuxBackend};
    let Some(h) = Harness::boot("duplicates", Some("#!/bin/sh\nexec sleep 300\n")) else { return };
    let mut c = h.client("before");
    let path = h.paths.tmux_sock();
    let alt = path.with_file_name("tmux-alt.sock");
    let mut cleanup = SecondServer(path.clone(), path.with_extension("rescue"), None);
    let other = shell(&mut c);
    let recovering = shell(&mut c);
    let ticket = c.create_ticket("two live copies");
    let agent = c.spawn_claude(ticket);
    hook_send(&h.paths.hook_sock(), &agent.to_string(), "Stop", "{}");
    c.await_state(agent, "idle", |s| matches!(s, SessionState::Idle { .. }));
    let board = c.board();
    let collision = board.session(agent).unwrap().sid16();
    let original = board.session(agent).unwrap().pane_key.clone().unwrap();
    let name = board.session(recovering).unwrap().sid16();
    let unrelated = board.session(other).unwrap().sid16();
    let dead = "1111111111111111";
    let wait_dead = |sid: &str| {
        wait_until(Duration::from_secs(5), "retained pane", || {
            list_panes(&path).iter().any(|(n, _, d)| n == sid && *d)
        });
    };
    h.restart_after(|| {
        checked_tmux(&path, &["respawn-pane", "-k", "-t", &name, "exit 1"]);
        checked_tmux(&path, &["new-session", "-d", "-s", dead, "exit 1"]);
        wait_dead(&name);
        wait_dead(dead);
        start_second(&h, &mut cleanup);
        for sid in [&name, &collision] {
            checked_tmux(&path, &["new-session", "-d", "-s", sid, "/bin/sh"]);
        }
        checked_tmux(&path, &["new-session", "-d", "-s", dead, "exit 1"]);
        wait_dead(dead);
    });
    let mut c = h.client("after");
    let board = c.board();
    let live = board.session(recovering).unwrap().pane_key.clone().unwrap();
    assert_eq!(
        live,
        checked_tmux(&alt, &["display-message", "-p", "-t", &name, "#{pid}:#{pane_id}"])
    );
    assert_eq!(board.session(agent).unwrap().pane_key.as_ref(), Some(&original));
    assert!(!list_panes(&path).iter().any(|(n, _, _)| n == &name || n == dead));
    assert!(!list_panes(&alt).iter().any(|(n, _, _)| n == dead));
    focus_on(&mut c, recovering, &alt);
    focus_on(&mut c, agent, &path);
    focus_on(&mut c, other, &path);
    let fresh = shell(&mut c);
    focus_on(&mut c, fresh, &path);
    assert!(inspect_servers(&path, &h.paths.state_dir).is_err());
    assert!(!h.command(&["clean", "--dry-run"]).output().unwrap().status.success());

    let be = TmuxBackend::new(path.clone(), &h.paths.state_dir, None).unwrap();
    assert!(be.resolve().unwrap());
    assert_eq!(be.pane_key(&name).unwrap(), live);
    assert!(be.capture_shell(&collision).is_err());
    assert!(be.send_text(&collision, "wrong").is_err());
    assert!(be.kill_session(&collision).is_err());
    let second =
        checked_tmux(&alt, &["display-message", "-p", "-t", &collision, "#{pid}:#{pane_id}"]);
    be.send_text(&second, "alternate-marker").unwrap();
    wait_until(Duration::from_secs(3), "exact input", || {
        be.capture_shell(&second).unwrap().0.contains("alternate-marker")
    });
    assert!(!be.capture_shell(&original).unwrap().0.contains("alternate-marker"));
    err_containing(c.request(Command::SleepSession { id: agent }), "duplicate session");
    err_containing(c.request(Command::KillSession { id: agent }), "duplicate session");
    assert!(matches!(c.board().session(agent).unwrap().state, SessionState::Idle { .. }));
    assert!(be.capture_shell(&original).is_ok() && be.capture_shell(&second).is_ok());
    be.send_text(&unrelated, "unrelated-marker").unwrap();
    wait_until(Duration::from_secs(3), "unrelated input", || {
        be.capture_shell(&unrelated).unwrap().0.contains("unrelated-marker")
    });
    be.kill_session(&unrelated).unwrap();
    assert!(be.capture_shell(&unrelated).is_err());
}

#[test]
fn an_unreadable_dead_pane_stays_parked_until_cleanup_retries() {
    let stub = claude_stub("#!/bin/sh\nexec sleep 300\n");
    let Some(h) = Harness::boot_staged("failed-reap", Some(&stub), &[], |f, _| {
        // TERM succeeds. Fail the first removal and its follow-up listing,
        // then let the next removal reach the same retained dead pane.
        stage_tmux(
            f,
            &format!(
                r#"#!/bin/sh
for arg do
    case "$arg" in
        kill-session)
            if [ ! -e '{dir}/failed' ]; then touch '{dir}/failed'; exit 1; fi
            touch '{dir}/retried' ;;
        list-panes)
            if [ -e '{dir}/failed' ] && [ ! -e '{dir}/retried' ]; then
                touch '{dir}/unreadable'; exit 1
            fi ;;
    esac
done
exec '{tmux}' "$@"
"#,
                dir = f.dir.display(),
                tmux = mesimon_backend_tmux::tmux_bin().display(),
            ),
        );
    }) else {
        return;
    };
    let mut c = h.client("sleep");
    let ticket = c.create_ticket("unreadable after TERM");
    let id = c.spawn_claude(ticket);
    hook_send(&h.paths.hook_sock(), &id.to_string(), "Stop", "{}");
    c.await_state(id, "idle", |s| matches!(s, SessionState::Idle { .. }));
    let sid = c.record(id).sid16();
    let path = h.paths.tmux_sock();
    assert!(matches!(c.request(Command::SleepSession { id }), Response::Ok));
    wait_until(Duration::from_secs(12), "failed inspection of the dead pane", || {
        h.dir.join("unreadable").exists()
            && list_panes(&path).iter().any(|(name, _, dead)| *name == sid && *dead)
    });
    wait_until(Duration::from_secs(12), "retry to remove the pane", || {
        assert_eq!(c.record(id).state, SessionState::Sleeping);
        h.dir.join("retried").exists() && !list_panes(&path).iter().any(|(name, _, _)| *name == sid)
    });
    assert_eq!(c.record(id).state, SessionState::Sleeping);
}
