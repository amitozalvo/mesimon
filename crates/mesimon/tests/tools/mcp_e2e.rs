//! T-84: the board tools a mesimon-spawned session gets, the tier that keeps
//! everything else out of reach, the guards that stop the agent and `automove`
//! fighting over a card, and the write gate.
//!
//! Real tmux, an in-process daemon, the real built binary driven as Claude
//! Code drives it: `mesimon mcp` as a stdio subprocess speaking JSON-RPC.

// Integration-test crate: `allow-unwrap-in-tests` only reaches items marked
// #[test], not the helpers beside them, so the D26 exemption is stated here.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;
use common::*;

use std::io::BufRead;
use std::io::Write;
use std::process::{Command as Proc, Stdio};
use std::time::{Duration, Instant};

use mesimon_core::board::SessionKind;
use mesimon_core::command::{Command, Response};
use mesimon_core::Principal;
use serde_json::{json, Value};

/// Send the actual old envelope (no capability field), or an unsupported
/// contract. Do not use TestClient's current-reader envelope or unwrap rules.
pub(crate) fn compatibility_call(
    c: &mut TestClient,
    session: uuid::Uuid,
    command: Command,
    protocol: Option<u32>,
) -> Value {
    compatibility_send(c, session, serde_json::to_value(command).unwrap(), protocol)
}

/// [`compatibility_call`], the command as another build spells it.
fn compatibility_send(
    c: &mut TestClient,
    session: uuid::Uuid,
    command: Value,
    protocol: Option<u32>,
) -> Value {
    let principal = serde_json::to_value(Principal::Agent { session }).unwrap();
    let mut wire = json!({ "principal": principal, "command": command });
    if let Some(protocol) = protocol {
        wire["mcp_protocol"] = json!(protocol);
    }
    writeln!(c.write, "{wire}").unwrap();
    let mut line = String::new();
    c.read.read_line(&mut line).unwrap();
    serde_json::from_str(&line).unwrap()
}

#[test]
fn old_mcp_receipts_remain_readable_and_incompatible_writes_do_not_happen() {
    let Some(h) = Harness::boot("mcp-compat", Some("#!/bin/sh\ncat >/dev/null\n")) else {
        return;
    };
    let mut c = h.client("mcp-compat");
    let own = c.create_ticket("coordinate");
    assert!(matches!(
        c.request(Command::WriteNote {
            ticket: own,
            note: None,
            text: "crown brief".into(),
            rev: None,
        }),
        Response::NoteWritten { .. }
    ));
    let other = c.create_ticket("original title");
    let key = c.board().ticket(other).unwrap().short_key.clone();
    let sid = c.spawn_claude(own);
    assert!(matches!(c.request(Command::CrownTicket { id: own }), Response::Ok));

    // This subset freezes the beta.13 reader at the changed surfaces: no
    // new receipt variants, and vocabulary fields are required, not optional.
    #[derive(serde::Deserialize, Debug)]
    #[serde(tag = "resp", rename_all = "snake_case")]
    #[allow(dead_code)]
    enum LegacyResponse {
        AgentTicket { ticket: LegacyTicket },
        NoteWritten { note: Option<ulid::Ulid> },
        AgentRaised { reason: String, board_version: u64 },
        AgentCreated { key: String, column: String, board_version: u64, replayed: bool },
        Err { message: String },
    }
    #[derive(serde::Deserialize, Debug)]
    #[allow(dead_code)]
    struct LegacyTicket {
        key: String,
        title: String,
        allowed_columns: Vec<String>,
        allowed_tags: Vec<Value>,
        seen: String,
    }
    let legacy = |value: &Value| {
        serde_json::from_value::<LegacyResponse>(value.clone())
            .unwrap_or_else(|e| panic!("old reader failed: {e}: {value}"))
    };
    // A write before the first own read must not acquire a CrownRules
    // wrapper the old reader cannot parse, or lose its successful receipt.
    let written = compatibility_call(
        &mut c,
        sid,
        Command::AgentWriteNote { key: Some(key.clone()), note: None, text: "kept once".into() },
        None,
    );
    assert!(matches!(legacy(&written), LegacyResponse::NoteWritten { note: Some(_) }));
    let own_read = compatibility_call(&mut c, sid, Command::AgentGetTicket { full: false }, None);
    legacy(&own_read);
    assert!(own_read["ticket"]["crown"].is_string(), "stripped rules were not told");
    let read = compatibility_call(
        &mut c,
        sid,
        Command::AgentReadTicket { key: key.clone(), full: false, plan: false },
        None,
    );
    legacy(&read);
    let renamed = compatibility_call(
        &mut c,
        sid,
        Command::AgentRenameTicket {
            key: key.clone(),
            title: "legacy rename".into(),
            seen: Some(read["ticket"]["seen"].as_str().unwrap().into()),
        },
        None,
    );
    legacy(&renamed);
    assert_eq!(renamed["ticket"]["title"], "legacy rename");
    assert_eq!(renamed["ticket"]["notes"].as_array().unwrap().len(), 1);
    // T-1072: the crown's filing carries its new stamp beside the fields an
    // old reader knows, which reads it as it read the answer before.
    let filed = compatibility_call(
        &mut c,
        sid,
        Command::AgentCreateTicket {
            title: "legacy filing".into(),
            column: None,
            description: None,
            tags: Vec::new(),
            idempotency_key: None,
            tier: None,
            workspace: Some("worktree".into()),
        },
        None,
    );
    assert!(matches!(legacy(&filed), LegacyResponse::AgentCreated { replayed: false, .. }));
    assert!(filed["seen"].as_str().is_some_and(|s| s.starts_with("receipt:")), "{filed}");

    // Protocol 1 shims remain supported alongside protocol 0 and current MCP_PROTOCOL.
    let p1_read = compatibility_call(&mut c, sid, Command::AgentGetTicket { full: false }, Some(1));
    assert_eq!(p1_read["resp"], "agent_ticket", "{p1_read}");
    assert!(p1_read["ticket"]["crown"].is_string(), "protocol zero cannot settle delivery");
    for protocol in 1..=6 {
        let read = compatibility_call(
            &mut c,
            sid,
            Command::AgentGetTicket { full: false },
            Some(protocol),
        );
        assert_eq!(read["rules"], mesimon_core::mcp::CROWN_RULES_AT);
        let ticket = &read["inner"]["ticket"];
        assert!(ticket["key_about"].is_string());
        for field in ["description", "allowed_columns", "allowed_tags"] {
            assert_eq!(ticket.get(field).is_some(), protocol < 6, "protocol {protocol} {field}");
        }
    }
    // A reader newer than the daemon (T-1889) gets the newest shape it has.
    let newer = Some(mesimon_core::command::MCP_PROTOCOL + 1);
    let future = compatibility_call(&mut c, sid, Command::AgentGetTicket { full: false }, newer);
    assert_eq!(future["inner"]["resp"], "agent_ticket", "{future}");
    assert!(future["inner"]["ticket"].get("allowed_tags").is_none(), "{future}");

    // Own-ticket writes from an older shim still get the plain receipt.
    let p4 = compatibility_call(
        &mut c,
        sid,
        Command::AgentWriteNote { key: None, note: None, text: "legacy own note".into() },
        Some(4),
    );
    assert_eq!(p4["rules"], mesimon_core::mcp::CROWN_RULES_AT);
    assert!(matches!(legacy(&p4["inner"]), LegacyResponse::NoteWritten { note: Some(_) }));
    let p5 = compatibility_call(
        &mut c,
        sid,
        Command::AgentWriteNote { key: None, note: None, text: "revision receipt".into() },
        Some(5),
    );
    assert_eq!(p5["rules"], mesimon_core::mcp::CROWN_RULES_AT);
    assert_eq!(p5["inner"]["resp"], "agent_note_written");
    assert!(p5["inner"]["rev"].is_string() && p5["inner"].get("seen").is_none());

    // An argument a newer shim has and this daemon does not is refused by
    // name before dispatch, where serde alone would drop it and rename.
    let refused = compatibility_send(
        &mut c,
        sid,
        json!({
            "cmd": "agent_rename_ticket",
            "key": key,
            "title": "must not happen",
            "seen": renamed["ticket"]["seen"],
            "only_if": "still open",
        }),
        newer,
    );
    let LegacyResponse::Err { message } = legacy(&refused) else { panic!("{refused}") };
    assert!(message.contains("daemon is older than this session's Mesimon binary"));
    assert!(message.contains("`only_if`") && message.contains("not applied"));
    assert!(message.contains("U on the board"));
    assert!(message.contains("raise_hand"));
    assert!(!message.to_lowercase().contains("sleep"));
    assert_eq!(c.board().ticket(other).unwrap().title, "legacy rename");

    // A post-beta.13 command carrying no reader capability is also stopped
    // before it could place a hold on the train.
    let hold = compatibility_call(
        &mut c,
        sid,
        Command::AgentHoldTicket {
            key: key.clone(),
            hold: true,
            seen: Some(renamed["ticket"]["seen"].as_str().unwrap().into()),
        },
        None,
    );
    let LegacyResponse::Err { message } = legacy(&hold) else { panic!("{hold}") };
    assert!(message.contains("not applied"));
    assert!(message.contains("Sleeping and waking"));
    assert!(message.contains("raise_hand"));
    assert!(!message.contains("handover"));
    assert!(!c.board().ticket(other).unwrap().manual_merge);
    for (protocol, reason) in [
        (None, "Please sleep and wake this agent to refresh its tools"),
        (newer, "Please press U on the board to hand over the daemon"),
    ] {
        let hand = compatibility_call(
            &mut c,
            sid,
            Command::AgentHand { reason: reason.into(), id: None, edit: Default::default() },
            protocol,
        );
        let receipt = |reply: &Value| {
            if protocol.is_some() {
                assert_eq!(reply["rules"], mesimon_core::mcp::CROWN_RULES_AT);
                reply["inner"].clone()
            } else {
                reply.clone()
            }
        };
        let hand = receipt(&hand);
        assert_eq!(hand["resp"], "agent_hand_receipt", "{hand}");
        assert_eq!(hand["status"], "opened");
        assert_eq!(hand["reason"], reason);
        let raised = compatibility_call(
            &mut c,
            sid,
            Command::AgentRaiseHand { reason: reason.into() },
            protocol,
        );
        assert!(
            matches!(legacy(&receipt(&raised)), LegacyResponse::AgentRaised { reason: kept, .. } if kept == reason)
        );
    }
}

