//! Phase 2 through the MCP executable, the local socket, a private pane and restart.
use crate::common::*;
use mesimon_core::command::{Command, Response};
use serde_json::{json, Value};
use std::time::Duration;

fn shim(h: &Harness, sid: uuid::Uuid) -> Shim {
    Shim::ready(&h.paths.orch_sock(), sid)
}

fn typed(s: &mut Shim, reason: &str) -> String {
    let r = s.call_ok(
        "raise_hand",
        json!({"reason":reason,"ask":{
        "kind":"question","why":"The export needs a destination."
    },"operation":uuid::Uuid::new_v4()}),
    );
    assert_eq!((&r["revision"], &r["route"]), (&json!(1), &json!("person")), "{r}");
    r["id"].as_str().expect("raise_hand returns its hand id").to_owned()
}

fn submit(t: ulid::Ulid, id: &str, op: uuid::Uuid, words: &str) -> Command {
    serde_json::from_value(json!({"cmd":"send_hand_answers","ticket":t,"operation":op,
        "answers":[{"id":id,"revision":1,"kind":"clarify","text":words}]}))
    .expect("valid send_hand_answers command")
}

fn status(shim: &mut Shim, id: &str) -> Value {
    let view = shim.call_ok("get_ticket", json!({}));
    view["open_hands"]
        .as_array()
        .expect("get_ticket lists open hands")
        .iter()
        .find(|h| h["id"] == id)
        .expect("the asker retains its outstanding clarification")
        .clone()
}

#[test]
fn old_shim_receipt_and_typed_dedup_withdrawal_and_replacement_share_the_real_writer() {
    let Some(h) = Harness::boot_with_env(
        "answer-shim",
        Some(SILENT_STUB),
        &[("MESIMON_NOTIFY", "off"), ("MESIMON_SOUND", "off")],
    ) else {
        return;
    };
    let mut c = h.client("answer-shim");
    c.open_to_new("TODO");
    let t = c.create_ticket("Export destination");
    let sid = c.spawn_claude(t);
    let mut s = shim(&h, sid);
    let legacy = s.call_ok("raise_hand", json!({"reason":"Review the log"}));
    assert_eq!(legacy["status"], "opened");
    assert_eq!(legacy["stays"], "This hand stays until the person lowers it or you withdraw it.");
    assert!(legacy.get("revision").is_none());
    let old = typed(&mut s, "Where should the CSV go?");
    assert_eq!(typed(&mut s, "Where should the CSV go?"), old);
    assert!(!s.call_err("lower_hand", json!({"id":old})).is_empty());
    assert!(!s
        .call_err("raise_hand", json!({"id":old,"reason":"Silently change destination?"}))
        .is_empty());
    let change = json!({"id":old,"revision":1,"operation":uuid::Uuid::new_v4(),
                        "reason":"The CSV export was cancelled."});
    let withdrawn = s.call_ok("lower_hand", change.clone());
    assert_eq!(withdrawn["status"], "withdrawn");
    assert_eq!(s.call_ok("lower_hand", change), withdrawn);
    let next = typed(&mut s, "Where should the PDF go?");
    assert_ne!(old, next);
    let view = s.call_ok("get_ticket", json!({}));
    let ids: Vec<_> = view["open_hands"].as_array().unwrap().iter().map(|h| &h["id"]).collect();
    assert_eq!(ids, [&legacy["id"], &json!(next)]);
    assert!(matches!(
        c.request(submit(t, &old, uuid::Uuid::new_v4(), "Yesterday's answer")),
        Response::Err { .. }
    ));
    let closed =
        serde_json::to_value(c.board().ticket(t).unwrap()).unwrap()["closed_hands"].clone();
    assert!(closed
        .as_array()
        .expect("get_ticket lists open hands")
        .iter()
        .any(|h| h["id"] == old && h["withdrawal_reason"] == "The CSV export was cancelled."));
    // T-1786 R2: a `why` keeps its lines through the real shim and writer,
    // its `\r\n` and tabs normalised; a lone `\r` is still refused.
    let ask = |why: &str| {
        json!({"reason":"Upload the build","ask":{"kind":"step","why":why},
               "operation":uuid::Uuid::new_v4()})
    };
    let lined = s.call_ok("raise_hand", ask("Done:\r\n\t1. Build\r\n2. Upload"));
    let lined = lined["id"].as_str().expect("raise_hand returns its hand id").to_owned();
    let hands = serde_json::to_value(c.board().ticket(t).unwrap()).unwrap()["open_hands"].clone();
    let why =
        hands.as_array().unwrap().iter().find(|h| h["id"] == lined).unwrap()["ask"]["why"].clone();
    assert_eq!(why, "Done:\n    1. Build\n2. Upload");
    assert!(s.call_err("raise_hand", ask("one\rtwo")).contains("line breaks, no other controls"));
}

