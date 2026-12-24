//! `deny_permission` over a real daemon and the real `mesimon approve`
//! (T-2083): the crown is woken for its worker's permission prompt, reads
//! what it asks and refuses it with words, and allows nothing.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::common::*;

use std::io::Write;
use std::process::{Child, Stdio};
use std::time::Duration;

use mesimon_core::board::{Reason, SessionState};
use mesimon_core::command::{Command, Response};
use mesimon_core::Principal;
use serde_json::{json, Value};

/// Records what is typed into each pane, one file for all.
const STUB: &str = "#!/bin/sh\nstty -icanon 2>/dev/null\n\
                    cat | while IFS= read -r line; do \
                    printf '%s\\n' \"$line\" >> \"$(dirname \"$0\")/got.txt\"; done\n";

fn permission(command: &str) -> Value {
    json!({
        "hook_event_name": "PermissionRequest", "tool_name": "Bash",
        "tool_input": { "command": command, "description": "Publish the crate" },
    })
}

/// Claude Code at a permission prompt: its `PermissionRequest` observer, and
/// `mesimon approve` held open beside the prompt.
fn stop_on(h: &Harness, c: &mut TestClient, id: uuid::Uuid, command: &str) -> Child {
    let conversation = c.record(id).claude_session_id.unwrap_or(id);
    let mut body = permission(command);
    body["session_id"] = json!(conversation);
    let sock = h.paths.hook_sock();
    hook_send(&sock, &id.to_string(), "PermissionRequest", &body.to_string());
    let mut approve = std::process::Command::new(env!("CARGO_BIN_EXE_mesimon"))
        .args(["approve", "--sock", sock.to_str().unwrap(), "--session", &id.to_string()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    approve.stdin.take().unwrap().write_all(body.to_string().as_bytes()).unwrap();
    c.await_state(id, "at the permission", |s| {
        *s == SessionState::RequiresAction { reason: Reason::Permission }
    });
    approve
}

fn said(approve: Child) -> String {
    String::from_utf8(approve.wait_with_output().unwrap().stdout).unwrap()
}

#[test]
fn the_crown_refuses_a_worker_s_permission_and_a_person_s_agent_s_never() {
    let env = [("MESIMON_NO_TAG_SEED", "1"), ("MESIMON_PANE_QUIET_MS", "600000")];
    let Some(h) = Harness::boot_with_env("crown_deny", Some(STUB), &env) else { return };
    init_repo(&h.repo, "a.txt", "hello\n");
    let mut c = h.client("crown_deny");
    let typed = || std::fs::read_to_string(h.dir.join("got.txt")).unwrap_or_default();
    let (a, p, w) =
        (c.create_ticket("coordinate"), c.create_ticket("the person's"), c.create_ticket("worker"));
    let (kp, kw) = (c.key_of(p), c.key_of(w));
    let sa = c.spawn_claude(a);
    let sp = c.spawn_claude(p);
    assert!(matches!(c.request(Command::CrownTicket { id: a }), Response::Ok));
    std::thread::sleep(Duration::from_millis(500));
    for s in [sa, sp] {
        h.one_turn(&mut c, s);
    }
    assert!(matches!(c.crown_start(sa, &kw, "worktree"), Response::AgentStarted { .. }));
    wait_until(Duration::from_secs(15), "the worker's start to land", || {
        c.board().live_agent(w).is_some()
    });
    let ws = c.board().live_agent(w).unwrap().id;
    std::thread::sleep(Duration::from_millis(500));
    h.prompt_turn(&mut c, ws);
    h.prompt_turn(&mut c, sp);
    let crown = Principal::Agent { session: sa };
    let deny = |c: &mut TestClient, key: &str, request: &str, text: &str| {
        let seen = c.agent_read(sa, key).unwrap().seen;
        Command::AgentDenyPermission {
            key: key.into(),
            seen,
            request: request.into(),
            text: text.into(),
        }
    };

    // ---- a person's agent: no wake, no request, no denial ------------------
    let theirs = stop_on(&h, &mut c, sp, "cargo publish");
    let needs = c.agent_read(sa, &kp).unwrap().needs_you.unwrap();
    assert_eq!((needs.reason.as_str(), needs.request), ("permission", None));
    let cmd = deny(&mut c, &kp, "permission:0-0", "No.");
    let Response::Err { message } = c.send(crown.clone(), cmd) else { panic!("denied") };
    assert!(message.contains("a person started"), "{message}");

    // ---- the crown's worker: woken, and the card still needs the person ----
    let held = stop_on(&h, &mut c, ws, "cargo publish");
    let wake = format!("{kw} \"worker\" stops on a permission prompt");
    wait_until(Duration::from_secs(10), "the permission's wake", || typed().contains(&wake));
    assert!(!typed().contains("cargo publish"), "the command never rides a wake");
    assert!(!typed().contains(&format!("{kp} \"the person's\" stops")), "nor a person's agent");
    h.prompt_turn(&mut c, sa);
    let needs = c.agent_read(sa, &kw).unwrap().needs_you.unwrap();
    let asks = needs.permission.expect("what it asks");
    assert_eq!(asks.command.as_deref(), Some("cargo publish"));
    assert_eq!(asks.summary.as_deref(), Some("Publish the crate"));
    let request = needs.request.expect("the crown may refuse it");

    // ---- refused with words: Claude Code reads a deny and its message ------
    let words = "Do not publish. Commit on the branch and end the turn.";
    let cmd = deny(&mut c, &kw, &request, words);
    let sock = h.paths.orch_sock();
    let by = crown.clone();
    let call = std::thread::spawn(move || TestClient::connect(&sock).send(by, cmd));
    let out: Value = serde_json::from_str(&said(held)).unwrap();
    let decision = &out["hookSpecificOutput"]["decision"];
    assert_eq!((&decision["behavior"], &decision["message"]), (&json!("deny"), &json!(words)));
    assert!(!call.is_finished(), "the receipt waits for the prompt to leave");
    // The agent goes on in the same turn: its next call is what says so.
    let next = json!({ "tool_name": "Bash", "tool_use_id": "toolu_next" }).to_string();
    hook_send(&h.paths.hook_sock(), &ws.to_string(), "PreToolUse", &next);
    let reply = call.join().unwrap();
    let Response::AgentPermissionDenied { outcome, reason, .. } = &reply else {
        panic!("{reply:?}")
    };
    assert_eq!((outcome.as_str(), reason), ("redirected", &None));
    c.await_state(ws, "going on", |s| *s == SessionState::Running);
    assert_eq!(feed_count_with(&h, "deny_permission", w, "\"redirected\""), 1);
    let touches = c.crown_touches();
    assert!(touches.iter().any(|t| t.ticket == w && t.action == "denied permission"));

    // ---- the person's own prompt heard nothing through all of it -----------
    let Response::Err { message } = ({
        let cmd = deny(&mut c, &kw, &request, words);
        c.send(crown, cmd)
    }) else {
        panic!("a second denial of one prompt")
    };
    assert!(message.contains("not stopped on a permission"), "{message}");
    hook_send(&h.paths.hook_sock(), &sp.to_string(), "PostToolUse", &next);
    c.await_state(sp, "the person allowed it", |s| *s == SessionState::Running);
    let mut theirs = theirs;
    let _ = theirs.kill();
    assert_eq!(said(theirs), "", "no decision was written for it");
}
