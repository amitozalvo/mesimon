//! One phone, two computers of one seat (T-1612 S5): paired once on the
//! first, it reaches the second with no second code, and unpairing it on
//! the first while the second is stopped purges it from the second's relay
//! board at once.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::team_rig::*;
use crate::common::*;
use mesimon_core::command::{Command, Response};
use mesimon_core::mesophon::{self as api, Answer, LocalAction, PeerHost, Reply};
use mesimon_team::control::{self, Auth, Channel, Registration, Welcome, Wire};
use mesimon_team::crypto::{BoardId, DeviceId, DeviceKeys, DevicePublic, ObjectId};
use mesimon_team::invite::InviteCode;
use mesimon_team::wire::Credential;
use std::time::Duration;

const SEAT_WAIT: Duration = Duration::from_secs(60);

/// The next frame off the relay, read as its wire.
trait WireRead {
    fn wire(&mut self) -> Wire;
}

impl WireRead for WsSocket {
    fn wire(&mut self) -> Wire {
        self.read_json()
    }
}

/// The phone: one key pair and one relay registration, a live channel to
/// one computer at a time.
pub(crate) struct Phone {
    pub(crate) keys: DeviceKeys,
    credential: Option<Credential>,
}

/// A live channel to one computer.
pub(crate) struct Link {
    sock: WsSocket,
    channel: Channel,
    pub(crate) incarnation: String,
    next: u64,
    pub(crate) welcome_board: BoardId,
    pub(crate) welcome_grant: BoardId,
    pub(crate) host: DevicePublic,
}

impl Phone {
    pub(crate) fn new() -> Self {
        Self { keys: DeviceKeys::generate(), credential: None }
    }

    fn authenticate(&mut self, sock: &mut WsSocket) {
        let auth = Auth {
            credential: self.credential.clone(),
            register: self
                .credential
                .is_none()
                .then(|| Registration { name: "Phone".into(), public: self.keys.public() }),
        };
        sock.send_json(&auth);
        let Wire::Authenticated { credential, .. } = sock.wire() else { panic!("authenticated") };
        if let Some(c) = credential {
            self.credential = Some(c);
        }
    }

    /// The one QR: the invite code `mac` shows.
    pub(crate) fn pair(&mut self, mac: &mut Mac, http_port: u16) -> Link {
        let Response::Mesophon { info } =
            mac.client.request(Command::Mesophon { action: LocalAction::Pair })
        else {
            panic!("pair")
        };
        let invite = InviteCode::parse(&info.code.expect("an invite code")).unwrap();
        let mut sock = WsSocket::open(http_port);
        self.authenticate(&mut sock);
        let challenge = ObjectId::random();
        let pair = Wire::Pair {
            challenge,
            hash: mesimon_team::hex::encode(&invite.secret_hash()),
            public: self.keys.public(),
            proof: mesimon_team::hex::encode(&invite.proof(&self.keys.public())),
        };
        // The invite reaches the relay with the host's next `host` frame:
        // until then the relay knows no computer for it.
        let deadline = std::time::Instant::now() + LONG;
        let welcome = loop {
            sock.send_json(&pair);
            match sock.wire() {
                Wire::Welcome { welcome, .. } => break welcome,
                Wire::Error { code } if code == "offline" => {
                    assert!(std::time::Instant::now() < deadline, "no computer took the invite");
                    std::thread::sleep(Duration::from_millis(200));
                }
                other => panic!("pairing: {}", serde_json::to_string(&other).unwrap()),
            }
        };
        assert!(invite.names_owner(&welcome.host));
        self.link(sock, *welcome, challenge)
    }

