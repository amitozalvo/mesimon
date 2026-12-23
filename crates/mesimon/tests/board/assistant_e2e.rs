//! An assistant on one Mac (T-2047), through the real `mesimon daemon` and
//! the relay: a local client that says it is an assistant is refused; the
//! code pairs and leaves it waiting; the three words, typed at the Mac, turn
//! it on; it reads the board in its own answers and a phone's request on its
//! connection is refused; a phone paired beside it is in no way it; and a
//! revoke refuses it at once and takes it off the relay's list.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::mesophon_multihost_e2e::{control, enable, Phone};
use super::team_rig::*;
use crate::common::*;
use mesimon_core::assistant::{self as wire, Refusal, Stage, Switches};
use mesimon_core::command::{Command, Response};
use mesimon_core::mesophon::{self as api, Info, LocalAction};
use mesimon_core::principal::Principal;
use mesimon_team::control::{Auth, Channel, Registration, Wire};
use mesimon_team::crypto::{DeviceKeys, ObjectId};
use mesimon_team::invite::InviteCode;
use std::time::{Duration, Instant};

/// The assistant's end: a relay device of its own and one sealed connection.
struct Assistant {
    keys: DeviceKeys,
    sock: WsSocket,
    channel: Channel,
    incarnation: String,
    next: u64,
    board: String,
    grant: String,
    stage: String,
}

fn local(mac: &mut Mac, action: LocalAction) -> Info {
    match mac.client.request(Command::Mesophon { action }) {
        Response::Mesophon { info } => info,
        other => panic!("{other:?}"),
    }
}

impl Assistant {
    /// Pair with the code the Mac shows, as a new relay device.
    fn pair(code: &str, http_port: u16) -> Self {
        let invite =
            InviteCode::parse(code.strip_prefix(wire::CODE_PREFIX).expect("an assistant's code"))
                .unwrap();
        let keys = DeviceKeys::generate();
        let mut sock = WsSocket::open(http_port);
        sock.send_json(&Auth {
            credential: None,
            register: Some(Registration { name: "Claude".into(), public: keys.public() }),
        });
        let Wire::Authenticated { .. } = sock.read_json() else { panic!("authenticated") };
        let challenge = ObjectId::random();
        let pair = Wire::Pair {
            challenge,
            hash: mesimon_team::hex::encode(&invite.secret_hash()),
            public: keys.public(),
            proof: mesimon_team::hex::encode(&invite.proof(&keys.public())),
        };
        // The code reaches the relay with the Mac's next `host` frame.
        let deadline = Instant::now() + LONG;
        let welcome = loop {
            sock.send_json(&pair);
            match sock.read_json() {
                Wire::Welcome { welcome, .. } => break *welcome,
                Wire::Error { code } if code == "offline" => {
                    assert!(Instant::now() < deadline, "no computer took the code");
                    std::thread::sleep(Duration::from_millis(200));
                }
                other => panic!("pairing: {}", serde_json::to_string(&other).unwrap()),
            }
        };
        assert!(invite.names_owner(&welcome.host), "the Mac the code names");
        assert_eq!(welcome.connection, challenge);
        let (channel, ready) = Channel::client(&welcome, &keys).unwrap();
        assert_eq!(ready["reply"]["kind"], "ready", "{ready}");
        Self {
            incarnation: ready["reply"]["incarnation"].as_str().unwrap().into(),
            stage: ready["reply"]["stage"].as_str().unwrap().into(),
            board: welcome.board.to_hex(),
            grant: welcome.grant.to_hex(),
            keys,
            sock,
            channel,
            next: 1,
        }
    }

    /// The next sealed answer the Mac sends, whatever it answers.
    fn heard(&mut self) -> serde_json::Value {
        loop {
            let Wire::Packet { record, .. } = self.sock.read_json() else { continue };
            return self.channel.open(&record).unwrap();
        }
    }

    /// Seal `body` under a fresh id and wait for the answer to it.
    fn send(&mut self, body: impl FnOnce(&str, u64) -> serde_json::Value) -> serde_json::Value {
        let id = self.next;
        self.next += 1;
        let record = self.channel.seal(&self.keys, body(&self.incarnation, id)).unwrap();
        self.sock.send_json(&Wire::Packet { peer: String::new(), record });
        loop {
            let answer = self.heard();
            if answer["id"] == id {
                return answer["reply"].clone();
            }
        }
    }

    fn ask(&mut self, ask: wire::Request) -> wire::Reply {
        let reply = self.send(|incarnation, id| {
            serde_json::to_value(wire::Command { incarnation: incarnation.into(), id, ask })
                .unwrap()
        });
        serde_json::from_value(reply).unwrap()
    }
}