// The fixture records complete input lines but never reports a native acceptance.
// The only positive receipt is the matching UserPromptSubmit supplied by this test.
#[test]
fn retry_across_restart_before_and_after_pane_io_needs_correlated_evidence_or_explicit_resend() {
    let Some(h) = Harness::boot_with_env(
        "answer-restart",
        Some(RECORDING_STUB),
        &[("MESIMON_CLAUDE_ROAD", "hooks"), ("MESIMON_NOTIFY", "off"), ("MESIMON_SOUND", "off")],
    ) else {
        return;
    };
    let mut c = h.client("answer-restart");
    c.open_to_new("TODO");
    let t = c.create_ticket("Export destination");
    let sid = c.spawn_claude(t);
    let mut s = shim(&h, sid);
    let id = typed(&mut s, "Where should the CSV go?");
    // Submit the board's prefilled title, leaving a clean input line in the recording pane.
    let target = c.board().session(sid).unwrap().sid16();
    assert!(tmux(&h.paths.tmux_sock())
        .args(["send-keys", "-t", &target, "Enter"])
        .status()
        .unwrap()
        .success());
    h.prompt_turn(&mut c, sid);
    // The turn stands at a permission dialog, whose Enter an answer's keys
    // would be: there it waits. Into a turn that only runs it is typed at
    // once (T-2076), and this stage is the one before any pane I/O.
    hook_send(
        &h.paths.hook_sock(),
        &sid.to_string(),
        "PermissionRequest",
        r#"{"tool_name":"Bash","tool_input":{"command":"npm test"},"prompt_id":"p1"}"#,
    );
    c.await_state(sid, "at its dialog", |s| {
        matches!(s, mesimon_core::board::SessionState::RequiresAction { .. })
    });
    let words = "Which destinations are private?";
    let op = uuid::Uuid::new_v4();
    let queued = serde_json::to_value(c.request(submit(t, &id, op, words))).unwrap();
    assert_eq!(queued["status"], "queued");
    assert_eq!(status(&mut s, &id)["responses"][0]["text"], words);
    std::thread::sleep(Duration::from_millis(1500));
    assert!(!h.got().contains(words));
    drop(s);
    drop(c);
    h.restart();
    let mut c = h.client("answer-retry");
    let mut s = shim(&h, sid);
    assert_eq!(serde_json::to_value(c.request(submit(t, &id, op, words))).unwrap(), queued);
    h.one_turn(&mut c, sid);
    let copies = || h.got().lines().filter(|l| *l == words).count();
    wait_until(Duration::from_secs(12), "exact submitted words in original pane", || copies() == 1);
    assert_ne!(status(&mut s, &id)["status"], "waiting", "pane write alone is not a receipt");
    drop(s);
    drop(c);
    h.restart();
    let mut c = h.client("answer-uncertain");
    let mut s = shim(&h, sid);
    assert_eq!(status(&mut s, &id)["status"], "delivery_unknown");
    h.one_turn(&mut c, sid);
    assert_eq!(serde_json::to_value(c.request(submit(t, &id, op, words))).unwrap(), queued);
    assert_eq!(copies(), 1, "neither restart, idle nor operation replay resends");
    let retry = serde_json::from_value(json!({"cmd":"resend_hand_answers","ticket":t,
        "previous_operation":op,"operation":uuid::Uuid::new_v4(),"accept_duplicate":true}))
    .unwrap();
    assert!(!matches!(c.request(retry), Response::Err { .. }));
    wait_until(Duration::from_secs(12), "confirmed resend", || copies() == 2);
    // The receipt comes from the seat's own pane, as Claude's hook in it would
    // send it (a runner's own tmux names another pane). The person's question
    // alone is not the message the asker was sent (T-1606).
    let pane = c.board().session(sid).unwrap().pane_key.clone().expect("the seat's pane");
    hook_send_from_pane(
        &h.paths.hook_sock(),
        &sid.to_string(),
        "UserPromptSubmit",
        None,
        Some(&pane),
        &json!({"prompt":words}).to_string(),
    );
    std::thread::sleep(Duration::from_millis(500));
    assert_ne!(status(&mut s, &id)["status"], "waiting", "a member's own words are no receipt");
    let sent =
        format!("question hand {id} · revision 2\n> Where should the CSV go?\n\nThe person asks:\n{words}\n\nUpdate this ask or withdraw it if resolved.");
    hook_send_from_pane(
        &h.paths.hook_sock(),
        &sid.to_string(),
        "UserPromptSubmit",
        None,
        Some(&pane),
        &json!({"prompt":format!("<pasted_content id=1>\n{sent}\n</pasted_content>")}).to_string(),
    );
    wait_until(Duration::from_secs(8), "matching native receipt", || {
        status(&mut s, &id)["status"] == "waiting"
    });
    assert_eq!(copies(), 2);
}