// ------------------------------------------------------------ the wire

fn notices_of(resp: &Response) -> Vec<String> {
    match resp {
        Response::Board { notices, .. } => notices.iter().map(|n| n.kind.clone()).collect(),
        other => panic!("expected board, got {other:?}"),
    }
}

fn wait_for_column(c: &mut TestClient, ticket: ulid::Ulid, want: &str, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        let board = board_of(c.request(Command::Snapshot));
        if board.ticket(ticket).unwrap().column == want {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{what}: never reached {want}; column={} sessions={:?}",
            board.ticket(ticket).unwrap().column,
            board.sessions.iter().map(|s| (&s.state, &s.confidence)).collect::<Vec<_>>()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// `automove` is edge-triggered on session-state transitions, so a test that
/// wants it to fire has to actually move the session — sending a second
/// `UserPromptSubmit` to an already-`Running` session produces no edge and no
/// move, and an assertion resting on that would pass for the wrong reason.
fn wait_for_idle(c: &mut TestClient, sid: uuid::Uuid, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        let board = board_of(c.request(Command::Snapshot));
        let rec = board.sessions.iter().find(|s| s.id == sid).unwrap();
        if matches!(rec.state, mesimon_core::board::SessionState::Idle { .. }) {
            return;
        }
        assert!(Instant::now() < deadline, "{what}: session never went idle ({:?})", rec.state);
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// End the turn and start another — the only way to produce a fresh `Running`
/// edge, and therefore the only way to make `automove` consider a move.
fn turn(c: &mut TestClient, hook_sock: &std::path::Path, sid: uuid::Uuid, what: &str) {
    hook_send(hook_sock, &sid.to_string(), "Stop", r#"{"stop_hook_active":false}"#);
    wait_for_idle(c, sid, what);
    hook_send(hook_sock, &sid.to_string(), "UserPromptSubmit", r#"{"session_id":"x"}"#);
}

// ------------------------------------------------------------------ the test

#[test]
fn agent_board_tools_tier_and_collisions() {
    if !common::require_tmux() {
        return;
    }
    let fixture = common::TestFixture::new("mcp");
    let dir = fixture.dir.clone();
    std::fs::create_dir_all(&dir).unwrap();
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();

    let paths = fixture.paths(&repo);
    let sock = paths.orch_sock();
    let hook_sock = paths.hook_sock();
    let tmux_sock = paths.tmux_sock();
    let state_dir = paths.state_dir.clone();

    let stub = dir.join("claude-stub.sh");
    std::fs::write(&stub, "#!/bin/sh\ntrap 'exit 0' TERM\nwhile true; do sleep 1; done\n").unwrap();
    std::fs::set_permissions(&stub, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();

    fixture.set_env("MESIMON_HOOK_BIN", env!("CARGO_BIN_EXE_mesimon"));
    fixture.set_env("MESIMON_CLAUDE_BIN", &stub);
    // The no-undo window, widened past this test's wall clock so the guard is
    // certainly armed at every step. Its expiry is a `movegate` unit test —
    // sleeping out a real window here would only buy flakiness.
    fixture.set_env("MESIMON_PINGPONG_MS", "600000");
    // The registry is built by hand below, from nothing: decline the starter
    // tags a fresh board is otherwise offered.
    fixture.set_env("MESIMON_NO_TAG_SEED", "1");

    let daemon_repo = repo.clone();
    let daemon = fixture.daemon(&daemon_repo);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !sock.exists() {
        assert!(Instant::now() < deadline, "daemon socket never appeared");
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut c = TestClient::connect(&sock);

    let _ = c.request(Command::CreateTicket {
        column: "TODO".into(),
        title: "the work".into(),
        workspace: None,
        tier: None,
    });
    // REVIEW takes no new tickets (T-764): the decoy is minted and moved.
    let Response::Created { id: decoy } = c.request(Command::CreateTicket {
        column: "TODO".into(),
        title: "decoy".into(),
        workspace: None,
        tier: None,
    }) else {
        panic!("decoy")
    };
    let moved = c.request(Command::MoveTicket { id: decoy, column: "REVIEW".into(), before: None });
    assert!(matches!(moved, Response::Ok), "{moved:?}");
    let board = board_of(c.request(Command::Snapshot));
    let ticket = board.tickets.iter().find(|t| t.title == "the work").unwrap().id;
    let key = board.ticket(ticket).unwrap().short_key.clone();

    let sid = match c.request(Command::SpawnSession {
        ticket,
        kind: SessionKind::Claude,
        submit_prompt: false,
        plan: false,
    }) {
        Response::Spawned { id, .. } => id,
        other => panic!("spawn failed: {other:?}"),
    };

    // ---- the config travels on argv and is installed nowhere -------------
    let board = board_of(c.request(Command::Snapshot));
    let rec = board.sessions.iter().find(|s| s.id == sid).unwrap();
    // On the mod road (T-577) the mod registers the tools: no blob at all,
    // the tier on the pane (`launch_tools`).
    if test_road() == "hooks" {
        let i = rec.argv.iter().position(|a| a == "--mcp-config").expect("--mcp-config");
        let blob: Value = serde_json::from_str(&rec.argv[i + 1]).unwrap();
        assert_eq!(blob["mcpServers"]["mesimon"]["type"], "stdio");
    }
    assert_eq!(launch_tools(&tmux_sock, rec).as_deref(), Some("full"));
    // The three files mesimon must never have written, and the one it must not
    // have created in the repo. This is the whole of "only for sessions
    // mesimon created": there is nowhere else for the config to have come from.
    for forbidden in
        [repo.join(".mcp.json"), repo.join(".claude/settings.local.json"), dir.join(".claude.json")]
    {
        assert!(!forbidden.exists(), "mesimon wrote {forbidden:?}");
    }

    // ---- and the whole surface can be switched off (T-217) ---------------
    // Off means the flag is ABSENT, not an empty config: a session that was
    // never told about mesimon cannot be told about it later, and that is the
    // whole of what the switch promises. A second ticket, because a live
    // pane's argv was fixed at exec and nothing can revise it.
    assert!(matches!(c.request(Command::SetMcpTools { on: false }), Response::Ok));
    let quiet = match c.request(Command::CreateTicket {
        column: "TODO".into(),
        title: "no tools".into(),
        workspace: None,
        tier: None,
    }) {
        Response::Created { id, .. } => id,
        other => panic!("create failed: {other:?}"),
    };
    let quiet_sid = match c.request(Command::SpawnSession {
        ticket: quiet,
        kind: SessionKind::Claude,
        submit_prompt: false,
        plan: false,
    }) {
        Response::Spawned { id, .. } => id,
        other => panic!("spawn failed: {other:?}"),
    };
    let board = board_of(c.request(Command::Snapshot));
    let quiet_rec = board.sessions.iter().find(|s| s.id == quiet_sid).unwrap();
    assert!(
        !quiet_rec.argv.iter().any(|a| a == "--mcp-config"),
        "the switch is off, so the flag is not there at all: {:?}",
        quiet_rec.argv
    );
    assert_eq!(launch_tools(&tmux_sock, quiet_rec), None, "and no tier on the pane");
    // The hooks are untouched — the two flags are different promises, and
    // turning the tools off must not also blind the board to attention: the
    // hook set, or on the mod road the mod, which carries the frames.
    let observed = if test_road() == "hooks" { "--settings" } else { "--plugin-dir" };
    assert!(quiet_rec.argv.iter().any(|a| a == observed), "{:?}", quiet_rec.argv);
    assert!(matches!(c.request(Command::SetMcpTools { on: true }), Response::Ok));

    // ---- the session knows which ticket it is on, from the shell ---------
    // MESIMON_TICKET now reaches a shared-checkout session too; before T-84 it
    // was worktree-only, which is the board default's blind spot.
    // It rides the launcher's `--set`, on the pane's command line on purpose:
    // a ticket key is not a secret, and `ps` naming a pane's ticket is useful.
    // (The user's captured environment is NOT there — shell_env_e2e holds that.)
    let start = tmux(&tmux_sock)
        .args(["list-panes", "-t", &rec.sid16(), "-F", "#{pane_start_command}"])
        .output()
        .expect("tmux list-panes");
    let start = String::from_utf8_lossy(&start.stdout);
    assert!(
        start.contains(&format!("MESIMON_TICKET={key}")),
        "shared-checkout session must carry MESIMON_TICKET: {start}"
    );

    // ---- … and from the model, through the tools ------------------------
    let mut shim = Shim::start(&sock, sid);
    let init = shim.rpc("initialize", json!({"protocolVersion": "2025-11-25"}));
    assert_eq!(init["result"]["serverInfo"]["name"], "mesimon");
    assert!(init["result"].get("instructions").is_none(), "instructions is the injection surface");
    assert_eq!(init["result"]["capabilities"], json!({"tools": {}}));
    shim.notify("notifications/initialized");

    let tools = shim.rpc("tools/list", json!({}));
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "get_ticket",
            "list_board",
            "move_ticket",
            "read_note",
            "read_attachment",
            "write_note",
            "edit_note",
            "create_ticket",
            "tag_ticket",
            "raise_hand",
            "lower_hand",
            // The crown's three (T-411), its start (T-412), its sleep
            // (T-539), its ask (T-413), its answer (T-569), its plan
            // accept (T-582), its merge (T-613), its watch (T-712) and its
            // train hold (T-919): listed on every full-tier session, refused
            // by the daemon on every ticket but the crowned one.
            "rename_ticket",
            "set_workspace",
            "archive_ticket",
            "start_agent",
            "sleep_agent",
            "ask_agent",
            "ask_board",
            // Its answer to a connected assistant's ask (T-2062).
            "answer_assistant",
            "answer_agent",
            "accept_plan",
            // Its refusal of a permission (T-2083): it can allow none.
            "deny_permission",
            "merge_ticket",
            "watch_ticket",
            "hold_ticket",
            "propose_change",
            "sample_agent",
            // mesimon's docs (T-1105), answered by the shim itself.
            "help"
        ]
    );

    // T-1105: the ticket's own question finds the row that answers it, and
    // an empty query lists the topics; the daemon is asked nothing.
    let h =
        shim.call_ok("help", json!({ "query": "how can I change default workspace to worktree" }));
    let text = h["passages"].to_string();
    assert!(text.contains("Workspace [worktree | shared checkout]"), "{h}");
    let h = shim.call_ok("help", json!({}));
    assert_eq!(h["matched"], false);
    assert!(h["topics"].as_array().is_some_and(|t| !t.is_empty()), "{h}");

    let t = shim.call_ok("get_ticket", json!({}));
    assert_eq!(t["key"], key.as_str());
    assert_eq!(t["title"], "the work");
    assert_eq!(t["workspace"], "shared_checkout");
    let allowed: Vec<&str> =
        t["allowed_columns"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    assert!(!allowed.contains(&t["column"].as_str().unwrap()), "current column is not a move");
    assert!(allowed.contains(&"REVIEW"));
    // T-735: a column holding out unticked summary boxes is not offered to a
    // ticket with one, and refuses it if asked; off, it is offered again.
    let set_ticked = |c: &mut TestClient, on| {
        let board = board_of(c.request(Command::Snapshot));
        let mut settings = board.column("REVIEW").unwrap().settings.clone();
        settings.requires_ticked = on;
        assert!(matches!(
            c.request(Command::SetColumnSettings { name: "REVIEW".into(), settings }),
            Response::Ok
        ));
    };
    let allowed_now = |shim: &mut Shim| -> Vec<String> {
        let t = shim.call_ok("get_ticket", json!({}));
        t["allowed_columns"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().into())
            .collect()
    };
    let boxed = match c.request(Command::WriteNote {
        ticket,
        note: None,
        text: "## Summary\n- [ ] left\n".into(),
        rev: None,
    }) {
        Response::NoteWritten { note: Some(id) } => id,
        other => panic!("note write failed: {other:?}"),
    };
    set_ticked(&mut c, true);
    assert!(!allowed_now(&mut shim).contains(&"REVIEW".to_string()));
    let msg = shim.call_err("move_ticket", json!({"to_column": "REVIEW"}));
    assert!(msg.contains("1 summary box is unticked"), "{msg}");
    set_ticked(&mut c, false);
    assert!(allowed_now(&mut shim).contains(&"REVIEW".to_string()));
    assert!(matches!(
        c.request(Command::WriteNote { ticket, note: Some(boxed), text: String::new(), rev: None }),
        Response::NoteWritten { .. }
    ));
    // T-376: the current column's own rules ride along, so the agent can see
    // what the board will do by itself and leave that move to the board.
    assert_eq!(t["column"], "TODO");
    assert_eq!(t["automove"], json!({"on_working": "IN PROGRESS", "on_done": null}));
    assert_eq!(t["tags"], json!([]), "nothing worn yet");
    assert_eq!(t["allowed_tags"], json!([]), "nothing in the registry yet");
    // Before anyone has made a tag there is nothing to wear, and the refusal
    // says where tags come from rather than minting one.
    let msg = shim.call_err("tag_ticket", json!({"name": "bug"}));
    assert!(msg.contains("no tags yet"), "{msg}");

    // ---- tags: worn ones on get_ticket, the registry as allowed_tags -----
    // A person tags the caller's ticket and registers two more names; the
    // agent sees what it wears and every word the board knows, group and all.
    assert!(matches!(
        c.request(Command::SetTag { id: ticket, group: 1, name: Some("BUG".into()) }),
        Response::Ok
    ));
    assert!(matches!(
        c.request(Command::RegisterTag { group: 1, name: "FEAT".into() }),
        Response::Ok
    ));
    assert!(matches!(
        c.request(Command::RegisterTag { group: 2, name: "P1".into() }),
        Response::Ok
    ));
    let t = shim.call_ok("get_ticket", json!({}));
    assert_eq!(t["tags"], json!([{"name": "BUG", "group": 1}]));
    assert_eq!(
        t["allowed_tags"],
        json!([{"name": "BUG", "group": 1}, {"name": "FEAT", "group": 1}, {"name": "P1", "group": 2}])
    );

    // Only the destination that selected BUG holds this ticket.
    let mut settings =
        board_of(c.request(Command::Snapshot)).column("REVIEW").unwrap().settings.clone();
    settings.blocked_tags.push(mesimon_core::board::TagRef { group: 1, name: "BUG".into() });
    assert!(matches!(
        c.request(Command::SetColumnSettings { name: "REVIEW".into(), settings }),
        Response::Ok
    ));
    assert!(!allowed_now(&mut shim).contains(&"REVIEW".to_owned()));
    assert!(shim.call_err("move_ticket", json!({"to_column": "REVIEW"})).contains("BUG"));
    let mut settings =
        board_of(c.request(Command::Snapshot)).column("REVIEW").unwrap().settings.clone();
    settings.blocked_tags.clear();
    assert!(matches!(
        c.request(Command::SetColumnSettings { name: "REVIEW".into(), settings }),
        Response::Ok
    ));

    assert!(allowed_now(&mut shim).contains(&"REVIEW".to_owned()));

    // ---- no tool reads a session, at any tier ---------------------------
    let mut listed = shim.call_ok("list_board", json!({}));
    // The daemon's binary path (T-941) is the checkout's, whose folder a
    // ticket worktree names after its title (T-969's says "session").
    listed["daemon"]["path"] = json!("<binary>");
    let raw = serde_json::to_string(&listed).unwrap();
    for leak in ["session", "argv", "transcript", "cwd", "pid", "claude_session_id"] {
        assert!(!raw.contains(leak), "list_board leaked {leak:?}: {raw}");
    }
    assert!(raw.contains("decoy"), "the board is genuinely visible");

    // ---- create_ticket: a new card, no session, the agent as its author ---
    let made = shim.call_with_meta(
        "create_ticket",
        json!({"title": "  found: flaky test  ", "description": "# Seen\n\nwhile on the work"}),
        "toolu_create_1",
    );
    assert_eq!(made["column"], "TODO", "no column named means the first column");
    assert_eq!(made["replayed"], false);
    // T-1072: no keyed tool is a worker's, so its filing carries no stamp.
    assert!(made.get("seen").is_none(), "a worker's filing: {made}");
    let new_key = made["key"].as_str().unwrap().to_string();
    assert!(new_key.starts_with("T-"), "a key, not an id: {new_key}");
    let board = board_of(c.request(Command::Snapshot));
    let new = board.tickets.iter().find(|t| t.short_key == new_key).expect("the ticket exists");
    assert_eq!(new.title, "found: flaky test", "trimmed, as typed");
    assert_eq!(new.column, "TODO");
    assert_eq!(new.notes.len(), 1, "the description is the first note");
    assert_eq!(new.notes[0].created_by, format!("agent:{sid}"));
    assert!(board.sessions.iter().all(|s| s.ticket != new.id), "a created ticket has no session");
    // The caller's own binding did not move.
    assert_eq!(shim.call_ok("get_ticket", json!({}))["key"], key.as_str());
    // A retry under the same tool-use id is the first receipt, not a second card.
    let again = shim.call_with_meta(
        "create_ticket",
        json!({"title": "  found: flaky test  "}),
        "toolu_create_1",
    );
    assert_eq!(again["key"], new_key.as_str());
    assert_eq!(again["replayed"], true);
    assert!(again.get("seen").is_none(), "nor does its replay: {again}");
    let board = board_of(c.request(Command::Snapshot));
    assert_eq!(board.tickets.iter().filter(|t| t.title == "found: flaky test").count(), 1);
    // A named column is honoured; a column that is not there is refused, and
    // the refusal is an answer the model can read rather than a transport error.
    let in_done = shim.call_ok("create_ticket", json!({"title": "second", "column": "DONE"}));
    assert_eq!(in_done["column"], "DONE");
    // A column a ticket only reaches by moving (T-764) refuses, and says
    // where a new one goes.
    let closed = shim.call_err("create_ticket", json!({"title": "second", "column": "REVIEW"}));
    assert!(closed.contains("REVIEW takes no new tickets: file it in TODO"), "{closed}");
    let refused = shim.call_err("create_ticket", json!({"title": "third", "column": "NOPE"}));
    assert!(refused.contains("no such column"), "{refused}");
    assert!(shim.call_err("create_ticket", json!({})).contains("title"));

    // ---- the default column (T-279): where an unplaced card lands -------
    // A person chooses it in Settings; an agent may not (it would be choosing
    // what the user sees first). Once chosen, an omitted column means that
    // one; a named column is still honoured; a rename carries it; deleting
    // the column puts the first column back. On a column of its own, so the
    // board the rest of this test walks keeps its shape.
    assert!(matches!(
        c.request(Command::AddColumn { name: "INBOX".into(), after: None }),
        Response::Ok
    ));
    assert!(matches!(
        c.send(
            Principal::Agent { session: sid },
            Command::SetDefaultColumn { column: Some("INBOX".into()) }
        ),
        Response::Err { .. }
    ));
    assert!(matches!(
        c.request(Command::SetDefaultColumn { column: Some("NOPE".into()) }),
        Response::Err { .. }
    ));
    assert!(matches!(
        c.request(Command::SetDefaultColumn { column: Some("INBOX".into()) }),
        Response::Ok
    ));
    let landed = shim.call_ok("create_ticket", json!({"title": "unplaced"}));
    assert_eq!(landed["column"], "INBOX", "no column named means the chosen default");
    let placed = shim.call_ok("create_ticket", json!({"title": "placed", "column": "TODO"}));
    assert_eq!(placed["column"], "TODO", "a named column still wins");
    assert!(matches!(
        c.request(Command::RenameColumn { name: "INBOX".into(), to: "LATER".into() }),
        Response::Ok
    ));
    let board = board_of(c.request(Command::Snapshot));
    assert_eq!(board.default_column.as_deref(), Some("LATER"), "a rename carries the default");
    assert_eq!(shim.call_ok("create_ticket", json!({"title": "after rename"}))["column"], "LATER");
    let board = board_of(c.request(Command::Snapshot));
    for t in board.tickets.iter().filter(|t| t.column == "LATER") {
        assert!(matches!(
            c.request(Command::MoveTicket { id: t.id, column: "TODO".into(), before: None }),
            Response::Ok
        ));
    }
    assert!(matches!(c.request(Command::DeleteColumn { name: "LATER".into() }), Response::Ok));
    let board = board_of(c.request(Command::Snapshot));
    assert_eq!(board.default_column, None, "the default goes with its column");
    assert_eq!(
        shim.call_ok("create_ticket", json!({"title": "after delete"}))["column"],
        "TODO",
        "back to the first column"
    );
    // `None` is the first column by choice, and the board's word is the same.
    assert!(matches!(c.request(Command::SetDefaultColumn { column: None }), Response::Ok));
    assert_eq!(board_of(c.request(Command::Snapshot)).landing_column().as_deref(), Some("TODO"));

    // ---- create_ticket wears tags, by name, from the registry -----------
    // Names resolve case-insensitively when that is unambiguous, land on
    // their registry group, and a repeat is one tag, not a refusal.
    let tagged =
        shim.call_ok("create_ticket", json!({"title": "tagged", "tags": ["bug", "P1", "BUG"]}));
    let board = board_of(c.request(Command::Snapshot));
    let made = board.tickets.iter().find(|t| t.short_key == tagged["key"]).expect("minted");
    let worn: Vec<(u8, &str)> = made.tags.iter().map(|r| (r.group, r.name.as_str())).collect();
    assert_eq!(worn, [(1, "BUG"), (2, "P1")]);
    assert_eq!(board.tags.len(), 3, "the registry is the human's; nothing was added to it");
    // A name the board does not know is refused, not minted, and the refusal
    // says where the real names are. Two names on one group are refused too.
    // Either way no card is left behind.
    let before = board.tickets.len();
    let unknown = shim.call_err("create_ticket", json!({"title": "x", "tags": ["NOPE"]}));
    assert!(unknown.contains("no such tag") && unknown.contains("allowed_tags"), "{unknown}");
    let clash = shim.call_err("create_ticket", json!({"title": "x", "tags": ["BUG", "FEAT"]}));
    assert!(clash.contains("one tag per group"), "{clash}");
    let shaped = shim.call_err("create_ticket", json!({"title": "x", "tags": "BUG"}));
    assert!(shaped.contains("array"), "{shaped}");
    assert_eq!(board_of(c.request(Command::Snapshot)).tickets.len(), before, "nothing minted");

    // ---- tag_ticket: the user's vocabulary, worn but never written -------
    // Two more names, the same word on two axes, so the ambiguity has a case.
    for (group, name) in [(3u8, "frontend"), (4u8, "frontend")] {
        assert!(matches!(
            c.request(Command::RegisterTag { group, name: name.into() }),
            Response::Ok
        ));
    }
    let registry_before = board_of(c.request(Command::Snapshot)).tags.clone();
    assert_eq!(registry_before.len(), 5);
    let t = shim.call_ok("get_ticket", json!({}));
    assert_eq!(t["tags"], json!([{"name": "BUG", "group": 1}]), "what the person put on");
    assert_eq!(t["allowed_tags"].as_array().unwrap().len(), 5);
    // One per axis: the groupmate comes off, and the receipt says so. The
    // agent's spelling is not what is stored — the registry's is.
    let worn = shim.call_ok("tag_ticket", json!({"name": "feat"}));
    assert_eq!(worn["tags"], json!([{"name": "FEAT", "group": 1}]));
    assert_eq!(worn["replaced"], "BUG");
    assert!(board_of(c.request(Command::Snapshot)).ticket(ticket).unwrap().wears(1, "FEAT"));
    // Wearing what is worn: no change, no error, no groupmate named.
    let worn = shim.call_ok("tag_ticket", json!({"name": "FEAT"}));
    assert_eq!(worn["tags"], json!([{"name": "FEAT", "group": 1}]));
    assert!(worn["replaced"].is_null());
    // A name on two axes needs the axis said; said, it lands.
    let msg = shim.call_err("tag_ticket", json!({"name": "frontend"}));
    assert!(msg.contains("(3, 4)") && msg.contains("group"), "{msg}");
    let worn = shim.call_ok("tag_ticket", json!({"name": "frontend", "group": 3}));
    assert_eq!(
        worn["tags"],
        json!([{"name": "FEAT", "group": 1}, {"name": "frontend", "group": 3}])
    );
    // A word the user never chose is refused, not registered; so is a real
    // word on the wrong axis.
    let msg = shim.call_err("tag_ticket", json!({"name": "invented-by-agent"}));
    assert!(msg.contains("no such tag") && msg.contains("allowed_tags"), "{msg}");
    let msg = shim.call_err("tag_ticket", json!({"name": "bug", "group": 2}));
    assert!(msg.contains("in group 2"), "{msg}");
    // Taking one off, and taking it off again: idempotent, no error.
    let worn = shim.call_ok("tag_ticket", json!({"name": "FEAT", "remove": true}));
    assert_eq!(worn["tags"], json!([{"name": "frontend", "group": 3}]));
    let worn = shim.call_ok("tag_ticket", json!({"name": "FEAT", "remove": true}));
    assert_eq!(worn["tags"], json!([{"name": "frontend", "group": 3}]));
    // Through all of it the registry did not move: same five, same order.
    assert_eq!(board_of(c.request(Command::Snapshot)).tags, registry_before);

    // ---- the never-tier, on the wire ------------------------------------
    // Not "there is no tool for it" — the daemon refuses the command even when
    // it is handed one directly, which is what makes the tool list a summary
    // of the policy rather than the policy itself.
    let agent = Principal::Agent { session: sid };
    for forbidden in [
        Command::SpawnSession {
            ticket,
            kind: SessionKind::Bash,
            submit_prompt: false,
            plan: false,
        },
        Command::KillSession { id: sid },
        Command::DeleteTicket { id: ticket, discard_worktree: true },
        Command::ArchiveTicket { id: ticket },
        Command::RenameTicket { id: ticket, title: "hijacked".into() },
        Command::MoveTicket { id: ticket, column: "DONE".into(), before: None },
        // The human's tag commands: this one registers on the fly, and the
        // registry is the user's.
        Command::SetTag { id: ticket, group: 1, name: Some("hijacked".into()) },
        Command::RegisterTag { group: 4, name: "hijacked".into() },
        // Where its own cards land by default (T-279): the user's to choose.
        Command::SetDefaultColumn { column: Some("DONE".into()) },
        Command::Snapshot,
        Command::Shutdown,
    ] {
        let label = format!("{forbidden:?}");
        match c.send(agent.clone(), forbidden) {
            Response::Err { message } => {
                assert!(message.contains("agent"), "{label}: unhelpful refusal {message:?}")
            }
            other => panic!("{label} must be refused for an agent, got {other:?}"),
        }
    }
    // A local client cannot borrow the agent path either.
    match c.request(Command::AgentGetTicket { full: false }) {
        Response::Err { .. } => {}
        other => panic!("agent commands need an agent principal, got {other:?}"),
    }

    // ---- move_ticket, and the idempotency replay -------------------------
    let moved = shim.call_with_meta("move_ticket", json!({"to_column": "REVIEW"}), "toolu_01");
    assert_eq!(moved["column"], "REVIEW");
    assert_eq!(moved["replayed"], false);
    assert_eq!(board_of(c.request(Command::Snapshot)).ticket(ticket).unwrap().column, "REVIEW");
    // The rules follow the column, not the ticket: in REVIEW it is the
    // turn's start that moves it, and the end of a turn does nothing. The
    // last box ticked sends it on (T-2065), a rule TODO's answer above does
    // not carry.
    assert_eq!(
        shim.call_ok("get_ticket", json!({}))["automove"],
        json!({
            "on_working": "IN PROGRESS",
            "on_done": null,
            "on_merged": "DONE",
            "on_ticked": "DONE"
        })
    );

    // The retry after a dropped connection: the same tool-use id must replay
    // the first answer, never move the card a second time.
    let _ = c.request(Command::MoveTicket { id: ticket, column: "TODO".into(), before: None });
    let again = shim.call_with_meta("move_ticket", json!({"to_column": "REVIEW"}), "toolu_01");
    assert_eq!(again["replayed"], true, "a repeated tool-use id must replay");
    assert_eq!(
        board_of(c.request(Command::Snapshot)).ticket(ticket).unwrap().column,
        "TODO",
        "a replayed call must not move the card again"
    );

    // ---- refusals the model can act on ----------------------------------
    let msg = shim.call_err("move_ticket", json!({"to_column": "NO SUCH COLUMN"}));
    assert!(msg.contains("no such column"), "{msg}");

    // ---- the collision: an agent move vs automove ------------------------
    //
    // Session transitions are scarce here on purpose: the attention machine
    // has its own flap guard (>4 committed changes in 20 s pins it at Low
    // confidence, and `automove` refuses to move on Low). So this drives the
    // minimum number of turns and gets both directions of the collision out
    // of them.
    //
    // First, the positive control. The card is in TODO because a human put it
    // there; a `Running` edge drags a TODO ticket to IN PROGRESS, and that is
    // not an undo of REVIEW → TODO, so it must go through. A guard that
    // refused this would be worse than no guard: the board would just stop
    // working.
    hook_send(&hook_sock, &sid.to_string(), "SessionStart", r#"{"source":"startup"}"#);
    hook_send(&hook_sock, &sid.to_string(), "UserPromptSubmit", r#"{"session_id":"x"}"#);
    wait_for_column(&mut c, ticket, "IN PROGRESS", "running after a human park");

    // That move was made by `automove`, so the agent may not now undo it —
    // and the refusal has to name what it is protecting, because an agent
    // told only "no" will simply try again.
    let msg = shim.call_err("move_ticket", json!({"to_column": "TODO"}));
    assert!(msg.contains("undo"), "the refusal must name what it protects: {msg}");

    // A different destination is not an undo. The agent says it is done.
    let moved = shim.call_ok("move_ticket", json!({"to_column": "REVIEW"}));
    assert_eq!(moved["column"], "REVIEW");

    // Now the other direction: work resumes, and `automove` would drag a
    // REVIEW ticket back to IN PROGRESS on the `Running` edge — the exact
    // reverse of the move the agent just made. That is the flap.
    turn(&mut c, &hook_sock, sid, "agent said review");
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(
        board_of(c.request(Command::Snapshot)).ticket(ticket).unwrap().column,
        "REVIEW",
        "automove must not undo the move the agent just made"
    );

    // ---- the flap fuse ---------------------------------------------------
    // Six automatic moves of one ticket inside the window suspend automation
    // for it. Alternating agent moves are not caught by the no-undo rule —
    // that only fires against a DIFFERENT principal — so the fuse is what
    // stops a card oscillating, and it is the protection that will still hold
    // for whatever automation M5 adds.
    for i in 0..8 {
        let dest = if i % 2 == 0 { "REVIEW" } else { "IN PROGRESS" };
        let _ =
            shim.rpc("tools/call", json!({"name":"move_ticket","arguments":{"to_column":dest}}));
    }
    assert!(
        notices_of(&c.request(Command::Snapshot)).contains(&"automation_suspended".to_string()),
        "a blown fuse must be visible on the board, not silent"
    );
    let msg = shim.call_err("move_ticket", json!({"to_column": "DONE"}));
    assert!(msg.contains("suspended"), "{msg}");
    // A move by hand clears it, and the notice goes away with it.
    let _ = c.request(Command::MoveTicket { id: ticket, column: "TODO".into(), before: None });
    assert!(
        !notices_of(&c.request(Command::Snapshot)).contains(&"automation_suspended".to_string()),
        "moving by hand must clear the suspension"
    );
    // Not the column it just came from — that would be an undo, which is a
    // different rule and would pass for the wrong reason.
    let moved = shim.call_ok("move_ticket", json!({"to_column": "IN PROGRESS"}));
    assert_eq!(moved["column"], "IN PROGRESS", "the fuse is cleared, not permanent");

    // ---- the write gate --------------------------------------------------
    let board_file = repo.join(".mesimon/board/tickets").join(&key).join("ticket.toml");
    assert!(board_file.is_file(), "the ticket file exists to be protected");
    let denied =
        gate_verdict(&hook_sock, sid, &repo, &state_dir, &board_file.display().to_string());
    assert_eq!(
        denied["hookSpecificOutput"]["permissionDecision"], "deny",
        "a structured write into .mesimon/ must be refused: {denied}"
    );
    let reason = denied["hookSpecificOutput"]["permissionDecisionReason"].as_str().unwrap();
    assert!(reason.contains("mesimon"), "the denial must say who refused: {reason}");
    // The state dir too.
    let denied = gate_verdict(
        &hook_sock,
        sid,
        &repo,
        &state_dir,
        &state_dir.join("sessions.json").display().to_string(),
    );
    assert_eq!(denied["hookSpecificOutput"]["permissionDecision"], "deny");
    // T-1644: the state root's machine files, in the state root's words; this
    // board's worktrees are the agent's own.
    let state_root = state_dir.parent().unwrap();
    for machine in ["CROWN.md", "tiers.toml", "team/device.toml"] {
        let denied = gate_verdict(
            &hook_sock,
            sid,
            &repo,
            &state_dir,
            &state_root.join(machine).display().to_string(),
        );
        assert_eq!(
            denied["hookSpecificOutput"]["permissionDecisionReason"],
            mesimon_core::verdict::RuleId::StateRoot.reason(),
            "{machine}: {denied}"
        );
    }
    let own = state_dir.join("worktrees/T-1/api/src/lib.rs");
    std::fs::create_dir_all(own.parent().unwrap()).unwrap();
    let out = gate_raw(&hook_sock, sid, &repo, &state_dir, &own.display().to_string());
    assert!(out.is_empty(), "a worktree leg is the agent's own, got {out:?}");
    // …and ordinary source is silent. Empty stdout, never `{"decision":"ask"}`:
    // `ask` collapses to a deny in headless, which would refuse every edit.
    let out = gate_raw(
        &hook_sock,
        sid,
        &repo,
        &state_dir,
        &repo.join("src/main.rs").display().to_string(),
    );
    assert!(out.is_empty(), "the gate must have no opinion on ordinary writes, got {out:?}");

    // T-1238: `mesimon gate --provider agy` refuses board and state writes
    // (including the session's own `--add-dir` folder) as `{"decision":"deny","reason":"…"}`
    // and prints zero bytes on ordinary or worktree writes.
    let agy_session_hooks = state_dir.join("agy").join(sid.to_string()).join(".agents/hooks.json");
    std::fs::create_dir_all(agy_session_hooks.parent().unwrap()).unwrap();
    let agy_wt = state_dir.join("worktrees/T-1/src/lib.rs");
    std::fs::create_dir_all(agy_wt.parent().unwrap()).unwrap();
    for (tool, field, target) in [
        ("write_to_file", "TargetFile", board_file.display().to_string()),
        ("write_file", "Path", agy_session_hooks.display().to_string()),
        ("sed_file", "target_file", state_dir.join("sessions.json").display().to_string()),
        ("notebook_edit", "NotebookPath", board_file.display().to_string()),
        (
            "write_file",
            "Path",
            state_dir.parent().unwrap().join("team/device.toml").display().to_string(),
        ),
    ] {
        let out = gate_agy_raw(&hook_sock, sid, &repo, &state_dir, tool, field, &target);
        let denied: Value = serde_json::from_str(&out).expect("agy deny json");
        assert_eq!(denied["decision"], "deny", "{tool}: {denied}");
        assert!(denied["reason"].as_str().unwrap().contains("mesimon"), "{tool}: {denied}");
    }
    for allowed in [repo.join("src/main.rs"), agy_wt] {
        let out = gate_agy_raw(
            &hook_sock,
            sid,
            &repo,
            &state_dir,
            "write_file",
            "Path",
            &allowed.display().to_string(),
        );
        assert!(out.is_empty(), "agy pass must print nothing, got {out:?}");
    }

    // ---- teardown --------------------------------------------------------
    drop(shim);
    let _ = c.request(Command::Shutdown);
    let _ = daemon.join();
}

/// T-941: `list_board` states the daemon that answers: `Hello`'s build, and
/// the file at its own path now against the one it started from. The file is
/// a stand-in (`MESIMON_DAEMON_EXE`), so the binary every parallel test runs
/// is never touched. A foreground daemon (no restart is ever ours to make)
/// reports all the same, and reading the field moves nothing on the board.
#[test]
fn list_board_states_the_running_daemon() {
    if !common::require_tmux() {
        return;
    }
    let fixture = common::TestFixture::new("mcp-daemon");
    let dir = fixture.dir.clone();
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let paths = fixture.paths(&repo);
    let sock = paths.orch_sock();

    let stub = dir.join("claude-stub.sh");
    std::fs::write(&stub, "#!/bin/sh\ntrap 'exit 0' TERM\nwhile true; do sleep 1; done\n").unwrap();
    std::fs::set_permissions(&stub, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let exe = dir.join("mesimon-standin");
    std::fs::write(&exe, "the daemon's binary").unwrap();

    fixture.set_env("MESIMON_HOOK_BIN", env!("CARGO_BIN_EXE_mesimon"));
    fixture.set_env("MESIMON_CLAUDE_BIN", &stub);
    fixture.set_env("MESIMON_NO_TAG_SEED", "1");
    fixture.set_env("MESIMON_DAEMON_EXE", &exe);
    fixture.set_env("MESIMON_FAKE_BUILD", "0.0.1-fake");
    let daemon = fixture.daemon(&repo);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !sock.exists() {
        assert!(Instant::now() < deadline, "daemon socket never appeared");
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut c = TestClient::connect(&sock);
    let Response::Hello { build, detached, .. } = c.request(Command::Hello {
        version: mesimon_core::command::PROTOCOL_VERSION,
        client: "mcp-daemon-e2e".into(),
    }) else {
        panic!("hello")
    };
    assert!(!detached, "a foreground daemon, which no client may restart");
    let ticket = c.create_ticket("the work");
    let sid = c.spawn_claude(ticket);
    let mut shim = Shim::ready(&sock, sid);

    let fresh = shim.call_ok("list_board", json!({}));
    let version = fresh["board_version"].clone();
    let d = &fresh["daemon"];
    assert_eq!(d["build"], build.as_str(), "the build Hello says: {d}");
    assert_eq!(d["build"], "0.0.1-fake", "{d}");
    assert_eq!(d["path"], exe.display().to_string(), "the file compared is named: {d}");
    assert_eq!(d["binary"], "same", "a fresh boot: {d}");
    assert!(d["started_at"].as_str().unwrap().starts_with('@'), "{d}");
    assert_eq!(d["about"], mesimon_core::mcp::DAEMON_ABOUT);

    // A same-version rebuild: same bytes, a later mtime. The stamp differs,
    // and the build the daemon runs does not move with it.
    let later = std::time::SystemTime::now() + Duration::from_secs(60);
    std::fs::File::options().write(true).open(&exe).unwrap().set_modified(later).unwrap();
    let moved = shim.call_ok("list_board", json!({}));
    assert_eq!(moved["daemon"]["binary"], "differs", "{}", moved["daemon"]);
    assert_eq!(moved["daemon"]["build"], "0.0.1-fake");

    // Gone from its path: the comparison is unavailable, never "differs".
    std::fs::remove_file(&exe).unwrap();
    let gone = shim.call_ok("list_board", json!({}));
    assert_eq!(gone["daemon"]["binary"], "unknown", "{}", gone["daemon"]);

    assert_eq!(gone["board_version"], version, "reading the field changes nothing");

    drop(shim);
    let _ = c.request(Command::Shutdown);
    let _ = daemon.join();
}

/// Run the real `mesimon gate` over a PreToolUse payload and return its stdout.
fn gate_raw(
    hook_sock: &std::path::Path,
    session: uuid::Uuid,
    repo: &std::path::Path,
    state_dir: &std::path::Path,
    file_path: &str,
) -> String {
    let mut child = Proc::new(env!("CARGO_BIN_EXE_mesimon"))
        .args(["gate", "--session", &session.to_string(), "--sock"])
        .arg(hook_sock)
        .arg("--deny-board")
        .arg(repo.join(".mesimon"))
        .arg("--deny-state")
        .arg(state_dir)
        .arg("--deny-root")
        .arg(state_dir.parent().unwrap())
        .arg("--allow")
        .arg(state_dir.join("worktrees"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn gate");
    let payload = json!({
        "hook_event_name": "PreToolUse",
        "tool_name": "Edit",
        "cwd": repo.display().to_string(),
        "tool_input": {"file_path": file_path, "old_string": "a", "new_string": "b"},
    });
    child.stdin.take().unwrap().write_all(payload.to_string().as_bytes()).unwrap();
    let out = child.wait_with_output().expect("gate output");
    assert!(out.status.success(), "the gate always exits 0");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn gate_verdict(
    hook_sock: &std::path::Path,
    session: uuid::Uuid,
    repo: &std::path::Path,
    state_dir: &std::path::Path,
    file_path: &str,
) -> Value {
    let out = gate_raw(hook_sock, session, repo, state_dir, file_path);
    serde_json::from_str(&out).unwrap_or_else(|e| panic!("gate stdout is not json ({e}): {out:?}"))
}

fn gate_agy_raw(
    hook_sock: &std::path::Path,
    session: uuid::Uuid,
    repo: &std::path::Path,
    state_dir: &std::path::Path,
    tool: &str,
    field: &str,
    target: &str,
) -> String {
    let mut child = Proc::new(env!("CARGO_BIN_EXE_mesimon"))
        .args(["gate", "--provider", "agy", "--session", &session.to_string(), "--sock"])
        .arg(hook_sock)
        .arg("--deny-board")
        .arg(repo.join(".mesimon"))
        .arg("--deny-state")
        .arg(state_dir)
        .arg("--deny-root")
        .arg(state_dir.parent().unwrap())
        .arg("--allow")
        .arg(state_dir.join("worktrees"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn agy gate");
    let payload = json!({
        "hookEventName": "PreToolUse",
        "cwd": repo.display().to_string(),
        "toolCall": {"id": "call_1", "name": tool, "args": {field: target}},
    });
    child.stdin.take().unwrap().write_all(payload.to_string().as_bytes()).unwrap();
    let out = child.wait_with_output().expect("agy gate output");
    assert!(out.status.success(), "the agy gate always exits 0");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// A pre-seat-facts shim can stay in a crown pane across U and decode both
/// the additive success receipt and the original error variant with its suffix.
#[test]
fn a_surviving_shim_reads_ask_occupancy_after_handover() {
    let Some(h) = Harness::boot("old-seat-shim", Some(RECORDING_STUB)) else { return };
    let mut c = h.client("old-seat-shim");
    let own = c.create_ticket("coordinate");
    let other = c.create_ticket("standing reviewer");
    let key = c.key_of(other);
    let sid = c.spawn_claude(own);
    let reviewer = c.spawn_claude(other);
    assert!(matches!(c.request(Command::CrownTicket { id: own }), Response::Ok));
    let binary = std::env::var_os("MESIMON_TEST_PRE_SEAT_SHIM")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_mesimon").into());
    let mut shim = Shim::start_binary(&binary, &h.paths.orch_sock(), sid, &[]);
    shim.rpc("initialize", json!({"protocolVersion": "2025-11-25"}));
    shim.notify("notifications/initialized");
    shim.call_ok("get_ticket", json!({}));
    h.restart();
    let mut c = h.client("after-handover");
    let view = shim.call_ok("get_ticket", json!({"key": key}));
    let held = shim.call_ok("ask_agent", json!({"key":key,"seen":view["seen"],"text":"Review A"}));
    assert_eq!(held["asked"]["status"], "queued");
    if std::env::var_os("MESIMON_TEST_PRE_SEAT_SHIM").is_some() {
        assert!(held.get("seat_before").is_none(), "the old renderer omits the added data");
    } else {
        assert_eq!(held["seat_before"]["queued"], 0);
    }
    hook_send(
        &h.paths.hook_sock(),
        &reviewer.to_string(),
        "UserPromptSubmit",
        r#"{"prompt":"work"}"#,
    );
    c.await_state(reviewer, "reviewer working", |s| {
        *s == mesimon_core::board::SessionState::Running
    });
    let view = shim.call_ok("get_ticket", json!({"key":key}));
    let reason = shim.call_err(
        "ask_agent",
        json!({"key":key,"seen":view["seen"],"text":"Review B","deliver":"now","plan":true}),
    );
    assert!(
        reason.contains("mid-turn") && reason.contains("(seat: claude/claude, working, queued:"),
        "{reason}"
    );
}

/// T-1031: sizes are the UTF-8 bytes actually delivered in MCP text blocks,
/// on one fixed fixture. The first rules delivery is measured separately.
#[test]
fn crown_ticket_reply_sizes() {
    let Some(h) = Harness::boot("crown-reply-sizes", Some("#!/bin/sh\ncat >/dev/null\n")) else {
        return;
    };
    let mut c = h.client("crown-reply-sizes");
    let own = c.create_ticket("coordinate");
    let other = c.create_ticket("work");
    let key = c.board().ticket(other).unwrap().short_key.clone();
    for ticket in [own, other] {
        assert!(matches!(
            c.request(Command::WriteNote {
                ticket,
                note: None,
                text: "A worker's brief.\n".repeat(240),
                rev: None,
            }),
            Response::NoteWritten { .. }
        ));
    }
    let sid = c.spawn_claude(own);
    assert!(matches!(c.request(Command::CrownTicket { id: own }), Response::Ok));
    let mut shim = Shim::ready(&h.paths.orch_sock(), sid);
    let first = measured(&mut shim, "own first", "get_ticket", json!({}));
    assert!(first["crown"].as_str().unwrap().contains("crown"));
    let own_read = measured(&mut shim, "own repeated", "get_ticket", json!({}));
    assert!(own_read.get("crown").is_none());
    assert!(own_read.get("asks_sent").is_none());
    assert_eq!(own_read["provider"], "claude");
    assert_eq!(own_read["tier"]["name"], "claude");
    let listed = shim.call_ok("list_board", json!({}));
    let row =
        listed["tickets"].as_array().unwrap().iter().find(|r| r["key"] == own_read["key"]).unwrap();
    assert_eq!(row["provider"], own_read["provider"]);
    assert_eq!(row["tier"], own_read["tier"]["name"]);
    assert!(row.get("queued").is_none() && row.get("in_flight").is_none());
    assert!(own_read.get("description").is_none());
    assert_eq!(own_read["crown_rules_at"], mesimon_core::mcp::CROWN_RULES_AT);
    let explicit = shim.call_ok("get_ticket", json!({"full": true}));
    assert_eq!(explicit["crown"], first["crown"]);
    assert_eq!(explicit["description"], "A worker's brief.\n".repeat(240));
    let read = measured(&mut shim, "keyed read", "get_ticket", json!({"key": key}));
    assert_eq!(read["asks_sent"], 0);
    assert!(read.get("tier").is_none());
    let own_key = own_read["key"].as_str().unwrap();
    let own_keyed = shim.call_ok("get_ticket", json!({"key": own_key}));
    assert_eq!(own_keyed["tier"], json!({"name": "claude", "model": null, "effort": "default"}));
    for field in [
        "description",
        "description_cut",
        "key_about",
        "allowed_tags",
        "allowed_columns",
        "column_descriptions",
        "crown",
    ] {
        assert!(read.get(field).is_none(), "compact read includes {field}: {read}");
    }
    assert!(read["worktree_init"].get("about").is_none());
    assert!(read["summary"].get("about").is_none());
    let full = shim.call_ok("get_ticket", json!({"key": key, "full": true}));
    assert_eq!(full["description"], explicit["description"]);
    assert_eq!(full["seen"], read["seen"], "read shape does not change the stamp");
    assert_eq!(stable_notes(&full["notes"]), stable_notes(&read["notes"]));
    for field in ["title", "column", "workspace", "merge", "tags", "automove", "asks_sent"] {
        assert_eq!(full[field], read[field], "fact {field} survives compaction");
    }
    assert!(full["worktree_init"]["about"].is_string());
    assert!(full["summary"]["about"].is_string());
    assert!(full["allowed_tags"].is_array());
    assert!(full["allowed_columns"].is_array());
    let renamed = measured(
        &mut shim,
        "rename reply",
        "rename_ticket",
        json!({"key": key, "title": "renamed", "seen": read["seen"]}),
    );
    assert_eq!(renamed["crown_rules_at"], mesimon_core::mcp::CROWN_RULES_AT);
    assert_eq!(renamed.as_object().unwrap().len(), 4, "only key, seen, title and rules pointer");
    assert_eq!(renamed["title"], "renamed");
    assert_ne!(renamed["seen"], read["seen"]);

    // Create, replace and delete each hand back the stamp needed by the
    // very next edit. No read between the note write and the rename.
    let mut note = Value::Null;
    for (i, body) in
        ["## Summary\n- [ ] pending", "## Summary\n- [x] complete", ""].iter().enumerate()
    {
        let before = shim.call_ok("get_ticket", json!({"key": key}));
        let written = shim.call_ok("write_note", json!({"key": key, "note": note, "text": body}));
        note = written["note"].clone();
        assert_ne!(written["seen"], before["seen"]);
        assert_eq!(written["deleted"], body.is_empty());
        let updated = shim.call_ok(
            "rename_ticket",
            json!({"key": key, "title": format!("after note {i}"), "seen": written["seen"]}),
        );
        assert_ne!(updated["seen"], written["seen"]);
        let fresh = shim.call_ok("get_ticket", json!({"key": key}));
        if i == 0 {
            assert_eq!(fresh["summary"]["rows"][0]["done"], false);
            assert!(fresh["summary"].get("about").is_none());
        }
        // A ticked box is counted on a routine read, and listed on full (T-1279).
        if i == 1 {
            assert_eq!(fresh["summary"], json!({"ticked": 1}));
            let full = shim.call_ok("get_ticket", json!({"key": key, "full": true}));
            assert_eq!(full["summary"]["rows"][0]["done"], true);
        }
    }

    // An intervening person's write still invalidates a receipt's stamp.
    let written = shim.call_ok("write_note", json!({"key": key, "text": "crown's last note"}));
    assert!(matches!(
        c.request(Command::WriteNote {
            ticket: other,
            note: None,
            text: "a person's change".into(),
            rev: None
        }),
        Response::NoteWritten { .. }
    ));
    for (tool, args) in [
        ("rename_ticket", json!({"key": key, "title": "stale", "seen": written["seen"]})),
        ("move_ticket", json!({"key": key, "to_column": "TODO", "seen": written["seen"]})),
        ("ask_agent", json!({"key": key, "text": "go", "seen": written["seen"]})),
        ("start_agent", json!({"key": key, "workspace": "worktree", "seen": written["seen"]})),
    ] {
        assert!(shim.call_err(tool, args).contains("changed since it was read"), "{tool}");
    }

    // T-1072: the crown's filing, through the shim, hands back the new
    // ticket's stamp, and the next keyed write takes it with no read. A
    // retry under the same tool-use id replays that same stamp, and a
    // person's write stales it, replayed or not, and the write's own.
    let args = json!({"title": "filed by the crown", "workspace": "worktree"});
    let filed = shim.call_with_meta("create_ticket", args.clone(), "toolu_file_1072");
    let filed_key = filed["key"].as_str().unwrap().to_string();
    let filed_seen = filed["seen"].as_str().unwrap().to_string();
    assert!(filed_seen.starts_with("receipt:"), "{filed}");
    assert_ne!(json!(filed_seen), shim.call_ok("get_ticket", json!({"key": filed_key}))["seen"]);
    let renamed = shim.call_ok(
        "rename_ticket",
        json!({"key": filed_key, "title": "filed, renamed", "seen": filed_seen}),
    );
    assert_eq!(renamed["title"], "filed, renamed");
    let again = shim.call_with_meta("create_ticket", args, "toolu_file_1072");
    assert_eq!(again["key"], filed_key.as_str());
    assert_eq!(again["replayed"], true);
    assert_eq!(again["seen"], filed_seen.as_str(), "the first answer's stamp, not a new one");
    let filed_id = c.board().ticket_by_key(&filed_key).unwrap().id;
    assert!(matches!(
        c.request(Command::WriteNote {
            ticket: filed_id,
            note: None,
            text: "a person's change".into(),
            rev: None
        }),
        Response::NoteWritten { .. }
    ));
    for seen in [json!(filed_seen), renamed["seen"].clone()] {
        let refused = shim.call_err(
            "start_agent",
            json!({"key": filed_key, "workspace": "worktree", "seen": seen}),
        );
        assert!(refused.contains("changed since it was read"), "{refused}");
    }
}

fn measured(shim: &mut Shim, label: &str, tool: &str, args: Value) -> Value {
    let r = shim.call(tool, args);
    assert_eq!(r["isError"], false, "{r}");
    let bytes: usize =
        r["content"].as_array().unwrap().iter().map(|b| b["text"].as_str().unwrap().len()).sum();
    println!("{label}: {bytes} text bytes");
    serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap()
}

fn stable_notes(notes: &Value) -> Vec<Value> {
    let mut rows = notes.as_array().unwrap().clone();
    for row in &mut rows {
        row.as_object_mut().unwrap().remove("age_secs");
    }
    rows
}

#[test]
fn compact_note_index_keeps_the_tail_and_stamps_every_revision() {
    let Some(h) = Harness::boot("note-index", Some("#!/bin/sh\ncat >/dev/null\n")) else { return };
    let mut c = h.client("note-index");
    let crown = c.create_ticket("coordinate");
    let worker = c.create_ticket("review");
    let key = c.board().ticket(worker).unwrap().short_key.clone();
    let sid = c.spawn_claude(crown);
    assert!(matches!(c.request(Command::CrownTicket { id: crown }), Response::Ok));
    let mut shim = Shim::start(&h.paths.orch_sock(), sid);
    let mut ids = Vec::new();
    for count in [0, 5, 6, 179] {
        while ids.len() < count {
            let text = if ids.is_empty() {
                "# Brief\n\n## Summary\n- [ ] investigate".into()
            } else {
                format!("# Review {}", ids.len() + 1)
            };
            let Response::NoteWritten { note: Some(id) } =
                c.request(Command::WriteNote { ticket: worker, note: None, text, rev: None })
            else {
                panic!("write worker note")
            };
            ids.push(id);
        }
        let compact = measured(
            &mut shim,
            &format!("crown peer {count} notes"),
            "get_ticket",
            json!({"key": key}),
        );
        let full = shim.call_ok("get_ticket", json!({"key": key, "full": true}));
        let all = full["notes"].as_array().unwrap();
        assert_eq!(json!(all.iter().map(|r| &r["id"]).collect::<Vec<_>>()), json!(ids));
        if count == 6 {
            // A surviving pre-tail shim deserializes the daemon reply and drops unknown fields.
            if let Some(old) = std::env::var_os("MESIMON_TEST_OLD_MCP_BIN") {
                let mut child = Proc::new(old)
                    .args(["mcp", "--sock"])
                    .arg(h.paths.orch_sock())
                    .args(["--session", &sid.to_string(), "--call", "get_ticket"])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap();
                writeln!(child.stdin.take().unwrap(), "{}", json!({"key": key})).unwrap();
                let output = child.wait_with_output().unwrap();
                assert!(output.status.success());
                let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
                let old: Value =
                    serde_json::from_str(reply["content"][0]["text"].as_str().unwrap()).unwrap();
                assert_eq!(
                    stable_notes(&old["notes"]),
                    stable_notes(&full["notes"]),
                    "old shim must show all six notes"
                );
                assert!(old.get("notes_omitted").is_none());
            }
            for protocol in [None, Some(1), Some(2)] {
                let old = compatibility_call(
                    &mut c,
                    sid,
                    Command::AgentReadTicket { key: key.clone(), full: false, plan: false },
                    protocol,
                );
                // Readers 1 and 2 understand the existing CrownRules envelope;
                // the unversioned reader receives the bare ticket.
                let response = if protocol.is_some() {
                    assert_eq!(old["rules"], mesimon_core::mcp::CROWN_RULES_AT);
                    &old["inner"]
                } else {
                    &old
                };
                let read = &response["ticket"];
                assert_eq!(
                    stable_notes(&read["notes"]),
                    stable_notes(&full["notes"]),
                    "protocol {protocol:?}"
                );
                assert!(read.get("notes_omitted").is_none());
                assert_eq!(read.get("description").is_some(), protocol.is_none());
            }
        }
        let omitted = count.saturating_sub(5);
        assert_eq!(compact["notes"].as_array().unwrap().len(), count - omitted);
        assert_eq!(stable_notes(&compact["notes"]), stable_notes(&json!(all[omitted..])));
        assert_eq!(compact.get("notes_omitted").cloned(), (omitted > 0).then(|| json!(omitted)));
        assert!(full.get("notes_omitted").is_none());
        for field in ["seen", "asked", "told_hand", "state"] {
            assert_eq!(compact.get(field), full.get(field));
        }
        if count == 179 {
            assert_eq!(compact["summary"]["rows"][0]["text"], "investigate");
            assert!(matches!(
                c.request(Command::WriteNote {
                    ticket: worker,
                    note: Some(ids[0]),
                    text: "# Revised brief".into(),
                    rev: None,
                }),
                Response::NoteWritten { .. }
            ));
            let fresh = shim.call_ok("get_ticket", json!({"key": key}));
            assert_eq!(stable_notes(&fresh["notes"]), stable_notes(&compact["notes"]));
            assert_ne!(fresh["seen"], compact["seen"]);
            let refusal = shim.call(
                "rename_ticket",
                json!({"key": key, "seen": compact["seen"], "title": "stale edit"}),
            );
            assert_eq!(refusal["isError"], true);
            assert!(
                refusal["content"][0]["text"].as_str().unwrap().contains("changed since"),
                "{refusal}"
            );
        }
    }

    let worker_sid = c.spawn_claude(worker);
    let mut own = Shim::start(&h.paths.orch_sock(), worker_sid);
    measured(&mut own, "worker full 179 notes", "get_ticket", json!({"full": true}));
    for args in [json!({}), json!({"key": key})] {
        let read = measured(&mut own, "worker default 179 notes", "get_ticket", args);
        assert_eq!(read["notes"].as_array().unwrap().len(), 5);
        assert_eq!(read["notes_omitted"], 174);
        assert!(read["description"].as_str().unwrap().contains("Revised brief"));
    }
    let legacy =
        compatibility_call(&mut c, worker_sid, Command::AgentGetTicket { full: false }, Some(3));
    assert_eq!(legacy["ticket"]["notes"].as_array().unwrap().len(), 179);
    assert_eq!(legacy["ticket"]["notes"][0]["id"], json!(ids[0]));
    assert!(matches!(c.request(Command::CrownTicket { id: worker }), Response::Ok));
    let own_keyed = own.call_ok("get_ticket", json!({"key": key}));
    assert_eq!(own_keyed["notes"].as_array().unwrap().len(), 179);
    assert!(own_keyed.get("notes_omitted").is_none());
}
