//! An assistant on one Mac (T-2047), through the real `mesimon daemon` and
//! the relay: a local client that says it is an assistant is refused; the
//! code pairs and leaves it waiting; the three words, typed at the Mac, turn
//! it on; it reads the board in its own answers and a phone's request on its
//! connection is refused; a phone paired beside it is in no way it; and a
//! revoke refuses it at once and takes it off the relay's list. And what it
//! files and starts (T-2050) happens once across a daemon restart, under its
//! name, with the owner's two holds in the ticket's file. And its words to
//! the crown (T-2062): refused until the Mac's switch is on, then in the
//! crown's pane under its name, and the crown's one answer read back. And
//! the crown's raised hands (T-2066): read and answered only behind their
//! own switch, the answer in the crown's pane under the assistant's name,
//! and named again where the crown reads its own ticket. And one more board
//! of the same Mac (T-2072): offered there from the first board's files,
//! turned on with one press, its key sealed to the assistant's first device
//! alone, and each board disconnected on its own.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::mesophon_multihost_e2e::{control, enable, Phone};
use super::team_rig::*;
use crate::common::*;
use mesimon_core::assistant::{self as wire, Refusal, Stage, Switches};
use mesimon_core::board::SessionState;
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
            host: welcome.host,
            credential,
            keys,
            sock,
            channel,
            next: 1,
        }
    }

    /// The assistant on one more board of its Mac (T-2072): the key the
    /// Mac sealed to the device it holds on its first board, registered as
    /// a relay device and connected under the grant the Mac made for it.
    fn attached(
        key: mesimon_team::control::AttachKey,
        host: mesimon_team::crypto::DevicePublic,
        http_port: u16,
    ) -> Self {
        let keys = DeviceKeys::from_seed(key.seed);
        let deadline = Instant::now() + LONG;
        let mut sock = WsSocket::open(http_port);
        sock.send_json(&Auth {
            credential: None,
            register: Some(Registration { name: "Claude".into(), public: keys.public() }),
        });
        let Wire::Authenticated { credential, .. } = sock.read_json() else {
            panic!("authenticated")
        };
        let challenge = ObjectId::random();
        // Welcomed once the Mac's list with this device reached the relay.
        let welcome = loop {
            sock.send_json(&Wire::Connect {
                challenge,
                host: host.id(),
                board: key.board,
                public: keys.public(),
            });
            match sock.read_json() {
                Wire::Welcome { welcome, .. } => break *welcome,
                Wire::Error { code } if code == "offline" || code == "denied" => {
                    assert!(Instant::now() < deadline, "its new board never took it: {code}");
                    std::thread::sleep(Duration::from_millis(200));
                }
                other => panic!("connecting: {}", serde_json::to_string(&other).unwrap()),
            }
        };
        assert_eq!(welcome.host, host, "the Mac it already knew");
        assert_eq!(welcome.grant, key.grant, "the grant the Mac made for this board");
        let (channel, ready) = Channel::client(&welcome, &keys).unwrap();
        assert_eq!(ready["reply"]["kind"], "ready", "{ready}");
        Self {
            incarnation: ready["reply"]["incarnation"].as_str().unwrap().into(),
            stage: ready["reply"]["stage"].as_str().unwrap().into(),
            board: welcome.board.to_hex(),
            grant: welcome.grant.to_hex(),
            host: welcome.host,
            credential,
            keys,
            sock,
            channel,
            next: ready["reply"]["next"].as_u64().unwrap_or(1),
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
        crown: true,
        hands: true,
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
/// real daemon: a filing lands under its name; its own start
/// launches the ticket's agent under its name and leaves that name in the
/// ticket's file; a ticket written while the Mac was away
/// is filed once when the Mac returns; and after the restart every operation
/// answers as it did, the same request files nothing twice, and the
/// ticket still says who filed it and who started it.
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

    // Filed: once, quietly, as Claude's.
    let filing = uuid::Uuid::new_v4();
    let filed = claude.op(file(filing, "Fix the parser"));
    assert_eq!((filed.status, filed.existing), (wire::OpStatus::Applied, false), "{filed:?}");
    let key = filed.ticket.clone().expect("its key");
    let t = titled(&mut mac, "Fix the parser").pop().expect("the ticket");
    assert_eq!(t.short_key, key);
    assert_eq!(
        (t.assistant.filed_name.as_str(), t.assistant.started_name.as_str()),
        ("Claude", "")
    );
    let board = board_of(mac.client.request(Command::Snapshot));
    assert!(board.sessions.iter().all(|s| s.ticket != t.id), "a filing starts nothing");

    // Started by the assistant, on the ticket's own worktree: the agent is
    // Claude's by name, and the ticket says so before it launches.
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
    let named = titled(&mut mac, "Fix the parser").pop().unwrap();
    assert_eq!(named.assistant.started_name, "Claude", "named before the launch");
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
    assert_eq!(late.assistant.filed_name, "Claude");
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

    // Both names were read back from the ticket's file, and nothing holds
    // the ticket off the train.
    let kept = titled(&mut mac, "Fix the parser").pop().unwrap();
    assert_eq!(kept.assistant.filed_name, "Claude");
    assert_eq!(kept.assistant.started_name, "Claude");
    assert!(!kept.manual_merge);
}

/// An agent that keeps every line typed to it, beside itself.
const RECORDING: &str = "#!/bin/sh\nstty -icanon 2>/dev/null\ncat | while IFS= read -r line; do \
                         printf '%s\\n' \"$line\" >> \"$(dirname \"$0\")/got.txt\"; done\n";

#[test]
fn an_assistants_words_reach_the_crown_and_its_answer_comes_back_e2e() {
    if !require_tmux() {
        return;
    }
    let rig = Rig::new("assistant-crown");
    let http_port = rig.relay.http_port;
    let stub = rig.dir().join("crown-agent.sh");
    std::fs::write(&stub, RECORDING).unwrap();
    std::fs::set_permissions(&stub, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    rig.fixture.set_env("MESIMON_CLAUDE_BIN", &stub);
    let got = stub.with_file_name("got.txt");
    let repo = repository(&rig.dir().join("studio"), "first");
    let mut mac = rig.mac("Studio", repo);
    enable(&mut mac);
    let hooks = rig.paths(&mac.home, &mac.repo).hook_sock();

    // The board's crown: an agent on a crowned ticket, one turn behind it.
    let crown = mac.client.create_ticket("Coordinate");
    let agent = mac.client.spawn_claude(crown);
    assert!(matches!(mac.client.request(Command::CrownTicket { id: crown }), Response::Ok));
    hook_send(&hooks, &agent.to_string(), "UserPromptSubmit", r#"{"prompt":"go"}"#);
    mac.client.await_state(agent, "running", |s| *s == SessionState::Running);
    hook_send(&hooks, &agent.to_string(), "Stop", r#"{"stop_hook_active":false}"#);
    mac.client.await_state(agent, "idle", |s| matches!(s, SessionState::Idle { .. }));

    // Connected with every switch the pairing dialog starts on: no crown.
    let code = local(&mut mac, LocalAction::AssistantPair { switches: Switches::default() })
        .assistant_code
        .unwrap();
    let mut claude = Assistant::pair(&code, http_port);
    let wire::Reply::Confirm { words, .. } = claude.ask(wire::Request::Confirm {}) else {
        panic!("its words")
    };
    local(
        &mut mac,
        LocalAction::AssistantConfirm { grant: claude.grant.clone(), words: words.join(" ") },
    );
    assert_eq!(claude.heard()["reply"]["kind"], "connected");
    let probe = "mesimon-probe-2062 what is blocked";
    let asking = uuid::Uuid::new_v4();
    let ask = |operation| wire::Request::AskCrown {
        operation,
        text: probe.into(),
        kind: wire::MessageKind::Question,
    };
    let refused = claude.ask(ask(asking));
    assert!(
        matches!(refused, wire::Reply::Refused { reason: Refusal::SwitchOff, .. }),
        "off until the person turns it on: {refused:?}"
    );
    assert!(!std::fs::read_to_string(&got).unwrap_or_default().contains("mesimon-probe-2062"));

    // The person turns it on at the Mac: the words go into the crown's
    // pane through the board's template, under the assistant's name.
    let on = local(
        &mut mac,
        LocalAction::AssistantSwitch {
            grant: claude.grant.clone(),
            switch: wire::Switch::Crown,
            on: true,
        },
    );
    assert!(on.assistants.iter().any(|a| a.grant == claude.grant && a.switches.crown), "{on:?}");
    let taken = claude.op(ask(asking));
    assert_eq!(
        (taken.status, taken.asked),
        (wire::OpStatus::Queued, Some(wire::Asked::AskCrown)),
        "{taken:?}"
    );
    wait_until(LONG, "the words to land in the crown's pane", || {
        std::fs::read_to_string(&got).unwrap_or_default().contains(probe)
    });
    let text = std::fs::read_to_string(&got).unwrap();
    let line = text.lines().find(|l| l.contains(probe)).unwrap().to_string();
    assert!(
        line.contains("Claude, an assistant the person connected to this board, asks:"),
        "the template names the assistant: {line}"
    );
    let handle = line
        .split("answer_assistant reply=")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .unwrap_or_else(|| panic!("the handle: {line}"))
        .to_string();

    // Handed over is not delivered: the crown's own report of the words is.
    let body = serde_json::json!({ "prompt": line }).to_string();
    hook_send(&hooks, &agent.to_string(), "UserPromptSubmit", &body);
    wait_until(LONG, "the crown's report of the words", || {
        claude.op(wire::Request::Status { operation: asking }).status == wire::OpStatus::Delivered
    });
    // The crown reads the handle on its own ticket, and no words.
    match mac
        .client
        .send(Principal::Agent { session: agent }, Command::AgentGetTicket { full: true })
    {
        Response::CrownRules { inner, .. } => match *inner {
            Response::AgentTicket { ticket } => {
                assert_eq!(ticket.assistant_asks.len(), 1, "{:?}", ticket.assistant_asks);
                assert_eq!(ticket.assistant_asks[0].reply, handle);
                assert_eq!(ticket.assistant_asks[0].assistant, "Claude");
            }
            other => panic!("the crown's read: {other:?}"),
        },
        Response::AgentTicket { ticket } => {
            assert_eq!(ticket.assistant_asks.len(), 1, "{:?}", ticket.assistant_asks);
            assert_eq!(ticket.assistant_asks[0].reply, handle);
        }
        other => panic!("the crown's read: {other:?}"),
    }

    // Only the crown answers, once, and the assistant reads it as often
    // as it asks.
    let answer = |mac: &mut Mac, session: uuid::Uuid, text: &str| {
        mac.client.send(
            Principal::Agent { session },
            Command::AgentAnswerAssistant { reply: handle.clone(), text: text.into() },
        )
    };
    let worker = mac.client.create_ticket("A worker");
    let other = mac.client.spawn_claude(worker);
    let stranger = answer(&mut mac, other, "not the crown");
    assert!(matches!(stranger, Response::Err { .. }), "a worker answers nothing: {stranger:?}");
    let said = answer(&mut mac, agent, "T-4 waits on a review.");
    let said = match said {
        Response::CrownRules { inner, .. } => *inner,
        other => other,
    };
    assert!(
        matches!(&said, Response::AgentAnsweredAssistant { assistant, .. } if assistant == "Claude"),
        "{said:?}"
    );
    for _ in 0..2 {
        let read = claude.op(wire::Request::Status { operation: asking });
        assert_eq!(read.status, wire::OpStatus::Answered, "{read:?}");
        assert_eq!(read.answer.as_deref(), Some("T-4 waits on a review."));
    }
    let twice = answer(&mut mac, agent, "changed");
    let twice = match twice {
        Response::CrownRules { inner, .. } => *inner,
        other => other,
    };
    assert!(matches!(twice, Response::Err { .. }), "one answer: {twice:?}");
    // The same request again is that request: nothing more is typed.
    let again = claude.op(ask(asking));
    assert_eq!(again.status, wire::OpStatus::Answered);
    assert_eq!(
        std::fs::read_to_string(&got).unwrap().matches(probe).count(),
        1,
        "the words went in once"
    );

    // The feed names the road and holds none of the words.
    let feed_file = rig.paths(&mac.home, &mac.repo).state_dir.join("activity.jsonl");
    let feed = || std::fs::read_to_string(&feed_file).unwrap_or_default();
    wait_until(LONG, "the feed to name the ask and its answer", || {
        let feed = feed();
        feed.contains("\"assistant_ask_sent\"") && feed.contains("\"answer_assistant\"")
    });
    let feed = feed();
    assert!(!feed.contains("mesimon-probe-2062") && !feed.contains("waits on a review"), "{feed}");

    // Off again: the answer is gone from the Mac, and no read says more.
    local(
        &mut mac,
        LocalAction::AssistantSwitch {
            grant: claude.grant.clone(),
            switch: wire::Switch::Crown,
            on: false,
        },
    );
    for request in [wire::Request::Status { operation: asking }, ask(asking)] {
        let gated = claude.ask(request);
        assert!(
            matches!(gated, wire::Reply::Refused { reason: Refusal::SwitchOff, .. }),
            "{gated:?}"
        );
    }
    let ledger = std::fs::read_to_string(
        rig.paths(&mac.home, &mac.repo).state_dir.join("assistant-ops.json"),
    )
    .unwrap_or_default();
    assert!(!ledger.contains("waits on a review"), "the answer left the file: {ledger}");
}

/// A recording agent whose box reads as Claude Code's empty composer (the
/// crown e2e's stub): the crown's wake is pasted into a box read empty and
/// into no other.
const PAINTED_BOX: &str =
    "#!/bin/sh\nstty -icanon 2>/dev/null\npaint() { printf '\\033[2J\\033[999;1H\\033[3A\
     ────────────────────\\n❯ \\n────────────────────\\n  ? for shortcuts\
     \\033[999;1H\\033[2A\\033[3G'; }\npaint\ncat | while IFS= read -r line; do \
     printf '%s\\n' \"$line\" >> \"$(dirname \"$0\")/got.txt\"; paint; done\n";

/// T-2172, on the hooks the board really hears. A message goes into the
/// crown's pane under its kind. A notice rests at `delivered` and is never
/// said back. A question the crown's turn took and left is said back once,
/// in the crown's own wake, by its handle and never its words, when that
/// turn ends; a later turn's end says nothing more.
#[test]
fn an_unanswered_question_is_said_back_once_and_a_notice_never_e2e() {
    if !require_tmux() {
        return;
    }
    let rig = Rig::new("assistant-remind");
    let http_port = rig.relay.http_port;
    let stub = rig.dir().join("crown-agent.sh");
    std::fs::write(&stub, PAINTED_BOX).unwrap();
    std::fs::set_permissions(&stub, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    rig.fixture.set_env("MESIMON_CLAUDE_BIN", &stub);
    rig.fixture.set_env("MESIMON_CLAUDE_ROAD", "hooks");
    let got = stub.with_file_name("got.txt");
    let repo = repository(&rig.dir().join("studio"), "first");
    let mut mac = rig.mac("Studio", repo);
    enable(&mut mac);
    let hooks = rig.paths(&mac.home, &mac.repo).hook_sock();

    let crown = mac.client.create_ticket("Coordinate");
    let agent = mac.client.spawn_claude(crown);
    assert!(matches!(mac.client.request(Command::CrownTicket { id: crown }), Response::Ok));
    let turn_ends = |mac: &mut Mac| {
        mac.client.await_state(agent, "running", |s| *s == SessionState::Running);
        hook_send(&hooks, &agent.to_string(), "Stop", r#"{"stop_hook_active":false}"#);
        mac.client.await_state(agent, "idle", |s| matches!(s, SessionState::Idle { .. }));
    };
    hook_send(&hooks, &agent.to_string(), "UserPromptSubmit", r#"{"prompt":"go"}"#);
    turn_ends(&mut mac);

    let switches = Switches { crown: true, ..Switches::default() };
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

    let typed = || std::fs::read_to_string(&got).unwrap_or_default();
    // One message: sent, typed into the crown's pane, and reported by the
    // crown as its prompt. The line it was typed as.
    let send = |claude: &mut Assistant, kind: wire::MessageKind, text: &str| {
        let operation = uuid::Uuid::new_v4();
        let taken = claude.op(wire::Request::AskCrown { operation, text: text.into(), kind });
        assert_eq!(taken.status, wire::OpStatus::Queued, "{taken:?}");
        wait_until(LONG, "the words to land in the crown's pane", || typed().contains(text));
        let line = typed().lines().find(|l| l.contains(text)).unwrap().to_string();
        let body = serde_json::json!({ "prompt": line }).to_string();
        hook_send(&hooks, &agent.to_string(), "UserPromptSubmit", &body);
        wait_until(LONG, "the crown's report of the words", || {
            claude.op(wire::Request::Status { operation }).status == wire::OpStatus::Delivered
        });
        (operation, line)
    };

    // A notice: finished once the crown's session has it.
    let (notice, line) =
        send(&mut claude, wire::MessageKind::Notice, "mesimon-probe-2172 the release is out");
    assert!(line.contains("[notice ∙ no answer is owed] Claude, an assistant"), "{line}");
    let read = claude.op(wire::Request::Status { operation: notice });
    assert_eq!(read.message_kind, Some(wire::MessageKind::Notice), "{read:?}");
    assert!(read.message.contains("no answer is owed"), "{read:?}");
    turn_ends(&mut mac);

    // A question: the turn that took it ends with no answer.
    let probe = "mesimon-probe-2172 is T-4 blocked";
    let (question, line) = send(&mut claude, wire::MessageKind::Question, probe);
    assert!(line.contains("[question ∙ its assistant waits for an answer] Claude, an"), "{line}");
    let handle = line
        .split("answer_assistant reply=")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .unwrap_or_else(|| panic!("the handle: {line}"))
        .to_string();
    turn_ends(&mut mac);
    let reminder = format!("has not answered Claude's question {handle} from");
    wait_until(LONG, "the reminder to land in the crown's pane", || typed().contains(&reminder));
    let wake = typed().lines().find(|l| l.contains(&reminder)).unwrap().to_string();
    assert!(wake.contains("said once") && wake.contains("get_ticket key="), "{wake}");
    assert!(!wake.contains("T-4 blocked") && !wake.contains("the release"), "no words: {wake}");
    assert_eq!(wake.matches("question a").count(), 1, "the question, and not the notice: {wake}");

    // The crown takes the wake, and that turn ends too: nothing more is
    // said. Then it answers, and the assistant reads the answer.
    let body = serde_json::json!({ "prompt": wake }).to_string();
    hook_send(&hooks, &agent.to_string(), "UserPromptSubmit", &body);
    turn_ends(&mut mac);
    let said = as_agent(
        &mut mac,
        agent,
        Command::AgentAnswerAssistant { reply: handle.clone(), text: "No: it merged.".into() },
    );
    assert!(matches!(said, Response::AgentAnsweredAssistant { .. }), "{said:?}");
    let read = claude.op(wire::Request::Status { operation: question });
    assert_eq!(
        (read.status, read.answer.as_deref(), read.message_kind),
        (wire::OpStatus::Answered, Some("No: it merged."), Some(wire::MessageKind::Question)),
        "{read:?}"
    );
    hook_send(&hooks, &agent.to_string(), "UserPromptSubmit", r#"{"prompt":"carry on"}"#);
    turn_ends(&mut mac);
    assert_eq!(typed().matches("has not answered").count(), 1, "said once: {}", typed());
    let read = claude.op(wire::Request::Status { operation: notice });
    assert_eq!(read.status, wire::OpStatus::Delivered, "a notice rests there: {read:?}");

    // The crown's page keeps each step under the message's own id.
    let acts =
        std::fs::read_to_string(rig.paths(&mac.home, &mac.repo).state_dir.join("crown-acts.jsonl"))
            .unwrap_or_default();
    for word in ["assistant_told", "assistant_asked", "assistant_received", "answered_assistant"] {
        assert!(acts.contains(&format!("\"act\":\"{word}\"")), "{word}: {acts}");
    }
    assert!(acts.contains(&format!("\"msg\":\"{handle}\"")), "{acts}");
    assert!(!acts.contains("mesimon-probe-2172"), "never the words: {acts}");
}

/// What an agent's own call answers, out of the crown's rules where they
/// ride along.
fn as_agent(mac: &mut Mac, session: uuid::Uuid, command: Command) -> Response {
    match mac.client.send(Principal::Agent { session }, command) {
        Response::CrownRules { inner, .. } => *inner,
        other => other,
    }
}

/// A typed hand from `session`, as `raise_hand` sends it.
fn raise(mac: &mut Mac, session: uuid::Uuid, reason: &str, ask: serde_json::Value) {
    let edit = serde_json::from_value(
        serde_json::json!({ "operation": uuid::Uuid::new_v4(), "ask": ask }),
    )
    .unwrap();
    let raised =
        as_agent(mac, session, Command::AgentHand { edit, reason: reason.into(), id: None });
    assert!(!matches!(raised, Response::Err { .. }), "raise {reason}: {raised:?}");
}

#[test]
fn an_assistant_reads_and_answers_the_crowns_raised_hand_e2e() {
    if !require_tmux() {
        return;
    }
    let rig = Rig::new("assistant-hands");
    let http_port = rig.relay.http_port;
    let stub = rig.dir().join("crown-agent.sh");
    // An answer goes into an empty box alone, so the stub paints one.
    std::fs::write(&stub, claude_stub(RECORDING)).unwrap();
    std::fs::set_permissions(&stub, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    rig.fixture.set_env("MESIMON_CLAUDE_BIN", &stub);
    let got = stub.with_file_name("got.txt");
    let typed = || std::fs::read_to_string(&got).unwrap_or_default();
    let repo = repository(&rig.dir().join("studio"), "first");
    let mut mac = rig.mac("Studio", repo);
    enable(&mut mac);
    let hooks = rig.paths(&mac.home, &mac.repo).hook_sock();

    // The board's crown, one turn behind it, and a worker beside it. Each
    // raises a hand for the person.
    let crown = mac.client.create_ticket("Coordinate");
    let agent = mac.client.spawn_claude(crown);
    assert!(matches!(mac.client.request(Command::CrownTicket { id: crown }), Response::Ok));
    let turn = |agent: uuid::Uuid, client: &mut TestClient| {
        hook_send(&hooks, &agent.to_string(), "UserPromptSubmit", r#"{"prompt":"go"}"#);
        client.await_state(agent, "running", |s| *s == SessionState::Running);
        hook_send(&hooks, &agent.to_string(), "Stop", r#"{"stop_hook_active":false}"#);
        client.await_state(agent, "idle", |s| matches!(s, SessionState::Idle { .. }));
    };
    turn(agent, &mut mac.client);
    let worker_ticket = mac.client.create_ticket("A worker");
    let worker = mac.client.spawn_claude(worker_ticket);
    turn(worker, &mut mac.client);
    let decision = serde_json::json!({
        "kind": "decision", "why": "The gate is green.", "options": ["Ship", "Hold"],
    });
    raise(&mut mac, agent, "mesimon-probe-2066 ship today?", decision.clone());
    raise(&mut mac, worker, "mesimon-worker-2066 which key?", decision);

    // Connected with the switches the pairing dialog starts on: no hands.
    let code = local(&mut mac, LocalAction::AssistantPair { switches: Switches::default() })
        .assistant_code
        .unwrap();
    let mut claude = Assistant::pair(&code, http_port);
    let wire::Reply::Confirm { words, .. } = claude.ask(wire::Request::Confirm {}) else {
        panic!("its words")
    };
    local(
        &mut mac,
        LocalAction::AssistantConfirm { grant: claude.grant.clone(), words: words.join(" ") },
    );
    assert_eq!(claude.heard()["reply"]["kind"], "connected");
    let refused = claude.ask(wire::Request::CrownHands {});
    assert!(
        matches!(refused, wire::Reply::Refused { reason: Refusal::SwitchOff, .. }),
        "off until the person turns it on: {refused:?}"
    );

    // The person turns it on at the Mac. The crown's hand is read whole;
    // the worker's is nowhere in the answer.
    let on = local(
        &mut mac,
        LocalAction::AssistantSwitch {
            grant: claude.grant.clone(),
            switch: wire::Switch::Hands,
            on: true,
        },
    );
    assert!(on.assistants.iter().any(|a| a.grant == claude.grant && a.switches.hands), "{on:?}");
    let wire::Reply::CrownHands { hands, .. } = claude.ask(wire::Request::CrownHands {}) else {
        panic!("the crown's hands")
    };
    assert_eq!(hands.len(), 1, "the crown's own hands alone: {hands:?}");
    let hand = hands[0].clone();
    assert_eq!(hand.reason, "mesimon-probe-2066 ship today?");
    assert_eq!((hand.kind.as_str(), hand.options.len()), ("decision", 2), "{hand:?}");
    assert_eq!(hand.replies, [wire::HandReply::Answer]);
    assert!(!serde_json::to_string(&hands).unwrap().contains("mesimon-worker-2066"));

    // Its answer goes into the crown's pane as the person's, under its
    // name, and into nobody else's.
    let answering = uuid::Uuid::new_v4();
    let answer = |operation| wire::Request::AnswerHand {
        operation,
        hand: hand.id.clone(),
        revision: hand.revision,
        reply: wire::HandReply::Answer,
        text: "Ship".into(),
        note: Some("mesimon-note-2066 after the gate".into()),
    };
    let taken = claude.op(answer(answering));
    assert_eq!(
        (taken.status, taken.asked),
        (wire::OpStatus::Queued, Some(wire::Asked::AnswerHand)),
        "{taken:?}"
    );
    wait_until(LONG, "the answer to land in the crown's pane", || {
        typed().contains("mesimon-note-2066")
    });
    let text = typed();
    assert!(
        text.contains(
            "Claude, an assistant the person connected to this board, passes on the person's \
             choice:"
        ),
        "the words name the assistant: {text}"
    );
    let words = format!(
        "decision hand {}\n> mesimon-probe-2066 ship today?\n\nClaude, an assistant the person \
         connected to this board, passes on the person's choice:\nShip\nNote: mesimon-note-2066 \
         after the gate",
        hand.id
    );

    // Typed is not delivered: the crown's own report of the words is, and
    // until then its own read of the hand shows no answer.
    let read = |mac: &mut Mac| match as_agent(mac, agent, Command::AgentGetTicket { full: true }) {
        Response::AgentTicket { ticket } => serde_json::to_value(ticket).unwrap(),
        other => panic!("the crown's read: {other:?}"),
    };
    // On the hook set the paste is no receipt. The stand-in mod reports its
    // own submit, so on that road the answer is already delivered here.
    if test_road() == "hooks" {
        let before = read(&mut mac).to_string();
        assert!(!before.contains("via_assistant"), "{before}");
        assert!(!before.contains("mesimon-note-2066"), "{before}");
    }
    // The receipt is the crown's own pane's, as Claude's hook in it sends.
    let body = serde_json::json!({ "prompt": words }).to_string();
    let pane = mac.client.board().session(agent).unwrap().pane_key.clone().expect("its pane");
    hook_send_from_pane(&hooks, &agent.to_string(), "UserPromptSubmit", None, Some(&pane), &body);
    wait_until(LONG, "the crown's report of the answer", || {
        claude.op(wire::Request::Status { operation: answering }).status
            == wire::OpStatus::Delivered
    });
    let after = read(&mut mac);
    let given = &after["resolved_asks"][0]["responses"][0];
    assert_eq!(given["via_assistant"], "Claude", "{after}");
    assert_eq!(given["text"], "Ship", "{after}");
    // The same request again is that answer: nothing more is typed.
    assert_eq!(claude.op(answer(answering)).status, wire::OpStatus::Delivered);
    assert_eq!(typed().matches("mesimon-note-2066").count(), 1, "the answer went in once");

    // The worker's hand takes no answer from it, in an unknown hand's words.
    let worker_hand = {
        let board = mac.client.board();
        let t = board.tickets.iter().find(|t| t.id == worker_ticket).unwrap();
        t.open_hands[0].id.clone()
    };
    let theirs = claude.op(wire::Request::AnswerHand {
        operation: uuid::Uuid::new_v4(),
        hand: worker_hand,
        revision: 1,
        reply: wire::HandReply::Answer,
        text: "Ship".into(),
        note: None,
    });
    assert_eq!(
        (theirs.status, theirs.reason),
        (wire::OpStatus::Refused, Some(Refusal::NotFound)),
        "{theirs:?}"
    );
    let board = mac.client.board();
    let t = board.tickets.iter().find(|t| t.id == worker_ticket).unwrap();
    assert!(t.open_hands[0].responses.is_empty(), "the worker's hand is untouched");

    // A notice is acknowledged where it stands: closed, and nothing typed.
    turn(agent, &mut mac.client);
    raise(
        &mut mac,
        agent,
        "mesimon-probe-2066 the release is out",
        serde_json::json!({ "kind": "notice", "why": "For your records." }),
    );
    let wire::Reply::CrownHands { hands, .. } = claude.ask(wire::Request::CrownHands {}) else {
        panic!("the crown's hands")
    };
    assert_eq!(hands.len(), 1, "{hands:?}");
    assert_eq!(hands[0].replies, [wire::HandReply::Acknowledge]);
    let lines = typed().lines().count();
    let noted = claude.op(wire::Request::AnswerHand {
        operation: uuid::Uuid::new_v4(),
        hand: hands[0].id.clone(),
        revision: hands[0].revision,
        reply: wire::HandReply::Acknowledge,
        text: String::new(),
        note: None,
    });
    assert_eq!(noted.status, wire::OpStatus::Applied, "{noted:?}");
    let board = mac.client.board();
    let t = board.tickets.iter().find(|t| t.id == crown).unwrap();
    assert!(t.open_hands.is_empty(), "the notice is closed: {:?}", t.open_hands);
    assert_eq!(typed().lines().count(), lines, "an acknowledgement types nothing");

    // The feed names the read and the answer and holds none of the words.
    let feed_file = rig.paths(&mac.home, &mac.repo).state_dir.join("activity.jsonl");
    let feed = || std::fs::read_to_string(&feed_file).unwrap_or_default();
    wait_until(LONG, "the feed to name the read and the answer", || {
        let feed = feed();
        ["assistant_hands_read", "assistant_hand_answer", "assistant_hand_acknowledged"]
            .iter()
            .all(|name| feed.contains(&format!("\"{name}\"")))
    });
    assert!(!feed().contains("mesimon-note-2066"), "{}", feed());

    // Off again: no hand is read and none answered.
    local(
        &mut mac,
        LocalAction::AssistantSwitch {
            grant: claude.grant.clone(),
            switch: wire::Switch::Hands,
            on: false,
        },
    );
    for request in [wire::Request::CrownHands {}, answer(uuid::Uuid::new_v4())] {
        let gated = claude.ask(request);
        assert!(
            matches!(gated, wire::Reply::Refused { reason: Refusal::SwitchOff, .. }),
            "{gated:?}"
        );
    }
}

/// One more board of the same Mac (T-2072), through two real daemons under
/// one home and the relay's public frames. The second board reads the first
/// board's own files, offers the assistant by name and board, and one press
/// with the switches chosen there turns it on: no code, no words. The key
/// the Mac made for the second board opens only for the device the
/// assistant holds on the first, and the Mac keeps no secret half of it.
/// Each board is then its own: its switches, its Disconnect, and what the
/// relay is told to forget.
#[test]
fn a_connected_assistant_is_turned_on_for_another_board_of_its_mac_e2e() {
    if !require_tmux() {
        return;
    }
    let rig = Rig::new("assistant-attach");
    let http_port = rig.relay.http_port;
    let mut first = rig.mac("Studio", repository(&rig.dir().join("studio"), "first"));
    enable(&mut first);
    // The same Mac: one home, so one identity, and a second checkout.
    let mut second =
        rig.start("Studio", first.home.clone(), repository(&rig.dir().join("notes"), "first"));
    enable(&mut second);
    let created = second.client.request(Command::CreateTicket {
        column: "TODO".into(),
        title: "Sort the notes".into(),
        workspace: None,
        tier: None,
    });
    assert!(matches!(created, Response::Created { .. }), "{created:?}");
    let pointer = first.home.join(".local/state/mesimon/team/assistants.json");
    assert!(local(&mut second, LocalAction::Status).assistant_offers.is_empty());

    // Waiting on the first board: nothing is listed and nothing offered.
    let code = local(&mut first, LocalAction::AssistantPair { switches: Switches::default() })
        .assistant_code
        .unwrap();
    let mut claude = Assistant::pair(&code, http_port);
    assert!(!pointer.exists(), "a waiting assistant lists no board");
    assert!(local(&mut second, LocalAction::Status).assistant_offers.is_empty());
    let wire::Reply::Confirm { words, .. } = claude.ask(wire::Request::Confirm {}) else {
        panic!("its words")
    };
    local(
        &mut first,
        LocalAction::AssistantConfirm { grant: claude.grant.clone(), words: words.join(" ") },
    );
    assert_eq!(claude.heard()["reply"]["kind"], "connected");

    // Its words typed there: the second board offers it, by name and board.
    let info = local(&mut second, LocalAction::Status);
    assert_eq!(info.assistant_offers.len(), 1, "{info:?}");
    let offer = info.assistant_offers[0].clone();
    assert_eq!((offer.name.as_str(), offer.boards.clone()), ("Claude", vec!["studio".to_string()]));
    assert!(info.assistants.is_empty());
    // And the first board, which holds it, offers itself nothing.
    assert!(local(&mut first, LocalAction::Status).assistant_offers.is_empty());

    // A third board, opened while Remote Control is off there: turned on, it
    // offers the assistant the moment it says its offers are known (T-2071).
    let mut third =
        rig.start("Studio", first.home.clone(), repository(&rig.dir().join("lab"), "first"));
    let off = local(&mut third, LocalAction::Status);
    assert_eq!((off.enabled, off.assistants_nearby), (false, vec!["Claude".to_string()]));
    local(&mut third, LocalAction::Enable);
    let mut known = None;
    wait_until(LONG, "the third board's offers are known", || {
        // A snapshot, as an open page reads it: `Status` reads the files.
        let Response::Board { mesophon, .. } = third.client.request(Command::Snapshot) else {
            panic!("a board")
        };
        known = (mesophon.assistant_offers_known == Some(true)).then_some(mesophon);
        known.is_some()
    });
    let info = known.unwrap();
    assert_eq!(info.assistant_offers.len(), 1, "{info:?}");

    // One press, with the switches chosen on this board.
    let chosen = Switches { notes: true, ..Switches::default() };
    let info = local(
        &mut second,
        LocalAction::AssistantAttach { connection: offer.connection.clone(), switches: chosen },
    );
    assert!(info.assistant_attach_refusal.is_none(), "{info:?}");
    let mut on = info;
    wait_until(LONG, "the relay took the second board", || {
        on = local(&mut second, LocalAction::Status);
        on.assistants.len() == 1
    });
    let row = &on.assistants[0];
    assert_eq!((row.stage, row.switches, row.last_asked_ms), (Stage::Active, chosen, None));
    assert_ne!(row.grant, claude.grant, "a grant of its own");
    assert!(on.assistant_offers.is_empty() && on.assistant_attaching.is_none());

    // What the relay was sent: this board's device, sealed to the first
    // board's device. Only that device opens it, as its own Mac's.
    let second_board = {
        let boards = control(&rig);
        let boards = boards.as_object().unwrap();
        boards
            .iter()
            .find(|(_, b)| b["attached"].as_object().is_some_and(|a| !a.is_empty()))
            .map(|(id, _)| id.clone())
            .expect("an attach reached the relay")
    };
    assert_ne!(second_board, claude.board);
    let taken = control(&rig)[&second_board]["attached"].clone();
    let (device, frame) = taken.as_object().unwrap().iter().next().unwrap();
    assert_eq!(frame["anchor_board"], claude.board);
    assert_eq!(frame["anchor_device"], claude.keys.id().to_hex());
    assert_eq!(serde_json::from_value::<Switches>(frame["switches"].clone()).unwrap(), chosen);
    let envelope: mesimon_team::control::Envelope =
        serde_json::from_value(frame["envelope"].clone()).unwrap();
    let anchor_board = BoardId::parse(&claude.board).unwrap();
    let anchor_grant = BoardId::parse(&claude.grant).unwrap();
    let stranger = DeviceKeys::generate();
    let opens = |keys: &DeviceKeys| {
        mesimon_team::control::open_attach(
            anchor_board,
            anchor_grant,
            &envelope,
            keys,
            &claude.host,
        )
    };
    assert!(opens(&stranger).is_err(), "no other key opens it");
    let key = opens(&claude.keys).expect("the first board's device opens it");
    assert_eq!(key.board.to_hex(), second_board);
    assert_eq!(key.grant.to_hex(), row.grant);
    assert_eq!(&DeviceKeys::from_seed(key.seed).id().to_hex(), device);
    wait_until(LONG, "the second board lists its new device", || {
        control(&rig)[&second_board]["devices"]
            .as_array()
            .is_some_and(|d| d.iter().any(|x| x == device))
    });

    // This Mac kept the public half alone: no file under its home holds
    // the seed, and the list of its boards holds no key at all.
    let listed = fs_text(&pointer);
    for board in [&first, &second] {
        let state = rig.paths(&board.home, &board.repo).state_dir;
        assert!(listed.contains(state.to_str().unwrap()), "{listed}");
    }
    assert!(!listed.contains(device) && !listed.contains(&claude.keys.id().to_hex()), "{listed}");
    let seed = mesimon_team::hex::encode(&key.seed);
    let mut files = Vec::new();
    every_file(&first.home, &mut files);
    for (path, bytes) in &files {
        assert!(
            !bytes.windows(32).any(|w| w == key.seed)
                && !String::from_utf8_lossy(bytes).contains(&seed),
            "the seed is in {}",
            path.display()
        );
    }

    // The assistant on its new board: on at once, reading that board, with
    // the switches of the press and no others.
    let mut there = Assistant::attached(key, claude.host, http_port);
    assert_eq!(there.stage, "active");
    let wire::Reply::Board { tickets, board_name, .. } = there.ask(wire::Request::Board {}) else {
        panic!("its new board")
    };
    assert_eq!(board_name.as_deref(), Some("notes"));
    assert_eq!(tickets.len(), 1);
    assert_eq!(tickets[0].title, "Sort the notes");
    assert!(matches!(
        there.ask(wire::Request::Confirm {}),
        wire::Reply::Connected { switches, .. } if switches == chosen
    ));
    // Its first board still reads its own, with the switches it had there.
    let wire::Reply::Board { tickets, .. } = claude.ask(wire::Request::Board {}) else {
        panic!("its first board")
    };
    assert!(tickets.is_empty());
    assert!(tickets.iter().all(|t| t.latest.is_none()));

    // Disconnect on the first board: the second is as it was, and the
    // relay is told to forget the first board's device alone.
    let me = claude.keys.id().to_hex();
    local(&mut first, LocalAction::AssistantRevoke { grant: claude.grant.clone() });
    assert_eq!(claude.heard()["reply"]["kind"], "revoked");
    wait_until(LONG, "the relay is told to forget the first board's device", || {
        control(&rig)[&claude.board]["forgotten"]
            .as_array()
            .is_some_and(|f| f.contains(&me.clone().into()))
    });
    assert!(control(&rig)[&second_board]["forgotten"].as_array().unwrap().is_empty());
    let wire::Reply::Board { tickets, .. } = there.ask(wire::Request::Board {}) else {
        panic!("the second board still reads")
    };
    assert_eq!(tickets.len(), 1);
    assert_eq!(local(&mut second, LocalAction::Status).assistants.len(), 1);
    // The first board is offered it back, from the second.
    let back = local(&mut first, LocalAction::Status).assistant_offers;
    assert_eq!(back.len(), 1, "{back:?}");
    assert_eq!(
        (back[0].connection.as_str(), back[0].boards.clone()),
        (offer.connection.as_str(), vec!["notes".to_string()])
    );

    // And on the second: refused from that moment, and forgotten there.
    local(&mut second, LocalAction::AssistantRevoke { grant: there.grant.clone() });
    assert_eq!(there.heard()["reply"]["kind"], "revoked");
    wait_until(LONG, "the relay is told to forget the second board's device", || {
        control(&rig)[&second_board]["forgotten"]
            .as_array()
            .is_some_and(|f| f.contains(&device.clone().into()))
    });
    assert!(local(&mut first, LocalAction::Status).assistant_offers.is_empty());
    assert!(!fs_text(&pointer).contains("state_dir"), "no board holds an assistant now");
}

fn fs_text(path: &std::path::Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Every regular file under `dir`, read whole.
fn every_file(dir: &std::path::Path, out: &mut Vec<(std::path::PathBuf, Vec<u8>)>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            every_file(&path, out);
        } else if kind.is_file() {
            if let Ok(bytes) = std::fs::read(&path) {
                out.push((path, bytes));
            }
        }
    }
}
