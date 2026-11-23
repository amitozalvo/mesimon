//! Person-directed hands through the released tool transport, disk and restart.
use crate::common::*;
use serde_json::{json, Value};
use std::{fs, time::Duration};

const STAYS: &str = "This hand stays until the person lowers it or you withdraw it.";

fn worker(name: &str) -> (Harness, TestClient, ulid::Ulid, uuid::Uuid, Shim) {
    let h = Harness::boot(name, Some("#!/bin/sh\ncat >/dev/null\n")).expect("contract needs tmux");
    let mut client = h.client(name);
    client.open_to_new("TODO");
    let t = client.create_ticket("Hands on this ticket");
    let s = client.spawn_claude(t);
    let mut shim = Shim::start(&h.paths.orch_sock(), s);
    shim.rpc("initialize", json!({"protocolVersion":"2025-11-25"}));
    shim.notify("notifications/initialized");
    (h, client, t, s, shim)
}

fn id(receipt: &Value) -> String {
    let id = receipt["id"].as_str().expect("receipt names a hand");
    assert!(id.parse::<ulid::Ulid>().is_ok(), "fresh hand ids are ULIDs: {id}");
    id.to_owned()
}

// Bind server-minted ids across calls, independently validate time/version
// fields, then compare every key and every remaining value to literal receipts.
fn receipt(mut body: Value, reason: &str, status: &str, count: u64, hand: &str) -> u64 {
    let version = body
        .as_object_mut()
        .unwrap()
        .remove("board_version")
        .and_then(|v| v.as_u64())
        .expect("board version");
    let age = body
        .as_object_mut()
        .unwrap()
        .remove("age_secs")
        .and_then(|v| v.as_u64())
        .expect("elapsed seconds");
    assert!(age < 30, "fixture hand age {age}");
    assert_eq!(
        body,
        json!({"id":hand,"reason":reason,"status":status,"open_count":count,"stays":STAYS})
    );
    version
}

#[test]
#[ignore = "phase 1 contract"]
fn shim_receipts_duplicate_has_no_effect_and_restart_preserves_both_ids() {
    let (h, mut c, t, s, mut shim) = worker("ph-replay");
    let r = shim.call_ok("raise_hand", json!({"reason":"One?"}));
    let one = id(&r);
    receipt(r, "One?", "opened", 1, &one);
    let r = shim.call_ok("raise_hand", json!({"reason":"Two?"}));
    let two = id(&r);
    assert_ne!(one, two);
    let version = receipt(r, "Two?", "opened", 2, &two);
    let key = c.key_of(t);
    let file = h.paths.board_dir.join("board/tickets").join(key).join("ticket.toml");
    let before = fs::read(&file).unwrap();
    let stamp = fs::metadata(&file).unwrap().modified().unwrap();
    let replay = shim.call_ok("raise_hand", json!({"reason":"  Two?\u{7} "}));
    assert_eq!(receipt(replay, "Two?", "already_open", 2, &two), version);
    assert_eq!(fs::read(&file).unwrap(), before);
    assert_eq!(fs::metadata(&file).unwrap().modified().unwrap(), stamp);
    assert_eq!(c.board().needs_you_count(mesimon_core::clock::now_ms()), 1);
    drop(shim);
    drop(c);
    h.restart();
    let mut shim = Shim::start(&h.paths.orch_sock(), s);
    shim.rpc("initialize", json!({"protocolVersion":"2025-11-25"}));
    shim.notify("notifications/initialized");
    let own = shim.call_ok("get_ticket", json!({}));
    let mut list = own["open_hands"].as_array().expect("own open hands").clone();
    for item in &mut list {
        assert!(item.as_object_mut().unwrap().remove("age_secs").unwrap().as_u64().unwrap() < 120);
    }
    assert_eq!(list, [json!({"id":one,"reason":"One?"}), json!({"id":two,"reason":"Two?"})]);
    let feed = fs::read_to_string(h.paths.state_dir.join("activity.jsonl")).unwrap();
    let mutations: Vec<Value> = feed
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .filter(|row: &Value| {
            row["kind"] == "board" && row["actor"] == "agent" && row["cmd"] == "raise_hand"
        })
        .collect();
    assert_eq!(mutations.len(), 2, "a duplicate does not re-announce");
    assert!(!feed.contains("One?") && !feed.contains("Two?"));
}

#[test]
#[ignore = "phase 1 contract"]
fn shim_replace_and_withdraw_one_then_read_an_empty_list() {
    let (_h, _c, _t, _s, mut shim) = worker("ph-edits");
    let first = id(&shim.call_ok("raise_hand", json!({"reason":"Name?"})));
    let second = id(&shim.call_ok("raise_hand", json!({"reason":"Ship?"})));
    receipt(
        shim.call_ok("raise_hand", json!({"id":first,"reason":"Initials?"})),
        "Initials?",
        "replaced",
        2,
        &first,
    );
    let result = shim.call_ok("lower_hand", json!({"id":second}));
    assert_eq!(result, json!({"id":second,"status":"withdrawn","open_count":1}));
    let result = shim.call_ok("lower_hand", json!({"id":first}));
    assert_eq!(result, json!({"id":first,"status":"withdrawn","open_count":0}));
    assert_eq!(shim.call_ok("get_ticket", json!({}))["open_hands"], json!([]));
    assert!(!shim.call_err("lower_hand", json!({"id":first})).is_empty());
}

