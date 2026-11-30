//! The seat plane under a closed lid and a curious teammate (T-1612 S2, S3):
//! two computers of one seat and a contributor, real daemons over the fake
//! relay.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::team_rig::*;
use crate::common::*;
use mesimon_core::command::{Command, Response};
use mesimon_core::team::{TeamRemoteRun, SEAT_CROWN_DOC_OBJECT};
use mesimon_team::crypto::ObjectId;
use mesimon_team::wire::{Request, Response as Wire};
use serde_json::json;
use std::fs;
use std::time::Duration;

fn remote_run(mac: &mut Mac, ticket: ulid::Ulid) -> Option<TeamRemoteRun> {
    let want = ticket.to_string();
    team(&mut mac.client).board?.remote_runs.into_iter().find(|r| r.ticket == want)
}

fn hook(rig: &Rig, mac: &Mac, sid: uuid::Uuid, event: &str, body: &str) {
    hook_send(&rig.paths(&mac.home, &mac.repo).hook_sock(), &sid.to_string(), event, body);
}

/// The `0x03` objects a device's own `Sync` from the first record serves.
fn seat_records(rig: &Rig, mac: &Mac, board: mesimon_team::crypto::BoardId) -> Vec<ObjectId> {
    let (relay, credential) = relay_as(rig, mac);
    let mut out = Vec::new();
    let mut after = 0;
    loop {
        let Ok(Wire::Records { records, next, more }) =
            relay.call(Some(&credential), Request::Sync { board, after, limit: 500 })
        else {
            panic!("sync refused")
        };
        out.extend(records.into_iter().map(|r| r.object).filter(|o| o.is_seat_plane()));
        after = next;
        if !more {
            return out;
        }
    }
}