#[test]
fn two_local_clients_answer_the_same_revision_one_response_is_durable_and_private_to_the_asker() {
    let Some(h) = Harness::boot_with_env(
        "answer-race",
        Some(SILENT_STUB),
        &[("MESIMON_NOTIFY", "off"), ("MESIMON_SOUND", "off")],
    ) else {
        return;
    };
    let mut first = h.client("first");
    let mut second = h.client("second");
    first.open_to_new("TODO");
    let t = first.create_ticket("Accounting export");
    let sid = first.spawn_claude(t);
    let mut s = shim(&h, sid);
    let id = typed(&mut s, "Which destination?");
    h.prompt_turn(&mut first, sid);
    let gate = std::sync::Barrier::new(2);
    let race = |client: &mut TestClient, text: &str| {
        let command = submit(t, &id, uuid::Uuid::new_v4(), text);
        gate.wait();
        (text.to_owned(), serde_json::to_value(client.request(command)).unwrap())
    };
    let responses = std::thread::scope(|scope| {
        let a = scope.spawn(|| race(&mut first, "Which account?"));
        let b = race(&mut second, "Which ledger?");
        [a.join().unwrap(), b]
    });
    let winners: Vec<_> = responses.iter().filter(|(_, r)| r["status"] == "queued").collect();
    let losers: Vec<_> = responses.iter().filter(|(_, r)| r["resp"] == "err").collect();
    assert_eq!(winners.len(), 1, "{responses:?}");
    assert_eq!(losers.len(), 1, "{responses:?}");
    h.restart();
    let mut s = shim(&h, sid);
    let hand = status(&mut s, &id);
    assert_eq!(hand["responses"].as_array().unwrap().len(), 1);
    assert_eq!(hand["responses"][0]["text"], winners[0].0);
    let mut c = h.client("unrelated");
    let other = c.create_ticket("Different accountant");
    let mut stranger = shim(&h, c.spawn_claude(other));
    let view = stranger.call_ok("get_ticket", json!({}));
    assert!(!view.to_string().contains(&id));
    assert!(!view.to_string().contains(&winners[0].0));
}

