//! An assistant on one Mac (T-2047), through the real `mesimon daemon` and
//! the relay: a local client that says it is an assistant is refused; the
//! code pairs and leaves it waiting; the three words, typed at the Mac, turn
//! it on; it reads the board in its own answers and a phone's request on its
//! connection is refused; a phone paired beside it is in no way it; and a
//! revoke refuses it at once and takes it off the relay's list. And what it
//! files and starts (T-2050) happens once across a daemon restart, under its
//! name, with the owner's two holds in the ticket's file.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::mesophon_multihost_e2e::{control, enable, Phone};
use super::team_rig::*;
use crate::common::*;
use mesimon_core::assistant::{self as wire, Refusal, Stage, Switches};
use mesimon_core::command::{Command, Response};
use mesimon_core::mesophon::{self as api, Info, LocalAction};
use mesimon_core::principal::Principal;
use mesimon_team::control::{Auth, Channel, Registration, Wire};
use mesimon_team::crypto::{BoardId, DeviceKeys, ObjectId};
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
    /// What a later connection needs: the relay's credential and the Mac.
    credential: Option<mesimon_team::wire::Credential>,
    host: mesimon_team::crypto::DevicePublic,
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
        let Wire::Authenticated { credential, .. } = sock.read_json() else {
            panic!("authenticated")
        };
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
            host: welcome.host.clone(),
            credential,
            keys,
            sock,
            channel,
            next: 1,
        }
    }

    /// A new connection under the grant it already holds, no code.
    fn reconnect(&mut self, http_port: u16) {
        let board = BoardId::parse(&self.board).unwrap();
        let deadline = Instant::now() + LONG;
        let (sock, welcome, challenge) = loop {
            let mut sock = WsSocket::open(http_port);
            sock.send_json(&Auth { credential: self.credential.clone(), register: None });
            let Wire::Authenticated { .. } = sock.read_json() else { panic!("authenticated") };
            let challenge = ObjectId::random();
            sock.send_json(&Wire::Connect {
                challenge,
                host: self.host.id(),
                board,
                public: self.keys.public(),
            });
            match sock.read_json() {
                Wire::Welcome { welcome, .. } => break (sock, *welcome, challenge),
                Wire::Error { code } if code == "offline" => {
                    assert!(Instant::now() < deadline, "the Mac never came back");
                    std::thread::sleep(Duration::from_millis(200));
                }
                other => panic!("connecting: {}", serde_json::to_string(&other).unwrap()),
            }
        };
        assert_eq!(welcome.connection, challenge);
        assert_eq!(welcome.grant.to_hex(), self.grant, "the grant it held");
        let (channel, ready) = Channel::client(&welcome, &self.keys).unwrap();
        assert_eq!(ready["reply"]["kind"], "ready", "{ready}");
        self.incarnation = ready["reply"]["incarnation"].as_str().unwrap().into();
        self.next = ready["reply"]["next"].as_u64().unwrap_or(1);
        (self.sock, self.channel) = (sock, channel);
    }

    fn op(&mut self, ask: wire::Request) -> wire::Operation {
        match self.ask(ask) {
            wire::Reply::Operation(op) => op,
            other => panic!("not an operation: {other:?}"),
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

/// What an assistant files and starts happens once (T-2050), through the
/// real daemon: a filing lands under its name with the start hold; its own
/// start launches the ticket's agent under its name and leaves the owner's
/// merge hold in the ticket's file; a ticket written while the Mac was away
/// is filed once when the Mac returns; and after the restart every operation
/// answers as it did, the same request files nothing twice, and the
/// person's `t` returns the merge.
#[test]
fn a_filing_and_a_start_happen_once_across_a_daemon_restart_e2e() {
    if !require_tmux() {
        return;
    }
    let rig = Rig::new("assistant-ops");
    let http_port = rig.relay.http_port;
    let repo = repository(&rig.dir().join("studio"), "first");
    let mut mac = rig.mac("Studio", repo);
    enable(&mut mac);
    let switches = Switches { starts: true, ..Switches::default() };
    let code = local(&mut mac, LocalAction::AssistantPair { switches }).assistant_code.unwrap();
    let mut claude = Assistant::pair(&code, http_port);
    let wire::Reply::Confirm { words, .. } = claude.ask(wire::Request::Confirm {}) else {
        panic!("its words")
    };
    local(
        &mut mac,
        LocalAction::AssistantConfirm { grant: claude.grant.clone(), words: words.join(" ") },
    );
    assert_eq!(claude.heard()["reply"]["kind"], "connected");

    let file = |operation: uuid::Uuid, title: &str| wire::Request::File {
        operation,
        title: title.into(),
        description: "It drops the last line.".into(),
        column: None,
        tags: Vec::new(),
    };
    let titled = |mac: &mut Mac, title: &str| -> Vec<mesimon_core::board::Ticket> {
        let board = board_of(mac.client.request(Command::Snapshot));
        board.tickets.into_iter().filter(|t| t.title == title).collect()
    };

    // Filed: once, quietly, as Claude's, waiting for its owner.
    let filing = uuid::Uuid::new_v4();
    let filed = claude.op(file(filing, "Fix the parser"));
    assert_eq!((filed.status, filed.existing), (wire::OpStatus::Applied, false), "{filed:?}");
    let key = filed.ticket.clone().expect("its key");
    let t = titled(&mut mac, "Fix the parser").pop().expect("the ticket");
    assert_eq!(t.short_key, key);
    assert_eq!(
        (t.assistant.filed_name.as_str(), t.assistant.start_hold, t.assistant.merge_hold),
        ("Claude", true, false)
    );
    let board = board_of(mac.client.request(Command::Snapshot));
    assert!(board.sessions.iter().all(|s| s.ticket != t.id), "a filing starts nothing");

    // Started by the assistant, on the ticket's own worktree: the agent is
    // Claude's by name, and the merge is the owner's before it launches.
    let shared =
        claude.op(wire::Request::Start { operation: uuid::Uuid::new_v4(), ticket: key.clone() });
    assert_eq!(
        (shared.status, shared.reason),
        (wire::OpStatus::Refused, Some(Refusal::Seat)),
        "the shared checkout is refused: {shared:?}"
    );
    let set = mac.client.request(Command::SetWorkspace {
        id: t.id,
        workspace: Some(mesimon_core::board::WorkspaceStrategy::Worktree),
    });
    assert!(!matches!(set, Response::Err { .. }), "{set:?}");
    let starting = uuid::Uuid::new_v4();
    let begun = claude.op(wire::Request::Start { operation: starting, ticket: key.clone() });
    assert!(matches!(begun.status, wire::OpStatus::Queued | wire::OpStatus::Applied), "{begun:?}");
    let held = titled(&mut mac, "Fix the parser").pop().unwrap();
    assert!(held.assistant.merge_hold, "held before the launch");
    wait_until(LONG, "the assistant's start launches", || {
        claude.op(wire::Request::Status { operation: starting }).status == wire::OpStatus::Applied
    });
    let board = board_of(mac.client.request(Command::Snapshot));
    let session = board.sessions.iter().find(|s| s.ticket == t.id).expect("its agent");
    assert_eq!(session.assistant.as_ref().map(|a| a.name.as_str()), Some("Claude"));
    assert_eq!(session.assistant.as_ref().and_then(|a| a.operation), Some(starting));
    let again = claude.op(wire::Request::Start { operation: starting, ticket: key.clone() });
    assert_eq!(again.status, wire::OpStatus::Applied, "the same start is that start");
    assert_eq!(
        board_of(mac.client.request(Command::Snapshot))
            .sessions
            .iter()
            .filter(|s| s.ticket == t.id)
            .count(),
        1
    );

    // The Mac stops. A ticket written meanwhile waits at the relay; a start
    // has nowhere to wait.
    let relay_board = claude.board.clone();
    let mac = rig.stop(mac);
    wait_until(LONG, "the relay sees the Mac away", || {
        control(&rig)[&relay_board]["online"] == serde_json::Value::Bool(false)
    });
    let away = uuid::Uuid::new_v4();
    let letter = serde_json::json!({"letter": "assistant", "ask": {"ask": "file",
        "operation": away, "title": "Written while away",
        "description": "It drops the last line."}});
    let board_id = BoardId::parse(&claude.board).unwrap();
    let grant = BoardId::parse(&claude.grant).unwrap();
    let envelope =
        mesimon_team::control::seal_mail(board_id, grant, &claude.keys, &claude.host, letter)
            .unwrap();
    let id = envelope.id;
    claude.sock.send_json(&Wire::Deposit { board: board_id, envelope: Box::new(envelope) });
    loop {
        match claude.sock.read_json() {
            Wire::Deposited { id: kept } if kept == id => break,
            Wire::Refused { code, .. } => panic!("the letter was refused: {code}"),
            _ => {}
        }
    }

    // The Mac returns: the letter is filed once, and every operation
    // answers as it did before the restart.
    let mut mac = rig.start(mac.name, mac.home.clone(), mac.repo.clone());
    enable(&mut mac);
    wait_until(LONG, "the waiting ticket is filed", || {
        titled(&mut mac, "Written while away").len() == 1
    });
    claude.reconnect(http_port);
    let landed = claude.op(wire::Request::Status { operation: away });
    assert_eq!(landed.status, wire::OpStatus::Applied, "{landed:?}");
    let late = titled(&mut mac, "Written while away").pop().unwrap();
    assert_eq!(landed.ticket.as_deref(), Some(late.short_key.as_str()));
    assert!(late.assistant.start_hold && late.assistant.filed_name == "Claude");
    assert_eq!(claude.op(file(away, "Written while away")), landed, "the same request, live");
    assert_eq!(claude.op(file(filing, "Fix the parser")), filed, "the first filing's answer");
    let other = claude.op(file(filing, "Another title"));
    assert_eq!(
        (other.status, other.reason),
        (wire::OpStatus::Refused, Some(Refusal::Conflict)),
        "{other:?}"
    );
    let same = claude.op(file(uuid::Uuid::new_v4(), "Fix the parser"));
    assert!(same.existing && same.ticket.as_deref() == Some(key.as_str()), "{same:?}");
    assert_eq!(titled(&mut mac, "Fix the parser").len(), 1);
    assert_eq!(titled(&mut mac, "Written while away").len(), 1);
    assert_eq!(titled(&mut mac, "Another title").len(), 0);
    let started = claude.op(wire::Request::Status { operation: starting });
    assert_eq!(started.status, wire::OpStatus::Applied, "{started:?}");
    let unknown = claude.op(wire::Request::Status { operation: uuid::Uuid::new_v4() });
    assert_eq!(unknown.status, wire::OpStatus::Unknown);

    // Both holds were read back from the ticket's file, and the person's
    // `t` is what returns the merge.
    let kept = titled(&mut mac, "Fix the parser").pop().unwrap();
    assert!(kept.assistant.merge_hold && kept.assistant.start_hold);
    assert_eq!(kept.assistant.started_name, "Claude");
    ok(mac.client.request(Command::SetManualMerge { id: kept.id, on: false }));
    let freed = titled(&mut mac, "Fix the parser").pop().unwrap();
    assert!(!freed.assistant.merge_hold && !freed.manual_merge);
    assert_eq!(freed.assistant.started_name, "Claude", "it is still Claude's start");
}