#[test]
fn lid_close_duplicate_guard_and_confidentiality_e2e() {
    if !require_tmux() {
        return;
    }
    let rig = Rig::new("team-adversarial");
    // A presence quiet for 3 s reads asleep, so the lid closes in seconds.
    rig.fixture.set_env("MESIMON_SEAT_AWAKE_MS", "3000");
    let stub = rig.dir().join("claude-stub.sh");
    fs::write(&stub, claude_stub(RECORDING_STUB)).unwrap();
    fs::set_permissions(&stub, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    rig.fixture.set_env("MESIMON_CLAUDE_BIN", &stub);
    let (mut a, mut b) = linked_seat(&rig, "Studio", "Laptop");
    let board_hex = team(&mut a.client).board.unwrap().board;
    let board = mesimon_team::crypto::BoardId::parse(&board_hex).unwrap();

    // The board's CROWN.md reaches the laptop; neither global one is touched.
    fs::write(a.repo.join(".mesimon/CROWN.md"), "# Crown\nship on green\n").unwrap();
    let theirs = b.repo.join(".mesimon/CROWN.md");
    wait_until(LONG, "the laptop has the studio's CROWN.md", || {
        fs::read_to_string(&theirs).is_ok_and(|t| t.contains("ship on green"))
    });
    for mac in [&a, &b] {
        assert!(!mac.home.join(".local/state/mesimon/CROWN.md").exists(), "{}", mac.name);
    }

    // The studio runs an agent on a numbered ticket, which raises a typed
    // hand and waits at its composer.
    let t = a.client.create_ticket("held by the studio");
    wait_until(LONG, "the ticket is numbered", || a.client.key_of(t).starts_with("T-"));
    let sid = a.client.spawn_claude(t);
    hook(&rig, &a, sid, "UserPromptSubmit", r#"{"prompt":"go"}"#);
    a.client.await_state(sid, "running", |s| *s == mesimon_core::board::SessionState::Running);
    let mut shim = Shim::start(&a.sock, sid);
    shim.rpc("initialize", json!({"protocolVersion":"2025-11-25"}));
    shim.notify("notifications/initialized");
    let raised = shim.call_ok(
        "raise_hand",
        json!({"reason":"Where should the export go?","ask":{
            "kind":"question","why":"The export needs a destination."
        },"operation":uuid::Uuid::new_v4()}),
    );
    let hand = raised["id"].as_str().unwrap().to_owned();
    hook(&rig, &a, sid, "Stop", r#"{"stop_hook_active":false}"#);
    a.client
        .await_state(sid, "idle", |s| matches!(s, mesimon_core::board::SessionState::Idle { .. }));

    // The laptop shows the studio holding it, running, and the hand.
    wait_until(LONG, "the laptop reads the studio running it", || {
        remote_run(&mut b, t).is_some_and(|r| r.awake && r.host == "Studio")
    });
    wait_until(LONG, "the hand reaches the laptop", || {
        b.client.board().ticket(t).is_some_and(|t| t.open_hands.iter().any(|h| h.id == hand))
    });
    // Answered on the laptop, delivered by the studio to its own pane.
    let words = "Into the shared drive";
    let answer: Command = serde_json::from_value(json!({"cmd":"send_hand_answers","ticket":t,
        "operation":uuid::Uuid::new_v4(),
        "answers":[{"id":hand,"revision":1,"kind":"clarify","text":words}]}))
    .unwrap();
    let queued = serde_json::to_value(b.client.request(answer)).unwrap();
    assert_eq!(queued["status"], "queued", "{queued}");
    let got = rig.dir().join("got.txt");
    wait_until(LONG, "the studio's waiting agent gets the laptop's answer", || {
        fs::read_to_string(&got).is_ok_and(|g| g.contains(words))
    });

    // The duplicate guard while the studio is awake: the person and the
    // crown on the laptop are both refused, naming the studio.
    let refused = b.client.request(Command::SpawnSession {
        ticket: t,
        kind: mesimon_core::board::SessionKind::Claude,
        submit_prompt: false,
        plan: false,
    });
    err_containing(refused, "held on Studio (running)");
    let c = b.client.create_ticket("the laptop's crown");
    wait_until(LONG, "the crown's ticket is numbered", || b.client.key_of(c).starts_with("T-"));
    let crown = b.client.spawn_claude(c);
    ok(b.client.request(Command::CrownTicket { id: c }));
    hook(&rig, &b, crown, "UserPromptSubmit", r#"{"prompt":"go"}"#);
    hook(&rig, &b, crown, "Stop", r#"{"stop_hook_active":false}"#);
    b.client.await_state(crown, "idle", |s| {
        matches!(s, mesimon_core::board::SessionState::Idle { .. })
    });
    let key = b.client.key_of(t);
    err_containing(b.client.crown_start(crown, &key, "worktree"), "held on Studio (running)");
    let workspace = |mac: &mut Mac| mac.client.board().ticket(t).unwrap().workspace.clone();
    assert_eq!(workspace(&mut b), workspace(&mut a), "a refused start changes nothing here");

    // A teammate reads the board and never one seat-plane record, while
    // the seat's own computers are served them.
    let mut kai = join_from(&rig, &mut a, "Kai", &board_hex);
    wait_until(LONG, "Kai reads the board", || {
        titles(&mut kai).contains(&"held by the studio".to_string())
    });
    let doc = ObjectId(SEAT_CROWN_DOC_OBJECT);
    assert!(seat_records(&rig, &b, board).contains(&doc), "the seat reads its plane");
    assert!(seat_records(&rig, &kai, board).is_empty(), "a teammate is served no 0x03 record");
    let k = rig.state(&kai);
    assert!(k.seat_keys.is_empty() && k.seat_presence.is_empty());
    assert!(!kai.repo.join(".mesimon/CROWN.md").exists());

    // The lid closes on the studio: asleep, and still the studio's.
    let a = rig.stop(a);
    wait_until(LONG, "the laptop reads the studio asleep", || {
        remote_run(&mut b, t).is_some_and(|r| !r.awake)
    });
    let refused = b.client.request(Command::SpawnSession {
        ticket: t,
        kind: mesimon_core::board::SessionKind::Claude,
        submit_prompt: false,
        plan: false,
    });
    err_containing(refused, "held on Studio (asleep)");
    err_containing(b.client.crown_start(crown, &key, "worktree"), "held on Studio (asleep)");
    std::thread::sleep(Duration::from_millis(500));
    assert!(remote_run(&mut b, t).is_some(), "a quiet presence never lets the ticket go");
    // The person at the laptop takes it over.
    let took = b.client.request(Command::SpawnSessionTakeover {
        ticket: t,
        kind: mesimon_core::board::SessionKind::Claude,
        submit_prompt: false,
        plan: false,
    });
    assert!(matches!(took, Response::Spawned { .. }), "{took:?}");
    // The laptop is the later holder now: no badge, and its own follow-up
    // start meets no refusal of the studio's.
    wait_until(LONG, "the laptop's own hold supersedes the studio's", || {
        remote_run(&mut b, t).is_none()
    });
    let again = b.client.request(Command::SpawnSession {
        ticket: t,
        kind: mesimon_core::board::SessionKind::Claude,
        submit_prompt: false,
        plan: false,
    });
    if let Response::Err { message } = &again {
        assert!(!message.contains("held on"), "{message}");
    }
    // The studio's lid opens: its own older agent is refused its resume.
    let mut a = rig.start(a.name, a.home.clone(), a.repo.clone());
    wait_until(LONG, "the studio reads the laptop holding it", || {
        remote_run(&mut a, t).is_some_and(|r| r.host == "Laptop")
    });
    err_containing(
        a.client.request(Command::ResumeSession { id: sid, confirm: true }),
        "held on Laptop",
    );
    err_containing(
        a.client.request(Command::SpawnSession {
            ticket: t,
            kind: mesimon_core::board::SessionKind::Claude,
            submit_prompt: false,
            plan: false,
        }),
        "held on Laptop",
    );
}