#[test]
fn earlier_crown_hand_reaches_the_cleared_claude_and_renews_by_id() {
    let Some(h) = Harness::boot_with_env(
        "old-crown",
        Some(RECORDING_STUB),
        &[("MESIMON_CLAUDE_ROAD", "hooks"), ("MESIMON_NOTIFY", "off"), ("MESIMON_SOUND", "off")],
    ) else {
        return;
    };
    let mut c = h.client("old-crown");
    c.open_to_new("TODO");
    let t = c.create_ticket("Pointer plan");
    let sid = h.crown_idle(&mut c, t);
    let mut s = shim(&h, sid);
    let ask = json!({"kind":"decision","why":"A smaller scope.","options":["Build","Skip"],"recommend":"Skip"});
    let raised = s.call_ok(
        "raise_hand",
        json!({"reason":"Build?","ask":ask,"operation":uuid::Uuid::new_v4()}),
    );
    let id = raised["id"].as_str().unwrap();
    let next = clear_crown(&h, &mut c, sid);
    let words =
        format!("was it merged and shipped already?{}", "\n  Check the release log.".repeat(100));
    let reply = c.request(submit(t, id, uuid::Uuid::new_v4(), &words));
    assert!(matches!(reply, Response::HandReceipt { .. }), "{reply:?}");
    let board = c.board();
    let hand = &board.ticket(t).unwrap().open_hands[0];
    let response = &hand.responses[0];
    assert_eq!(response.recipient.as_ref().unwrap().conversation, next.to_string());
    let sent = mesimon_core::person_hand::compose_answer(hand, response);
    assert!(
        sent.contains(&format!("From a previous conversation · decision hand {id} · revision 2"))
    );
    assert!(sent
        .contains("> Recommended: Skip\n\nThe person asks:\nwas it merged and shipped already?"));
    wait_until(Duration::from_secs(12), "full question in cleared pane", || {
        h.got().contains(&sent)
    });
    let pane = c.record(sid).pane_key.unwrap();
    // Claude Code 2.1.346. The restart case above covers the older envelope.
    let prompt =
        format!("\n\n<pasted_content id=\"19e3\">\n{sent}\n</pasted_content id=\"19e3\">\n");
    hook_send_from_pane(
        &h.paths.hook_sock(),
        &sid.to_string(),
        "UserPromptSubmit",
        None,
        Some(&pane),
        &json!({"prompt":prompt}).to_string(),
    );
    wait_until(Duration::from_secs(7), "confirmed question", || {
        c.board().ticket(t).unwrap().open_hands[0].status == "waiting"
    });
    let read = status(&mut s, id);
    assert_eq!(read["origin"], "from a previous conversation");
    let renewed=s.call_ok("raise_hand",json!({"id":id,"revision":read["revision"],"reason":"Already shipped.","ask":ask,"operation":uuid::Uuid::new_v4()}));
    assert_eq!(renewed["status"], "renewed");
    assert_eq!(renewed["id"], id);
    assert_eq!(h.got().matches(&words).count(), 1);
}

fn clear_crown(h: &Harness, c: &mut TestClient, sid: uuid::Uuid) -> uuid::Uuid {
    let target = c.record(sid).sid16();
    // The two long questions below occupy over 100 physical rows.
    assert!(tmux(&h.paths.tmux_sock())
        .args(["resize-window", "-t", &target, "-x", "160", "-y", "150"])
        .status()
        .expect("tmux runs resize-window")
        .success());
    assert!(tmux(&h.paths.tmux_sock())
        .args(["send-keys", "-t", &target, "Enter"])
        .status()
        .expect("tmux runs send-keys")
        .success());
    let next = uuid::Uuid::new_v4();
    let clear = json!({"source":"clear","session_id":next,"transcript_path":h.dir.join(format!("{next}.jsonl"))});
    hook_send_with(
        &h.paths.hook_sock(),
        &sid.to_string(),
        "SessionStart",
        Some("clear"),
        &clear.to_string(),
    );
    wait_until(Duration::from_secs(7), "new conversation on the same seat", || {
        c.record(sid).claude_session_id == Some(next)
    });
    next
}

#[test]
fn a_cleared_crown_can_withdraw_the_proposal_at_the_revision_in_the_question() {
    let Some(h) = Harness::boot_with_env(
        "proposal-question",
        Some(RECORDING_STUB),
        &[("MESIMON_CLAUDE_ROAD", "hooks"), ("MESIMON_NOTIFY", "off"), ("MESIMON_SOUND", "off")],
    ) else {
        return;
    };
    let mut c = h.client("proposal-question");
    c.open_to_new("TODO");
    let t = c.create_ticket("Set up QA");
    let sid = h.crown_idle(&mut c, t);
    let mut s = shim(&h, sid);
    let seen = s.call_ok("list_board", json!({}))["setup"].clone();
    let proposal = s.call_ok(
        "propose_change",
        json!({
            "reason":"Add QA", "why":"Check releases.", "seen":seen,
            "changes":[{"column":"QA","add":{"after":"REVIEW"}},
            {"crown_doc":"board","base":"absent","text":"Check each release."}]
        }),
    );
    let id = proposal["id"].as_str().unwrap();
    let at = mesimon_core::usage::utc_of(c.board().ticket(t).unwrap().open_hands[0].at_ms / 1000);
    clear_crown(&h, &mut c, sid);
    let words = format!("Can we defer this?{}", "\n  Consider the release schedule.".repeat(80));
    let reply = c.request(submit(t, id, uuid::Uuid::new_v4(), &words));
    assert!(matches!(reply, Response::HandReceipt { .. }), "{reply:?}");
    let sent=format!("From a previous conversation · setup proposal {id} · revision 2\nRaised {:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC\n> Add QA\n> Why: Check releases.\n> 1. column QA after REVIEW\n> 2. board crown instructions\n\nThe person asks:\n{words}\n\nUpdate this proposal or withdraw it if resolved.",
        at.year+1900,at.mon+1,at.mday,at.hour,at.min,at.sec);
    wait_until(Duration::from_secs(12), "quoted setup proposal in the cleared pane", || {
        h.got().contains(&sent)
    });
    let pane = c.record(sid).pane_key.unwrap();
    let prompt =
        format!("\n\n<pasted_content id=\"19e3\">\n{sent}\n</pasted_content id=\"19e3\">\n");
    hook_send_from_pane(
        &h.paths.hook_sock(),
        &sid.to_string(),
        "UserPromptSubmit",
        None,
        Some(&pane),
        &json!({"prompt":prompt}).to_string(),
    );
    wait_until(Duration::from_secs(7), "question confirmed", || {
        c.board().ticket(t).unwrap().open_hands[0].status == "waiting"
    });
    let r = s.call_ok(
        "lower_hand",
        json!({"id":id,"revision":2,"operation":uuid::Uuid::new_v4(),"reason":"Deferred."}),
    );
    assert_eq!(r["status"], "withdrawn", "{r}");
    assert!(c.board().ticket(t).unwrap().open_hands.is_empty());
    assert!(c.board().column("QA").is_none());
    assert!(!h.repo.join(".mesimon/CROWN.md").exists());
    assert_eq!(h.got().matches(&sent).count(), 1);
}

