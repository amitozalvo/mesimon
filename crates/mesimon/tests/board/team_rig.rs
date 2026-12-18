//! The multi-daemon Teams harness (T-1612): computers, each with a home of
//! its own (so a device of its own) and a checkout, over the fake relay.
#![allow(clippy::unwrap_used, clippy::expect_used, dead_code)]

use crate::common::*;
use mesimon_core::command::{Command, Response};
use mesimon_core::team::TeamInfo;
use mesimon_daemon::team::device::DeviceFile;
use mesimon_daemon::team::state::TeamState;
use mesimon_team::crypto::{self, BoardId, DeviceKeys, ObjectId};
use mesimon_team::relay::{RelayClient, RelayEndpoint};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(crate) const LONG: Duration = Duration::from_secs(30);

/// One computer: a home of its own (so a device of its own) and a checkout.
pub(crate) struct Mac {
    pub(crate) name: &'static str,
    pub(crate) home: PathBuf,
    pub(crate) repo: PathBuf,
    pub(crate) sock: PathBuf,
    pub(crate) client: TestClient,
    pub(crate) _daemon: support::TestProcess,
}

pub(crate) struct Rig {
    pub(crate) fixture: TestFixture,
    pub(crate) endpoint: String,
    /// Each checkout's paths, registered with the fixture once.
    pub(crate) paths: std::cell::RefCell<std::collections::HashMap<PathBuf, mesimon_daemon::Paths>>,
    pub(crate) relay: FakeRelay,
}

impl Rig {
    pub(crate) fn new(name: &str) -> Self {
        let fixture = TestFixture::new(name);
        fixture.set_env("MESIMON_NOTIFY", "off");
        fixture.set_env("MESIMON_SOUND", "off");
        fixture.set_env("MESIMON_TEAMS", "1");
        fixture.set_env("MESIMON_TEAM_SYNC_MS", "250");
        let relay = FakeRelay::start(&fixture);
        let endpoint = relay.endpoint();
        Self { fixture, endpoint, paths: Default::default(), relay }
    }

    pub(crate) fn dir(&self) -> &Path {
        &self.fixture.dir
    }

    /// A daemon for `repo` under `name`'s home, signed in.
    pub(crate) fn mac(&self, name: &'static str, repo: PathBuf) -> Mac {
        let home = self.dir().join(format!("home-{name}"));
        fs::create_dir_all(&home).unwrap();
        let mut mac = self.start(name, home, repo);
        if !team(&mut mac.client).device.is_some_and(|d| d.registered) {
            let signed = mac.client.request(Command::TeamSignIn {
                relay: self.endpoint.clone(),
                display_name: name.into(),
                code: Some("MSMN-TEST-MANY".into()),
            });
            assert!(matches!(signed, Response::Ok), "{signed:?}");
        }
        wait_until(LONG, &format!("{name} signs in"), || {
            team(&mut mac.client).device.is_some_and(|d| d.registered)
        });
        mac
    }

    pub(crate) fn paths(&self, home: &Path, repo: &Path) -> mesimon_daemon::Paths {
        self.fixture.set_env("HOME", home);
        self.paths
            .borrow_mut()
            .entry(repo.to_path_buf())
            .or_insert_with(|| self.fixture.paths(repo))
            .clone()
    }

    pub(crate) fn start(&self, name: &'static str, home: PathBuf, repo: PathBuf) -> Mac {
        let sock = self.paths(&home, &repo).orch_sock();
        let daemon = self.fixture.daemon(&repo);
        let client = TestClient::connect(&sock);
        Mac { name, home, repo, sock, client, _daemon: daemon }
    }

    pub(crate) fn stop(&self, mut mac: Mac) -> Mac {
        assert!(matches!(mac.client.request(Command::Shutdown), Response::Ok));
        wait_until(LONG, &format!("{} stops", mac.name), || !mac.sock.exists());
        mac
    }

    /// The state file a computer keeps for its board.
    pub(crate) fn state(&self, mac: &Mac) -> TeamState {
        TeamState::load(&self.paths(&mac.home, &mac.repo).team_file()).unwrap().unwrap()
    }

