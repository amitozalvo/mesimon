//! An assistant on one Mac (T-2047), through the real `mesimon daemon` and
//! the relay: a local client that says it is an assistant is refused; the
//! code pairs and leaves it waiting; the three words, typed at the Mac, turn
//! it on; it reads the board in its own answers and a phone's request on its
//! connection is refused; a phone paired beside it is in no way it; and a
//! revoke refuses it at once and takes it off the relay's list. And what it
//! files and starts (T-2050) happens once across a daemon restart, under its
//! name, with the owner's two holds in the ticket's file. And its words to
//! the crown (T-2062): refused until the Mac's switch is on, then in the
//! crown's pane under its name, and the crown's one answer read back.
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
        crown: true,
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
    let ask = |operation| wire::Request::AskCrown { operation, text: probe.into() };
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
