//! Two running boards share one machine's relay sign-in.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common::*;
use mesimon_core::command::{Command, Response};
use mesimon_core::mesophon::LocalAction;
use mesimon_core::team::TeamInfo;
use mesimon_daemon::team::device::DeviceFile;
use std::fs;
use std::path::Path;
use std::time::Duration;

const KEY: &str = "MSMN-TEST-ONCE";

fn team(client: &mut TestClient) -> TeamInfo {
    let Response::Board { team, .. } = client.request(Command::Snapshot) else {
        panic!("expected a board snapshot");
    };
    team
}

fn sign_in(client: &mut TestClient, relay: &str, display_name: &str) -> Response {
    client.request(Command::TeamSignIn {
        relay: relay.into(),
        display_name: display_name.into(),
        code: Some(KEY.into()),
    })
}

fn signed_in_as(client: &mut TestClient, device_id: &str) -> bool {
    team(client).device.is_some_and(|d| d.registered && d.device == device_id)
}

fn assert_remote_control_off(client: &mut TestClient) {
    let Response::Mesophon { info } =
        client.request(Command::Mesophon { action: LocalAction::Status })
    else {
        panic!("expected Remote Control status");
    };
    assert!(!info.enabled);
    assert!(!info.connected);
    assert!(info.code.is_none());
    assert!(info.devices.is_empty());
}

fn shutdown(client: &mut TestClient, socket: &Path) {
    assert!(matches!(client.request(Command::Shutdown), Response::Ok));
    wait_until(Duration::from_secs(10), "daemon shut down", || !socket.exists());
}

#[test]
fn an_open_board_adopts_the_saved_identity_and_cannot_clobber_it() {
    if !require_tmux() {
        return;
    }
    let fixture = TestFixture::new("relay-sign-in");
    fixture.set_env("MESIMON_NOTIFY", "off");
    fixture.set_env("MESIMON_SOUND", "off");
    let root = &fixture.dir;
    let repo_a = root.join("board-a");
    let repo_b = root.join("board-b");
    fs::create_dir(&repo_a).unwrap();
    fs::create_dir(&repo_b).unwrap();
    let paths_a = fixture.paths(&repo_a);
    let paths_b = fixture.paths(&repo_b);
    let sock_a = paths_a.orch_sock();
    let sock_b = paths_b.orch_sock();
    let _daemon_a = fixture.daemon(&repo_a);
    let _daemon_b = fixture.daemon(&repo_b);
    let mut a = TestClient::connect(&sock_a);
    let mut b = TestClient::connect(&sock_b);
    assert!(team(&mut a).device.is_none());
    assert!(team(&mut b).device.is_none());

    let relay_py = root.join("fake_relay.py");
    fs::write(&relay_py, include_str!("../common/fake_relay.py")).unwrap();
    let _relay = fixture.spawn(vec![
        "python3".into(),
        "-B".into(),
        relay_py.to_str().unwrap().into(),
        root.to_str().unwrap().into(),
    ]);
    let relay_info = root.join("relay-info.json");
    wait_until(Duration::from_secs(10), "fake relay listening", || relay_info.exists());
    let info: serde_json::Value = serde_json::from_slice(&fs::read(relay_info).unwrap()).unwrap();
    let port = info["tls_port"].as_u64().unwrap();
    let pin = info["pin"].as_str().unwrap();
    let endpoint = format!("127.0.0.1:{port} {pin}");
    let device_path = root.join("home/.local/state/mesimon/team/device.toml");

    let gate = root.join("register-pending");
    let arrived = root.join("register-arrived");
    fs::write(&gate, "").unwrap();
    assert!(matches!(sign_in(&mut a, &endpoint, "Board A"), Response::Ok));
    wait_until(Duration::from_secs(5), "A's registration in flight", || arrived.exists());
    assert!(!device_path.exists(), "a pending candidate stays in memory");
    fs::remove_file(&gate).unwrap();

    wait_until(Duration::from_secs(5), "A signs in", || {
        team(&mut a).device.is_some_and(|d| d.registered)
    });
    let identity = DeviceFile::load(&device_path).unwrap().unwrap();
    let device_id = identity.keys().unwrap().id().to_hex();
    assert!(identity.credential.is_some());
    wait_until(Duration::from_secs(5), "open board B adopts A's identity", || {
        signed_in_as(&mut b, &device_id)
    });

    let redeem = b.request(Command::RedeemCode { code: "MSMN-TEST-RENEW".into() });
    assert!(matches!(redeem, Response::Ok));
    wait_until(Duration::from_secs(5), "B redeems a key with A's credential", || {
        team(&mut b).granted
    });
    let renewed = DeviceFile::load(&device_path).unwrap().unwrap();
    assert_eq!(renewed.access_code.as_deref(), Some("MSMN-TEST-RENEW"));
    assert_eq!(renewed.credential, identity.credential);
    let saved = fs::read(&device_path).unwrap();

    // A different address for the same stub forces a fresh registration.
    // The single-use key was already spent on A's credential.
    let alternate = format!("localhost:{port} {pin}");
    fs::remove_file(&arrived).unwrap();
    fs::write(&gate, "").unwrap();
    assert!(matches!(sign_in(&mut b, &alternate, "Rejected"), Response::Ok));
    wait_until(Duration::from_secs(5), "B's registration in flight", || arrived.exists());
    let raced = sign_in(&mut a, &alternate, "Racing");
    assert_eq!(fs::read(&device_path).unwrap(), saved);
    fs::remove_file(&gate).unwrap();
    assert!(matches!(raced, Response::Err { .. }), "{raced:?}");
    wait_until(Duration::from_secs(5), "B's registration rejected", || {
        team(&mut b).error.is_some_and(|message| message.contains("used up"))
    });
    assert_eq!(fs::read(&device_path).unwrap(), saved);
    assert!(signed_in_as(&mut a, &device_id));
    assert!(signed_in_as(&mut b, &device_id));
    assert_remote_control_off(&mut a);
    assert_remote_control_off(&mut b);

    shutdown(&mut a, &sock_a);
    shutdown(&mut b, &sock_b);
    let _daemon_a = fixture.daemon(&repo_a);
    let _daemon_b = fixture.daemon(&repo_b);
    let mut a = TestClient::connect(&sock_a);
    let mut b = TestClient::connect(&sock_b);
    assert_eq!(fs::read(&device_path).unwrap(), saved);
    assert!(signed_in_as(&mut a, &device_id));
    assert!(signed_in_as(&mut b, &device_id));
    assert_remote_control_off(&mut a);
    assert_remote_control_off(&mut b);
}