    pub(crate) fn frames(&self) -> String {
        fs::read_to_string(self.dir().join("relay-frames.log")).unwrap_or_default()
    }

    /// Records the relay serves as if `by` had put them: a relay that lies,
    /// or a teammate's computer writing what its daemon never would.
    pub(crate) fn inject(
        &self,
        board: BoardId,
        records: Vec<(ObjectId, u64, crypto::SealedRecord)>,
    ) {
        let records: Vec<serde_json::Value> = records
            .into_iter()
            .map(|(object, revision, record)| {
                serde_json::json!({ "object": object.to_hex(), "revision": revision, "record": record })
            })
            .collect();
        self.inject_spec(&serde_json::json!({ "board": board.to_hex(), "records": records }));
    }

    /// Hands the relay an `inject.json` (members, keys, epoch, records:
    /// `fake_relay.py`'s header) and waits for it to be taken. Written whole
    /// by a rename: the relay reads it at any request.
    pub(crate) fn inject_spec(&self, spec: &serde_json::Value) {
        let done = self.dir().join("inject.done");
        let _ = fs::remove_file(&done);
        let staged = self.dir().join("inject.json.tmp");
        fs::write(&staged, serde_json::to_vec(spec).unwrap()).unwrap();
        fs::rename(staged, self.dir().join("inject.json")).unwrap();
        wait_until(LONG, "the relay serves the injected records", || done.exists());
    }
}

pub(crate) fn git(dir: &Path, args: &[&str]) {
    let ok = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap()
        .status
        .success();
    assert!(ok, "git {args:?} in {}", dir.display());
}

pub(crate) fn repository(at: &Path, first: &str) -> PathBuf {
    fs::create_dir_all(at).unwrap();
    git(at, &["init", "-q", "-b", "main"]);
    git(at, &["commit", "-q", "--allow-empty", "-m", first]);
    at.to_path_buf()
}

pub(crate) fn clone(from: &Path, to: &Path) -> PathBuf {
    git(from.parent().unwrap(), &["clone", "-q", from.to_str().unwrap(), to.to_str().unwrap()]);
    to.to_path_buf()
}

pub(crate) fn team(client: &mut TestClient) -> TeamInfo {
    let Response::Board { team, .. } = client.request(Command::Snapshot) else {
        panic!("expected a board snapshot");
    };
    team
}

pub(crate) fn ok(resp: Response) {
    assert!(matches!(resp, Response::Ok), "{resp:?}");
}

pub(crate) fn device_id(mac: &mut Mac) -> String {
    team(&mut mac.client).device.unwrap().device
}

pub(crate) fn share(mac: &mut Mac) {
    ok(mac.client.request(Command::ShareBoard { notes: true }));
    wait_until(LONG, "the board shared", || {
        team(&mut mac.client)
            .board
            .is_some_and(|b| b.role == "owner" && b.sync.state == "synced" && b.sync.drafts == 0)
    });
}

pub(crate) fn settled(mac: &mut Mac) {
    wait_until(LONG, &format!("{}'s edits land", mac.name), || {
        team(&mut mac.client).board.is_some_and(|b| b.sync.drafts == 0)
    });
}

pub(crate) fn mint(mac: &mut Mac) -> String {
    ok(mac.client.request(Command::TeamMintLink));
    let mut code = None;
    wait_until(LONG, "a link code", || {
        code = team(&mut mac.client).board.and_then(|b| b.link_code);
        code.is_some()
    });
    code.unwrap()
}

/// `claimer` claims `code`; both screens show the same characters.
pub(crate) fn claim(granter: &mut Mac, claimer: &mut Mac, code: &str) -> String {
    ok(claimer
        .client
        .request(Command::TeamClaimLink { code: code.into(), allow_empty_repo: false }));
    let mut sas = None;
    wait_until(LONG, &format!("{} claims", claimer.name), || {
        sas = team(&mut claimer.client).board.and_then(|b| b.link_sas);
        sas.is_some()
    });
    let me = device_id(claimer);
    let mut shown = None;
    wait_until(LONG, &format!("{} sees {}'s claim", granter.name, claimer.name), || {
        shown = team(&mut granter.client)
            .board
            .and_then(|b| b.pending_links.into_iter().find(|p| p.device == me));
        shown.is_some()
    });
    let shown = shown.unwrap();
    assert_eq!(Some(shown.sas.clone()), sas, "both screens show the same code");
    assert_eq!(shown.display_name, claimer.name);
    shown.device
}