#[test]
fn a_prose_reply_then_clear_allows_a_fresh_proposal_question_and_renewal() {
    let Some(h) = Harness::boot_with_env(
        "proposal-reask",
        Some(RECORDING_STUB),
        &[("MESIMON_CLAUDE_ROAD", "hooks"), ("MESIMON_NOTIFY", "off"), ("MESIMON_SOUND", "off")],
    ) else {
        return;
    };
    let mut c = h.client("proposal-reask");
    c.open_to_new("TODO");
    let t = c.create_ticket("Revisit QA");
    let sid = h.crown_idle(&mut c, t);
    h.submit_stub_line(sid);
    let mut s = shim(&h, sid);
    let seen = s.call_ok("list_board", json!({}))["setup"].clone();
    let proposal = s.call_ok(
        "propose_change",
        json!({
            "reason":"Add QA", "why":"Check releases.", "seen":seen,
            "changes":[{"column":"QA","add":{"after":"REVIEW"}}]
        }),
    );
    let id = proposal["id"].as_str().unwrap();
    let at = mesimon_core::usage::utc_of(c.board().ticket(t).unwrap().open_hands[0].at_ms / 1000);
    // Keep the fixture's painted composer on screen across both submissions.
    for (revision, words) in [(1, "Why QA?"), (2, "Could we call it VERIFY?")] {
        let answer = serde_json::from_value(json!({"cmd":"send_hand_answers","ticket":t,
            "operation":uuid::Uuid::new_v4(),"answers":[{"id":id,"revision":revision,"kind":"clarify","text":words}]})).unwrap();
        let reply = c.request(answer);
        assert!(matches!(reply, Response::HandReceipt { .. }), "{reply:?}");
        let head = if revision == 1 {
            format!("setup proposal {id} · revision 2\n> Add QA")
        } else {
            format!("From a previous conversation · setup proposal {id} · revision 3\nRaised {:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC\n> Add QA\n> Why: Check releases.",
                at.year+1900, at.mon+1, at.mday, at.hour, at.min, at.sec)
        };
        let sent = format!("{head}\n> 1. column QA after REVIEW\n\nThe person asks:\n{words}\n\nUpdate this proposal or withdraw it if resolved.");
        wait_until(Duration::from_secs(12), "quoted question reaches the seated crown", || {
            h.got().contains(&sent)
        });
        let pane = c.record(sid).pane_key.unwrap();
        hook_send_from_pane(
            &h.paths.hook_sock(),
            &sid.to_string(),
            "UserPromptSubmit",
            None,
            Some(&pane),
            &json!({"prompt":sent}).to_string(),
        );
        wait_until(Duration::from_secs(7), "question delivered", || {
            c.board().ticket(t).unwrap().open_hands[0].status == "waiting"
        });
        if revision == 1 {
            hook_send(
                &h.paths.hook_sock(),
                &sid.to_string(),
                "Stop",
                r#"{"stop_hook_active":false,"last_assistant_message":"It gives releases a second read."}"#,
            );
            c.await_state(sid, "idle after prose", |s| {
                matches!(s, mesimon_core::board::SessionState::Idle { .. })
            });
            assert_eq!(c.board().ticket(t).unwrap().open_hands[0].status, "waiting");
            clear_crown(&h, &mut c, sid);
        }
    }
    let seen = s.call_ok("list_board", json!({}))["setup"].clone();
    let renewed = s.call_ok("propose_change", json!({"id":id,"reason":"Add VERIFY",
        "why":"Check releases.", "seen":seen, "changes":[{"column":"VERIFY","add":{"after":"REVIEW"}}]}));
    assert_eq!(renewed["status"], "renewed");
    assert_eq!(renewed["id"], id);
    assert_eq!(renewed["revision"], 4);
    assert_eq!(c.board().ticket(t).unwrap().open_hands[0].status, "open");
    assert_eq!(h.got().matches("Why QA?").count(), 1);
    assert_eq!(h.got().matches("Could we call it VERIFY?").count(), 1);
    assert!(c.board().column("VERIFY").is_none());
}