    /// No code: the pin another computer's board reply gave.
    pub(crate) fn connect(&mut self, http_port: u16, pin: &PeerHost) -> Link {
        let host = DeviceId::parse(&pin.device).unwrap();
        let board = BoardId::parse(pin.control_board.as_deref().unwrap()).unwrap();
        let mut sock = WsSocket::open(http_port);
        self.authenticate(&mut sock);
        let challenge = ObjectId::random();
        sock.send_json(&Wire::Connect { challenge, host, board, public: self.keys.public() });
        let welcome = loop {
            match sock.wire() {
                Wire::Welcome { welcome, .. } => break *welcome,
                Wire::Error { code } => panic!("connect refused: {code}"),
                _ => {}
            }
        };
        let sign = mesimon_team::hex::encode(&welcome.host.sign);
        let kex = mesimon_team::hex::encode(&welcome.host.kex);
        assert_eq!(Some(sign), pin.host_sign, "the computer the pin names");
        assert_eq!(Some(kex), pin.host_kex);
        assert_eq!(welcome.board, board);
        assert_eq!(Some(welcome.grant.to_hex()), pin.grant, "the seat's one grant");
        self.link(sock, welcome, challenge)
    }

    fn link(&self, sock: WsSocket, welcome: Welcome, challenge: ObjectId) -> Link {
        assert_eq!(welcome.connection, challenge);
        let (channel, ready) = Channel::client(&welcome, &self.keys).unwrap();
        let Answer { reply: Reply::Ready { incarnation, next, features, .. }, .. } =
            serde_json::from_value(ready).unwrap()
        else {
            panic!("ready")
        };
        assert!(features.iter().any(|f| f == "write_operations_v1"));
        Link {
            sock,
            channel,
            incarnation,
            next,
            welcome_board: welcome.board,
            welcome_grant: welcome.grant,
            host: welcome.host,
        }
    }
}

impl Link {
    pub(crate) fn call(&mut self, keys: &DeviceKeys, request: api::Request) -> Reply {
        let id = self.next;
        self.next += 1;
        let cmd =
            api::Command { operation: None, incarnation: self.incarnation.clone(), id, request };
        let record = self.channel.seal(keys, serde_json::to_value(&cmd).unwrap()).unwrap();
        self.sock.send_json(&Wire::Packet { peer: String::new(), record });
        loop {
            let Wire::Packet { record, .. } = self.sock.wire() else { continue };
            let ans: Answer = serde_json::from_value(self.channel.open(&record).unwrap()).unwrap();
            if ans.id == id {
                return ans.reply;
            }
        }
    }

    /// `(team_board, host_device, peer_hosts)` of this computer's board.
    fn seat(&mut self, keys: &DeviceKeys) -> (Option<String>, Option<String>, Vec<PeerHost>) {
        let Reply::Board { team_board, host_device, peer_hosts, .. } =
            self.call(keys, api::Request::Snapshot)
        else {
            panic!("a board")
        };
        (team_board, host_device, peer_hosts)
    }
}