#[test]
fn an_assistant_pairs_in_two_halves_reads_and_is_revoked_e2e() {
    if !require_tmux() {
        return;
    }
    let rig = Rig::new("assistant");
    let http_port = rig.relay.http_port;
    let repo = repository(&rig.dir().join("studio"), "first");
    let mut mac = rig.mac("Studio", repo);
    enable(&mut mac);
    let Response::Created { .. } = mac.client.request(Command::CreateTicket {
        column: "TODO".into(),
        title: "Fix the parser".into(),
        workspace: None,
        tier: None,
    }) else {
        panic!("a ticket")
    };

    // The local socket takes no assistant's word for itself.
    let forged = Principal::Assistant {
        assistant: "x".into(),
        grant: "y".into(),
        name: "Claude".into(),
        notes: true,
        starts: true,
    };
    for command in [
        Command::Snapshot,
        Command::Mesophon { action: LocalAction::AssistantPair { switches: Switches::default() } },
    ] {
        let answer = mac.client.send(forged.clone(), command);
        assert!(
            matches!(&answer, Response::Err { message }
                if message == "remote identities cannot be claimed by a local client"),
            "{answer:?}"
        );
    }
    assert!(local(&mut mac, LocalAction::Status).assistant_code.is_none());

    // The first half: the code pairs, and the assistant waits.
    let info = local(&mut mac, LocalAction::AssistantPair { switches: Switches::default() });
    let code = info.assistant_code.expect("a code");
    let mut claude = Assistant::pair(&code, http_port);
    assert_eq!(claude.stage, "waiting");
    let info = local(&mut mac, LocalAction::Status);
    assert!(info.assistant_code.is_none(), "one use");
    assert_eq!(info.assistants.len(), 1);
    assert_eq!(
        (info.assistants[0].name.as_str(), info.assistants[0].stage),
        ("Claude", Stage::Waiting)
    );
    assert!(info.devices.is_empty(), "it is no phone");
    let refused = claude.ask(wire::Request::Board {});
    assert!(
        matches!(refused, wire::Reply::Refused { reason: Refusal::Waiting, .. }),
        "{refused:?}"
    );

    // The second half: its three words, typed at the Mac.
    let wire::Reply::Confirm { words, .. } = claude.ask(wire::Request::Confirm {}) else {
        panic!("its words")
    };
    let wrong = mac.client.request(Command::Mesophon {
        action: LocalAction::AssistantConfirm {
            grant: claude.grant.clone(),
            words: "a b c".into(),
        },
    });
    assert!(matches!(wrong, Response::Err { .. }), "{wrong:?}");
    let info = local(
        &mut mac,
        LocalAction::AssistantConfirm { grant: claude.grant.clone(), words: words.join(" ") },
    );
    assert_eq!(info.assistants[0].stage, Stage::Active);
    assert_eq!(claude.heard()["reply"]["kind"], "connected", "the waiting connection hears it");

    // It reads the board in its own answer: the listed fields and no more.
    let wire::Reply::Board { tickets, .. } = claude.ask(wire::Request::Board {}) else {
        panic!("a board")
    };
    assert_eq!(tickets.len(), 1);
    assert_eq!((tickets[0].title.as_str(), tickets[0].column.as_str()), ("Fix the parser", "TODO"));
    assert!(tickets[0].latest.is_none(), "its notes switch is off");
    let key = tickets[0].key.clone();
    let note = claude.ask(wire::Request::Note { ticket: key, note: "x".into() });
    assert!(matches!(note, wire::Reply::Refused { reason: Refusal::SwitchOff, .. }), "{note:?}");

    // A phone's request on its connection is refused, whichever way it is dressed.
    for sample in wire::phone_request_samples() {
        let reply = claude.send(|incarnation, id| {
            serde_json::json!({"incarnation": incarnation, "id": id, "request": sample})
        });
        assert_eq!(
            (&reply["kind"], &reply["reason"]),
            (&"refused".into(), &"invalid".into()),
            "{sample}"
        );
    }
    let board = board_of(mac.client.request(Command::Snapshot));
    assert_eq!(board.tickets.len(), 1, "nothing a phone could ask was done");

    // A phone paired beside it is a phone, and the assistant still its own.
    let mut phone = Phone::new();
    let mut link = phone.pair(&mut mac, http_port);
    let api::Reply::Board { tickets, .. } = link.call(&phone.keys, api::Request::Snapshot) else {
        panic!("the phone's board")
    };
    assert_eq!(tickets.len(), 1);
    let info = local(&mut mac, LocalAction::Status);
    assert_eq!((info.devices.len(), info.assistants.len()), (1, 1));
    assert_ne!(info.devices[0].grant, claude.grant);
    let me = claude.keys.id().to_hex();
    let relay_board = claude.board.clone();
    let listed = |rig: &Rig, device: &str| {
        control(rig)[&relay_board]["devices"]
            .as_array()
            .is_some_and(|d| d.iter().any(|x| x == device))
    };
    assert!(listed(&rig, &me) && listed(&rig, &phone.keys.id().to_hex()));

    // Revoked: refused from that moment, and gone from the relay's list
    // while the phone stays.
    let info = local(&mut mac, LocalAction::AssistantRevoke { grant: claude.grant.clone() });
    assert!(info.assistants.is_empty());
    assert_eq!(claude.heard()["reply"]["kind"], "revoked");
    wait_until(LONG, "the relay drops the assistant's device", || !listed(&rig, &me));
    assert!(listed(&rig, &phone.keys.id().to_hex()), "the phone is untouched");
    let api::Reply::Board { .. } = link.call(&phone.keys, api::Request::Snapshot) else {
        panic!("the phone still reads")
    };
}