/// `claimer` links to `granter`'s board: claimed, confirmed and linked.
/// Returns the claimer's device.
pub(crate) fn link(granter: &mut Mac, claimer: &mut Mac) -> String {
    let code = mint(granter);
    let id = claim(granter, claimer, &code);
    ok(granter.client.request(Command::TeamConfirmLink { device: id.clone() }));
    wait_until(LONG, &format!("{} is linked", claimer.name), || linked(claimer));
    id
}

pub(crate) fn linked(claimer: &mut Mac) -> bool {
    team(&mut claimer.client)
        .board
        .is_some_and(|b| b.role == "owner" && b.link_sas.is_none() && b.repository)
}

pub(crate) fn titles(mac: &mut Mac) -> Vec<String> {
    mac.client.board().tickets.iter().map(|t| t.title.clone()).collect()
}

fn device_file(mac: &Mac) -> DeviceFile {
    DeviceFile::load(&mac.home.join(".local/state/mesimon/team/device.toml")).unwrap().unwrap()
}

/// A computer's device keys, read off its home.
pub(crate) fn keys_of(mac: &Mac) -> DeviceKeys {
    device_file(mac).keys().unwrap()
}

pub(crate) fn relay_as(rig: &Rig, mac: &Mac) -> (RelayClient, mesimon_team::wire::Credential) {
    let device = device_file(mac);
    let client = RelayClient::new(RelayEndpoint::parse(&rig.endpoint).unwrap()).unwrap();
    (client, device.credential.unwrap())
}

/// A teammate joins from `inviter`'s invite: its joined board's daemon,
/// under `name`'s home, reading the board.
pub(crate) fn join_from(rig: &Rig, inviter: &mut Mac, name: &'static str) -> Mac {
    let board_hex = team(&mut inviter.client).board.unwrap().board;
    ok(inviter.client.request(Command::MintInvite { role: "contributor".into() }));
    let mut invite = None;
    wait_until(LONG, "an invite", || {
        invite = team(&mut inviter.client).board.and_then(|b| b.invite);
        invite.is_some()
    });
    let base = rig.dir().join(name.to_lowercase());
    fs::create_dir_all(&base).unwrap();
    let mut joiner = rig.mac(name, base);
    // The joined board's root, registered with the fixture before the join
    // makes its state directory.
    let joined = joiner.home.join(".local/state/mesimon/team/boards").join(board_hex);
    fs::create_dir_all(&joined).unwrap();
    fs::set_permissions(&joined, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    rig.paths(&joiner.home, &joined);
    ok(joiner.client.request(Command::JoinBoard { code: invite.unwrap() }));
    let mut root = None;
    wait_until(LONG, &format!("{name} joins"), || {
        root = team(&mut joiner.client).boards.into_iter().find_map(|b| b.root);
        root.is_some()
    });
    let home = joiner.home.clone();
    rig.stop(joiner);
    rig.start(name, home, root.unwrap())
}

/// A shared board on `a_name`'s computer and a clone of its checkout linked
/// to it as `b_name`, both owners of the one seat, with the board open on
/// the second.
pub(crate) fn linked_seat(rig: &Rig, a_name: &'static str, b_name: &'static str) -> (Mac, Mac) {
    let origin = repository(&rig.dir().join(a_name.to_lowercase()), "root");
    let mut a = rig.mac(a_name, origin.clone());
    share(&mut a);
    a.client.create_ticket("the seat's first ticket");
    settled(&mut a);
    let mut b = rig.mac(b_name, clone(&origin, &rig.dir().join(b_name.to_lowercase())));
    link(&mut a, &mut b);
    wait_until(LONG, &format!("{b_name} opens the board"), || {
        titles(&mut b).contains(&"the seat's first ticket".to_string())
    });
    settled(&mut a);
    (a, b)
}