pub(crate) fn enable(mac: &mut Mac) {
    let enabled = mac.client.request(Command::Mesophon { action: LocalAction::Enable });
    assert!(matches!(enabled, Response::Mesophon { .. }), "enable: {enabled:?}");
    let deadline = std::time::Instant::now() + LONG;
    loop {
        let Response::Mesophon { info } =
            mac.client.request(Command::Mesophon { action: LocalAction::Status })
        else {
            panic!("status")
        };
        if info.connected {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{} never reached the relay: {:?}",
            mac.name,
            info.error
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Until every computer of the seat has said it reads the seat's rules and
/// the seat names this one's control board, Remote Control holds, and says
/// so (T-1665): it serves once the seat copy went round.
fn served(mac: &mut Mac) {
    wait_until(SEAT_WAIT, "the seat's Remote Control serves", || {
        let Response::Mesophon { info } =
            mac.client.request(Command::Mesophon { action: LocalAction::Status })
        else {
            panic!("status")
        };
        info.connected && info.error.is_none()
    });
}

pub(crate) fn control(rig: &Rig) -> serde_json::Value {
    std::fs::read(rig.dir().join("relay-control.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

#[test]
fn mesophon_multihost_and_sleeping_revoke_e2e() {
    if !require_tmux() {
        return;
    }
    let rig = Rig::new("mesophon-multihost");
    let http_port = rig.relay.http_port;
    let (mut a, mut b) = linked_seat(&rig, "Studio", "Laptop");
    let a_dev = device_id(&mut a);
    let b_dev = device_id(&mut b);
    enable(&mut a);
    enable(&mut b);
    served(&mut a);
    served(&mut b);

    // One QR, on the studio.
    let mut phone = Phone::new();
    let mut on_a = phone.pair(&mut a, http_port);
    let me = phone.keys.id().to_hex();

    // The seat's Remote Control reaches the laptop through the relay: the
    // studio's board then names the laptop with the pin that reaches it.
    let mut pin = None;
    wait_until(SEAT_WAIT, "the studio's board names the laptop with its pin", || {
        let (team_board, host, hosts) = on_a.seat(&phone.keys);
        assert!(team_board.is_some(), "the seat's board");
        assert_eq!(host.as_deref(), Some(a_dev.as_str()));
        pin = hosts.into_iter().find(|p| {
            p.device == b_dev
                && p.control_board.is_some()
                && p.grant.is_some()
                && p.host_sign.is_some()
                && p.host_kex.is_some()
        });
        pin.is_some()
    });
    let pin = pin.unwrap();
    let (team_on_a, _, _) = on_a.seat(&phone.keys);
    let b_board = pin.control_board.clone().unwrap();
    wait_until(SEAT_WAIT, "the laptop's relay board admits the phone", || {
        control(&rig)[&b_board]["devices"].as_array().is_some_and(|d| d.iter().any(|x| x == &me))
    });

    // No second code: the laptop answers with the same team board, and
    // names the studio.
    let mut on_b = phone.connect(http_port, &pin);
    let (team_on_b, host_b, hosts_b) = on_b.seat(&phone.keys);
    assert_eq!(team_on_b, team_on_a, "one board on both computers");
    assert_eq!(host_b.as_deref(), Some(b_dev.as_str()), "the live request went to the laptop");
    assert!(hosts_b.iter().any(|p| p.device == a_dev), "the laptop names the studio");
    assert!(on_b.welcome_board.to_hex() == b_board);

    // The laptop shelves the board for the phone before it stops.
    wait_until(LONG, "the laptop's shelf for the phone", || {
        control(&rig)[&b_board]["shelves"][&me].as_u64().is_some_and(|n| n > 0)
    });
    let b = rig.stop(b);
    wait_until(LONG, "the relay sees the laptop away", || {
        control(&rig)[&b_board]["online"] == serde_json::Value::Bool(false)
    });

    // Away-mail at the stopped laptop, taken back before it wakes.
    let letter = serde_json::json!({ "title": "while the laptop sleeps", "written_at": 1 });
    let envelope =
        control::seal_mail(on_b.welcome_board, on_b.welcome_grant, &phone.keys, &on_b.host, letter)
            .unwrap();
    let id = envelope.id;
    on_b.sock.send_json(&Wire::Deposit { board: on_b.welcome_board, envelope: Box::new(envelope) });
    loop {
        match on_b.sock.wire() {
            Wire::Deposited { id: kept } if kept == id => break,
            Wire::Refused { code, .. } => panic!("refused: {code}"),
            _ => {}
        }
    }
    wait_until(LONG, "the relay keeps the letter for the laptop", || {
        control(&rig)[&b_board]["mail"].as_array().is_some_and(|m| m.len() == 1)
    });
    on_b.sock.send_json(&Wire::Withdraw { board: on_b.welcome_board, id });
    loop {
        if let Wire::Withdrawn { id: w, removed } = on_b.sock.wire() {
            assert_eq!(w, id);
            assert!(removed, "never sent: taken back");
            break;
        }
    }

    // Unpaired on the studio while the laptop is stopped: the laptop's relay
    // board forgets the phone now, its shelf and its live socket included.
    let Response::Mesophon { info } =
        a.client.request(Command::Mesophon { action: LocalAction::Status })
    else {
        panic!("status")
    };
    let grant =
        info.devices.iter().find(|d| d.name == "Phone").expect("the phone's grant").grant.clone();
    ok(match a.client.request(Command::Mesophon { action: LocalAction::Revoke { grant } }) {
        Response::Mesophon { .. } => Response::Ok,
        other => other,
    });
    wait_until(LONG, "the stopped laptop's relay board purged the phone", || {
        let c = &control(&rig)[&b_board];
        !c["devices"].as_array().is_some_and(|d| d.iter().any(|x| x == &me))
            && c["shelves"].get(&me).is_none()
            && !c["live"].as_array().is_some_and(|l| l.iter().any(|x| x == &me))
    });
    assert!(on_b.sock.closed(), "the phone's live socket to the laptop closed");
    assert!(rig.frames().contains("revoke_control_peer"));
    drop(b);
}

#[test]
fn phone_push_is_local_to_the_grant_and_reprobed_on_restart() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    if !require_tmux() {
        return;
    }
    let rig = Rig::new("mesophon-push");
    let flag = rig.dir().join("push-v1");
    fs::write(&flag, "").unwrap();
    let mut mac = rig.mac("Studio", repository(&rig.dir().join("studio"), "first"));
    enable(&mut mac);
    let mut phone = Phone::new();
    let mut link = phone.pair(&mut mac, rig.relay.http_port);
    let pin = PeerHost {
        device: link.host.id().to_hex(),
        display_name: "Studio".into(),
        online: true,
        tickets: vec![],
        control_board: Some(link.welcome_board.to_hex()),
        host_sign: Some(mesimon_team::hex::encode(&link.host.sign)),
        host_kex: Some(mesimon_team::hex::encode(&link.host.kex)),
        grant: Some(link.welcome_grant.to_hex()),
        relay: None,
    };
    let sub = ObjectId::random().to_hex();
    let auth = "BTBZMqHH6r4Tts7J_aSIgg";
    let point =
        "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4";
    let configure = api::Request::PushConfigure {
        expected_revision: 0,
        subscription_id: sub.clone(),
        hide_details: true,
        finished_turns: false,
        p256dh: api::PushSecret(point.into()),
        auth: api::PushSecret(auth.into()),
    };
    for _ in 0..2 {
        let r = link.call(&phone.keys, configure.clone());
        assert!(
            matches!(r, Reply::PushStatus { revision: 1, available: true, hide_details: true, .. }),
            "{r:?}"
        );
    }
    let path = rig.paths(&mac.home, &mac.repo).state_dir.join("mesophon.json");
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    assert!(fs::read_to_string(&path).unwrap().contains(auth));
    let hosts = fs::read_to_string(rig.dir().join("push-host.log")).unwrap();
    assert!(hosts.contains(&link.welcome_grant.to_hex()));
    assert!(!hosts.contains(auth) && !hosts.contains(&sub));
    drop(link);
    let stopped = rig.stop(mac);
    fs::remove_file(flag).unwrap();
    let _mac = rig.start("Studio", stopped.home.clone(), stopped.repo.clone());
    let board = pin.control_board.as_ref().unwrap();
    wait_until(LONG, "legacy relay after restart", || {
        control(&rig)[board]["online"] == true && rig.frames().matches("control_push").count() >= 2
    });
    let mut again = phone.connect(rig.relay.http_port, &pin);
    let status = again.call(&phone.keys, api::Request::PushStatus);
    assert!(
        matches!(status, Reply::PushStatus {
            revision: 1, available: false, subscription_id: Some(ref s), ..
        } if s == &sub),
        "{status:?}"
    );
    let cleared = again.call(&phone.keys, api::Request::PushDisable { expected_revision: 1 });
    assert!(matches!(cleared, Reply::PushStatus { revision: 2, subscription_id: None, .. }));
    let disk = fs::read_to_string(path).unwrap();
    assert!(!disk.contains(auth) && !disk.contains(&sub));
}
