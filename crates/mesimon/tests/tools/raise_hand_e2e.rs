//! `raise_hand` (T-107) end to end: an agent asks for a person on its own
//! ticket through the real shim, the mark lands on the ticket FILE and in the
//! board's `!N`, the words come back scrubbed and capped, and the four roads
//! down — the person's `LowerHand`, a prompt reaching the agent, a turn that
//! starts with no prompt at all (T-311), and the dialog the agent asked in
//! its own pane going away (T-611) — each put it out.
//!
//! The point of the file is the LIFETIME. Raising is one call; what makes the
//! mark worth having is that the `Stop` which ends the turn moments later
//! leaves it standing, and that is a thing only a live daemon can be asked.
//! And three roads that deal with the agent rather than the card (T-861):
//! stepping into its pane, stepping out, and parking it.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

use mesimon_core::board::SessionKind;
use mesimon_core::command::{Command, Response};
use mesimon_core::Principal;
use serde_json::json;

use crate::common;
use common::*;

#[test]
fn a_raised_hand_outlives_the_turn_and_is_lowered_by_the_person_or_the_next_turn() {
    const STUB: &str = "#!/bin/sh\ncat | while IFS= read -r line; do :; done\n";
    // The archive at the end needs a parked session, and the sleep floor is
    // a minute of wall clock this test is not going to spend.
    let Some(h) =
        Harness::boot_with_env("raisehand", Some(STUB), &[("MESIMON_SLEEP_MIN_AGE_MS", "0")])
    else {
        return;
    };
    let sock = h.paths.orch_sock();
    let hook_sock = h.paths.hook_sock();
    let mut c = h.client("raisehand");

    c.open_to_new("IN PROGRESS");
    let ticket = match c.request(Command::CreateTicket {
        column: "IN PROGRESS".into(),
        title: "wire up login".into(),
        workspace: None,
        tier: None,
    }) {
        Response::Created { id, .. } => id,
        other => panic!("create: {other:?}"),
    };
    let key = c.board().ticket(ticket).unwrap().short_key.clone();
    let sid = match c.request(Command::SpawnSession {
        ticket,
        kind: SessionKind::Claude,
        submit_prompt: false,
        plan: false,
    }) {
        Response::Spawned { id, .. } => id,
        other => panic!("spawn: {other:?}"),
    };

    // ---- the tool, through the real shim ---------------------------------
    let mut shim = Shim::start(&sock, sid);
    shim.rpc("initialize", json!({"protocolVersion": "2025-11-25"}));
    shim.notify("notifications/initialized");
    assert_eq!(
        c.board().needs_you_count(mesimon_core::clock::now_ms()),
        0,
        "nothing needs anybody yet"
    );

    let r = shim.call_ok("raise_hand", json!({ "reason": "Auth0, or the session cookie?" }));
    assert_eq!(r["reason"], "Auth0, or the session cookie?");
    let board = c.board();
    assert_eq!(
        board.needs_you_count(mesimon_core::clock::now_ms()),
        1,
        "the header's count sees it"
    );
    let t = board.ticket(ticket).unwrap();
    assert!(t.hand_raised());
    let raised = &t.open_hands[0];
    assert_eq!(raised.reason, "Auth0, or the session cookie?");
    assert_eq!(raised.by, format!("agent:{sid}"), "the asker is named the way a note's author is");
    assert_eq!(r["id"], raised.id.as_str(), "the receipt names the hand");

    // On the ticket's own file, so a restart still knows somebody is waiting.
    let ticket_file = h.paths.board_dir.join("board/tickets").join(&key).join("ticket.toml");
    let file = std::fs::read_to_string(&ticket_file).unwrap();
    assert!(file.contains("[[open_hands]]"), "{file}");
    assert!(file.contains("Auth0"), "{file}");
    let open_ids = |c: &mut TestClient| -> Vec<String> {
        c.board().ticket(ticket).unwrap().open_hands.iter().map(|h| h.id.clone()).collect()
    };
    let lower_all = |c: &mut TestClient| {
        for hand in open_ids(c) {
            let lowered = c.request(Command::LowerHandById { ticket, hand });
            assert!(matches!(lowered, Response::Ok), "{lowered:?}");
        }
    };

    // The activity feed says who asked (it flushes on the 250 ms wheel), and
    // never what they asked: the words are the ticket's, not the log's.
    let feed_path = h.paths.state_dir.join("activity.jsonl");
    wait_until(Duration::from_secs(5), "the feed to name the ask", || {
        std::fs::read_to_string(&feed_path).unwrap_or_default().contains("raise_hand")
    });
    let feed = std::fs::read_to_string(&feed_path).unwrap();
    assert!(feed.contains("\"actor\":\"agent\""), "{feed}");
    assert!(!feed.contains("Auth0"), "never the words: {feed}");

    // ---- the turn ends, and the mark does not --------------------------
    // This is the whole reason it is not a session state: `Stop` lands
    // moments after the call on every real use.
    hook_send(&hook_sock, &sid.to_string(), "Stop", r#"{"stop_hook_active":false}"#);
    wait_until(Duration::from_secs(6), "the session goes idle", || {
        c.board().sessions.iter().any(|s| {
            s.id == sid && matches!(s.state, mesimon_core::board::SessionState::Idle { .. })
        })
    });
    assert!(c.board().ticket(ticket).unwrap().hand_raised(), "a finished turn is not an answer");

    // ---- the words are the board's, not the agent's ----------------------
    // Sanitized and capped at the boundary, and the receipt says what was
    // kept — a control character never reaches a card row.
    let long = "x".repeat(1000);
    let r = shim.call_ok("raise_hand", json!({ "reason": format!("a\tb\u{7}c {long}") }));
    let kept = r["reason"].as_str().unwrap();
    assert!(kept.len() <= mesimon_core::board::RAISE_REASON_MAX_BYTES, "{}", kept.len());
    assert!(!kept.contains('\u{7}'), "{kept}");
    assert_eq!(open_ids(&mut c).len(), 2, "different words are a second hand");
    assert_eq!(
        c.board().needs_you_count(mesimon_core::clock::now_ms()),
        1,
        "two hands are still one ticket in the count"
    );
    // An empty reason is refused where the model can read it.
    let msg = shim.call_err("raise_hand", json!({ "reason": "   " }));
    assert!(msg.contains("reason"), "{msg}");

    // ---- an older client's idless departure lowers nothing ----------------
    assert!(matches!(c.request(Command::LowerHand { id: ticket }), Response::Ok));
    assert_eq!(open_ids(&mut c).len(), 2, "an idless lower is no person's choice of hand");

    // ---- the person lowers each by its id ---------------------------------
    lower_all(&mut c);
    assert!(!c.board().ticket(ticket).unwrap().hand_raised());
    assert_eq!(c.board().needs_you_count(mesimon_core::clock::now_ms()), 0);
    let file = std::fs::read_to_string(&ticket_file).unwrap();
    assert!(!file.contains("[[open_hands]]"), "{file}");

    // ---- an ordinary prompt keeps it --------------------------------------
    shim.call_ok("raise_hand", json!({ "reason": "still stuck" }));
    assert!(c.board().ticket(ticket).unwrap().hand_raised());
    hook_send(&hook_sock, &sid.to_string(), "UserPromptSubmit", r#"{"session_id":"x"}"#);
    wait_until(Duration::from_secs(6), "the prompt starts a turn", || {
        c.board()
            .sessions
            .iter()
            .any(|s| s.id == sid && matches!(s.state, mesimon_core::board::SessionState::Running))
    });
    assert!(c.board().ticket(ticket).unwrap().hand_raised(), "a prompt is no explicit lower");
    assert_eq!(c.board().needs_you_count(mesimon_core::clock::now_ms()), 1);
    lower_all(&mut c);

    // ---- and so does a turn that starts without one ----------------------
    // The `!` bash road (T-311): a bash command typed in Claude Code puts its
    // output into the conversation and the model takes a turn on it, firing
    // no `UserPromptSubmit` whatever. That is how a person answers "run
    // `gcloud auth login`, then tell me", so the turn beginning has to be an
    // answer even when no prompt hook says so.
    shim.call_ok("raise_hand", json!({ "reason": "run `gcloud auth login`" }));
    hook_send(&hook_sock, &sid.to_string(), "Stop", r#"{"stop_hook_active":false}"#);
    wait_until(Duration::from_secs(6), "the turn to end", || {
        c.board().sessions.iter().any(|s| {
            s.id == sid
                && matches!(
                    s.state,
                    mesimon_core::board::SessionState::Idle {
                        stop_reason: mesimon_core::board::StopReason::EndTurn
                    }
                )
        })
    });
    assert!(c.board().ticket(ticket).unwrap().hand_raised(), "the Stop is still not an answer");
    hook_send(
        &hook_sock,
        &sid.to_string(),
        "PostToolUse",
        r#"{"tool_name":"Read","tool_response":{}}"#,
    );
    wait_until(Duration::from_secs(6), "the new turn starts", || {
        c.board()
            .sessions
            .iter()
            .any(|s| s.id == sid && matches!(s.state, mesimon_core::board::SessionState::Running))
    });
    assert!(c.board().ticket(ticket).unwrap().hand_raised(), "a new turn is no explicit lower");
    assert_eq!(c.board().needs_you_count(mesimon_core::clock::now_ms()), 1);
    lower_all(&mut c);

    // ---- the never-tier holds ---------------------------------------------
    // An agent withdraws its own hand by id; the person's commands stay the
    // person's.
    let mine = shim.call_ok("raise_hand", json!({ "reason": "one more" }));
    let mine = mine["id"].as_str().unwrap().to_string();
    match c.send(Principal::Agent { session: sid }, Command::LowerHand { id: ticket }) {
        Response::Err { message } => assert!(message.contains("agent"), "{message}"),
        other => panic!("an agent may not send the person's lower: {other:?}"),
    }
    let by_id = Command::LowerHandById { ticket, hand: mine.clone() };
    assert!(matches!(c.send(Principal::Agent { session: sid }, by_id), Response::Err { .. }));
    assert!(c.board().ticket(ticket).unwrap().hand_raised());
    let withdrawn = shim.call_ok("lower_hand", json!({ "id": mine }));
    assert_eq!(withdrawn["status"], "withdrawn");
    assert!(!c.board().ticket(ticket).unwrap().hand_raised());
    shim.call_ok("raise_hand", json!({ "reason": "one more" }));

    // ---- an archived ticket has no card to light --------------------------
    // Park the session first: an archive is refused while a pane is held,
    // and only an idle claude sleeps.
    hook_send(&hook_sock, &sid.to_string(), "Stop", r#"{"stop_hook_active":false}"#);
    wait_until(Duration::from_secs(6), "the turn to end", || {
        c.board().sessions.iter().any(|s| {
            s.id == sid && matches!(s.state, mesimon_core::board::SessionState::Idle { .. })
        })
    });
    assert!(matches!(c.request(Command::SleepSession { id: sid }), Response::Ok));
    wait_until(Duration::from_secs(6), "the session parks", || {
        c.board()
            .sessions
            .iter()
            .any(|s| s.id == sid && matches!(s.state, mesimon_core::board::SessionState::Sleeping))
    });
    assert!(matches!(c.request(Command::ArchiveTicket { id: ticket }), Response::Ok));
    assert_eq!(
        c.board().needs_you_count(mesimon_core::clock::now_ms()),
        0,
        "an archived ticket needs nobody"
    );
    match c.send(
        Principal::Agent { session: sid },
        Command::AgentRaiseHand { reason: "hello?".into() },
    ) {
        Response::Err { message } => assert!(message.contains("archived"), "{message}"),
        other => panic!("an archived ticket refuses the ask: {other:?}"),
    }
}

/// T-611: a hand raised and then asked in the agent's own pane comes down
/// with the answer there. The turn goes on, so no prompt and no new turn
/// would ever take it down. Both ways out of a dialog count — the answer's
/// `PostToolUse` (the mod's `ModAnswer` is ingested as one, and the mod pass
/// twins every frame) and the refusal road, the agent's next own call
/// (T-447) — and a tool finishing with no dialog before it does not.
#[test]
fn a_raised_hand_comes_down_with_the_dialog_it_stood_for() {
    use mesimon_core::board::{Reason, SessionState};
    const STUB: &str = "#!/bin/sh\ncat | while IFS= read -r line; do :; done\n";
    let Some(h) = Harness::boot("raisedialog", Some(STUB)) else { return };
    let sock = h.paths.orch_sock();
    let hook_sock = h.paths.hook_sock();
    let mut c = h.client("raisedialog");

    c.open_to_new("IN PROGRESS");
    let ticket = match c.request(Command::CreateTicket {
        column: "IN PROGRESS".into(),
        title: "pick a login".into(),
        workspace: None,
        tier: None,
    }) {
        Response::Created { id, .. } => id,
        other => panic!("create: {other:?}"),
    };
    let sid = match c.request(Command::SpawnSession {
        ticket,
        kind: SessionKind::Claude,
        submit_prompt: false,
        plan: false,
    }) {
        Response::Spawned { id, .. } => id,
        other => panic!("spawn: {other:?}"),
    };
    let mut shim = Shim::start(&sock, sid);
    shim.rpc("initialize", json!({"protocolVersion": "2025-11-25"}));
    shim.notify("notifications/initialized");

    let s = sid.to_string();
    let state_is = |c: &mut TestClient, want: &SessionState| {
        c.board().sessions.iter().any(|r| r.id == sid && r.state == *want)
    };
    let asking = SessionState::RequiresAction { reason: Reason::Question };
    let raised = |c: &mut TestClient| c.board().ticket(ticket).unwrap().hand_raised();
    let question = |request: &str| {
        json!({
            "tool_name": "AskUserQuestion",
            "tool_use_id": request,
            "tool_input": { "questions": [{
                "question": "Auth0, or the session cookie?", "header": "Login",
                "multiSelect": false,
                "options": [{ "label": "Auth0", "description": "" },
                            { "label": "cookie", "description": "" }]
            }]}
        })
        .to_string()
    };

    hook_send(&hook_sock, &s, "UserPromptSubmit", r#"{"prompt":"go"}"#);
    wait_until(Duration::from_secs(6), "running", || state_is(&mut c, &SessionState::Running));

    // ---- a tool finishing mid-turn is not an answer ----------------------
    shim.call_ok("raise_hand", json!({ "reason": "Auth0, or the session cookie?" }));
    hook_send(
        &hook_sock,
        &s,
        "PostToolUse",
        r#"{"tool_name":"Read","tool_use_id":"toolu_r1","tool_response":{}}"#,
    );
    // The dialog opening is the sync point: frames are taken in order.
    hook_send(&hook_sock, &s, "PreToolUse", &question("toolu_q1"));
    wait_until(Duration::from_secs(6), "the question", || state_is(&mut c, &asking));
    assert!(raised(&mut c), "neither the plain completion nor the dialog opening answers");

    // ---- the person answers in the pane ----------------------------------
    hook_send(&hook_sock, &s, "PostToolUse", &question("toolu_q1"));
    wait_until(Duration::from_secs(6), "the turn goes on", || {
        state_is(&mut c, &SessionState::Running)
    });
    assert!(raised(&mut c), "answering the dialog is no explicit lower");
    assert_eq!(c.board().needs_you_count(mesimon_core::clock::now_ms()), 1);

    // ---- or refuses it: the agent's next own call -------------------------
    shim.call_ok("raise_hand", json!({ "reason": "which one, then?" }));
    hook_send(&hook_sock, &s, "PreToolUse", &question("toolu_q2"));
    wait_until(Duration::from_secs(6), "asking again", || state_is(&mut c, &asking));
    assert!(raised(&mut c));
    hook_send(
        &hook_sock,
        &s,
        "PreToolUse",
        r#"{"tool_name":"Read","tool_use_id":"toolu_r2","tool_input":{}}"#,
    );
    wait_until(Duration::from_secs(6), "the refusal's next call", || {
        state_is(&mut c, &SessionState::Running)
    });
    assert!(raised(&mut c), "refusing the dialog keeps the ask");
    assert_eq!(c.board().ticket(ticket).unwrap().open_hands.len(), 2, "and the work after it");
}

/// T-861: a hand comes down when the person deals with the AGENT — steps
/// into its pane (`FocusStart`), steps out of it (`FocusEnd`, for a hand
/// raised while they were inside), or parks it (`SleepSession`) — not only
/// when they deal with the card. An autosleep is nobody dealing with it and
/// keeps the mark; `autosleep_e2e` has that timer, and this test does not
/// wait on one.
#[test]
fn a_raised_hand_comes_down_when_the_person_steps_in_or_parks_the_agent() {
    use mesimon_core::board::SessionState;
    const STUB: &str = "#!/bin/sh\ncat | while IFS= read -r line; do :; done\n";
    let Some(h) =
        Harness::boot_with_env("raisefocus", Some(STUB), &[("MESIMON_SLEEP_MIN_AGE_MS", "0")])
    else {
        return;
    };
    let sock = h.paths.orch_sock();
    let hook_sock = h.paths.hook_sock();
    let mut c = h.client("raisefocus");

    c.open_to_new("IN PROGRESS");
    let ticket = match c.request(Command::CreateTicket {
        column: "IN PROGRESS".into(),
        title: "pick a login".into(),
        workspace: None,
        tier: None,
    }) {
        Response::Created { id, .. } => id,
        other => panic!("create: {other:?}"),
    };
    let sid = match c.request(Command::SpawnSession {
        ticket,
        kind: SessionKind::Claude,
        submit_prompt: false,
        plan: false,
    }) {
        Response::Spawned { id, .. } => id,
        other => panic!("spawn: {other:?}"),
    };
    let mut shim = Shim::start(&sock, sid);
    shim.rpc("initialize", json!({"protocolVersion": "2025-11-25"}));
    shim.notify("notifications/initialized");
    let raised = |c: &mut TestClient| c.board().ticket(ticket).unwrap().hand_raised();

    // ---- stepping into the pane -------------------------------------------
    shim.call_ok("raise_hand", json!({ "reason": "Auth0, or the session cookie?" }));
    assert!(raised(&mut c));
    assert_eq!(c.board().needs_you_count(mesimon_core::clock::now_ms()), 1);
    assert!(
        matches!(c.request(Command::FocusStart { session: sid }), Response::Attach { .. }),
        "the pane is handed over"
    );
    assert!(raised(&mut c), "inside the session, the hand stays up");
    assert_eq!(c.board().needs_you_count(mesimon_core::clock::now_ms()), 1);

    // ---- a hand raised while inside comes down on the way out --------------
    shim.call_ok("raise_hand", json!({ "reason": "and the cookie's name?" }));
    assert!(raised(&mut c), "raised while the person is in the pane");
    assert!(matches!(c.request(Command::FocusEnd { session: sid }), Response::Ok));
    assert!(raised(&mut c), "coming out of the session, both hands stay up");
    assert_eq!(c.board().ticket(ticket).unwrap().open_hands.len(), 2);
    assert_eq!(c.board().needs_you_count(mesimon_core::clock::now_ms()), 1);

    // ---- parking the agent -------------------------------------------------
    shim.call_ok("raise_hand", json!({ "reason": "still: Auth0, or the cookie?" }));
    hook_send(&hook_sock, &sid.to_string(), "Stop", r#"{"stop_hook_active":false}"#);
    wait_until(Duration::from_secs(6), "the turn to end", || {
        c.board()
            .sessions
            .iter()
            .any(|s| s.id == sid && matches!(s.state, SessionState::Idle { .. }))
    });
    assert!(raised(&mut c), "a finished turn is still not an answer");
    assert!(matches!(c.request(Command::SleepSession { id: sid }), Response::Ok));
    assert!(raised(&mut c), "parked by the person, every hand stays up");
    assert_eq!(c.board().ticket(ticket).unwrap().open_hands.len(), 3);
    assert_eq!(c.board().needs_you_count(mesimon_core::clock::now_ms()), 1);
    let ticket_file = {
        let key = c.board().ticket(ticket).unwrap().short_key.clone();
        h.paths.board_dir.join("board/tickets").join(&key).join("ticket.toml")
    };
    let file = std::fs::read_to_string(&ticket_file).unwrap();
    assert_eq!(file.matches("[[open_hands]]").count(), 3, "and the file agrees: {file}");
    wait_until(Duration::from_secs(6), "the session parks", || {
        c.board().sessions.iter().any(|s| s.id == sid && matches!(s.state, SessionState::Sleeping))
    });
}
