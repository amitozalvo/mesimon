//! The board's `U` from the person's paired phone (T-1994): the phone reads
//! the computer's own mesimon on its board, asks a restart, and the daemon
//! mesimon started stops and leaves a successor on the same binary, through
//! the real `mesimon daemon` processes and the relay. The phone reaches the
//! successor again with no new pairing.
//!
//! The successor is detached, no child of the fixture's: `StopAt` stops it
//! when the test ends, and a run killed before then leaves it to the test
//! guard, which adopts a daemon serving the fixture's repo by its socket and
//! its exact `daemon --repo` argv (`ci/test_guard.py`, `roots`).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::mesophon_multihost_e2e::{control, enable, Phone};
use super::team_rig::*;
use crate::common::*;
use mesimon_core::command::{Command, Response, PROTOCOL_VERSION};
use mesimon_core::mesophon::{self as api, PeerHost, Reply};
use std::path::{Path, PathBuf};

/// The pid serving `sock`, asked on a connection of its own.
fn serving(sock: &Path) -> Option<u32> {
    if !sock.exists() {
        return None;
    }
    let mut client = TestClient::try_connect(sock, std::time::Duration::from_secs(2))?;
    match client.request(Command::Hello { version: PROTOCOL_VERSION, client: "restart-e2e".into() })
    {
        Response::Hello { daemon_pid, .. } => Some(daemon_pid),
        _ => None,
    }
}

/// The successor is detached, so no fixture process owns it: stopped here,
/// whatever the test's outcome.
struct StopAt(PathBuf);

impl Drop for StopAt {
    fn drop(&mut self) {
        if let Some(mut client) =
            TestClient::try_connect(&self.0, std::time::Duration::from_secs(2))
        {
            let _ = client.request(Command::Shutdown);
        }
        let deadline = std::time::Instant::now() + LONG;
        while self.0.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
}

#[test]
fn a_phone_restarts_the_board_onto_its_binary_e2e() {
    if !require_tmux() {
        return;
    }
    let rig = Rig::new("mesophon-restart");
    // A daemon mesimon started for itself, as a board's open does; its
    // successor is the real binary.
    rig.fixture.set_env("MESIMON_DETACHED", "1");
    rig.fixture.set_env("MESIMON_DAEMON_BIN", env!("CARGO_BIN_EXE_mesimon"));
    let repo = repository(&rig.dir().join("studio"), "first");
    let mut mac = rig.mac("Studio", repo);
    let _stop = StopAt(mac.sock.clone());
    enable(&mut mac);
    let mut phone = Phone::new();
    let mut link = phone.pair(&mut mac, rig.relay.http_port);

    let Reply::Board { host_update, .. } = link.call(&phone.keys, api::Request::Snapshot) else {
        panic!("a board")
    };
    let host = host_update.expect("a paired browser reads the computer's own mesimon");
    assert_eq!(host.build, env!("CARGO_PKG_VERSION"));
    assert!(host.restartable, "mesimon started this daemon");
    assert!(!host.rebuilt && host.stage.is_none() && host.failed.is_none(), "{host:?}");

    let before = serving(&mac.sock).expect("the daemon serves");
    let reply = link.call(&phone.keys, api::Request::Restart { install: None });
    assert!(
        matches!(&reply, Reply::Delivery { status, .. } if status == "restarting"),
        "{reply:?}"
    );
    wait_until(LONG, "the daemon the phone asked stops", || {
        mac._daemon.try_wait().ok().flatten().is_some()
    });
    let mut after = None;
    wait_until(LONG, "its successor serves the board", || {
        after = serving(&mac.sock).filter(|pid| *pid != before);
        after.is_some()
    });
    let log = std::fs::read_to_string(rig.paths(&mac.home, &mac.repo).daemon_log()).unwrap();
    assert!(log.contains("restarting, as a paired device asked"), "{log}");
    assert!(log.contains("stopped to restart"), "{log}");
    assert!(log.contains(&format!("started pid {}", after.unwrap())), "{log}");

    // The phone reaches the successor with the pin its first welcome gave:
    // no second code, a new incarnation, and the build it runs.
    let pin = PeerHost {
        device: link.host.id().to_hex(),
        display_name: "Studio".into(),
        online: true,
        tickets: Vec::new(),
        control_board: Some(link.welcome_board.to_hex()),
        host_sign: Some(mesimon_team::hex::encode(&link.host.sign)),
        host_kex: Some(mesimon_team::hex::encode(&link.host.kex)),
        grant: Some(link.welcome_grant.to_hex()),
        relay: None,
    };
    let board = link.welcome_board.to_hex();
    wait_until(LONG, "the successor is on the relay again", || {
        control(&rig)[&board]["online"] == serde_json::Value::Bool(true)
    });
    let mut again = phone.connect(rig.relay.http_port, &pin);
    assert_ne!(again.incarnation, link.incarnation, "the successor answers, not the old daemon");
    let Reply::Board { host_update, .. } = again.call(&phone.keys, api::Request::Snapshot) else {
        panic!("a board from the successor")
    };
    let host = host_update.expect("the successor reads its own mesimon to the phone");
    assert_eq!(host.build, env!("CARGO_PKG_VERSION"));
    assert!(host.restartable && host.stage.is_none() && host.failed.is_none(), "{host:?}");
}