#[test]
#[ignore = "phase 1 contract"]
fn tenth_raise_names_oldest_and_both_available_moves() {
    let (_h, _c, _t, _s, mut shim) = worker("ph-cap");
    let first = id(&shim.call_ok("raise_hand", json!({"reason":"Pick a date"})));
    for n in 2..=9 {
        shim.call_ok("raise_hand", json!({"reason":format!("Question {n}")}));
    }
    assert_eq!(shim.call_err("raise_hand",json!({"reason":"Tenth"})),
        format!("Nine hands are open. Oldest: {first} — Pick a date. You can replace the words of one of your own open hands with raise_hand(id, reason), or withdraw it with lower_hand(id)."));
}

#[test]
#[ignore = "phase 1 contract"]
fn prompt_and_stop_keep_both_hands_while_the_session_changes_state() {
    use mesimon_core::board::SessionState;
    let (h, mut c, t, s, mut shim) = worker("ph-turn");
    shim.call_ok("raise_hand", json!({"reason":"Name?"}));
    shim.call_ok("raise_hand", json!({"reason":"Date?"}));
    let sock = h.paths.hook_sock();
    for (event, body, running) in [
        ("UserPromptSubmit", r#"{"prompt":"Check the width"}"#, true),
        ("Stop", r#"{"stop_hook_active":false}"#, false),
    ] {
        hook_send(&sock, &s.to_string(), event, body);
        wait_until(Duration::from_secs(8), event, || {
            let b = c.board();
            let state = &b.session(s).unwrap().state;
            if running {
                matches!(state, SessionState::Running)
            } else {
                matches!(state, SessionState::Idle { .. })
            }
        });
        assert_eq!(c.board().needs_you_count(mesimon_core::clock::now_ms()), 1);
        let own = shim.call_ok("get_ticket", json!({}));
        assert_eq!(
            own["open_hands"]
                .as_array()
                .unwrap()
                .iter()
                .map(|h| h["reason"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["Name?", "Date?"]
        );
        assert!(c.board().ticket(t).unwrap().hand_raised());
    }
}

#[test]
#[ignore = "phase 1 contract"]
fn selected_local_id_survives_the_wire_and_an_agent_cannot_use_the_persons_command() {
    use mesimon_core::{command::Response, Principal};
    let (_h, mut c, t, s, mut shim) = worker("ph-select");
    let one = id(&shim.call_ok("raise_hand", json!({"reason":"First?"})));
    let two = id(&shim.call_ok("raise_hand", json!({"reason":"Second?"})));
    let command = |hand: &str| {
        serde_json::from_value(json!({"cmd":"lower_hand_by_id","ticket":t,"hand":hand}))
            .expect("the selected-hand command")
    };
    assert!(matches!(c.send(Principal::Agent { session: s }, command(&two)), Response::Err { .. }));
    let forged = Principal::Paired { device: "phone".into(), grant: "owner".into() };
    assert!(matches!(c.send(forged, command(&two)), Response::Err { .. }));
    assert!(matches!(c.request(command("stale")), Response::Err { .. }));
    assert!(matches!(c.request(command(&two)), Response::Ok));
    assert!(matches!(c.request(command(&two)), Response::Err { .. }));
    let view = shim.call_ok("get_ticket", json!({}));
    let remaining = view["open_hands"].as_array().unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0]["id"], one);
    assert_eq!(remaining[0]["reason"], "First?");
    assert_eq!(c.board().needs_you_count(mesimon_core::clock::now_ms()), 1);
}

#[test]
fn third_read_a_crowns_mark_stays_the_crowns_across_a_real_daemon_restart() {
    use mesimon_core::command::{Command, Response};
    use mesimon_core::Principal;

    let Some(h) = Harness::boot("ph-promotion-restart", Some("#!/bin/sh\ncat >/dev/null\n")) else {
        return;
    };
    let mut client = h.client("ph-promotion-restart");
    client.open_to_new("TODO");
    let ticket = client.create_ticket("Worker");
    let worker_session = client.spawn_claude(ticket);
    let crown = client.create_ticket("Coordinate");
    let crown_session = client.spawn_claude(crown);
    assert!(matches!(client.request(Command::CrownTicket { id: crown }), Response::Ok));
    h.prompt_turn(&mut client, crown_session);
    let key = client.key_of(ticket);
    let seen = client.agent_read(crown_session, &key).unwrap().seen;
    let watch = client.send(
        Principal::Agent { session: crown_session },
        Command::AgentWatchTicket { key: key.clone(), unwatch: false, seen },
    );
    assert!(matches!(watch, Response::AgentTicketUpdated { .. }), "{watch:?}");
    let mark = client.send(
        Principal::Agent { session: worker_session },
        Command::AgentRaiseHand { reason: "Review?".into() },
    );
    assert!(matches!(mark, Response::AgentRaised { .. }), "{mark:?}");
    let file = h.paths.board_dir.join("board/tickets").join(key).join("ticket.toml");
    assert!(client.board().ticket(ticket).unwrap().raised.is_some());
    let blocked = file.with_extension("tmp");
    fs::create_dir(&blocked).unwrap();
    client.request(Command::Uncrown);
    let before = client.board().ticket(ticket).unwrap().open_hands.clone();
    drop(client);
    // Storage is available again to the replacement daemon.
    h.restart_after(|| fs::remove_dir(blocked).unwrap());
    let board = h.client("ph-promotion-restored").board();
    let restored = board.ticket(ticket).unwrap();
    for published in before {
        assert!(
            restored.open_hands.contains(&published),
            "published {published:?}, restarted with {:?}",
            restored.open_hands
        );
    }
    // A mark for the crown stays the crown's from raise to end (the crown's
    // ruling on the third read): no person row, and still a mark.
    assert!(restored.raised.as_ref().is_some_and(|r| r.reason == "Review?" && r.for_crown));
    assert!(restored.open_hands.iter().all(|h| h.reason != "Review?"));
}
