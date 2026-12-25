//! Crown rules on the wire: one successful delivery per tenure, new conversation,
//! completed compaction or changed rule text. Own full reads always carry them.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;
use common::*;

use mesimon_core::command::{Command, CrownNoteView, Response};
use mesimon_core::mcp::{crown_view, CROWN_RULES_AT};
use mesimon_core::Principal;

const STUB: &str =
    "#!/bin/sh\nstty -icanon 2>/dev/null\ncat | while IFS= read -r line; do :; done\n";

/// One `list_board` from `session`: the rules beside it, or `None`.
fn listed(c: &mut TestClient, session: uuid::Uuid) -> Option<String> {
    listed_with_notes(c, session).map(|(rules, _)| rules)
}

fn listed_with_notes(
    c: &mut TestClient,
    session: uuid::Uuid,
) -> Option<(String, Vec<CrownNoteView>)> {
    match c.send_raw(Principal::Agent { session }, Command::AgentListBoard) {
        Response::CrownRules { rules, notes, inner } => {
            assert!(matches!(*inner, Response::AgentBoard { .. }), "{inner:?}");
            (rules != CROWN_RULES_AT).then_some((rules, notes))
        }
        Response::AgentBoard { .. } => None,
        other => panic!("list_board: {other:?}"),
    }
}