/// T-2076: answers given while their asker is inside a turn reach its real
/// pane without waiting for an idle, one after another in the person's
/// order, each closed by its own prompt receipt. The road is the test
/// pass's: the hook set, or the mod under `MESIMON_TEST_ROAD=mod`.
#[test]
fn answers_reach_a_running_asker_through_its_pane_one_after_another() {
    let Some(h) = Harness::boot_with_env(
        "answer-mid-turn",
        Some(RECORDING_STUB),
        &[("MESIMON_NOTIFY", "off"), ("MESIMON_SOUND", "off")],
    ) else {
        return;
    };
    let mut c = h.client("answer-mid-turn");
    c.open_to_new("TODO");
    let t = c.create_ticket("Export destination");
    let sid = c.spawn_claude(t);
    let mut s = shim(&h, sid);
    let asks = [("Where should the CSV go?", "north-2076"), ("Which delimiter?", "comma-2076")];
    let ids: Vec<String> = asks.iter().map(|(reason, _)| typed(&mut s, reason)).collect();
    h.submit_stub_line(sid);
    h.prompt_turn(&mut c, sid);
    for (id, (_, words)) in ids.iter().zip(asks) {
        let answer: Command = serde_json::from_value(json!({"cmd":"send_hand_answers","ticket":t,
            "operation":uuid::Uuid::new_v4(),
            "answers":[{"id":id,"revision":1,"kind":"answer","text":words}]}))
        .expect("valid send_hand_answers command");
        assert_eq!(serde_json::to_value(c.request(answer)).unwrap()["status"], "queued");
        std::thread::sleep(Duration::from_millis(5));
    }
    let pane = c.board().session(sid).unwrap().pane_key.clone().expect("the seat's pane");
    let typed_in = |words: &str| h.got().lines().filter(|l| *l == words).count();
    let closed = |c: &mut TestClient, id: &str| {
        let ticket = serde_json::to_value(c.board().ticket(t).unwrap()).unwrap();
        ticket["closed_hands"]
            .as_array()
            .is_some_and(|hands| hands.iter().any(|h| h["id"] == id && h["status"] == "delivered"))
    };
    for (n, (id, (reason, words))) in ids.iter().zip(asks).enumerate() {
        wait_until(Duration::from_secs(12), "the answer typed into the running pane", || {
            typed_in(words) == 1
        });
        if n == 0 {
            // The second waits for the first one's receipt, however long.
            std::thread::sleep(Duration::from_millis(1500));
            assert_eq!(typed_in(asks[1].1), 0, "one answer at a time");
            assert_eq!(status(&mut s, &ids[1])["status"], "queued");
        }
        let sent = format!("question hand {id}\n> {reason}\n\nThe person answers:\n{words}");
        hook_send_from_pane(
            &h.paths.hook_sock(),
            &sid.to_string(),
            "UserPromptSubmit",
            None,
            Some(&pane),
            &json!({"prompt":format!("<pasted_content id=1>\n{sent}\n</pasted_content>")})
                .to_string(),
        );
        wait_until(Duration::from_secs(8), "its own prompt closes the answered hand", || {
            closed(&mut c, id)
        });
    }
    assert_eq!(
        c.board().session(sid).unwrap().state,
        mesimon_core::board::SessionState::Running,
        "the asker never idled"
    );
    assert_eq!((typed_in(asks[0].1), typed_in(asks[1].1)), (1, 1), "each went in once");
}