#[test]
fn the_crown_is_told_its_rules_once_per_crowning() {
    let Some(h) = Harness::boot("crown-rules", Some(STUB)) else { return };
    let hook_sock = h.paths.hook_sock();
    let mut c = h.client("crown-rules");
    let a = c.create_ticket("coordinate");
    let b = c.create_ticket("other work");
    // An agent already at work before anyone crowns it.
    let sa = c.spawn_claude(a);
    let sb = c.spawn_claude(b);
    assert_eq!(listed(&mut c, sa), None, "an uncrowned session is told nothing");

    // ---- crowned mid-run: the first call carries them, the next does not --
    assert!(matches!(c.request(Command::CrownTicket { id: a }), Response::Ok));
    assert_eq!(listed(&mut c, sa), Some(crown_view()), "the first crown call, whichever tool");
    assert_eq!(listed(&mut c, sa), None, "said once");
    assert_eq!(listed(&mut c, sb), None, "a worker is never told the crown's rules");
    for on in [false, true] {
        assert!(matches!(c.request(Command::SetCrownProposes { on }), Response::Ok));
        let rules = listed(&mut c, sa).expect("a changed setup switch re-delivers the crown rules");
        assert_eq!(rules.contains(mesimon_core::mcp::CHANGE_SHAPES), on);
        assert_eq!(listed(&mut c, sa), None);
    }
    // A refused first call leaves the first successful delivery pending.
    assert!(matches!(c.request(Command::Uncrown), Response::Ok));
    assert!(matches!(c.request(Command::CrownTicket { id: a }), Response::Ok));
    assert!(matches!(
        c.send_raw(
            Principal::Agent { session: sa },
            Command::AgentReadTicket { key: "T-999".into(), full: false, plan: false },
        ),
        Response::Err { .. }
    ));
    assert_eq!(listed(&mut c, sa), Some(crown_view()));
    assert_eq!(listed(&mut c, sa), None);

    // ---- the crown's own get_ticket is the telling, and adds nothing ----
    assert!(matches!(c.request(Command::Uncrown), Response::Ok));
    assert!(matches!(c.request(Command::CrownTicket { id: a }), Response::Ok));
    match c.send_raw(Principal::Agent { session: sa }, Command::AgentGetTicket { full: false }) {
        Response::AgentTicket { ticket } => assert_eq!(ticket.crown, Some(crown_view())),
        other => panic!("the crown's own read: {other:?}"),
    }
    assert_eq!(listed(&mut c, sa), None, "its own read told it");

    // ---- another crowning, another agent: fresh ----------------------------
    assert!(matches!(c.request(Command::CrownTicket { id: b }), Response::Ok));
    assert_eq!(listed(&mut c, sb), Some(crown_view()), "the new crown is told");
    assert_eq!(listed(&mut c, sa), None, "the old one is no crown");
    assert!(matches!(c.request(Command::CrownTicket { id: a }), Response::Ok));
    assert_eq!(listed(&mut c, sa), Some(crown_view()), "crowned again: told again");

    // A real boundary can arrive on either hook. Screen recovery and a
    // vetoed or abandoned attempt carry no evidence of context loss.
    let compacting = |c: &mut TestClient| c.sessions_of(a).first().is_some_and(|r| r.compacting);
    let secs = std::time::Duration::from_secs(5);
    // No PreCompact (first: a SessionStart{compact} right after a PostCompact
    // is that compaction's own, T-894): the compaction's SessionStart opens it.
    hook_send(&hook_sock, &sa.to_string(), "SessionStart", r#"{"source":"compact"}"#);
    wait_until(secs, "a window its SessionStart opened", || compacting(&mut c));
    assert_eq!(listed(&mut c, sa), Some(crown_view()));
    hook_send(&hook_sock, &sa.to_string(), "Stop", r#"{"stop_hook_active":false}"#);
    wait_until(secs, "that window to close", || !compacting(&mut c));
    assert_eq!(listed(&mut c, sa), None, "the Stop does not rearm it");
    hook_send(&hook_sock, &sa.to_string(), "PreCompact", r#"{"trigger":"manual"}"#);
    wait_until(secs, "the compaction window", || compacting(&mut c));
    assert_eq!(listed(&mut c, sa), None, "PreCompact alone is provisional");
    hook_send(&hook_sock, &sa.to_string(), "PostCompact", r#"{"trigger":"manual"}"#);
    wait_until(secs, "the compaction's end", || !compacting(&mut c));
    assert_eq!(listed(&mut c, sa), Some(crown_view()), "PostCompact confirms a real boundary");
    assert_eq!(listed(&mut c, sa), None);
    // Interrupted: PreCompact alone, then the next prompt closes the window.
    hook_send(&hook_sock, &sa.to_string(), "PreCompact", r#"{"trigger":"manual"}"#);
    wait_until(secs, "a second window", || compacting(&mut c));
    assert_eq!(listed(&mut c, sa), None);
    hook_send(&hook_sock, &sa.to_string(), "UserPromptSubmit", r#"{"prompt":"go"}"#);
    wait_until(secs, "the interrupted window to close", || !compacting(&mut c));
    assert_eq!(listed(&mut c, sa), None, "an abandoned compaction changes no context");
    hook_send(&hook_sock, &sa.to_string(), "Stop", r#"{"stop_hook_active":false}"#);

    // ---- a clear forgets them; a resume of this UUID keeps them ------------
    hook_send(
        &hook_sock,
        &sa.to_string(),
        "SessionStart",
        &serde_json::json!({"source":"resume","session_id":sa}).to_string(),
    );
    assert_eq!(listed(&mut c, sa), None, "a resume keeps the conversation that read them");
    hook_send(&hook_sock, &sa.to_string(), "SessionStart", r#"{"source":"clear"}"#);
    // The frame rides the hook socket, the call the board's: the first call
    // after the frame lands is the one that carries them.
    wait_until(secs, "a clear to forget them", || listed(&mut c, sa).is_some());
    assert_eq!(listed(&mut c, sa), None);

    // The list already delivered the rules. Every routine read points back.
    for _ in 0..2 {
        let response =
            c.send_raw(Principal::Agent { session: sa }, Command::AgentGetTicket { full: false });
        let Response::CrownRules { rules, inner, .. } = response else { panic!("missing pointer") };
        assert_eq!(rules, CROWN_RULES_AT);
        assert!(matches!(*inner, Response::AgentTicket {ticket} if ticket.crown.is_none()));
    }

    match c.send_raw(Principal::Agent { session: sa }, Command::AgentGetTicket { full: true }) {
        Response::AgentTicket { ticket } => assert_eq!(ticket.crown, Some(crown_view())),
        other => panic!("explicit rules: {other:?}"),
    }

    // ---- a restart keeps them where nothing moved (T-1279) ------------------
    // Handover alone supplies no evidence of a new conversation or compaction.
    drop(c);
    h.restart();
    let mut c = h.client("crown-rules-after");
    assert_eq!(listed(&mut c, sa), None, "same crown after handover");
    // This resume names a path without a UUID. Nothing ties it to the
    // unnamed clear above, even though its last line predates the telling.
    let transcript = h.repo.join("crown-transcript.jsonl");
    std::fs::write(
        &transcript,
        "{\"uuid\":\"u0\",\"type\":\"user\",\"timestamp\":\"2020-01-01T00:00:00.000Z\",\"message\":{\"content\":\"go\"}}\n",
    )
    .unwrap();
    let payload = format!(
        r#"{{"source":"resume","session_id":"x","transcript_path":"{}","cwd":"/tmp"}}"#,
        transcript.display()
    );
    hook_send(&hook_sock, &sa.to_string(), "SessionStart", &payload);
    wait_until(secs, "the transcript path", || {
        c.sessions_of(a).first().and_then(|r| r.transcript_path.clone()).as_deref()
            == transcript.to_str()
    });
    assert_eq!(listed(&mut c, sa), Some(crown_view()), "unproven resume after an unnamed clear");
    assert_eq!(listed(&mut c, sa), None, "one copy on the resumed lead");
    // Told again, so the record holds a telling after the transcript's line.
    assert!(matches!(c.request(Command::Uncrown), Response::Ok));
    assert!(matches!(c.request(Command::CrownTicket { id: a }), Response::Ok));
    assert_eq!(listed(&mut c, sa), Some(crown_view()));
    drop(c);
    h.restart();
    let mut c = h.client("crown-rules-kept");
    assert_eq!(listed(&mut c, sa), None, "a restart that changed nothing tells nothing");
    // All legacy receipts prove one automatic delivery.
    for legacy in [Some(false), None, Some(true)] {
        drop(c);
        h.restart_after(|| {
            let path = h.paths.crown_file();
            let mut ledger: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            let receipt = &mut ledger["rules"][sa.to_string()];
            receipt.as_object_mut().unwrap().remove("conversation");
            if let Some(acked) = legacy {
                receipt["own_acked"] = acked.into();
            } else {
                receipt.as_object_mut().unwrap().remove("own_acked");
            }
            std::fs::write(path, serde_json::to_vec(&ledger).unwrap()).unwrap();
        });
        c = h.client("crown-rules-upgrade");
        let mut shim = Shim::ready(&h.paths.orch_sock(), sa);
        for tool in ["list_board", "get_ticket", "list_board"] {
            let body = shim.call_ok(tool, serde_json::json!({}));
            assert!(body.get("crown_rules").is_none());
            assert_eq!(body["crown_rules_at"], CROWN_RULES_AT);
            if tool == "get_ticket" {
                assert!(body.get("crown").is_none());
            }
        }
    }
    // A compaction while no daemon listened: told again.
    drop(c);
    h.restart_after(|| {
        use std::io::Write as _;
        let stamp = iso_ms(now_ms());
        let mut f = std::fs::OpenOptions::new().append(true).open(&transcript).unwrap();
        writeln!(
            f,
            r#"{{"uuid":"c1","type":"system","subtype":"compact_boundary","isSidechain":false,"timestamp":"{stamp}"}}"#
        )
        .unwrap();
    });
    let mut c = h.client("crown-rules-compacted");
    assert_eq!(listed(&mut c, sa), Some(crown_view()), "compacted while down: told again");
    assert_eq!(listed(&mut c, sa), None);

    // Missed SessionStart. Test a lead hook with a path and the mod's
    // id-only payload. D24 keeps the old seat transcript throughout.
    let projects = h.dir.join("claude-home/projects/test");
    std::fs::create_dir_all(&projects).unwrap();
    drop(c);
    for id_only in [false, true] {
        h.restart();
        let mut c = h.client("crown-rules-missed-clear");
        assert_eq!(listed(&mut c, sa), None);
        let next = uuid::Uuid::new_v4();
        let path = if id_only { &projects } else { &h.dir }.join(format!("{next}.jsonl"));
        let payload = if id_only {
            serde_json::json!({"session_id":next, "prompt":"next"})
        } else {
            serde_json::json!({"transcript_path":path, "prompt":"next"})
        };
        hook_send(&hook_sock, &sa.to_string(), "UserPromptSubmit", &payload.to_string());
        wait_until(secs, "the new conversation's rules", || {
            listed(&mut c, sa) == Some(crown_view())
        });
        hook_send(&hook_sock, &sa.to_string(), "PreToolUse", &payload.to_string());
        let mut shim = Shim::ready(&h.paths.orch_sock(), sa);
        assert_eq!(
            shim.call_ok("get_ticket", serde_json::json!({}))["crown_rules_at"],
            CROWN_RULES_AT
        );
        assert_eq!(c.record(sa).transcript_path.as_deref(), transcript.to_str());
        drop(c);
        let compact = |file: &std::path::Path| {
            let row = serde_json::json!({"uuid":"c2", "type":"system",
                "subtype":"compact_boundary", "timestamp":iso_ms(now_ms())});
            std::fs::write(file, format!("{row}\n")).unwrap();
        };
        h.restart_after(|| compact(&transcript));
        let mut c = h.client("crown-rules-kept-after-missed-start");
        assert_eq!(listed(&mut c, sa), None, "ignore the old transcript, id_only={id_only}");
        drop(c);
        h.restart_after(|| compact(&path));
        let mut c = h.client("crown-rules-compacted-after-missed-start");
        assert_eq!(
            listed(&mut c, sa),
            Some(crown_view()),
            "observed lead compacted, id_only={id_only}"
        );
        assert_eq!(listed(&mut c, sa), None);
        drop(c);
        h.restart();
        assert_eq!(listed(&mut h.client("crown-rules-settled"), sa), None);
    }
}

/// Exercise both wakes on the same seat, with the same crown tenure.
fn crown_wakes(
    c: &mut TestClient,
    id: uuid::Uuid,
    history: &std::path::Path,
    idle: impl Fn(&mut TestClient),
) {
    use mesimon_core::board::SessionState;

    let ticket = c.record(id).ticket;
    assert!(matches!(c.request(Command::CrownTicket { id: ticket }), Response::Ok));
    assert_eq!(listed(c, id), Some(crown_view()));
    assert_eq!(listed(c, id), None);
    for missing in [false, true] {
        idle(c);
        c.await_state(id, "ready to park", |state| matches!(state, SessionState::Idle { .. }));
        let park = c.request(Command::SleepSession { id });
        assert!(matches!(park, Response::Ok), "{park:?}");
        assert_eq!(c.record(id).state, SessionState::Sleeping);
        if missing {
            std::fs::remove_file(history).unwrap();
        }
        let wake = c.request(Command::WakeSession { id });
        assert!(
            matches!(wake, Response::Spawned { id: same, fresh } if same == id && fresh == missing),
            "{wake:?}"
        );
        assert_eq!(
            listed(c, id).as_deref(),
            missing.then(crown_view).as_deref(),
            "first allowed reply, missing history = {missing}"
        );
        assert_eq!(listed(c, id), None, "next reply");
    }
}

#[test]
fn claude_crown_wakes_with_rules_only_when_history_is_missing() {
    let Some(h) = Harness::boot("crown-wake-claude", Some(STUB)) else { return };
    let mut c = h.client("crown-wake-claude");
    let ticket = c.create_ticket("Coordinate");
    let id = c.spawn_claude(ticket);
    let history = h.dir.join("claude-home/projects/test").join(format!("{id}.jsonl"));
    std::fs::create_dir_all(history.parent().unwrap()).unwrap();
    std::fs::write(&history, "{\"type\":\"user\"}\n").unwrap();
    crown_wakes(&mut c, id, &history, |_| {
        hook_send(&h.paths.hook_sock(), &id.to_string(), "Stop", "{}");
    });
    drop(c);
    h.restart();
    assert_eq!(listed(&mut h.client("fresh-claude-wake"), id), None);
}

fn live_agy_seat() -> Option<(Harness, TestClient, uuid::Uuid)> {
    use mesimon_core::board::{AgentProvider, SessionKind, WorkspaceStrategy};
    use std::os::unix::fs::PermissionsExt;

    let h = Harness::boot_staged("crown-wake-agy", None, &[], |owner, repo| {
        let fake = owner.dir.join("fake_agy.py");
        std::fs::write(&fake, include_str!("../common/fake_agy.py")).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
        let home = owner.dir.join("agy-home");
        std::fs::create_dir_all(home.join("conversations")).unwrap();
        std::fs::write(
            home.join("settings.json"),
            serde_json::json!({"trustedWorkspaces": [repo]}).to_string(),
        )
        .unwrap();
        owner.set_env("MESIMON_AGY_HOME", home);
        owner.set_env("MESIMON_AGY_BIN", fake);
    })?;
    let mut c = h.client("crown-wake-agy");
    assert!(matches!(
        c.request(Command::SetAgentProvider { provider: AgentProvider::Agy }),
        Response::Ok
    ));
    let Response::Created { id: ticket, .. } = c.request(Command::CreateTicket {
        column: "TODO".into(),
        title: "Coordinate".into(),
        workspace: Some(WorkspaceStrategy::SharedCheckout),
        tier: None,
    }) else {
        panic!("create agy ticket")
    };
    let Response::Spawned { id, .. } = c.request(Command::SpawnSession {
        ticket,
        kind: SessionKind::Agy,
        submit_prompt: true,
        plan: false,
    }) else {
        panic!("start agy")
    };
    wait_until(std::time::Duration::from_secs(15), "agy's first conversation", || {
        c.record(id).agy_conversation_id.is_some()
    });
    // It reads idle from its first paint too: only in its first turn can a
    // caller end that turn and park it (T-2086).
    c.await_state(id, "agy's first turn", |s| *s == mesimon_core::board::SessionState::Running);
    Some((h, c, id))
}

#[test]
fn agy_crown_wakes_with_rules_only_when_history_is_missing() {
    let Some((h, mut c, id)) = live_agy_seat() else { return };
    let conversation = c.record(id).agy_conversation_id.unwrap();
    let history = h.dir.join("agy-home/conversations").join(format!("{conversation}.pb"));
    std::fs::write(&history, "saved conversation").unwrap();
    let cues = h.dir.join("agy-cue");
    std::fs::create_dir_all(&cues).unwrap();
    crown_wakes(&mut c, id, &history, |_| {
        std::fs::write(cues.join("stop"), "").unwrap();
    });
    drop(c);
    h.restart();
    let mut shim = Shim::ready(&h.paths.orch_sock(), id);
    assert_eq!(shim.call_ok("get_ticket", serde_json::json!({}))["crown_rules_at"], CROWN_RULES_AT);
}

/// A staged start's token outlived its pane (T-2086): a seat parked before its
/// first prompt was heard kept it through the wake, and the next daemon,
/// finding no pane that carried it, called the live seat crashed.
#[test]
fn a_restart_keeps_an_agy_seat_whose_first_launch_token_outlived_its_pane() {
    use mesimon_core::board::SessionState;

    let Some((h, mut c, id)) = live_agy_seat() else { return };
    let leave_token = || {
        let file = h.paths.sessions_file();
        let mut saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        let seats = saved["sessions"].as_array_mut().unwrap();
        let seat = seats.iter_mut().find(|s| s["id"] == id.to_string()).unwrap();
        seat["agy_startup"] = serde_json::json!(uuid::Uuid::new_v4());
        std::fs::write(file, saved.to_string()).unwrap();
    };
    std::fs::create_dir_all(h.dir.join("agy-cue")).unwrap();
    std::fs::write(h.dir.join("agy-cue/stop"), "").unwrap();
    c.await_state(id, "ready to park", |s| matches!(s, SessionState::Idle { .. }));
    assert!(matches!(c.request(Command::SleepSession { id }), Response::Ok));
    drop(c);

    // Parked: still parked, so it can be woken.
    h.restart_after(leave_token);
    let mut c = h.client("agy-stale-token");
    assert_eq!(c.record(id).state, SessionState::Sleeping);
    let wake = c.request(Command::WakeSession { id });
    assert!(matches!(wake, Response::Spawned { .. }), "{wake:?}");
    let pane = c.record(id).pane_key;
    drop(c);

    // Awake: the pane is the seat's own, and its agent is still served.
    h.restart_after(leave_token);
    let rec = h.client("agy-stale-token").record(id);
    assert!(rec.state.has_pane(), "{:?} {:?}", rec.state, rec.detail);
    assert_eq!((rec.pane_key, rec.agy_startup), (pane, None));
    Shim::ready(&h.paths.orch_sock(), id).call_ok("get_ticket", serde_json::json!({}));
}

#[test]
fn agy_lead_change_after_handover_receives_one_copy_and_keeps_the_pointer() {
    let Some((h, mut c, id)) = live_agy_seat() else { return };
    let ticket = c.record(id).ticket;
    assert!(matches!(c.request(Command::CrownTicket { id: ticket }), Response::Ok));
    // agy emits no compaction hook. An own full read cannot use up the
    // recovery pointer, even across handover.
    let mut shim = Shim::ready(&h.paths.orch_sock(), id);
    assert_eq!(shim.call_ok("get_ticket", serde_json::json!({"full":true}))["crown"], crown_view());
    drop(c);
    h.restart();
    let c = h.client("crown-rules-missed-agy");
    assert_eq!(shim.call_ok("get_ticket", serde_json::json!({}))["crown_rules_at"], CROWN_RULES_AT);
    drop(c);
    let next = uuid::Uuid::new_v4().to_string();
    // The seat checkpoint advanced while the rules ledger still named the old lead.
    h.restart_after(|| {
        let file = h.paths.sessions_file();
        let mut saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        let seat = saved["sessions"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|s| s["id"] == id.to_string())
            .unwrap();
        seat["agy_conversation_id"] = serde_json::json!(next);
        std::fs::write(file, saved.to_string()).unwrap();
    });
    let mut c = h.client("crown-rules-changed-agy");
    assert_eq!(c.record(id).agy_conversation_id, Some(next));
    assert_eq!(listed(&mut c, id), Some(crown_view()));
    assert_eq!(shim.call_ok("get_ticket", serde_json::json!({}))["crown_rules_at"], CROWN_RULES_AT);
}

/// The worker the crown started on `w`, idle on a worktree of its own, and
/// the crown `sa` crowned on `a` (T-930's review: the deferred receipts).
fn crown_and_worker(c: &mut TestClient, h: &Harness) -> (uuid::Uuid, uuid::Uuid, String) {
    init_repo(&h.repo, "a.txt", "hello\n");
    let hook_sock = h.paths.hook_sock();
    let a = c.create_ticket("coordinate");
    let w = c.create_ticket("the crown's worker");
    let kw = c.board().ticket(w).unwrap().short_key.clone();
    let sa = c.spawn_claude(a);
    assert!(matches!(c.request(Command::CrownTicket { id: a }), Response::Ok));
    hook_send(&hook_sock, &sa.to_string(), "UserPromptSubmit", r#"{"prompt":"go"}"#);
    hook_send(&hook_sock, &sa.to_string(), "Stop", r#"{"stop_hook_active":false}"#);
    c.await_state(sa, "the crown idle", |s| {
        matches!(s, mesimon_core::board::SessionState::Idle { .. })
    });
    let seen = read_seen(c, sa, &kw);
    assert!(matches!(
        c.send(
            Principal::Agent { session: sa },
            Command::AgentStartTicket {
                key: kw.clone(),
                seen: Some(seen),
                plan: false,
                tier: None,
                workspace: Some("worktree".into()),
                expect_secs: None,
            },
        ),
        Response::AgentStarted { .. }
    ));
    wait_until(std::time::Duration::from_secs(15), "the worker's seat", || {
        c.board().live_agent(w).is_some()
    });
    let ws = c.board().live_agent(w).unwrap().id;
    std::thread::sleep(std::time::Duration::from_millis(500));
    hook_send(&hook_sock, &ws.to_string(), "UserPromptSubmit", r#"{"prompt":"go"}"#);
    c.await_state(ws, "the worker running", |s| *s == mesimon_core::board::SessionState::Running);
    (sa, ws, kw)
}

fn read_seen(c: &mut TestClient, session: uuid::Uuid, key: &str) -> String {
    match c.send(
        Principal::Agent { session },
        Command::AgentReadTicket { key: key.into(), full: false, plan: false },
    ) {
        Response::AgentTicket { ticket } => ticket.seen.expect("a stamp"),
        other => panic!("read {key}: {other:?}"),
    }
}

/// Uncrown and crown `a` again: every crown's record is forgotten, so the
/// call after this is the first since a crowning (the stamp is the
/// ticket's own and does not move).
fn crown_again(c: &mut TestClient, sa: uuid::Uuid) {
    let a = c.board().sessions.iter().find(|s| s.id == sa).unwrap().ticket;
    assert!(matches!(c.request(Command::Uncrown), Response::Ok));
    assert!(matches!(c.request(Command::CrownTicket { id: a }), Response::Ok));
}

/// T-930's review: an `answer_agent` call is answered when its delivery
/// settles, by a reply the writer parks; when that is the crown's first
/// call since a crowning, the reply it reads carries the rules, and the
/// next call does not.
#[test]
fn a_deferred_answer_as_the_first_call_carries_the_rules() {
    const STUB: &str = "#!/bin/sh\nstty -icanon 2>/dev/null\n\
                        printf 'Which auth provider?\\n\\342\\235\\257 1. Okta\\n  2. Auth0\\n  \
                        3. Type something.\\nEnter to select \\302\\267 Esc to cancel\\n'\n\
                        cat | while IFS= read -r line; do :; done\n";
    let Some(h) = Harness::boot_with_env(
        "crown-rules-answer",
        Some(STUB),
        &[("MESIMON_NO_TAG_SEED", "1"), ("MESIMON_PANE_QUIET_MS", "600000")],
    ) else {
        return;
    };
    let mut c = h.client("crown-rules-answer");
    let (sa, ws, kw) = crown_and_worker(&mut c, &h);
    let question = serde_json::json!({
        "tool_name": "AskUserQuestion",
        "tool_use_id": "toolu_q1",
        "tool_input": { "questions": [{
            "question": "Which auth provider?", "header": "Auth",
            "options": [{ "label": "Okta", "description": "" }, { "label": "Auth0", "description": "" }],
            "multiSelect": false
        }]}
    });
    hook_send(&h.paths.hook_sock(), &ws.to_string(), "PreToolUse", &question.to_string());
    c.await_state(ws, "asking", |s| {
        *s == mesimon_core::board::SessionState::RequiresAction {
            reason: mesimon_core::board::Reason::Question,
        }
    });
    let seen = read_seen(&mut c, sa, &kw);
    crown_again(&mut c, sa);
    let answer = Command::AgentAnswerTicket {
        key: kw.clone(),
        seen: Some(seen),
        request: c.dialog(&kw, "toolu_q1"),
        index: Some(0),
        text: None,
        answers: None,
    };
    match c.send_raw(Principal::Agent { session: sa }, answer) {
        Response::CrownRules { rules, inner, .. } => {
            assert_eq!(rules, crown_view());
            assert!(
                matches!(*inner, Response::AgentAnswered { .. }),
                "the deferred receipt: {inner:?}"
            );
        }
        other => panic!("the first call, deferred: {other:?}"),
    }
    assert_eq!(listed(&mut c, sa), None, "told by the deferred reply");
}

/// The same for `accept_plan`'s deferred receipt (T-930's review).
#[test]
fn a_deferred_plan_accept_as_the_first_call_carries_the_rules() {
    use mesimon_core::board::{Reason, SessionState};
    const STUB: &str = include_str!("../common/fake_claude_dialog.py");
    const PLAN: &str = "1. Read the code\n2. Write the code";
    let Some(h) = Harness::boot_bare(
        "crown-rules-plan",
        Some(STUB),
        &[("MESIMON_NO_TAG_SEED", "1"), ("MESIMON_PANE_QUIET_MS", "600000")],
    ) else {
        return;
    };
    let mut c = h.client("crown-rules-plan");
    let (sa, ws, kw) = crown_and_worker(&mut c, &h);
    std::fs::write(
        h.dir.join(format!("dialog-{kw}.json")),
        serde_json::json!({ "plan": PLAN }).to_string(),
    )
    .unwrap();
    wait_until(std::time::Duration::from_secs(10), "the plan drawn", || {
        match c.request(Command::PaneTail { session: ws, lines: 60 }) {
            Response::PaneTail { lines, .. } => {
                lines.join("\n").contains("Would you like to proceed?")
            }
            _ => false,
        }
    });
    let frame = serde_json::json!({
        "tool_name": "ExitPlanMode", "tool_use_id": "toolu_p1", "tool_input": { "plan": PLAN }
    });
    hook_send(&h.paths.hook_sock(), &ws.to_string(), "PreToolUse", &frame.to_string());
    c.await_state(ws, "on its plan", |s| {
        *s == SessionState::RequiresAction { reason: Reason::Plan }
    });
    let seen = read_seen(&mut c, sa, &kw);
    crown_again(&mut c, sa);
    let accept = Command::AgentAcceptPlan {
        key: kw.clone(),
        seen: Some(seen),
        request: c.dialog(&kw, "toolu_p1"),
    };
    match c.send_raw(Principal::Agent { session: sa }, accept) {
        Response::CrownRules { rules, inner, .. } => {
            assert_eq!(rules, crown_view());
            assert!(
                matches!(*inner, Response::AgentPlanAccepted { .. }),
                "the deferred receipt: {inner:?}"
            );
        }
        other => panic!("the first call, deferred: {other:?}"),
    }
    assert_eq!(listed(&mut c, sa), None, "told by the deferred reply");
}

/// The same for a plan sent back with words (T-943), whose receipt waits
/// for the dialog to leave: the agent's next tool call after the Enter.
#[test]
fn a_deferred_plan_sent_back_as_the_first_call_carries_the_rules() {
    use mesimon_core::board::{Reason, SessionState};
    const STUB: &str = include_str!("../common/fake_claude_dialog.py");
    const PLAN: &str = "1. Read the code\n2. Write the code";
    let Some(h) = Harness::boot_bare(
        "crown-rules-revise",
        Some(STUB),
        &[("MESIMON_NO_TAG_SEED", "1"), ("MESIMON_PANE_QUIET_MS", "600000")],
    ) else {
        return;
    };
    let mut c = h.client("crown-rules-revise");
    let (sa, ws, kw) = crown_and_worker(&mut c, &h);
    std::fs::write(
        h.dir.join(format!("dialog-{kw}.json")),
        serde_json::json!({ "plan": PLAN }).to_string(),
    )
    .unwrap();
    wait_until(std::time::Duration::from_secs(10), "the plan drawn", || {
        match c.request(Command::PaneTail { session: ws, lines: 60 }) {
            Response::PaneTail { lines, .. } => {
                lines.join("\n").contains("Would you like to proceed?")
            }
            _ => false,
        }
    });
    let frame = serde_json::json!({
        "tool_name": "ExitPlanMode", "tool_use_id": "toolu_p1", "tool_input": { "plan": PLAN }
    });
    hook_send(&h.paths.hook_sock(), &ws.to_string(), "PreToolUse", &frame.to_string());
    c.await_state(ws, "on its plan", |s| {
        *s == SessionState::RequiresAction { reason: Reason::Plan }
    });
    let seen = read_seen(&mut c, sa, &kw);
    crown_again(&mut c, sa);
    let changed = h.dir.join(format!("changed-{kw}.json"));
    let (hook_sock, worker) = (h.paths.hook_sock(), ws.to_string());
    let next = std::thread::spawn(move || {
        wait_until(std::time::Duration::from_secs(10), "the plan sent back", || changed.exists());
        let edit =
            serde_json::json!({ "tool_name": "Edit", "tool_use_id": "toolu_e1", "tool_input": {} });
        hook_send(&hook_sock, &worker, "PreToolUse", &edit.to_string());
    });
    let revise = Command::AgentRevisePlan {
        key: kw.clone(),
        seen: Some(seen),
        request: c.dialog(&kw, "toolu_p1"),
        text: "Use echo, not Write.".into(),
    };
    match c.send_raw(Principal::Agent { session: sa }, revise) {
        Response::CrownRules { rules, inner, .. } => {
            assert_eq!(rules, crown_view());
            assert!(
                matches!(&*inner, Response::AgentPlanAccepted { outcome, .. } if outcome == "input_sent"),
                "the deferred receipt: {inner:?}"
            );
        }
        other => panic!("the first call, deferred: {other:?}"),
    }
    next.join().unwrap();
    assert_eq!(listed(&mut c, sa), None, "told by the deferred reply");
}

/// T-1511: through the real `mesimon mcp` shim, `crown_rules` and the crown
/// ticket's own note index (`id` + `name`) ride inside `content[0]` JSON
/// (never a `content[1]` block that Codex JS `exec` wrappers drop), and
/// own-ticket `get_ticket` preserves its `crown` field.
#[test]
fn crown_rules_and_note_index_ride_content_zero_json() {
    use mesimon_core::board::AgentTools;
    use serde_json::{json, Value};

    let Some(h) = Harness::boot("crown-rules-json", Some(STUB)) else { return };
    let mut c = h.client("crown-rules-json");
    assert!(matches!(c.request(Command::SetMcpTools { on: true }), Response::Ok));

    let crown_t = c.create_ticket("Coordinate Astra");
    let worker_t = c.create_ticket("Worker slice");
    let worker_key = c.board().ticket(worker_t).unwrap().short_key.clone();
    let Response::NoteWritten { note: Some(desc_id) } = c.request(Command::WriteNote {
        ticket: crown_t,
        note: None,
        text: "# Crown brief\n\nCoordinate the batch.".into(),
        rev: None,
    }) else {
        panic!("write crown brief");
    };
    let Response::NoteWritten { note: Some(ledger_id) } = c.request(Command::WriteNote {
        ticket: crown_t,
        note: None,
        text: "# Standing ledger\n\nBatch state.".into(),
        rev: None,
    }) else {
        panic!("write crown ledger");
    };
    let Response::NoteWritten { note: Some(worker_note) } = c.request(Command::WriteNote {
        ticket: worker_t,
        note: None,
        text: "# Worker spec\n\nShip the fix.".into(),
        rev: None,
    }) else {
        panic!("write worker spec");
    };

    let sa = c.spawn_claude(crown_t);
    assert!(matches!(c.request(Command::CrownTicket { id: crown_t }), Response::Ok));
    let mut mcp = Shim::start_with(&h.paths.orch_sock(), sa, &["--tools", AgentTools::Full.word()]);

    // 1. Keyed worker `get_ticket` on refresh: `content` has 1 block, worker's
    // own `notes` stay intact, and `crown_rules` + `crown_notes` (`id`, `name`)
    // ride inside `content[0]` JSON.
    let raw = mcp.call("get_ticket", json!({ "key": worker_key }));
    assert_eq!(raw["isError"], false, "{raw}");
    let blocks = raw["content"].as_array().unwrap();
    assert_eq!(blocks.len(), 1, "must not emit content[1]: {raw}");
    let body: Value = serde_json::from_str(blocks[0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(body["key"], worker_key);
    assert_eq!(body["notes"][0]["id"], worker_note.to_string());
    assert_eq!(body["crown_rules"], crown_view());
    let expected_notes = json!([
        { "id": desc_id, "name": "Crown brief" },
        { "id": ledger_id, "name": "Standing ledger" },
    ]);
    assert_eq!(body["crown_notes"], expected_notes, "{body}");

    // Second call omits `crown_rules` and `crown_notes`.
    let second = mcp.call_ok("list_board", json!({}));
    assert!(second.get("crown_rules").is_none() && second.get("crown_notes").is_none(), "{second}");

    assert_eq!(second["crown_rules_at"], CROWN_RULES_AT);
    let worker = mcp.call_ok("get_ticket", json!({ "key": worker_key }));
    assert_eq!(worker["crown_rules_at"], CROWN_RULES_AT);
    assert!(worker.get("description_from").is_none());
    let own_key = c.key_of(crown_t);
    for args in [json!({}), json!({"key":own_key,"plan":false}), json!({"key":own_key,"plan":true})]
    {
        let own = mcp.call_ok("get_ticket", args.clone());
        assert_eq!(own["crown_rules_at"], CROWN_RULES_AT);
        assert!(own["key_about"].is_string() && own["open_hands"].is_array());
        assert_eq!(own["notes"][0]["id"], desc_id.to_string());
        assert_eq!(own["notes"][1]["id"], ledger_id.to_string());
        assert_eq!(own["asks_sent"].is_number(), args.get("key").is_some());
        for field in [
            "crown",
            "description",
            "description_cut",
            "description_from",
            "allowed_columns",
            "column_descriptions",
            "allowed_tags",
            "cost_about",
            "context_about",
        ] {
            assert!(own.get(field).is_none(), "{field}: {own}");
        }
    }
    assert_eq!(mcp.call_ok("list_board", json!({}))["crown_rules_at"], CROWN_RULES_AT);
    for args in [json!({"full":true}), json!({"key":own_key, "full":true})] {
        let own = mcp.call_ok("get_ticket", args);
        assert_eq!(own["crown"], crown_view());
        assert!(own["crown_docs"].is_array());
        assert_eq!(own["description"], "# Crown brief\n\nCoordinate the batch.");
        assert!(own["allowed_tags"].is_array() && own["allowed_columns"].is_array());
        assert!(own.get("crown_rules_at").is_none());
        assert!(own["ask_route"].is_string());
    }

    // 2. Own-ticket `get_ticket` on refresh preserves `crown` (no duplicate `crown_rules`).
    crown_again(&mut c, sa);
    let own_raw = mcp.call("get_ticket", json!({}));
    assert_eq!(own_raw["content"].as_array().unwrap().len(), 1, "{own_raw}");
    let own: Value = serde_json::from_str(own_raw["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(own["crown"], crown_view());
    assert!(own.get("crown_rules").is_none(), "{own}");
    assert_eq!(own["notes"].as_array().unwrap().len(), 2);

    // 3. `read_note` returns verbatim markdown without wrapping or consuming
    // `crown_rules`, leaving `crown_rules` + `crown_notes` owed for the next
    // structured JSON tool call.
    crown_again(&mut c, sa);
    let note_raw =
        mcp.call("read_note", json!({ "key": worker_key, "note": worker_note.to_string() }));
    assert_eq!(note_raw["isError"], false, "{note_raw}");
    assert_eq!(note_raw["content"].as_array().unwrap().len(), 1, "{note_raw}");
    assert_eq!(note_raw["content"][0]["text"], "# Worker spec\n\nShip the fix.");
    let after_note = mcp.call_ok("list_board", json!({}));
    assert_eq!(after_note["crown_rules"], crown_view(), "{after_note}");
    assert_eq!(after_note["crown_notes"], expected_notes, "{after_note}");

    // 4. `read_attachment` keeps its PNG at `content[0]` without consuming
    // `crown_rules`, leaving `crown_rules` + `crown_notes` owed for the next
    // structured JSON tool call.
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==";
    let Response::AttachmentUploaded { upload: pic_id } = c.request(Command::UploadAttachment {
        file: None,
        upload: None,
        offset: 0,
        data: PNG.into(),
        complete: true,
    }) else {
        panic!("upload attachment");
    };
    assert!(matches!(
        c.request(Command::SaveNoteWithAttachments {
            ticket: worker_t,
            note: None,
            text: format!("[Image #1]({})", mesimon_core::attachment::target(pic_id)),
            uploads: vec![pic_id],
            rev: None,
        }),
        Response::NoteWritten { .. }
    ));
    crown_again(&mut c, sa);
    let pic_raw =
        mcp.call("read_attachment", json!({ "key": worker_key, "attachment": pic_id.to_string() }));
    assert_eq!(pic_raw["isError"], false, "{pic_raw}");
    assert_eq!(pic_raw["content"].as_array().unwrap().len(), 1, "{pic_raw}");
    assert_eq!(pic_raw["content"][0]["type"], "image");
    assert_eq!(pic_raw["content"][0]["data"], PNG);
    let after_pic = mcp.call_ok("list_board", json!({}));
    assert_eq!(after_pic["crown_rules"], crown_view(), "{after_pic}");
    assert_eq!(after_pic["crown_notes"], expected_notes, "{after_pic}");

    // 5. Tools-Off refusals contain the error alone.
    crown_again(&mut c, sa);
    assert!(matches!(c.request(Command::SetMcpTools { on: false }), Response::Ok));
    let denied = mcp.call("list_board", json!({}));
    assert_eq!(denied["isError"], true, "{denied}");
    assert_eq!(denied["content"].as_array().unwrap().len(), 1, "{denied}");
    let denied_text = denied["content"][0]["text"].as_str().unwrap();
    assert!(!denied_text.contains("crown_rules"), "{denied_text}");
    for secret in [
        "crown_notes",
        "Crown brief",
        "Standing ledger",
        &desc_id.to_string(),
        &ledger_id.to_string(),
    ] {
        assert!(!denied_text.contains(secret), "refusal leaked {secret:?}: {denied_text}");
    }
    assert!(matches!(c.request(Command::SetMcpTools { on: true }), Response::Ok));

    // 6. `mesimon agent-brief` suppresses `brief::TEXT` while crowned and
    // restores it dynamically when uncrowned live without relaunch.
    let crown_short_key = c.board().ticket(crown_t).unwrap().short_key.clone();
    wait_until(std::time::Duration::from_secs(5), "sessions.json flushed", || {
        h.paths.state_dir.join("sessions.json").exists()
    });
    let run_brief = || -> String {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_mesimon"))
            .arg("agent-brief")
            .env("MESIMON_AGENT_BRIEF", "1")
            .env("MESIMON_GATE_BOARD", &h.paths.board_dir)
            .env("MESIMON_GATE_STATE", &h.paths.state_dir)
            .env("MESIMON_SESSION", sa.to_string())
            .env("MESIMON_TICKET", &crown_short_key)
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    };
    assert_eq!(run_brief(), "", "crowned seat suppresses worker brief");
    assert!(matches!(c.request(Command::Uncrown), Response::Ok));
    let restored: Value = serde_json::from_str(&run_brief())
        .expect("live uncrowning restores worker brief JSON without relaunch");
    assert_eq!(restored["hookSpecificOutput"]["additionalContext"], mesimon_core::brief::TEXT);
    assert!(matches!(c.request(Command::CrownTicket { id: crown_t }), Response::Ok));
    assert_eq!(run_brief(), "", "re-crowning suppresses worker brief again");
}

/// T-1515: user-authored global (`~/.local/state/mesimon/CROWN.md`) and board
/// (`<repo>/.mesimon/CROWN.md`) instructions ride `crown_view` (global first,
/// board second) inside `content[0]` JSON, refresh a running crown live when
/// edited on disk or via `WriteCrownDoc`, and never copy files into
/// `.mesimon/board/tickets/`.
#[test]
fn user_authored_global_and_board_crown_md_ride_the_crown_brief_and_refresh_live() {
    use mesimon_core::board::AgentTools;
    use mesimon_core::command::CrownScope;
    use mesimon_core::mcp::{crown_view_with, CrownDocInput};
    use serde_json::json;

    let Some(h) = Harness::boot("crown-docs", Some(STUB)) else { return };
    let hook_sock = h.paths.hook_sock();
    let mut c = h.client("crown-docs");
    assert!(matches!(c.request(Command::SetMcpTools { on: true }), Response::Ok));
    let a = c.create_ticket("coordinate");
    let key = c.board().ticket(a).unwrap().short_key.clone();
    let sa = c.spawn_claude(a);
    let mut mcp = Shim::start_with(&h.paths.orch_sock(), sa, &["--tools", AgentTools::Full.word()]);

    let global_file = h.paths.global_crown_file().expect("global CROWN.md path");
    let board_file = h.paths.board_crown_file();
    assert!(
        global_file.starts_with(&h.dir),
        "global_crown_file must isolate inside Harness dir {:?}, got {:?}",
        h.dir,
        global_file
    );
    assert!(
        board_file.starts_with(&h.dir),
        "board_crown_file must isolate inside Harness dir {:?}, got {:?}",
        h.dir,
        board_file
    );
    assert!(!global_file.exists() && !board_file.exists(), "absent by default");

    std::fs::write(&global_file, "Global rule: keep PRs small.\n").unwrap();
    std::fs::write(&board_file, "Board rule: run cargo ut.\n").unwrap();

    let expected_v1 = crown_view_with(
        Some(CrownDocInput {
            path: &global_file.display().to_string(),
            text: "Global rule: keep PRs small.",
        }),
        Some(CrownDocInput {
            path: &board_file.display().to_string(),
            text: "Board rule: run cargo ut.",
        }),
    );

    assert!(matches!(c.request(Command::CrownTicket { id: a }), Response::Ok));
    let raw = mcp.call("list_board", json!({}));
    assert_eq!(raw["isError"], false, "{raw}");
    assert_eq!(raw["content"].as_array().unwrap().len(), 1, "single content[0] block: {raw}");
    let body: serde_json::Value =
        serde_json::from_str(raw["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(body["crown_rules"], expected_v1, "global then board delivered in content[0] JSON");
    assert_eq!(listed(&mut c, sa), None, "said once while unchanged");

    // Snapshot reports both present CROWN.md metas in [Global, Board] order,
    // and nothing was copied into `.mesimon/board/tickets/<key>/`.
    match c.request(Command::Snapshot) {
        Response::Board { crown_docs, board, .. } => {
            let scopes: Vec<_> = crown_docs.iter().map(|d| d.scope).collect();
            assert_eq!(scopes, vec![CrownScope::Global, CrownScope::Board]);
            assert!(board.ticket(a).unwrap().notes.is_empty(), "never persisted as ticket notes");
        }
        other => panic!("snapshot: {other:?}"),
    }
    let ticket_dir = h.paths.board_dir.join("board/tickets").join(&key);
    let entries: Vec<_> = std::fs::read_dir(&ticket_dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
        .collect();
    assert_eq!(entries, vec!["ticket.toml"], "zero CROWN.md copies in ticket dir: {entries:?}");

    // Live edit on disk refreshes the running crown on its very next tool call!
    std::fs::write(&board_file, "Board rule v2: check goldens.\n").unwrap();
    let expected_v2 = crown_view_with(
        Some(CrownDocInput {
            path: &global_file.display().to_string(),
            text: "Global rule: keep PRs small.",
        }),
        Some(CrownDocInput {
            path: &board_file.display().to_string(),
            text: "Board rule v2: check goldens.",
        }),
    );
    let refreshed = mcp.call_ok("list_board", json!({}));
    assert_eq!(
        refreshed["crown_rules"], expected_v2,
        "live disk edit triggers content[0] re-delivery"
    );
    assert_eq!(listed(&mut c, sa), None);

    // Post-compaction refresh carries the current global + board instructions.
    let secs = std::time::Duration::from_secs(5);
    hook_send(&hook_sock, &sa.to_string(), "PreCompact", r#"{"trigger":"manual"}"#);
    wait_until(secs, "compaction open", || c.sessions_of(a).first().is_some_and(|r| r.compacting));
    hook_send(&hook_sock, &sa.to_string(), "PostCompact", r#"{"trigger":"manual"}"#);
    wait_until(secs, "compaction closed", || {
        !c.sessions_of(a).first().is_some_and(|r| r.compacting)
    });
    let own = mcp.call_ok("get_ticket", json!({}));
    assert_eq!(own["crown"], expected_v2);
    assert!(own.get("crown_rules").is_none(), "{own}");
    assert_eq!(listed(&mut c, sa), None);

    // Tools-Off errors leave the composed rules owed.
    crown_again(&mut c, sa);
    assert!(matches!(c.request(Command::SetMcpTools { on: false }), Response::Ok));
    let denied = mcp.call("list_board", json!({}));
    assert_eq!(denied["isError"], true, "{denied}");
    let denied_text = denied["content"][0]["text"].as_str().unwrap();
    assert!(!denied_text.contains("crown_rules"), "{denied_text}");
    assert!(
        !denied_text.contains("Global rule") && !denied_text.contains("Board rule"),
        "tools-Off refusal must omit user CROWN.md instructions: {denied_text}"
    );
    assert!(matches!(c.request(Command::SetMcpTools { on: true }), Response::Ok));
    assert_eq!(
        mcp.call_ok("list_board", json!({}))["crown_rules"],
        expected_v2,
        "tools-Off refusal left composed CROWN.md rules owed for the next allowed call"
    );

    // WriteCrownDoc blank unlinks the file and resets the crown to the remaining rules.
    let global_rev = match c.request(Command::ReadCrownDoc { scope: CrownScope::Global }) {
        Response::CrownDoc { meta, .. } => meta.rev,
        other => panic!("ReadCrownDoc: {other:?}"),
    };
    assert!(matches!(
        c.request(Command::WriteCrownDoc {
            scope: CrownScope::Global,
            text: String::new(),
            expected_rev: Some(global_rev),
            ticket: Some(a),
        }),
        Response::CrownDocWritten { scope: CrownScope::Global, deleted: true, meta: None }
    ));
    assert!(!global_file.exists(), "blank WriteCrownDoc unlinks global CROWN.md");
    let expected_v3 = crown_view_with(
        None,
        Some(CrownDocInput {
            path: &board_file.display().to_string(),
            text: "Board rule v2: check goldens.",
        }),
    );
    assert_eq!(mcp.call_ok("list_board", json!({}))["crown_rules"], expected_v3);

    // T-1554: `CreateCrownDoc` writes a missing file atomically once (`0600`
    // for Global), delivers `STARTER_TEXT` in `crown_rules`, refuses to
    // overwrite an existing non-empty file, and `WriteCrownDoc` with an
    // uncrowned `ticket` is refused by the daemon while `ticket: None`
    // (Settings › Crown › Playbook) remains ticket-independent.
    let starter = mesimon_core::crowndoc::STARTER_TEXT;
    assert!(matches!(
        c.request(Command::CreateCrownDoc { scope: CrownScope::Global, text: starter.into() }),
        Response::CrownDocWritten { scope: CrownScope::Global, deleted: false, meta: Some(_) }
    ));
    assert!(global_file.exists(), "CreateCrownDoc creates global CROWN.md");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&global_file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "global starter CROWN.md must stay 0600, got {mode:o}");
    }
    match c.request(Command::CreateCrownDoc {
        scope: CrownScope::Global,
        text: "clobber attempt".into(),
    }) {
        Response::Err { message } => assert!(message.contains("already exists"), "{message}"),
        other => panic!("CreateCrownDoc must refuse existing file: {other:?}"),
    }
    assert_eq!(std::fs::read_to_string(&global_file).unwrap().trim_end(), starter.trim_end());
    let uncrowned_id = c.create_ticket("Uncrowned worker");
    match c.request(Command::WriteCrownDoc {
        scope: CrownScope::Global,
        text: "wrong ticket".into(),
        expected_rev: None,
        ticket: Some(uncrowned_id),
    }) {
        Response::Err { message } => assert!(message.contains("no longer crowned"), "{message}"),
        other => panic!("ticket-scoped WriteCrownDoc must reject uncrowned ticket: {other:?}"),
    }
    let expected_starter = crown_view_with(
        Some(CrownDocInput { path: &global_file.display().to_string(), text: starter }),
        Some(CrownDocInput {
            path: &board_file.display().to_string(),
            text: "Board rule v2: check goldens.",
        }),
    );
    assert_eq!(mcp.call_ok("list_board", json!({}))["crown_rules"], expected_starter);
}

#[test]
fn crown_ticket_bytes_across_context_boundaries() {
    use serde_json::json;
    let Some(h) = Harness::boot("crown-bytes", Some(STUB)) else { return };
    let mut c = h.client("crown-bytes");
    let a = c.create_ticket("Coordinator");
    let b = c.create_ticket("Worker");
    let key = c.key_of(b);
    let sa = c.spawn_claude(a);
    assert!(matches!(c.request(Command::CrownTicket { id: a }), Response::Ok));
    assert!(matches!(
        c.request(Command::WriteNote {
            ticket: a,
            note: None,
            text: format!("# Brief\n{}", "abc".repeat(1000)),
            rev: None,
        }),
        Response::NoteWritten { .. }
    ));
    let mut ticket = c.board().ticket(a).unwrap().clone();
    for i in 0..17 {
        let hand = serde_json::from_value(json!({
            "id":format!("ask-{i}"), "by": format!("agent:{sa}"), "conversation":sa,
            "reason":"Which stock?", "revision":1, "ask":{"kind":"decision","why":"New labels","options":["Matte","Gloss"]},
            "status":if i==16 {"open"} else {"delivered"},
            "responses": if i==16 {json!([])} else {json!([{"kind":"answer","text":"Gloss","note":"For this run","pane":"%42","wire_key":"777","frame":"f"}])}
        })).unwrap();
        if i == 16 {
            ticket.open_hands.push(hand);
        } else {
            ticket
                .closed_hands
                .push(mesimon_core::person_hand::ClosedHand { hand, ..Default::default() });
        }
    }
    drop(c);
    h.restart_after(|| mesimon_daemon::store::save_ticket(&h.paths, &ticket).unwrap());
    let mut shim = Shim::ready(&h.paths.orch_sock(), sa);
    let peer = json!({"key":key});
    assert!(shim.call_ok("get_ticket", peer.clone())["crown_rules"].is_string());
    h.restart();
    let mut c = h.client("crown-bytes");
    let hooks = h.paths.hook_sock();
    let secs = std::time::Duration::from_secs(5);
    for edge in ["restart", "compact", "clear"] {
        for first in [true, false] {
            match edge {
                "compact" => {
                    hook_send(&hooks, &sa.to_string(), "PreCompact", r#"{"trigger":"manual"}"#);
                    wait_until(secs, "compacting", || c.sessions_of(a)[0].compacting);
                    hook_send(&hooks, &sa.to_string(), "PostCompact", r#"{"trigger":"manual"}"#);
                    wait_until(secs, "compacted", || !c.sessions_of(a)[0].compacting);
                }
                "clear" => {
                    let id = uuid::Uuid::new_v4();
                    hook_send(
                        &hooks,
                        &sa.to_string(),
                        "SessionStart",
                        &json!({"source":"clear","session_id":id}).to_string(),
                    );
                    wait_until(secs, "cleared", || {
                        c.sessions_of(a)[0].claude_session_id == Some(id)
                    });
                }
                _ if !first => {
                    crown_again(&mut c, sa);
                    assert!(shim.call_ok("get_ticket", peer.clone())["crown_rules"].is_string());
                    drop(c);
                    h.restart();
                    c = h.client("crown-bytes");
                }
                _ => {}
            }
            if !first {
                let worker = shim.call_ok("get_ticket", peer.clone());
                let bytes = serde_json::to_vec(&worker).unwrap().len();
                let cap = if edge == "restart" { 2100 } else { 25000 };
                assert!(bytes <= cap, "{edge} peer: {bytes} bytes over {cap}");
                assert_eq!(worker["crown_rules"].is_string(), edge != "restart");
            }
            let own = shim.call_ok("get_ticket", json!({}));
            let bytes = serde_json::to_vec(&own).unwrap().len();
            assert_eq!(own["open_hands"].as_array().unwrap().len(), usize::from(edge != "clear"));
            let due = first && edge != "restart";
            assert_eq!(own["crown"].is_string(), due);
            assert_eq!(own["crown_rules_at"].is_string(), !due);
            let cap = if due { 27000 } else { 4000 };
            assert!(bytes <= cap, "{edge} own first={first}: {bytes} bytes over {cap}");
            if edge == "clear" {
                assert!(
                    own.get("resolved_asks").is_none()
                        && own.get("resolved_asks_omitted").is_none()
                );
            } else {
                assert_eq!(own["resolved_asks"].as_array().unwrap().len(), 3);
                assert_eq!(own["resolved_asks_omitted"], 13);
                assert_eq!(own["open_hands"][0]["revision"], 1);
            }
        }
    }
}
