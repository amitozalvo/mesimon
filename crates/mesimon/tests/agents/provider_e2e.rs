//! Provider selection, ownership and observation safety through the real daemon.
//! The fixture runtime publishes explicitly synthetic observations. Native
//! compatibility is checked separately by ci/codex-state-e2e.py.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;
use common::*;

use std::path::PathBuf;
use std::time::Duration;

use mesimon_core::board::{
    AgentProvider, ExitReason, FailReason, SessionKind, SessionRecord, SessionState, StopReason,
    WorkspaceStrategy, CODEX_RESUME_FAILED,
};
use mesimon_core::command::{
    AgentTicketView, Command, Deliver, PendingAction, Response, StartPrompt,
};
use mesimon_core::Principal;
use serde_json::{json, Value};

struct Fixture {
    owner: TestFixture,
    repo: PathBuf,
    paths: mesimon_daemon::Paths,
    daemon: std::cell::RefCell<support::TestProcess>,
}

impl Fixture {
    fn boot(name: &str) -> Option<Self> {
        Self::boot_with_spawn_failure(name, false)
    }

    fn boot_with_spawn_failure(name: &str, enable_spawn_failure: bool) -> Option<Self> {
        Self::boot_configured(name, enable_spawn_failure, &[])
    }

    fn boot_configured(
        name: &str,
        enable_spawn_failure: bool,
        env: &[(&str, &str)],
    ) -> Option<Self> {
        Self::boot_layout(name, enable_spawn_failure, env, true)
    }

    fn boot_layout(
        name: &str,
        enable_spawn_failure: bool,
        env: &[(&str, &str)],
        root_repo: bool,
    ) -> Option<Self> {
        if !require_tmux() {
            return None;
        }
        let owner = TestFixture::new(name);
        let repo = owner.dir.join("repo");
        let git_root = if root_repo { repo.clone() } else { repo.join("child") };
        init_repo(&git_root, "README.md", "Provider fixture.\n");
        owner.fake_codex();
        owner.set_env("MESIMON_PANE_QUIET_MS", "600000");
        owner.set_env("MESIMON_SLEEP_MIN_AGE_MS", "0");
        if enable_spawn_failure || env.iter().any(|(key, _)| *key == "MESIMON_TEST_LEGACY_FOCUS") {
            let wrapper = owner.dir.join("tmux-with-test-barrier.py");
            let tmux = mesimon_backend_tmux::tmux_bin();
            let fail = owner.dir.join("fail-spawn");
            std::fs::write(
                &wrapper,
                format!(
                    r#"#!/usr/bin/env python3
import os,sys,time
from pathlib import Path
root=Path(__file__).parent
args=sys.argv[1:]
if 'new-session' in args and Path({fail}).exists(): sys.exit(71)
arm=root/'legacy-focus-arm'
if arm.exists():
    phase=arm.read_text()
    # T-2174 wraps the write in tmux if-shell's successful branch.
    write=args[-2] if 'if-shell' in args else ' '.join(args)
    paste='paste-buffer ' in write and phase=='paste'
    enter='send-keys ' in write and write.endswith(' Enter') and phase=='enter'
    if paste or enter:
        arm.unlink()
        (root/'legacy-focus-entered').write_text(phase)
        deadline=time.monotonic()+8
        while not (root/'legacy-focus-release').exists():
            if time.monotonic()>=deadline: sys.exit(72)
            time.sleep(.01)
os.execv({tmux}, [{tmux}]+args)
"#,
                    fail = serde_json::to_string(&fail).unwrap(),
                    tmux = serde_json::to_string(&tmux).unwrap(),
                ),
            )
            .unwrap();
            std::fs::set_permissions(&wrapper, std::os::unix::fs::PermissionsExt::from_mode(0o700))
                .unwrap();
            owner.set_env("MESIMON_TMUX_BIN", wrapper);
        }
        for (key, value) in env {
            owner.set_env(key, value);
        }
        let paths = owner.paths(&repo);
        let daemon = std::cell::RefCell::new(owner.daemon(&repo));
        wait_until(Duration::from_secs(10), "provider daemon socket", || {
            paths.orch_sock().exists()
        });
        Some(Self { owner, repo, paths, daemon })
    }

    fn client(&self) -> TestClient {
        TestClient::connect(&self.paths.orch_sock())
    }

    fn control(&self, id: uuid::Uuid, value: Value) {
        codex_control(&self.paths, id, &value);
    }

    fn claude_idle(&self, c: &mut TestClient, id: uuid::Uuid) {
        let history = self.owner.dir.join(format!("{id}.jsonl"));
        std::fs::write(&history, "{}\n").unwrap();
        hook_send_with(
            &self.paths.hook_sock(),
            &id.to_string(),
            "SessionStart",
            Some("startup"),
            &json!({"session_id":id,"transcript_path":history,"cwd":self.repo}).to_string(),
        );
        c.await_state(id, "Claude input ready", |s| matches!(s, SessionState::Idle { .. }));
    }

    fn claude_start(&self, c: &mut TestClient, id: uuid::Uuid) {
        hook_send(&self.paths.hook_sock(), &id.to_string(), "UserPromptSubmit", "{}");
        c.await_state(id, "Claude running", |s| *s == SessionState::Running);
    }

    fn claude_stop(&self, c: &mut TestClient, id: uuid::Uuid) {
        hook_send(&self.paths.hook_sock(), &id.to_string(), "Stop", "{}");
        c.await_state(id, "Claude completed", |s| {
            *s == (SessionState::Idle { stop_reason: StopReason::EndTurn })
        });
    }

    fn codex_ready(&self, c: &mut TestClient, id: uuid::Uuid) {
        c.await_state(id, "synthetic Codex input ready", |s| {
            matches!(s, SessionState::Idle { .. })
        });
        wait_until(Duration::from_secs(10), "Codex prefill delivery", || {
            !session(c, id).pending_prefill
        });
    }

    fn restart(&self, c: &mut TestClient) -> TestClient {
        assert!(matches!(c.request(Command::Shutdown), Response::Ok));
        wait_until(Duration::from_secs(10), "owned daemon shutdown", || {
            !self.paths.orch_sock().exists()
        });
        // The socket disappears before the process drops its writer lock.
        // A replacement started in that gap exits without serving.
        assert_eq!(self.daemon.borrow().wait().unwrap(), 0);
        self.daemon.replace(self.owner.daemon(&self.repo));
        wait_until(Duration::from_secs(10), "replacement daemon", || {
            self.paths.orch_sock().exists()
        });
        self.client()
    }
}

fn ticket(c: &mut TestClient, title: &str, workspace: Option<WorkspaceStrategy>) -> ulid::Ulid {
    match c.request(Command::CreateTicket {
        column: "TODO".into(),
        title: title.into(),
        workspace,
        tier: None,
    }) {
        Response::Created { id, .. } => id,
        response => panic!("create ticket: {response:?}"),
    }
}

fn select(c: &mut TestClient, provider: AgentProvider) {
    assert!(matches!(c.request(Command::SetAgentProvider { provider }), Response::Ok));
    assert_eq!(c.board().agent_provider, provider);
}

/// An archived ticket's parked record is off the snapshot (T-804), and
/// asked for by its ticket.
fn session(c: &mut TestClient, id: uuid::Uuid) -> SessionRecord {
    let board = c.board();
    if let Some(rec) = board.sessions.iter().find(|s| s.id == id) {
        return rec.clone();
    }
    let archived: Vec<_> = c.archived().iter().map(|t| t.id).collect();
    archived.into_iter().flat_map(|t| c.sessions_of(t)).find(|s| s.id == id).expect("session")
}

#[test]
fn codex_continuations_refresh_ticket_reads_and_hourly_cost_across_handover() {
    let Some(h) = Fixture::boot("codex-rollouts") else { return };
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let crown = ticket(&mut c, "Read ticket usage", None);
    let sa = c.spawn_claude(crown);
    h.codex_ready(&mut c, sa);
    assert!(matches!(c.request(Command::CrownTicket { id: crown }), Response::Ok));
    assert!(matches!(c.request(Command::SetCrownCost { on: true }), Response::Ok));
    let worker = ticket(&mut c, "Rotate a rollout", None);
    let key = c.key_of(worker);
    let sid = c.spawn_claude(worker);
    h.codex_ready(&mut c, sid);
    let thread = session(&mut c, sid).codex_thread_id.unwrap();
    let day = h.owner.dir.join("synthetic-codex-home/sessions/2026/10/01");
    std::fs::create_dir_all(&day).unwrap();
    let base = day.join(format!("rollout-base-{thread}.jsonl"));
    let second = day.join(format!("rollout-second-{thread}_z.jsonl"));
    let third = day.join(format!("rollout-third-{thread}_a.jsonl"));
    let stamp = |hour| format!("2026-10-01T{hour}:00:00Z");
    let write_rollout = |path, hour, model, input, cached, output, last, reply| {
        let header = json!({"timestamp":stamp(hour), "type":"session_meta",
            "payload":{"id":thread,"cwd":h.repo,"thread_source":"user"}});
        let tokens = json!({"timestamp":stamp(hour),"type":"event_msg","payload":{
            "type":"token_count","info":{"model_context_window":1000,
                "total_token_usage":{"input_tokens":input,"cached_input_tokens":cached,"output_tokens":output},
                "last_token_usage":{"input_tokens":last}}}});
        let message = json!({"timestamp":stamp(hour),"type":"response_item","payload":{
            "type":"message","role":"assistant","content":[{"type":"output_text","text":reply}]}});
        let records = if model {
            format!(
                "{header}\n{}\n{tokens}\n{message}\n",
                json!({"type":"turn_context","payload":{"model":"gpt-6-astra"}})
            )
        } else {
            format!("{header}\n{tokens}\n{message}\n")
        };
        std::fs::write(path, records).unwrap();
    };
    let complete = |turn| {
        h.control(
            sid,
            json!({"state":{"state":"idle","stop_reason":"end_turn"},
            "turn_id":turn,"history_path":base}),
        );
    };
    let await_read = |c: &mut TestClient, path: &std::path::Path, pct, total| {
        wait_until(Duration::from_secs(10), "the continuation's context and cost", || {
            matches!(c.send(Principal::Agent { session: sa },
                Command::AgentReadTicket { key: key.clone(), full: false, plan: false }),
                Response::AgentTicket { ticket } if ticket.context.as_ref().and_then(|v| v.pct) == Some(pct)
                    && ticket.cost.as_ref().is_some_and(|v| v.tokens == total && v.unpriced == 0))
        });
        let mut shim = Shim::ready(&h.paths.orch_sock(), sa);
        let answer = shim.call_ok("get_ticket", json!({"key":key}));
        assert_eq!(answer["context"]["pct"], json!(pct));
        assert_eq!(answer["cost"]["tokens"], json!(total));
        let rec = session(c, sid);
        assert_eq!(rec.transcript_path.as_deref(), path.to_str());
        let preview = mesimon_daemon::agents::read_preview(SessionKind::Codex, path).unwrap();
        assert_eq!(preview.text, Some(format!("Reply at {pct}%")));
    };

    write_rollout(&base, 10, true, 100, 20, 10, 100, "Reply at 10%");
    complete("turn-1");
    await_read(&mut c, &base, 10, 110);
    write_rollout(&second, 11, false, 400, 50, 25, 300, "Reply at 30%");
    complete("turn-2");
    await_read(&mut c, &second, 30, 425);

    let mut c = h.restart(&mut c);
    await_read(&mut c, &second, 30, 425);
    write_rollout(&third, 12, false, 900, 130, 55, 500, "Reply at 50%");
    complete("turn-3");
    await_read(&mut c, &third, 50, 955);
    let mut c = h.restart(&mut c);
    await_read(&mut c, &third, 50, 955);

    let disk = mesimon_daemon::cost::read_only(&h.paths).unwrap();
    let row = &disk.tickets[&worker];
    assert_eq!(row.conversations.len(), 3);
    assert_eq!(row.hours.len(), 3);
    for (hour, expected) in [(10, (80, 20, 10)), (11, (270, 30, 15)), (12, (420, 80, 30))] {
        let hour = mesimon_core::usage::rfc3339_ms(&stamp(hour)).unwrap() / 3_600_000;
        let tokens = row.hours[&hour]["gpt-6-astra"];
        assert_eq!((tokens.input, tokens.read, tokens.output), expected);
    }
}

#[test]
fn project_switches_preserve_old_running_and_sleeping_sessions_and_scoped_tools() {
    let Some(h) = Fixture::boot("providers") else { return };
    let mut c = h.client();
    assert_eq!(c.board().agent_provider, AgentProvider::ClaudeCode);
    let a = ticket(&mut c, "old Claude", None);
    let claude = c.spawn_claude(a);
    h.claude_idle(&mut c, claude);
    select(&mut c, AgentProvider::Codex);
    let b = ticket(&mut c, "new Codex", None);
    let codex = c.spawn_claude(b);
    h.codex_ready(&mut c, codex);
    assert!(!h.repo.join(".codex").exists(), "shared checkout is not ours to prepare");
    let native_before = session(&mut c, codex);
    // A plain start's title waits in the box for the person (T-2079).
    assert_eq!(native_before.typed_title.as_deref(), Some("new Codex"));
    assert!(native_before.awaits_first_prompt);
    let foreign =
        json!({"session_id":claude, "transcript_path":h.owner.dir.join("foreign-claude.jsonl")})
            .to_string();
    hook_send_with(
        &h.paths.hook_sock(),
        &codex.to_string(),
        "SessionEnd",
        Some("prompt_input_exit"),
        &foreign,
    );
    hook_send(&h.paths.hook_sock(), &codex.to_string(), "PermissionRequest", &foreign);
    std::thread::sleep(Duration::from_millis(400));
    let native_after = session(&mut c, codex);
    assert_eq!(native_after.state, native_before.state, "Claude hooks cannot change Codex state");
    assert_eq!(native_after.codex_thread_id, native_before.codex_thread_id);
    assert_eq!(native_after.transcript_path, native_before.transcript_path);
    assert_eq!(native_after.claude_session_id, None);
    let thread = session(&mut c, codex).codex_thread_id.unwrap();
    assert_eq!(session(&mut c, codex).kind, SessionKind::Codex);
    for id in [claude, codex] {
        assert!(matches!(
            c.send(Principal::Agent { session: id }, Command::AgentGetTicket { full: false }),
            Response::AgentTicket { .. }
        ));
        assert!(matches!(
            c.send(
                Principal::Agent { session: id },
                Command::SetAgentProvider { provider: AgentProvider::ClaudeCode }
            ),
            Response::Err { .. }
        ));
    }
    assert!(matches!(
        c.request(Command::SpawnSession {
            ticket: a,
            kind: SessionKind::Codex,
            submit_prompt: false,
            plan: false
        }),
        Response::Err { .. }
    ));
    h.claude_start(&mut c, claude);
    h.claude_stop(&mut c, claude);
    assert!(matches!(c.request(Command::SleepSession { id: claude }), Response::Ok));
    assert!(matches!(
        c.request(Command::WakeSession { id: claude }),
        Response::Spawned { fresh: false, .. }
    ));
    assert_eq!(session(&mut c, claude).kind, SessionKind::Claude);
    h.claude_idle(&mut c, claude);
    h.control(
        codex,
        json!({"state":{"state":"idle","stop_reason":"end_turn"},"turn_id":"synthetic-finished"}),
    );
    c.await_state(codex, "Codex complete", |s| {
        *s == (SessionState::Idle { stop_reason: StopReason::EndTurn })
    });
    assert!(matches!(c.request(Command::SleepSession { id: codex }), Response::Ok));
    wait_until(Duration::from_secs(10), "Codex worker fully stopped", || {
        !session(&mut c, codex).codex_stopping
    });
    select(&mut c, AgentProvider::ClaudeCode);
    assert!(matches!(
        c.request(Command::SpawnSession {
            ticket: b,
            kind: SessionKind::Claude,
            submit_prompt: false,
            plan: false
        }),
        Response::Err { .. }
    ));
    let woke = c.request(Command::WakeSession { id: codex });
    assert!(matches!(woke, Response::Spawned { fresh: false, .. }), "{woke:?}");
    c.await_state(codex, "resumed Codex", |s| matches!(s, SessionState::Idle { .. }));
    assert_eq!(session(&mut c, codex).codex_thread_id.as_deref(), Some(thread.as_str()));
    let launches = std::fs::read_to_string(h.owner.dir.join("runtime-launches.jsonl")).unwrap();
    assert!(launches
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .any(|v| v["resume"] == thread));
    let d = ticket(&mut c, "new Claude again", None);
    let new_claude = c.spawn_claude(d);
    assert_eq!(session(&mut c, new_claude).kind, SessionKind::Claude);
    c = h.restart(&mut c);
    assert_eq!(c.board().agent_provider, AgentProvider::ClaudeCode);
    assert_eq!(session(&mut c, codex).kind, SessionKind::Codex);
    assert_eq!(session(&mut c, codex).codex_thread_id.as_deref(), Some(thread.as_str()));
    assert_eq!(session(&mut c, claude).kind, SessionKind::Claude);
}

#[test]
fn a_crown_wakes_a_person_parked_codex_seat_on_its_original_thread() {
    let Some(h) = Fixture::boot("codex-parked-takeover") else { return };
    let mut c = h.client();
    let crown = ticket(&mut c, "Coordinate", None);
    let caller = c.spawn_claude(crown);
    assert!(matches!(c.request(Command::CrownTicket { id: crown }), Response::Ok));
    select(&mut c, AgentProvider::Codex);
    let worker = ticket(&mut c, "Standing reviewer", None);
    let key = c.key_of(worker);
    let id = c.spawn_claude(worker);
    h.codex_ready(&mut c, id);
    let thread = c.record(id).codex_thread_id.unwrap();
    assert!(matches!(c.request(Command::SleepSession { id }), Response::Ok));
    wait_until(Duration::from_secs(15), "parked checkout released", || {
        !c.crown_board(caller).checkout_held_by.contains(&key)
    });
    assert_eq!(c.record(id).started_by, None);
    let wake = c.crown_start(caller, &key, "shared_checkout");
    assert!(matches!(wake, Response::AgentStarted { woken: true, .. }), "{wake:?}");
    h.codex_ready(&mut c, id);
    let seat = c.board().live_agent(worker).unwrap().clone();
    assert_eq!(seat.id, id);
    assert_eq!(seat.started_by, Some(crown));
    assert_eq!(seat.codex_thread_id, Some(thread));
}

/// Enter on a parked agent's ticket-page row sends ResumeSession. Codex
/// announces a rollout path at selection but creates it on the first turn.
#[test]
fn parked_codex_before_first_turn_wakes_working_on_its_brief() {
    let Some(h) = Fixture::boot("codex_empty_wake") else { return };
    initial(&h, json!({"deferred_rollout":true}));
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let t = ticket(&mut c, "count the entries", None);
    assert!(matches!(
        c.request(Command::WriteNote {
            ticket: t,
            note: None,
            text: "Include hidden entries.".into(),
            rev: None,
        }),
        Response::NoteWritten { .. }
    ));
    let id = c.spawn_claude(t);
    h.codex_ready(&mut c, id);
    let unused = c.record(id).codex_thread_id.unwrap();
    assert!(matches!(c.request(Command::SleepSession { id }), Response::Ok));
    wait_until(Duration::from_secs(10), "park cleanup", || !c.record(id).codex_stopping);

    assert!(matches!(
        c.request(Command::ResumeSession { id, confirm: false }),
        Response::Spawned { fresh: true, .. }
    ));
    c.await_state(id, "first turn after wake", |s| *s == SessionState::Running);
    assert_ne!(c.record(id).codex_thread_id.as_deref(), Some(unused.as_str()));
    let input = input(&h, id).replace('\r', "\n");
    assert!(input.contains("count the entries\n\nInclude hidden entries."), "{input:?}");
    assert_eq!(submits(&h, id), 1);
}

#[test]
fn parked_codex_after_switching_from_a_resumed_thread_wakes_fresh() {
    let Some(h) = Fixture::boot("codex_switched_wake") else { return };
    initial(&h, json!({"deferred_rollout":true}));
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let ticket = ticket(&mut c, "wake after selecting a new thread", None);
    let id = c.spawn_claude(ticket);
    h.codex_ready(&mut c, id);
    let original = c.record(id);
    let original_history = PathBuf::from(original.transcript_path.unwrap());
    std::fs::write(&original_history, "{}\n").unwrap();
    assert!(matches!(c.request(Command::SleepSession { id }), Response::Ok));
    wait_until(Duration::from_secs(10), "original park cleanup", || !c.record(id).codex_stopping);
    let exact = c.request(Command::ResumeSession { id, confirm: false });
    assert!(matches!(exact, Response::Spawned { fresh: false, .. }), "{exact:?}");
    h.codex_ready(&mut c, id);
    assert_eq!(c.record(id).codex_thread_id, original.codex_thread_id);
    assert_eq!(c.record(id).codex_thread_before_first_turn, Some(false));

    h.control(id, json!({"state":{"state":"running"},"turn_id":"before-clear"}));
    c.await_state(id, "standing seat ran a turn", |s| *s == SessionState::Running);
    let unused = "unpersisted-thread";
    h.control(id, json!({"select_thread":unused,"state":{"state":"idle","stop_reason":"unknown"}}));
    wait_until(Duration::from_secs(10), "the new thread without a rollout", || {
        let rec = c.record(id);
        rec.codex_thread_id.as_deref() == Some(unused)
            && matches!(rec.state, SessionState::Idle { .. })
            && !rec.observation_hold
            && rec.codex_thread_before_first_turn == Some(true)
            && rec.transcript_path.is_some_and(|p| !PathBuf::from(p).exists())
    });
    assert!(matches!(c.request(Command::SleepSession { id }), Response::Ok));
    wait_until(Duration::from_secs(10), "switched park cleanup", || !c.record(id).codex_stopping);
    let wake = c.request(Command::WakeSession { id });
    assert!(matches!(wake, Response::Spawned { fresh: true, .. }), "{wake:?}");
    h.codex_ready(&mut c, id);
    assert_ne!(c.record(id).codex_thread_id.as_deref(), Some(unused));
    assert!(original_history.is_file());
    assert!(!c.record(id).pending_submit, "standing seat must not replay its ticket brief");
}

#[test]
fn failed_empty_codex_selection_can_retry_on_the_same_seat() {
    let Some(h) = Fixture::boot("codex_retry_empty") else { return };
    initial(&h, json!({"deferred_rollout":true}));
    let mut c = h.client();
    let crown = ticket(&mut c, "coordinate", None);
    let reader = c.spawn_claude(crown);
    assert!(matches!(c.request(Command::CrownTicket { id: crown }), Response::Ok));
    h.claude_idle(&mut c, reader);
    select(&mut c, AgentProvider::Codex);

    for crown_retry in [false, true] {
        let (ticket, id) = if crown_retry {
            let t = ticket(&mut c, "retry the crown's empty conversation", None);
            let key = c.key_of(t);
            let started = c.crown_start(reader, &key, "worktree");
            assert!(matches!(started, Response::AgentStarted { .. }), "{started:?}");
            wait_until(Duration::from_secs(10), "crown's seat starts", || {
                c.board().sessions.iter().any(|s| s.ticket == t)
            });
            let id = c.board().sessions.iter().find(|s| s.ticket == t).unwrap().id;
            c.await_state(id, "crown's first turn", |s| *s == SessionState::Running);
            let turn = c.record(id).codex_turn_id.unwrap();
            h.control(
                id,
                json!({"state":{"state":"idle","stop_reason":"end_turn"},"turn_id":turn}),
            );
            c.await_state(id, "crown's first turn ends", |s| {
                *s == (SessionState::Idle { stop_reason: StopReason::EndTurn })
            });
            assert!(matches!(c.request(Command::SleepSession { id }), Response::Ok));
            wait_until(Duration::from_secs(10), "original park cleanup", || {
                !c.record(id).codex_stopping
            });
            h.control(id, json!({}));
            let exact = c.request(Command::ResumeSession { id, confirm: false });
            assert!(matches!(exact, Response::Spawned { fresh: false, .. }), "{exact:?}");
            h.codex_ready(&mut c, id);
            h.control(id, json!({"select_thread":"crown-unpersisted-thread"}));
            wait_until(Duration::from_secs(10), "crown's empty thread", || {
                c.record(id).codex_thread_id.as_deref() == Some("crown-unpersisted-thread")
            });
            (t, id)
        } else {
            let (t, id, _, _) = cut(&mut c, "retry an empty conversation");
            h.codex_ready(&mut c, id);
            (t, id)
        };
        let unused = c.record(id).codex_thread_id.unwrap();
        assert!(matches!(c.request(Command::SleepSession { id }), Response::Ok));
        wait_until(Duration::from_secs(10), "park cleanup", || !c.record(id).codex_stopping);
        // Force the exact attempt an older daemon made for this empty thread.
        let path = mesimon_daemon::agents::codex::snapshot_path(&h.paths, id);
        let mut snapshot: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        snapshot["launch_phase"] = json!("unknown");
        mesimon_daemon::agents::codex::write_json(&path, &snapshot).unwrap();
        let exact = c.request(Command::ResumeSession { id, confirm: false });
        assert!(matches!(exact, Response::Spawned { fresh: false, .. }), "{exact:?}");
        c.await_state(id, "failed exact resume", |s| {
            *s == (SessionState::Exited { reason: ExitReason::Crashed })
        });
        wait_until(Duration::from_secs(10), "failed resume cleanup", || {
            !c.record(id).codex_stopping
        });
        assert_eq!(c.record(id).detail.as_deref(), Some(CODEX_RESUME_FAILED));

        let receipt = if crown_retry {
            let key = c.key_of(ticket);
            let started = c.crown_start(reader, &key, "worktree");
            let Response::AgentStarted {
                prompt: Some(StartPrompt::None), seen: Some(seen), ..
            } = started
            else {
                panic!(
                    "standing seat must report no pending brief and carry its receipt: {started:?}"
                );
            };
            Some((key, seen))
        } else {
            let resumed = c.request(Command::ResumeSession { id, confirm: false });
            assert!(matches!(resumed, Response::Spawned { fresh: true, .. }), "{resumed:?}");
            None
        };
        if crown_retry {
            h.codex_ready(&mut c, id);
            assert!(!c.record(id).pending_submit);
        } else {
            c.await_state(id, "first brief on an unused seat", |s| *s == SessionState::Running);
            assert_eq!(submits(&h, id), 1);
        }
        assert_ne!(c.record(id).codex_thread_id.as_deref(), Some(unused.as_str()));
        assert!(c.record(id).detail.is_none());
        if let Some((key, seen)) = receipt {
            let ask = c.send(
                Principal::Agent { session: reader },
                Command::AgentAskTicket {
                    key,
                    text: "Follow up on the standing seat.".into(),
                    seen: Some(seen),
                    plan: false,
                    deliver: mesimon_core::command::Deliver::Idle,
                    expect_secs: None,
                },
            );
            assert!(matches!(ask, Response::AgentAsked { .. }), "{ask:?}");
        }
    }
}

/// The provider bed normally replaces the entire runtime. For the wake, let
/// the production supervisor launch both children and record their actual argv.
#[test]
fn reclaimed_codex_rollout_resumes_without_native_terminal_permission_flags() {
    use mesimon_core::board::{CodexApproval, CodexSandbox};
    use std::os::unix::fs::{symlink, PermissionsExt};

    let Some(h) = Fixture::boot("codex-reclaimed-resume") else { return };
    initial(&h, json!({"deferred_rollout":true}));
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let (ticket, id, _, tree) = cut(&mut c, "resume the reviewer");
    h.codex_ready(&mut c, id);
    h.control(id, json!({"state":{"state":"idle","stop_reason":"end_turn"},"turn_id":"prior"}));
    c.await_state(id, "completed reviewer", |s| {
        *s == SessionState::Idle { stop_reason: StopReason::EndTurn }
    });
    let worker = c.record(id);
    let thread = worker.codex_thread_id.unwrap();
    let rollout = PathBuf::from(worker.transcript_path.unwrap());
    assert!(matches!(c.request(Command::SleepSession { id }), Response::Ok));
    wait_until(Duration::from_secs(10), "park cleanup", || !c.record(id).codex_stopping);
    assert!(matches!(c.request(Command::ArchiveTicket { id: ticket }), Response::Ok));
    wait_until(Duration::from_secs(15), "worktree reclaimed", || !tree.exists());
    assert!(rollout.is_file());
    assert!(matches!(c.request(Command::UnarchiveTicket { id: ticket }), Response::Ok));
    let board = c.board();
    let name = board.ticket(ticket).unwrap().column.clone();
    let mut settings = board.column(&name).unwrap().settings.clone();
    settings.codex_sandbox = CodexSandbox::ReadOnly;
    settings.codex_approval = CodexApproval::Never;
    assert!(matches!(c.request(Command::SetColumnSettings { name, settings }), Response::Ok));

    let runtime = h.owner.dir.join("fake-codex-runtime.py");
    std::fs::remove_file(&runtime).unwrap();
    symlink(env!("CARGO_BIN_EXE_mesimon"), runtime).unwrap();
    let cli = h.owner.dir.join("must-not-launch-real-codex");
    std::fs::write(
        &cli,
        r#"#!/usr/bin/env python3
import json, socket, sys, time
from pathlib import Path
args = sys.argv[1:]
server = "app-server" in args
root = Path(__file__).parent
capture = root / ("server-argv" if server else "terminal-argv")
capture.with_suffix(".tmp").write_text(json.dumps(args))
capture.with_suffix(".tmp").replace(capture)
if server:
    with socket.socket(socket.AF_UNIX) as listener:
        listener.bind(args[args.index("--listen") + 1].removeprefix("unix://"))
        listener.listen()
        time.sleep(15)
"#,
    )
    .unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(matches!(
        c.request(Command::ResumeSession { id, confirm: false }),
        Response::Provisioning
    ));
    let terminal = h.owner.dir.join("terminal-argv");
    wait_until(Duration::from_secs(15), "native resume command", || terminal.exists());
    let args = |path| serde_json::from_slice::<Vec<String>>(&std::fs::read(path).unwrap()).unwrap();
    let native = args(terminal);
    let server = args(h.owner.dir.join("server-argv"));
    assert!(tree.is_dir() && rollout.is_file());
    assert!(native.ends_with(&["resume".into(), thread]));
    for setting in [r#"sandbox_mode="read-only""#, r#"approval_policy="never""#] {
        assert!(server.iter().any(|arg| arg == setting), "{server:?}");
        assert!(!native.iter().any(|arg| arg == setting), "remote resume rejects {setting}");
    }
}

#[test]
fn parked_codex_with_a_turn_reports_failed_thread_selection() {
    let Some(h) = Fixture::boot("codex_failed_selection") else { return };
    initial(&h, json!({"deferred_rollout":true}));
    let mut c = h.client();
    let crown = ticket(&mut c, "coordinate", None);
    let reader = c.spawn_claude(crown);
    assert!(matches!(c.request(Command::CrownTicket { id: crown }), Response::Ok));
    h.claude_idle(&mut c, reader);
    select(&mut c, AgentProvider::Codex);
    let (t, id, _, _) = cut(&mut c, "resume my conversation");
    let key = c.key_of(t);
    h.codex_ready(&mut c, id);
    h.control(id, json!({"state":{"state":"idle","stop_reason":"end_turn"},"turn_id":"prior"}));
    c.await_state(id, "prior turn completed", |s| {
        *s == (SessionState::Idle { stop_reason: StopReason::EndTurn })
    });
    // Even an empty later projection and a lost file cannot erase that turn.
    h.control(id, json!({"state":{"state":"idle","stop_reason":"unknown"},"turn_id":null}));
    c.await_state(id, "back at the idle composer", |s| {
        *s == (SessionState::Idle { stop_reason: StopReason::Unknown })
    });
    assert!(matches!(c.request(Command::SleepSession { id }), Response::Ok));
    wait_until(Duration::from_secs(10), "park cleanup", || !c.record(id).codex_stopping);

    std::fs::remove_file(c.record(id).transcript_path.unwrap()).unwrap();
    assert!(matches!(
        c.request(Command::ResumeSession { id, confirm: false }),
        Response::Spawned { fresh: false, .. }
    ));
    c.await_state(id, "failed exact resume", |s| matches!(s, SessionState::Exited { .. }));
    wait_until(Duration::from_secs(10), "failed resume cleanup", || !c.record(id).codex_stopping);
    let state = c.agent_read(reader, &key).unwrap().state.unwrap();
    assert_eq!(state.exited.as_deref(), Some("resume failed ∙ no thread selected"));
    let retry = c.request(Command::ResumeSession { id, confirm: false });
    assert!(matches!(retry, Response::Spawned { fresh: false, .. }), "{retry:?}");
    c.await_state(id, "failed retry keeps the old thread", |s| {
        *s == (SessionState::Exited { reason: ExitReason::Crashed })
    });
}

/// A column's timer applies to Codex too, but an idle-looking observation
/// hold and an active turn must survive it. Wake keeps the exact thread.
#[test]
fn column_autosleep_parks_codex_only_when_observed_quiet_and_resumes_its_thread() {
    let Some(h) = Fixture::boot_configured(
        "codexautosleep",
        false,
        &[
            ("MESIMON_INACTIVITY_PARK_TICKS", "1"),
            ("MESIMON_INACTIVITY_MINUTE_MS", "3000"),
            ("MESIMON_CODEX_BIN", "/usr/bin/tail"),
        ],
    ) else {
        return;
    };
    // T-1055: the real native app-server holds the rollout below the pane's
    // runtime. A snapshot-only fixture missed the resulting ownership veto.
    std::fs::write(h.owner.dir.join("initial-screen.json"), r#"{"history_owner":true}"#).unwrap();
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let mut ids = Vec::new();
    for title in ["quiet", "held", "working"] {
        let t = ticket(&mut c, title, None);
        let id = c.spawn_claude(t);
        h.codex_ready(&mut c, id);
        ids.push(id);
    }
    let [quiet, held, working] = ids[..] else { unreachable!() };
    h.control(held, json!({"hold":true}));
    h.control(working, json!({"state":{"state":"running"},"turn_id":"working-turn"}));
    c.await_state(working, "active Codex turn", |s| *s == SessionState::Running);
    wait_until(Duration::from_secs(10), "observation hold", || {
        session(&mut c, held).observation_hold
    });
    let thread = session(&mut c, quiet).codex_thread_id.unwrap();
    let rec = session(&mut c, quiet);
    let owner = std::process::Command::new("lsof")
        .args(["-t", rec.transcript_path.as_deref().unwrap()])
        .output()
        .unwrap();
    assert!(
        owner.status.success() && !owner.stdout.is_empty(),
        "the fixture must expose a live native transcript owner"
    );
    std::thread::sleep(Duration::from_secs(4));
    assert!(session(&mut c, quiet).state.has_pane(), "timer defaults off");
    let mut settings = c.board().column("DONE").unwrap().settings.clone();
    settings.sleep_after_minutes = 1;
    settings.requires_merge = false;
    assert!(matches!(
        c.request(Command::SetColumnSettings { name: "DONE".into(), settings }),
        Response::Ok
    ));
    for id in [quiet, held, working] {
        let ticket = session(&mut c, id).ticket;
        assert!(matches!(
            c.request(Command::MoveTicket { id: ticket, column: "DONE".into(), before: None }),
            Response::Ok
        ));
    }
    c.await_state(quiet, "Codex automatically sleeping", |s| *s == SessionState::Sleeping);
    assert!(session(&mut c, held).state.has_pane(), "observation hold prevents auto-sleep");
    assert_eq!(session(&mut c, working).state, SessionState::Running);
    wait_until(Duration::from_secs(10), "automatic Codex cleanup", || {
        !session(&mut c, quiet).codex_stopping
    });
    assert_eq!(session(&mut c, quiet).codex_thread_id.as_deref(), Some(thread.as_str()));
    let feed = std::fs::read_to_string(h.paths.state_dir.join("activity.jsonl")).unwrap();
    assert!(feed
        .lines()
        .any(|line| { line.contains("\"autosleep\"") && line.contains("\"automation\"") }));
    assert!(matches!(
        c.request(Command::WakeSession { id: quiet }),
        Response::Spawned { fresh: false, .. }
    ));
    h.codex_ready(&mut c, quiet);
    assert_eq!(session(&mut c, quiet).codex_thread_id.as_deref(), Some(thread.as_str()));
    let launches = std::fs::read_to_string(h.owner.dir.join("runtime-launches.jsonl")).unwrap();
    assert!(launches
        .lines()
        .any(|line| { serde_json::from_str::<Value>(line).unwrap()["resume"] == thread }));
    c.await_state(quiet, "resumed Codex sleeps again", |s| *s == SessionState::Sleeping);
    h.control(held, json!({"hold":false}));
    c.await_state(held, "released observation hold sleeps", |s| *s == SessionState::Sleeping);
    assert_eq!(session(&mut c, working).state, SessionState::Running);
}

fn starts_with_any_status_line(footer: &str) {
    let Some(h) = Fixture::boot("providercontextstart") else { return };
    std::fs::write(
        h.owner.dir.join("initial-screen.json"),
        json!({
            "screen":format!("Synthetic provider fixture\r\n› \r\n{footer}")
        })
        .to_string(),
    )
    .unwrap();
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let immediate = ticket(&mut c, "immediate start", None);
    let id = match c.request(Command::SpawnSession {
        ticket: immediate,
        kind: SessionKind::Codex,
        submit_prompt: true,
        plan: false,
    }) {
        Response::Spawned { id, .. } => id,
        response => panic!("immediate spawn: {response:?}"),
    };
    c.await_state(id, "immediate prompt accepted", |s| *s == SessionState::Running);
    let waiting = ticket(&mut c, "queued start", None);
    assert!(matches!(
        c.request(Command::PromptSession {
            ticket: waiting,
            text: "queued instructions".into(),
            queued: true,
            immediately: false,
            accept_plan: false,
            plan: false,
            tier: None,
            recipient: None,
            resend: false,
            uploads: Vec::new(),
        }),
        Response::Queued { .. }
    ));
    assert!(c.board().live_agent(waiting).is_none());
    h.control(id, json!({"state":{"state":"idle","stop_reason":"end_turn"}}));
    wait_until(Duration::from_secs(15), "queued prompt accepted", || {
        c.board().live_agent(waiting).is_some_and(|s| s.state == SessionState::Running)
    });
    let queued = c.board().live_agent(waiting).unwrap().id;
    std::thread::sleep(Duration::from_millis(1200));
    for (sid, title) in [(id, "immediate start"), (queued, "queued start")] {
        let record = session(&mut c, sid);
        assert!(!record.pending_prefill && !record.pending_submit && !record.codex_submit_sent);
        let input = std::fs::read_to_string(h.owner.dir.join(format!("{sid}.input"))).unwrap();
        assert_eq!(input.matches(title).count(), 1, "{input:?}");
        if sid == queued {
            assert_eq!(input.matches("queued instructions").count(), 1, "{input:?}");
        }
        assert_eq!(
            std::fs::read_to_string(h.owner.dir.join(format!("{sid}.submits"))).unwrap(),
            "1"
        );
    }
}

#[test]
fn arbitrary_status_line_submits_immediate_and_queued_starts_once() {
    starts_with_any_status_line("my completely arbitrary status");
}

#[test]
fn no_status_line_submits_immediate_and_queued_starts_once() {
    starts_with_any_status_line("");
}

#[test]
fn a_hidden_cursor_keeps_initial_input_out_of_a_startup_dialog() {
    let Some(h) = Fixture::boot("providercursorhold") else { return };
    std::fs::write(
        h.owner.dir.join("initial-screen.json"),
        json!({
            "screen":"› old composer\r\n? for shortcuts\r\nUnknown startup dialog\r\n› 1. Continue",
            "cursor":null
        })
        .to_string(),
    )
    .unwrap();
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let ticket = ticket(&mut c, "wait for the actual composer", None);
    let id = match c.request(Command::SpawnSession {
        ticket,
        kind: SessionKind::Codex,
        submit_prompt: true,
        plan: false,
    }) {
        Response::Spawned { id, .. } => id,
        response => panic!("spawn: {response:?}"),
    };
    c.await_state(id, "structured idle with a native modal", |s| {
        matches!(s, SessionState::Idle { .. })
    });
    std::thread::sleep(Duration::from_millis(1500));
    assert!(session(&mut c, id).pending_prefill);
    assert!(!h.owner.dir.join(format!("{id}.input")).exists());
    h.control(id, json!({"screen":"Synthetic provider fixture\r\n› ","cursor":[2,1]}));
    c.await_state(id, "composer accepts prompt after dialog closes", |s| {
        *s == SessionState::Running
    });
    assert_eq!(std::fs::read_to_string(h.owner.dir.join(format!("{id}.submits"))).unwrap(), "1");
}

#[test]
fn codex_worktree_launches_expose_existing_trust_without_writing_settings() {
    let Some(h) = Fixture::boot("provider-worktree-layer") else { return };
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let ticket = ticket(&mut c, "reuse repository trust", Some(WorkspaceStrategy::Worktree));
    assert!(matches!(
        c.request(Command::SpawnSession {
            ticket,
            kind: SessionKind::Codex,
            submit_prompt: false,
            plan: false,
        }),
        Response::Provisioning
    ));
    wait_until(Duration::from_secs(15), "Codex worktree launch", || {
        c.board().live_agent(ticket).is_some()
    });
    let id = c.board().live_agent(ticket).unwrap().id;
    h.codex_ready(&mut c, id);
    let rec = session(&mut c, id);
    let cwd = PathBuf::from(&rec.cwd);
    let layer = cwd.join(".codex");
    assert!(layer.is_dir());
    assert_eq!(std::fs::read_dir(&layer).unwrap().count(), 0, "no config file or trust entry");
    assert!(git(&cwd, &["status", "--porcelain"]).is_empty(), "empty directory keeps Git clean");
    assert!(!h.repo.join(".codex").exists());

    // A missing directory on wake covers worktrees provisioned by older
    // versions too. Existing config, files and symlinks belong to the user.
    let settings = "# User settings\napproval_policy = \"on-request\"\n";
    let elsewhere = h.owner.dir.join("existing-codex");
    std::fs::create_dir(&elsewhere).unwrap();
    std::fs::write(elsewhere.join("config.toml"), settings).unwrap();
    for existing in ["missing", "config", "symlink", "file"] {
        assert!(matches!(c.request(Command::SleepSession { id }), Response::Ok));
        wait_until(Duration::from_secs(10), "Codex stopped before worktree wake", || {
            !session(&mut c, id).codex_stopping
        });
        match existing {
            "missing" => std::fs::remove_dir(&layer).unwrap(),
            "config" => std::fs::write(layer.join("config.toml"), settings).unwrap(),
            "symlink" => {
                std::fs::remove_file(layer.join("config.toml")).unwrap();
                std::fs::remove_dir(&layer).unwrap();
                std::os::unix::fs::symlink(&elsewhere, &layer).unwrap();
            }
            "file" => {
                std::fs::remove_file(&layer).unwrap();
                std::fs::write(&layer, "user file").unwrap();
            }
            _ => unreachable!(),
        }
        assert!(matches!(
            c.request(Command::WakeSession { id }),
            Response::Spawned { fresh: false, .. }
        ));
        h.codex_ready(&mut c, id);
        assert_eq!(session(&mut c, id).codex_thread_id, rec.codex_thread_id);
        match existing {
            "missing" => assert_eq!(std::fs::read_dir(&layer).unwrap().count(), 0),
            "config" => {
                assert_eq!(std::fs::read_to_string(layer.join("config.toml")).unwrap(), settings);
            }
            "symlink" => {
                assert_eq!(std::fs::read_link(&layer).unwrap(), elsewhere);
                assert_eq!(std::fs::read_to_string(layer.join("config.toml")).unwrap(), settings);
                assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 1);
            }
            "file" => assert_eq!(std::fs::read_to_string(&layer).unwrap(), "user file"),
            _ => unreachable!(),
        }
    }
    let config: Value = serde_json::from_slice(
        &std::fs::read(h.paths.hooks_dir().join(format!("{id}.codex.json"))).unwrap(),
    )
    .unwrap();
    assert!(!config["config_flags"].to_string().contains("trust_level"));
    // Codex's update prompt blocks the relay and its installer runs in the pane (T-923).
    assert!(config["config_flags"].to_string().contains("check_for_update_on_startup=false"));
    assert!(!h.owner.dir.join("synthetic-codex-home").exists(), "no user trust configuration");
    assert!(!h.repo.join(".codex").exists());
}

#[test]
fn codex_does_not_add_a_project_layer_to_a_plain_folder_workspace() {
    let Some(h) = Fixture::boot_layout("provider-folder-layer", false, &[], false) else {
        return;
    };
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let ticket = ticket(&mut c, "folder workspace", Some(WorkspaceStrategy::Worktree));
    assert!(matches!(
        c.request(Command::SpawnSession {
            ticket,
            kind: SessionKind::Codex,
            submit_prompt: false,
            plan: false,
        }),
        Response::Provisioning
    ));
    wait_until(Duration::from_secs(15), "Codex folder workspace launch", || {
        c.board().live_agent(ticket).is_some()
    });
    let id = c.board().live_agent(ticket).unwrap().id;
    h.codex_ready(&mut c, id);
    let cwd = PathBuf::from(session(&mut c, id).cwd);
    assert!(cwd.join("child/.git").is_file(), "nested repo has its own Git worktree");
    assert!(!cwd.join(".codex").exists(), "container has no main checkout to inherit from");
    assert!(!cwd.join("child/.codex").exists(), "only the launch cwd is prepared");
    assert!(!h.repo.join(".codex").exists());
}

#[test]
fn worktree_trust_calls_for_the_person_before_delivering_the_queued_prompt() {
    use mesimon_core::board::Reason;
    let Some(h) = Fixture::boot("providerworktreetrust") else { return };
    std::fs::write(
        h.owner.dir.join("initial-screen.json"),
        json!({
            "screen":"  Trust this folder? Codex can read, edit, and run files here, subject to\r\n  your permission settings.\r\n› 1. Trust and continue\r\n  2. Quit",
            "cursor":null
        })
        .to_string(),
    )
    .unwrap();
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let ticket = ticket(&mut c, "start after my trust decision", Some(WorkspaceStrategy::Worktree));
    let mut notifications = mesimon_core::notify::Differ::default();
    notifications.scan(&c.board(), false, Default::default());
    assert!(matches!(
        c.request(Command::SpawnSession {
            ticket,
            kind: SessionKind::Codex,
            submit_prompt: true,
            plan: false,
        }),
        Response::Provisioning
    ));
    wait_until(Duration::from_secs(15), "Codex starts in the provisioned worktree", || {
        c.board().live_agent(ticket).is_some()
    });
    let id = c.board().live_agent(ticket).unwrap().id;
    c.await_state(id, "folder trust is visible on the board", |state| {
        *state == SessionState::RequiresAction { reason: Reason::Trust }
    });
    let board = c.board();
    assert!(mesimon_core::attention::attention_queue(&board).iter().any(|s| s.id == id));
    assert_eq!(
        notifications.scan(&board, false, Default::default()),
        vec![mesimon_core::notify::Event::needs_you(
            ticket,
            &board.ticket(ticket).unwrap().short_key,
            "TRUST"
        )
        .for_session(board.session(id).unwrap())]
    );
    let held = session(&mut c, id);
    assert_eq!(held.detail.as_deref(), Some("Codex asks to trust this folder"));
    assert!(held.pending_prefill && held.pending_submit);
    assert!(!h.owner.dir.join(format!("{id}.input")).exists());
    assert_eq!(board.ticket(ticket).unwrap().column, "TODO");

    // Folder trust may lead to hook review, still before the first turn.
    h.control(id, json!({"screen":"Hooks need review\r\n1. Review hooks\r\n2. Trust all and continue", "cursor":null}));
    std::thread::sleep(Duration::from_millis(1800));
    assert_eq!(session(&mut c, id).state, SessionState::RequiresAction { reason: Reason::Trust });
    assert!(
        !h.owner.dir.join(format!("{id}.input")).exists(),
        "no answer or prompt in either dialog"
    );

    h.control(id, json!({"screen":"Synthetic provider fixture\r\n› ","cursor":[2,1]}));
    c.await_state(id, "composer accepts the original prompt after trust", |state| {
        *state == SessionState::Running
    });
    let running = session(&mut c, id);
    assert!(running.detail.is_none());
    assert!(!running.pending_prefill && !running.pending_submit);
    let input = std::fs::read_to_string(h.owner.dir.join(format!("{id}.input"))).unwrap();
    assert_eq!(input.matches("start after my trust decision").count(), 1);
    assert_eq!(std::fs::read_to_string(h.owner.dir.join(format!("{id}.submits"))).unwrap(), "1");
}

#[test]
fn queued_start_keeps_first_provider_even_when_its_words_are_replaced() {
    let Some(h) = Fixture::boot("providerqueue") else { return };
    let mut c = h.client();
    let holder = ticket(&mut c, "holder", None);
    let id = c.spawn_claude(holder);
    h.claude_idle(&mut c, id);
    h.claude_start(&mut c, id);
    select(&mut c, AgentProvider::Codex);
    let waiting = ticket(&mut c, "queued Codex", None);
    assert!(matches!(
        c.request(Command::PromptSession {
            ticket: waiting,
            text: "first words".into(),
            queued: true,
            immediately: false,
            accept_plan: false,
            plan: false,
            tier: None,
            recipient: None,
            resend: false,
            uploads: Vec::new(),
        }),
        Response::Queued { .. }
    ));
    select(&mut c, AgentProvider::ClaudeCode);
    assert!(matches!(
        c.request(Command::PromptSession {
            ticket: waiting,
            text: "replacement words".into(),
            queued: true,
            immediately: false,
            accept_plan: false,
            plan: false,
            tier: None,
            recipient: None,
            resend: false,
            uploads: Vec::new(),
        }),
        Response::Queued { .. }
    ));
    h.claude_stop(&mut c, id);
    wait_until(Duration::from_secs(15), "captured Codex queued start", || {
        c.board().live_agent(waiting).is_some()
    });
    let record = c.board().live_agent(waiting).unwrap().clone();
    assert_eq!(record.kind, SessionKind::Codex);
    wait_until(Duration::from_secs(15), "one queued submit", || {
        h.owner.dir.join(format!("{}.submits", record.id)).exists()
    });
    let text = std::fs::read_to_string(h.owner.dir.join(format!("{}.input", record.id))).unwrap();
    assert!(text.contains("replacement words"), "{text:?}");
    assert!(!text.contains("first words"), "{text:?}");
    assert_eq!(
        std::fs::read_to_string(h.owner.dir.join(format!("{}.submits", record.id))).unwrap(),
        "1"
    );
}

/// A real census result backed only by this fixture's synthetic history.
fn external_candidate(h: &Fixture, c: &mut TestClient) -> uuid::Uuid {
    let directory = h.owner.dir.join("synthetic-codex-home/sessions/2026/09/10");
    std::fs::create_dir_all(&directory).unwrap();
    let metadata = json!({"type":"session_meta", "payload":{
        "id":"synthetic-external-reservation-candidate", "cwd":h.paths.repo_root,
        "source":"cli", "cli_version":"0.153.4"}});
    std::fs::write(directory.join("external-reservation.jsonl"), format!("{metadata}\n")).unwrap();
    rescan_external(c)
        .into_iter()
        .find(|item| item.conversation_id == "synthetic-external-reservation-candidate")
        .expect("owned external history discovered")
        .id
}

fn assert_external_cannot_displace_reservation(
    c: &mut TestClient,
    ticket: ulid::Ulid,
    selector: uuid::Uuid,
) {
    let response =
        c.request(Command::AttachExternal { claude_session_id: selector, ticket: Some(ticket) });
    assert!(
        matches!(response, Response::Err { ref message } if message.contains("already provisioning")),
        "external adoption displaced an accepted reservation: {response:?}"
    );
    assert!(!c.board().sessions.iter().any(|record| record.ticket == ticket
        && record.provenance == mesimon_core::board::Provenance::Adopted));
}

#[test]
fn provisioning_captures_provider_and_excludes_a_competing_agent() {
    let Some(h) = Fixture::boot("providerprovision") else { return };
    let mut c = h.client();
    let external = external_candidate(&h, &mut c);
    let hook = h.repo.join(".git/hooks/post-checkout");
    std::fs::write(&hook,"#!/bin/sh\nbase=$(dirname \"$0\")\ntouch \"$base/entered\"\ni=0\nwhile [ ! -e \"$base/released\" ] && [ \"$i\" -lt 100 ]; do sleep 0.05; i=$((i+1)); done\n").unwrap();
    std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    select(&mut c, AgentProvider::Codex);
    let t = ticket(&mut c, "provision Codex", Some(WorkspaceStrategy::Worktree));
    assert!(matches!(
        c.request(Command::SpawnSession {
            ticket: t,
            kind: SessionKind::Claude,
            submit_prompt: false,
            plan: false
        }),
        Response::Provisioning
    ));
    wait_until(Duration::from_secs(5), "owned provisioning hook", || {
        h.repo.join(".git/hooks/entered").exists()
    });
    select(&mut c, AgentProvider::ClaudeCode);
    assert_external_cannot_displace_reservation(&mut c, t, external);
    // A repeated request coalesces into the already accepted provision; it
    // must neither replace its captured provider nor reserve a second seat.
    assert!(matches!(
        c.request(Command::SpawnSession {
            ticket: t,
            kind: SessionKind::Claude,
            submit_prompt: false,
            plan: false
        }),
        Response::Provisioning
    ));
    std::fs::write(h.repo.join(".git/hooks/released"), "").unwrap();
    wait_until(Duration::from_secs(15), "captured provisioned provider", || {
        c.board().live_agent(t).is_some()
    });
    assert_eq!(c.board().live_agent(t).unwrap().kind, SessionKind::Codex);
    assert_eq!(c.board().sessions.iter().filter(|s| s.ticket == t && s.kind.is_agent()).count(), 1);
}

#[test]
fn lost_codex_observation_holds_the_checkout_and_recovers_without_duplicate_submit() {
    let Some(h) = Fixture::boot("providerhold") else { return };
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let mut obsolete = h.client();
    match obsolete
        .request(Command::Hello { version: 1, client: "obsolete-provider-fixture".into() })
    {
        Response::Err { message } => assert!(message.contains("protocol 1 unsupported")),
        response => panic!("old client must be refused before provider snapshots: {response:?}"),
    }
    let holder = ticket(&mut c, "Codex observed", None);
    let id = c.spawn_claude(holder);
    h.codex_ready(&mut c, id);
    h.control(id, json!({"publish":false}));
    std::thread::sleep(Duration::from_millis(250));
    let snap_path = mesimon_daemon::agents::codex::snapshot_path(&h.paths, id);
    let mut aging: mesimon_daemon::agents::codex::Snapshot =
        serde_json::from_slice(&std::fs::read(&snap_path).unwrap()).unwrap();
    aging.heartbeat_ms = mesimon_core::clock::now_ms()
        .saturating_sub(mesimon_daemon::agents::codex::Snapshot::STALE_MS - 300);
    mesimon_daemon::agents::codex::write_json(&snap_path, &aging).unwrap();
    c.await_state(id, "lost observation", |s| matches!(s, SessionState::Unknown { .. }));
    assert!(session(&mut c, id).observation_hold);
    select(&mut c, AgentProvider::ClaudeCode);
    let waiting = ticket(&mut c, "must wait", None);
    assert!(matches!(
        c.request(Command::PromptSession {
            ticket: waiting,
            text: "after observation recovers".into(),
            queued: true,
            immediately: false,
            accept_plan: false,
            plan: false,
            tier: None,
            recipient: None,
            resend: false,
            uploads: Vec::new(),
        }),
        Response::Queued { .. }
    ));
    std::thread::sleep(Duration::from_millis(1800));
    assert!(c.board().live_agent(waiting).is_none());
    assert_eq!(pending_of(&mut c, Some(waiting)).len(), 1);
    h.control(
        id,
        json!({"publish":true,"state":{"state":"idle","stop_reason":"unknown"},"hold":false}),
    );
    wait_until(Duration::from_secs(15), "audited recovery releases queued start", || {
        c.board().live_agent(waiting).is_some()
    });
    assert_eq!(c.board().live_agent(waiting).unwrap().kind, SessionKind::Claude);
}

#[test]
fn sleeping_codex_holds_checkout_and_refuses_wake_until_worker_stops() {
    let Some(h) = Fixture::boot("providerstop") else { return };
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let holder = ticket(&mut c, "stop owns checkout", None);
    let id = c.spawn_claude(holder);
    h.codex_ready(&mut c, id);
    h.control(id, json!({"stop_delay":2}));
    std::thread::sleep(Duration::from_millis(250));
    assert!(matches!(c.request(Command::SleepSession { id }), Response::Ok));
    let stopping = session(&mut c, id);
    assert_eq!(stopping.state, SessionState::Sleeping);
    assert!(stopping.codex_stopping);
    assert!(matches!(c.request(Command::WakeSession { id }), Response::Err { .. }));
    select(&mut c, AgentProvider::ClaudeCode);
    let waiting = ticket(&mut c, "wait for server teardown", None);
    assert!(matches!(
        c.request(Command::PromptSession {
            ticket: waiting,
            text: "after owned server stops".into(),
            queued: true,
            immediately: false,
            accept_plan: false,
            plan: false,
            tier: None,
            recipient: None,
            resend: false,
            uploads: Vec::new(),
        }),
        Response::Queued { .. }
    ));
    std::thread::sleep(Duration::from_millis(400));
    assert!(session(&mut c, id).codex_stopping);
    assert!(c.board().live_agent(waiting).is_none());
    wait_until(Duration::from_secs(10), "stopped server releases checkout", || {
        !session(&mut c, id).codex_stopping && c.board().live_agent(waiting).is_some()
    });
    assert_eq!(c.board().live_agent(waiting).unwrap().kind, SessionKind::Claude);
}

#[test]
fn killed_codex_keeps_agent_seat_until_its_server_cleanup_is_acknowledged() {
    let Some(h) = Fixture::boot("providerkillseat") else { return };
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let ticket = ticket(&mut c, "one agent until cleanup", None);
    let id = c.spawn_claude(ticket);
    h.codex_ready(&mut c, id);
    h.control(id, json!({"stop_delay":2}));
    std::thread::sleep(Duration::from_millis(250));
    assert!(matches!(c.request(Command::KillSession { id }), Response::Ok));
    assert!(session(&mut c, id).codex_stopping);
    select(&mut c, AgentProvider::ClaudeCode);
    match c.request(Command::SpawnSession {
        ticket,
        kind: SessionKind::Claude,
        submit_prompt: false,
        plan: false,
    }) {
        Response::Err { message } => assert!(message.contains("stopping")),
        response => panic!("replacement must wait for stopped server: {response:?}"),
    }
    assert_eq!(c.board().live_agent(ticket).unwrap().id, id);
    wait_until(Duration::from_secs(10), "killed Codex server cleanup", || {
        !session(&mut c, id).codex_stopping
    });
    // The server has stopped, but the ticket still offers the Codex
    // conversation. Switching providers cannot replace it until dismissal.
    let refused = c.request(Command::SpawnSession {
        ticket,
        kind: SessionKind::Claude,
        submit_prompt: false,
        plan: false,
    });
    assert!(
        matches!(&refused, Response::Err { message } if message.contains("already has an exited agent")),
        "{refused:?}"
    );
    assert_eq!(c.board().dead_agent(ticket).unwrap().id, id);
    assert!(matches!(c.request(Command::KillSession { id }), Response::Ok));
    let replacement = c.spawn_claude(ticket);
    assert_eq!(session(&mut c, replacement).kind, SessionKind::Claude);
    assert_eq!(
        c.board()
            .sessions
            .iter()
            .filter(|s| s.ticket == ticket && (s.state.is_live() || s.codex_stopping))
            .count(),
        1
    );
}

#[test]
fn a_deleted_tickets_crashed_codex_record_is_released_once_no_known_owner_remains() {
    // T-357: the runtime dies without ever reporting `stopped`, so its record
    // keeps `codex_stopping`. Deleting the ticket keeps the record as cleanup
    // evidence (on purpose), but with no ticket no gesture can reach it, and
    // `is_working` held a laptop awake and a shared checkout busy for days.
    // The daemon now releases such a record itself — only on the positive
    // evidence a human resume would rely on, and never while a known owner
    // is still present.
    let Some(h) = Fixture::boot("providerorphan") else { return };
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let holder = ticket(&mut c, "crashed runtime on a deleted ticket", None);
    let id = c.spawn_claude(holder);
    h.codex_ready(&mut c, id);
    h.control(id, json!({"stop_ack": false}));
    std::thread::sleep(Duration::from_millis(250));
    assert!(matches!(c.request(Command::KillSession { id }), Response::Ok));
    wait_until(Duration::from_secs(10), "runtime pane died without a stop ack", || {
        let s = session(&mut c, id);
        s.codex_stopping && !s.state.has_pane()
    });
    std::thread::sleep(Duration::from_millis(1200));
    assert!(session(&mut c, id).codex_stopping, "a crash never confirms cleanup");
    // A listener on an old runtime endpoint is a known owner: the sweep must
    // refuse while it stands, through the undo window and a retry.
    let config: Value = serde_json::from_slice(
        &std::fs::read(h.paths.hooks_dir().join(format!("{id}.codex.json"))).unwrap(),
    )
    .unwrap();
    let endpoint = PathBuf::from(config["proxy_socket"].as_str().unwrap());
    let _ = std::fs::remove_file(&endpoint);
    let listener = std::os::unix::net::UnixListener::bind(&endpoint).unwrap();
    assert!(matches!(
        c.request(Command::DeleteTicket { id: holder, discard_worktree: false }),
        Response::Ok
    ));
    std::thread::sleep(Duration::from_secs(13));
    assert!(c.board().ticket(holder).is_none(), "the undo window has closed");
    assert!(
        c.board().sessions.iter().any(|s| s.id == id && s.codex_stopping),
        "a live endpoint is a known owner; the record must stay"
    );
    let journal = std::fs::read_to_string(h.paths.daemon_log()).unwrap();
    assert!(journal.contains("codex orphan kept"), "{journal}");
    drop(listener);
    std::fs::remove_file(&endpoint).unwrap();
    wait_until(Duration::from_secs(40), "orphaned cleanup record released", || {
        c.board().sessions.iter().all(|s| s.id != id)
    });
    // The feed flushes on the wheel, one tick behind the snapshot.
    wait_until(Duration::from_secs(5), "release reaches the feed", || {
        std::fs::read_to_string(h.paths.activity_log()).unwrap().contains("CodexOrphanReleased")
    });
    let journal = std::fs::read_to_string(h.paths.daemon_log()).unwrap();
    assert!(journal.contains("codex orphan released"), "{journal}");
}

#[test]
fn archiving_sleeping_codex_preserves_worktree_until_server_cleanup_finishes() {
    let Some(h) = Fixture::boot("providerarchivestop") else { return };
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let ticket = ticket(&mut c, "merged cleanup still owns cwd", Some(WorkspaceStrategy::Worktree));
    assert!(matches!(
        c.request(Command::SpawnSession {
            ticket,
            kind: SessionKind::Codex,
            submit_prompt: false,
            plan: false
        }),
        Response::Provisioning
    ));
    wait_until(Duration::from_secs(15), "Codex worktree provisioned", || {
        c.board().live_agent(ticket).is_some()
    });
    let id = c.board().live_agent(ticket).unwrap().id;
    h.codex_ready(&mut c, id);
    let path = PathBuf::from(session(&mut c, id).cwd);
    std::fs::write(path.join("landed.txt"), "owned fixture commit\n").unwrap();
    git(&path, &["add", "landed.txt"]);
    git(&path, &["commit", "-qm", "landed"]);
    let branch = git(&path, &["branch", "--show-current"]);
    git(&h.repo, &["merge", "--ff-only", branch.trim()]);
    h.control(id, json!({"stop_delay":2}));
    std::thread::sleep(Duration::from_millis(250));
    assert!(matches!(c.request(Command::SleepSession { id }), Response::Ok));
    assert!(matches!(c.request(Command::ArchiveTicket { id: ticket }), Response::Ok));
    std::thread::sleep(Duration::from_millis(600));
    assert!(session(&mut c, id).codex_stopping, "server has not confirmed cleanup");
    assert!(path.is_dir(), "archive must preserve cwd while owned server stops");
    wait_until(Duration::from_secs(15), "archive teardown follows server cleanup", || {
        !session(&mut c, id).codex_stopping && !path.exists()
    });
}

#[test]
fn an_accepted_exited_resume_reserves_the_provisioning_seat_across_provider_switches() {
    let Some(h) = Fixture::boot("providerresumeseat") else { return };
    let mut c = h.client();
    let external = external_candidate(&h, &mut c);
    select(&mut c, AgentProvider::Codex);
    let ticket =
        ticket(&mut c, "resume original after rebuilding", Some(WorkspaceStrategy::Worktree));
    assert!(matches!(
        c.request(Command::SpawnSession {
            ticket,
            kind: SessionKind::Codex,
            submit_prompt: false,
            plan: false
        }),
        Response::Provisioning
    ));
    wait_until(Duration::from_secs(15), "first worktree provisioned", || {
        c.board().live_agent(ticket).is_some()
    });
    let id = c.board().live_agent(ticket).unwrap().id;
    h.codex_ready(&mut c, id);
    let original = session(&mut c, id);
    let path = PathBuf::from(&original.cwd);
    assert!(matches!(c.request(Command::KillSession { id }), Response::Ok));
    wait_until(Duration::from_secs(10), "original server stopped", || {
        !session(&mut c, id).codex_stopping
    });
    assert!(matches!(c.request(Command::ArchiveTicket { id: ticket }), Response::Ok));
    wait_until(Duration::from_secs(15), "merged empty worktree reclaimed", || !path.exists());
    assert!(matches!(c.request(Command::UnarchiveTicket { id: ticket }), Response::Ok));
    let hook = h.repo.join(".git/hooks/post-checkout");
    std::fs::write(&hook, "#!/bin/sh\nbase=$(dirname \"$0\")\ntouch \"$base/entered\"\ni=0\nwhile [ ! -e \"$base/released\" ] && [ \"$i\" -lt 100 ]; do sleep 0.05; i=$((i+1)); done\n").unwrap();
    std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let resumed = c.request(Command::ResumeSession { id, confirm: false });
    assert!(matches!(resumed, Response::Provisioning), "{resumed:?}");
    wait_until(Duration::from_secs(5), "resume provisioning entered barrier", || {
        h.repo.join(".git/hooks/entered").exists()
    });
    select(&mut c, AgentProvider::ClaudeCode);
    assert_external_cannot_displace_reservation(&mut c, ticket, external);
    match c.request(Command::SpawnSession {
        ticket,
        kind: SessionKind::Claude,
        submit_prompt: false,
        plan: false,
    }) {
        Response::Err { message } => assert!(message.contains("resume is already provisioning")),
        response => panic!("accepted original resume reserves provider: {response:?}"),
    }
    let resumed = c.request(Command::ResumeSession { id, confirm: false });
    assert!(matches!(resumed, Response::Provisioning), "{resumed:?}");
    std::fs::write(h.repo.join(".git/hooks/released"), "").unwrap();
    wait_until(Duration::from_secs(15), "original record resumes after rebuild", || {
        c.board().live_agent(ticket).is_some_and(|record| record.id == id)
    });
    h.codex_ready(&mut c, id);
    let resumed = session(&mut c, id);
    assert_eq!(resumed.kind, SessionKind::Codex);
    assert_eq!(resumed.codex_thread_id, original.codex_thread_id);
    assert_eq!(c.board().sessions.iter().filter(|record| record.ticket == ticket).count(), 1);
}

#[test]
fn daemon_handover_keeps_sent_codex_prompt_held_without_pressing_enter_again() {
    let Some(h) = Fixture::boot("providersenthold") else { return };
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let ticket = ticket(&mut c, "original title", None);
    let id = c.spawn_claude(ticket);
    h.codex_ready(&mut c, id);
    h.control(id, json!({"ack":false,"editor":""}));
    std::thread::sleep(Duration::from_millis(250));
    assert!(matches!(c.prompt(ticket, "send exactly once"), Response::Ok));
    wait_until(Duration::from_secs(10), "submitted native Enter awaiting acknowledgement", || {
        let record = session(&mut c, id);
        record.pending_submit && record.codex_submit_sent
    });
    c = h.restart(&mut c);
    std::thread::sleep(Duration::from_millis(800));
    let record = session(&mut c, id);
    assert!(record.pending_submit && record.codex_submit_sent && record.observation_hold);
    assert_eq!(std::fs::read_to_string(h.owner.dir.join(format!("{id}.submits"))).unwrap(), "1");
    h.control(id, json!({"state":{"state":"running"},"turn_id":"accepted-after-handover"}));
    wait_until(Duration::from_secs(10), "observed turn acknowledges owed submission", || {
        let record = session(&mut c, id);
        !record.pending_submit && !record.codex_submit_sent && record.state == SessionState::Running
    });
}

fn submits(h: &Fixture, id: uuid::Uuid) -> u32 {
    std::fs::read_to_string(h.owner.dir.join(format!("{id}.submits")))
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(0)
}

fn fed(h: &Fixture, cmd: &str, ticket: ulid::Ulid) -> usize {
    let needle = format!("\"cmd\":\"{cmd}\"");
    std::fs::read_to_string(h.paths.activity_log())
        .unwrap_or_default()
        .lines()
        .filter(|l| l.contains(&needle) && l.contains(&ticket.to_string()))
        .count()
}

#[test]
fn codex_local_plan_waits_for_main_and_for_the_attached_client_to_leave() {
    use mesimon_core::board::Reason;
    let Some(h) = Fixture::boot_configured(
        "codex-local-plan-focus",
        false,
        &[("MESIMON_PERSON_IDLE_MS", "30000")],
    ) else {
        return;
    };
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let ticket = ticket(&mut c, "Native plan focus", None);
    let id = c.spawn_claude(ticket);
    h.codex_ready(&mut c, id);
    let paint = |text: &str, tag: &str| {
        h.control(
            id,
            json!({
                "state":{"state":"requires_action","reason":"plan"},
                "turn_id":"locally-planned","has_side_chats":true,"bound_input":true,
                "screen":text,"cursor":null,"barrier":tag,
            }),
        );
        wait_until(Duration::from_secs(5), tag, || {
            std::fs::read_to_string(h.owner.dir.join(format!("{id}.paint")))
                .is_ok_and(|value| value == tag)
        });
    };
    let side = " Renamed side ×         +\r\n\r\n\r\n\r\n\r\n› SIDE_DRAFT\r\n\r\n  Side from main thread · ⌃/ to switch";
    paint(side, "side with outstanding main plan");
    c.await_state(id, "main holds its plan", |state| {
        *state == (SessionState::RequiresAction { reason: Reason::Plan })
    });
    let raw = h.owner.dir.join(format!("{id}.input"));
    let original = std::fs::read(&raw).unwrap_or_default();
    assert!(matches!(
        c.request(Command::PromptSession {
            recipient: None,
            ticket,
            text: String::new(),
            queued: true,
            immediately: false,
            accept_plan: true,
            plan: false,
            tier: None,
            resend: false,
            uploads: Vec::new(),
        }),
        Response::Queued { .. }
    ));
    let sid = session(&mut c, id).sid16();
    let socket = h.paths.tmux_sock();
    let person = person_attaches(&socket, &sid);
    let main = "\r\n  >_ OpenAI Codex\r\n\r\n\r\nImplement this plan?\r\n› Yes, implement this plan\r\n  No, stay in Plan mode\r\nPress enter to confirm or esc to go back";
    paint(main, "main plan with an attached person");
    // At least one scheduler pass must leave the queued acceptance intact.
    std::thread::sleep(Duration::from_millis(1300));
    assert_eq!(std::fs::read(&raw).unwrap_or_default(), original);
    assert_eq!(submits(&h, id), 0);
    person_leaves(&socket, &sid, person);
    wait_until(
        Duration::from_secs(10),
        "one local Enter after genuine main return and detach",
        || submits(&h, id) == 1,
    );
    let written = std::fs::read(raw).unwrap();
    assert!(matches!(written.strip_prefix(original.as_slice()), Some(b"\r" | b"\n")));
}

#[test]
fn codex_legacy_paste_and_enter_each_reach_side_after_the_last_screen_check() {
    // Exercise the old keyboard writer using the legacy-capability path.
    // The tmux wrapper pauses after its last screen check, at the syscall
    // boundary. Only the fixture's human focus changes during each pause.
    for phase in ["paste", "enter"] {
        let Some(h) = Fixture::boot_configured(
            "provider-legacy-focus",
            false,
            &[("MESIMON_TEST_LEGACY_FOCUS", "1")],
        ) else {
            return;
        };
        let mut c = h.client();
        select(&mut c, AgentProvider::Codex);
        let ticket = ticket(&mut c, "Legacy focus control", None);
        let id = c.spawn_claude(ticket);
        h.codex_ready(&mut c, id);
        h.control(
            id,
            json!({"screen":"Main\r\n› \r\n\r\n  footer","cursor":[2,1],"barrier":"main"}),
        );
        let marker = h.owner.dir.join(format!("{id}.paint"));
        wait_until(Duration::from_secs(5), "legacy main accepted by fixture", || {
            std::fs::read_to_string(&marker).is_ok_and(|s| s == "main")
        });
        let armed = h.owner.dir.join("legacy-focus-arm");
        std::fs::write(&armed, phase).unwrap();
        assert!(matches!(c.prompt(ticket, "LEGACY_WORDS"), Response::Ok));
        let entered = h.owner.dir.join("legacy-focus-entered");
        wait_until(Duration::from_secs(5), "old writer is past its final sample", || {
            std::fs::read_to_string(&entered).is_ok_and(|s| s == phase)
        });
        let raw = h.owner.dir.join(format!("{id}.input"));
        if phase == "enter" {
            let received = std::fs::read(&raw).unwrap();
            assert!(received.windows(b"LEGACY_WORDS".len()).any(|p| p == b"LEGACY_WORDS"));
            assert_eq!(submits(&h, id), 0);
        }
        h.control(id, json!({
            "screen":" Renamed side ×       +\r\n\r\n\r\n\r\n\r\n› SIDE_DRAFT\r\n\r\n  Side from main thread · ⌃/ to switch",
            "cursor":[12,5],"barrier":"side","side_focused":true
        }));
        wait_until(Duration::from_secs(5), "side focus painted before old writer resumes", || {
            std::fs::read_to_string(&marker).is_ok_and(|s| s == "side")
        });
        std::fs::write(h.owner.dir.join("legacy-focus-release"), "").unwrap();
        let side_log = h.owner.dir.join(format!("{id}.side-input"));
        wait_until(Duration::from_secs(5), "old writer bytes land under side focus", || {
            side_log.exists()
        });
        let side_bytes = std::fs::read(&side_log).unwrap();
        eprintln!(
            "legacy writer after {phase} barrier, bytes delivered to side: {side_bytes:02x?}"
        );
        if phase == "paste" {
            assert!(
                side_bytes.windows(b"LEGACY_WORDS".len()).any(|p| p == b"LEGACY_WORDS"),
                "{side_bytes:?}"
            );
            assert!(side_bytes.windows(6).any(|p| p == b"\x1b[200~"));
        } else {
            assert!(side_bytes.contains(&b'\r') || side_bytes.contains(&b'\n'), "{side_bytes:?}");
            wait_until(Duration::from_secs(5), "old Enter submits with side focused", || {
                submits(&h, id) == 1
            });
        }
    }
}

#[test]
fn codex_bound_input_survives_a_focus_flip_after_the_accepted_main_sample() {
    let Some(h) = Fixture::boot("provider-bound-focus") else { return };
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let ticket = ticket(&mut c, "Bound input", None);
    let id = c.spawn_claude(ticket);
    h.codex_ready(&mut c, id);
    let rec = session(&mut c, id);
    let snapshot = mesimon_daemon::agents::codex::snapshot_path(&h.paths, id);
    let mailbox = snapshot.with_extension(format!("{:x}.input", rec.codex_generation.unwrap()));
    let bytes = || std::fs::read(h.owner.dir.join(format!("{id}.input"))).unwrap_or_default();
    let paints = h.owner.dir.join(format!("{id}.paint"));
    let rpc = h.owner.dir.join(format!("{id}.rpc"));
    let main = "\r\nCodex main\r\n\r\n\r\n\r\n› \r\n\r\n  gpt-5.4 · fixture · Main [default]\r\n  ← for agents · ? for shortcuts · ⌃/ for side";
    let side = " Renamed side ×           +\r\n\r\n\r\n\r\n\r\n› SIDE_DRAFT\r\n\r\n  gpt-5.4 · fixture · Agent\r\n  Side from main thread · ⌃/ to switch";
    let paint = |tag: &str, side_focused: bool, consume: bool, running: Option<&str>| {
        let mut v = json!({
            "screen":if side_focused { side } else { main },
            "cursor": [if side_focused { 12 } else { 2 }, 5],
            "barrier":tag,"bound_input":true,"has_side_chats":true,
            "consume_rpc":consume,"side_focused":side_focused,
            "state":if running.is_some() { json!({"state":"running"}) } else { json!({"state":"idle","stop_reason":"unknown"}) },
        });
        if let Some(turn) = running {
            v["turn_id"] = json!(turn);
        }
        h.control(id, v);
        wait_until(Duration::from_secs(8), tag, || {
            std::fs::read_to_string(&paints).is_ok_and(|seen| seen == tag)
        });
    };
    paint("main-before-start", false, false, None);
    wait_until(Duration::from_secs(8), "the daemon projects side history", || {
        session(&mut c, id).codex_has_side_chats
    });
    let before = bytes();
    assert!(matches!(c.prompt(ticket, "BOUND_START"), Response::Ok));
    // The file is published only after the daemon accepted the main screen
    // and saved the action. The relay cannot consume it until we release it.
    wait_until(Duration::from_secs(8), "accepted sample before start dispatch", || {
        mailbox.exists()
    });
    paint("side-before-start-dispatch", true, false, None);
    assert_eq!(bytes(), before);
    c = h.restart(&mut c);
    assert!(session(&mut c, id).codex_dispatch.is_some());
    paint("release-start-on-side", true, true, None);
    c.await_state(id, "matching bound start", |s| *s == SessionState::Running);
    assert!(!session(&mut c, id).pending_submit);
    let turn = session(&mut c, id).codex_turn_id.unwrap();
    paint("main-before-steer", false, false, Some(&turn));
    assert!(matches!(c.prompt(ticket, "BOUND_STEER"), Response::Ok));
    wait_until(Duration::from_secs(8), "accepted sample before steer dispatch", || {
        mailbox.exists()
    });
    paint("side-before-steer-dispatch", true, true, Some(&turn));
    wait_until(Duration::from_secs(8), "bound steer settled", || {
        !session(&mut c, id).pending_submit
    });
    // This command is admitted with the narrow side chat already on screen.
    paint("side-before-steady-steer", true, true, Some(&turn));
    assert!(matches!(c.prompt(ticket, "BOUND_STEADY_SIDE"), Response::Ok));
    wait_until(Duration::from_secs(8), "steady side steer reached the bound turn", || {
        std::fs::read_to_string(&rpc).is_ok_and(|seen| seen.contains("BOUND_STEADY_SIDE"))
            && !session(&mut c, id).pending_submit
    });
    h.control(
        id,
        json!({
            "screen":"Codex main\r\nApproval required\r\n› 1. Yes, proceed\r\n  2. Decline",
            "cursor":null,"barrier":"main-dialog-before-steer","bound_input":true,
            "has_side_chats":true,"consume_rpc":true,"state":{"state":"running"},"turn_id":turn,
        }),
    );
    wait_until(Duration::from_secs(8), "main dialog painted", || {
        std::fs::read_to_string(&paints).is_ok_and(|seen| seen == "main-dialog-before-steer")
    });
    match c.prompt(ticket, "BLOCKED_BY_MAIN_DIALOG") {
        Response::Err { message } => {
            assert_eq!(message, mesimon_core::command::ANSWER_IN_PANE_FIRST)
        }
        other => panic!("main dialog did not block the steer: {other:?}"),
    }
    paint("main-before-idle-shell", false, false, None);
    c.await_state(id, "idle again", |s| matches!(s, SessionState::Idle { .. }));
    let before_column = c.board().ticket(ticket).unwrap().column.clone();
    assert!(matches!(c.prompt(ticket, "!pwd"), Response::Ok));
    wait_until(Duration::from_secs(8), "accepted sample before shell dispatch", || {
        mailbox.exists()
    });
    paint("side-before-shell-dispatch", true, true, None);
    wait_until(Duration::from_secs(8), "bound shell settled without a turn", || {
        let rec = session(&mut c, id);
        !rec.pending_submit && !rec.observation_hold
    });
    assert_eq!(session(&mut c, id).codex_turn_id.as_deref(), Some(turn.as_str()));
    assert_eq!(c.board().ticket(ticket).unwrap().column, before_column);
    let input = std::fs::read_to_string(rpc).unwrap();
    let entries: Vec<Value> = input.lines().map(|row| serde_json::from_str(row).unwrap()).collect();
    assert_eq!(entries.len(), 4, "{input}");
    assert_eq!(entries[0]["action"]["Start"]["text"], "BOUND_START");
    assert_eq!(entries[1]["action"]["Steer"]["turn"], turn);
    assert_eq!(entries[2]["action"]["Steer"], json!({"turn":turn,"text":"BOUND_STEADY_SIDE"}));
    assert_eq!(entries[3]["action"]["Shell"]["command"], "pwd");
    for entry in entries {
        assert_eq!(entry["thread"], rec.codex_thread_id.as_deref().unwrap());
    }
    assert_eq!(bytes(), before, "semantic input must write no bytes to the PTY");
    eprintln!(
        "bound start, steer and shell wrote zero terminal bytes and left the side draft alone"
    );
    assert!(!h.owner.dir.join(format!("{id}.side-input")).exists());
}

#[test]
fn a_bound_codex_crown_ask_settles_as_board_authored_and_keeps_the_hand() {
    let Some(h) = Fixture::boot("provider-bound-crown-ask") else { return };
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let crown_ticket = ticket(&mut c, "crown coordinator", None);
    let crown_id = c.spawn_claude(crown_ticket);
    h.codex_ready(&mut c, crown_id);
    assert!(matches!(c.request(Command::CrownTicket { id: crown_ticket }), Response::Ok));
    h.control(crown_id, json!({"state":{"state":"running"},"turn_id":"crown-active"}));
    c.await_state(crown_id, "crown stays in its own turn", |s| *s == SessionState::Running);

    let worker = ticket(&mut c, "worker with an open hand", None);
    assert!(matches!(c.crown_start(crown_id, "T-2", "worktree"), Response::AgentStarted { .. }));
    wait_until(Duration::from_secs(15), "worker seat spawned", || {
        c.board().live_agent(worker).is_some()
    });
    let id = c.board().live_agent(worker).unwrap().id;
    h.codex_ready(&mut c, id);
    wait_until(Duration::from_secs(10), "initial brief submitted", || submits(&h, id) == 1);
    h.control(id, json!({"state":{"state":"running"},"turn_id":"initial-turn"}));
    c.await_state(id, "initial brief started", |s| *s == SessionState::Running);
    h.control(
        id,
        json!({
            "state":{"state":"idle","stop_reason":"end_turn"},
            "bound_input":true,"consume_rpc":true
        }),
    );
    c.await_state(id, "bound worker becomes idle", |s| {
        *s == SessionState::Idle { stop_reason: StopReason::EndTurn }
    });

    assert!(matches!(
        c.send(
            Principal::Agent { session: id },
            Command::AgentRaiseHand { reason: "Which checkout should I use?".into() }
        ),
        Response::AgentRaised { .. }
    ));
    let raised = c.board().ticket(worker).unwrap().raised.clone().unwrap();
    let before = submits(&h, id);
    let words = "check the status of the working tree";
    let answer = c.crown_ask(crown_id, "T-2", words, mesimon_core::command::Deliver::Idle, None);
    assert!(matches!(answer, Response::AgentAsked { .. }), "{answer:?}");
    c.await_state(id, "crown ask started a bound turn", |s| *s == SessionState::Running);
    let rec = session(&mut c, id);
    assert!(!rec.pending_submit);
    assert_eq!(submits(&h, id), before);
    let rpc = std::fs::read_to_string(h.owner.dir.join(format!("{id}.rpc"))).unwrap();
    let request: Value = serde_json::from_str(rpc.trim()).unwrap();
    assert_eq!(request["action"]["Start"]["text"], words);
    assert_eq!(request["thread"], rec.codex_thread_id.unwrap());
    assert_eq!(c.agent_read(crown_id, "T-2").unwrap().asked.unwrap().status, "handed");
    assert_eq!(c.board().ticket(worker).unwrap().raised.as_ref(), Some(&raised));
}

/// The relay has closed the addressed turn while the daemon still projects
/// Running. The control file is the barrier between refusal and committed idle.
#[test]
fn refused_bound_crown_steer_reaches_next_idle_once() {
    let Some(h) = Fixture::boot("provider-refused-steer") else { return };
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let crown = ticket(&mut c, "crown", None);
    let coordinator = c.spawn_claude(crown);
    h.codex_ready(&mut c, coordinator);
    assert!(matches!(c.request(Command::CrownTicket { id: crown }), Response::Ok));
    h.control(coordinator, json!({"state":{"state":"running"},"turn_id":"coordinator"}));
    c.await_state(coordinator, "crown running", |s| *s == SessionState::Running);
    let worker = ticket(&mut c, "waiting for the crown", None);
    assert!(matches!(c.crown_start(coordinator, "T-2", "worktree"), Response::AgentStarted { .. }));
    wait_until(Duration::from_secs(15), "worker seat", || c.board().live_agent(worker).is_some());
    let id = c.board().live_agent(worker).unwrap().id;
    h.codex_ready(&mut c, id);
    wait_until(Duration::from_secs(15), "brief submitted", || submits(&h, id) == 1);
    let running = json!({"state":{"state":"running"},"turn_id":"old","bound_input":true,"consume_rpc":true,"miss_steer":true});
    let idle = json!({"state":{"state":"idle","stop_reason":"end_turn"},"bound_input":true,"consume_rpc":true});
    h.control(id, running.clone());
    c.await_state(id, "running before refusal", |s| *s == SessionState::Running);
    assert!(matches!(
        c.send(
            Principal::Agent { session: id },
            Command::AgentRaiseHand { reason: "Which branch?".into() }
        ),
        Response::AgentRaised { .. }
    ));
    let raised = c.board().ticket(worker).unwrap().raised.clone();
    let before = input(&h, id);
    let words = "continue on the same branch";
    let reply = c.crown_ask(coordinator, "T-2", words, Deliver::Now, None);
    let Response::AgentAsked { asked: Some(sent), .. } = reply else { panic!("{reply:?}") };
    wait_until(Duration::from_secs(20), "refused steer queued under original id", || {
        c.agent_read(coordinator, "T-2").unwrap().asked.is_some_and(|a| {
            a.ask == sent.ask && a.status == "queued" && a.why.contains("turn ended")
        })
    });
    let waiting = c.agent_read(coordinator, "T-2").unwrap();
    assert_eq!(
        (waiting.provider.as_deref(), waiting.queued, waiting.in_flight),
        (Some("codex"), Some(1), Some(0))
    );
    assert!(session(&mut c, id).unsent.is_none());
    h.control(id, idle.clone());
    wait_until(Duration::from_secs(25), "idle Start handed", || {
        c.agent_read(coordinator, "T-2")
            .unwrap()
            .asked
            .is_some_and(|a| a.ask == sent.ask && a.status == "handed")
    });
    let rec = session(&mut c, id);
    let rpc = std::fs::read_to_string(h.owner.dir.join(format!("{id}.rpc"))).unwrap();
    let requests: Vec<Value> = rpc.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0]["action"]["Steer"]["text"], words);
    assert_eq!(requests[1]["action"]["Start"]["text"], words);
    assert_eq!(requests[0]["thread"], requests[1]["thread"]);
    assert_eq!(requests[1]["thread"], rec.codex_thread_id.unwrap());
    assert_eq!(c.board().ticket(worker).unwrap().raised, raised);
    assert_eq!(c.board().ticket(worker).unwrap().asks_sent, 1);
    assert_eq!(input(&h, id), before, "no fallback keys");
    h.control(id,json!({"state":{"state":"idle","stop_reason":"end_turn"},"turn_id":rec.codex_turn_id,"bound_input":true,"consume_rpc":true}));
    wait_until(Duration::from_secs(20), "original ask taken", || {
        c.agent_read(coordinator, "T-2")
            .unwrap()
            .asked
            .is_some_and(|a| a.ask == sent.ask && a.status == "taken")
    });
    h.control(id, running);
    c.await_state(id, "another running turn", |s| *s == SessionState::Running);
    assert!(matches!(c.prompt(worker, "a person's own steer"), Response::Ok));
    wait_until(Duration::from_secs(15), "person's refused steer stays unsent", || {
        session(&mut c, id).unsent.is_some_and(|u| u.text == "a person's own steer")
    });
}

/// The person's attached feedback was refused at the end of a turn. The
/// saved link must survive that refusal and belong to just one explicit resend.
#[test]
fn codex_attached_prompt_resend_waits_for_the_person_then_clears_on_start() {
    let Some(h) = Fixture::boot("codex-attached-resend") else { return };
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let ticket = ticket(&mut c, "attached feedback", None);
    let id = c.spawn_claude(ticket);
    h.codex_ready(&mut c, id);
    h.control(
        id,
        json!({"state":{"state":"running"},"turn_id":"old","bound_input":true,
        "consume_rpc":true,"miss_steer":true}),
    );
    c.await_state(id, "addressed turn", |s| *s == SessionState::Running);
    let Response::AttachmentUploaded { upload } = c.request(Command::UploadAttachment {
        upload: None, file: None, offset: 0, complete: true,
        data: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==".into(),
    }) else { panic!("upload failed") };
    let words =
        format!("layout feedback\n  see [Image #1]({})", mesimon_core::attachment::target(upload));
    let prompt = |resend| Command::PromptSession {
        ticket,
        text: if resend { String::new() } else { words.clone() },
        queued: false,
        immediately: false,
        accept_plan: false,
        plan: false,
        tier: None,
        recipient: None,
        resend,
        uploads: if resend { vec![] } else { vec![upload] },
    };
    let before = input(&h, id);
    assert!(matches!(c.request(prompt(false)), Response::Ok));
    wait_until(Duration::from_secs(15), "refused attached prompt", || {
        session(&mut c, id).unsent.is_some_and(|u| u.text == words)
    });
    h.control(id, json!({"state":{"state":"idle","stop_reason":"end_turn"},
        "bound_input":true,"consume_rpc":true,"screen":"Synthetic provider fixture\r\n› my draft","cursor":[10,1]}));
    c.await_state(id, "idle with a draft", |s| matches!(s, SessionState::Idle { .. }));
    assert!(matches!(c.request(prompt(true)), Response::Err { .. }));
    h.control(
        id,
        json!({"bound_input":true,"consume_rpc":true,"barrier":"clear",
        "screen":"Synthetic provider fixture\r\n› ","cursor":[2,1]}),
    );
    wait_until(Duration::from_secs(5), "composer cleared", || {
        std::fs::read_to_string(h.owner.dir.join(format!("{id}.paint"))).is_ok_and(|s| s == "clear")
    });
    assert!(session(&mut c, id).unsent.is_some());
    let reply = c.request(prompt(true));
    assert!(matches!(reply, Response::Ok), "{reply:?}");
    c.await_state(id, "resent prompt started", |s| *s == SessionState::Running);
    assert!(session(&mut c, id).unsent.is_none());
    c = h.restart(&mut c);
    assert!(session(&mut c, id).unsent.is_none());
    let rpc = std::fs::read_to_string(h.owner.dir.join(format!("{id}.rpc"))).unwrap();
    let requests: Vec<Value> = rpc.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0]["action"]["Steer"]["text"], words);
    assert_eq!(requests[1]["action"]["Start"]["text"], words);
    assert_eq!(input(&h, id), before, "resend pressed a native key");
}

/// A Codex worker whose turn ended `failed` (T-1625: a refusal banner over a
/// composer that waits) takes the crown's `deliver: idle` ask, typed on the
/// paste road and as a bound `turn/start`, and `sleep_agent` parks it. Before,
/// the queue let the words out (T-899) and the Codex input gate, `Idle` only,
/// kept them parked until a restart, and the park was refused "still awake".
#[test]
fn a_failed_codex_worker_takes_the_crown_s_ask_and_sleep_agent_parks_it() {
    let Some(h) = Fixture::boot("provider-failed-codex") else { return };
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let crown_ticket = ticket(&mut c, "crown coordinator", None);
    let crown_id = c.spawn_claude(crown_ticket);
    h.codex_ready(&mut c, crown_id);
    assert!(matches!(c.request(Command::CrownTicket { id: crown_ticket }), Response::Ok));
    h.control(crown_id, json!({"state":{"state":"running"},"turn_id":"crown-active"}));
    c.await_state(crown_id, "crown stays in its own turn", |s| *s == SessionState::Running);

    let worker = ticket(&mut c, "worker whose turn fails", None);
    assert!(matches!(c.crown_start(crown_id, "T-2", "worktree"), Response::AgentStarted { .. }));
    wait_until(Duration::from_secs(15), "worker seat spawned", || {
        c.board().live_agent(worker).is_some()
    });
    let id = c.board().live_agent(worker).unwrap().id;
    h.codex_ready(&mut c, id);
    wait_until(Duration::from_secs(10), "initial brief submitted", || submits(&h, id) == 1);
    h.control(id, json!({"state":{"state":"running"},"turn_id":"initial-turn"}));
    c.await_state(id, "initial brief started", |s| *s == SessionState::Running);
    let failed = SessionState::Failed { reason: FailReason::Unknown };
    let fail = json!({"state":"failed","reason":"unknown"});

    // The paste road: typed into the composer the failed turn left.
    h.control(id, json!({"state":fail,"turn_id":"initial-turn"}));
    c.await_state(id, "the first turn failed", |s| *s == failed);
    let answer = c.crown_ask(crown_id, "T-2", "try again", Deliver::Idle, None);
    assert!(matches!(answer, Response::AgentAsked { .. }), "{answer:?}");
    wait_until(Duration::from_secs(15), "the ask is typed into the failed seat", || {
        submits(&h, id) == 2
    });
    c.await_state(id, "the ask started a turn", |s| *s == SessionState::Running);
    wait_until(Duration::from_secs(10), "the ask is taken", || !session(&mut c, id).pending_submit);

    // The bound road: a `turn/start` on the failed turn's thread.
    h.control(id, json!({"state":fail,"bound_input":true,"consume_rpc":true}));
    c.await_state(id, "the second turn failed", |s| *s == failed);
    let words = "carry on from where it stopped";
    let answer = c.crown_ask(crown_id, "T-2", words, Deliver::Idle, None);
    assert!(matches!(answer, Response::AgentAsked { .. }), "{answer:?}");
    c.await_state(id, "the bound ask started a turn", |s| *s == SessionState::Running);
    assert_eq!(submits(&h, id), 2, "a bound start presses no key");
    let rpc = std::fs::read_to_string(h.owner.dir.join(format!("{id}.rpc"))).unwrap();
    let request: Value = serde_json::from_str(rpc.lines().last().unwrap()).unwrap();
    assert_eq!(request["action"]["Start"]["text"], words);
    wait_until(Duration::from_secs(10), "the bound ask is taken", || {
        !session(&mut c, id).pending_submit
    });

    // A failed seat parks on the crown's word, conversation kept.
    h.control(id, json!({"state":fail,"bound_input":true,"consume_rpc":true,"hold":false}));
    c.await_state(id, "the third turn failed", |s| *s == failed);
    let parked = c.crown_sleep(crown_id, "T-2");
    assert!(matches!(parked, Response::AgentTicketUpdated { .. }), "{parked:?}");
    c.await_state(id, "the failed seat is parked", |s| *s == SessionState::Sleeping);
}

/// The crown's `/new` into a bound Codex worker (T-1623), on Codex 0.172's
/// road: pasted under its slash menu, entered, its question of where the new
/// conversation runs answered with `Use current Git worktree`, and taken on
/// the switch to the new thread, never `sent` for good. The seat then takes
/// the crown's next words as a bound start on the new thread.
#[test]
fn a_crown_s_new_into_a_bound_codex_worker_runs_and_is_taken() {
    codex_thread_command("/new", ClearRoad::Idle);
}

#[test]
fn codex_clear_settles_and_accepts_the_next_crown_ask() {
    codex_thread_command("/clear", ClearRoad::Idle);
}

#[test]
fn codex_noop_slash_releases_its_enter() {
    codex_thread_command("/status", ClearRoad::Idle);
}

#[test]
fn codex_restart_after_clear_enter_releases_the_unconfirmed_ask() {
    codex_thread_command("/clear", ClearRoad::Restart);
}

#[test]
fn codex_running_clear_asked_now_waits_until_idle() {
    codex_thread_command("/clear", ClearRoad::Working);
}

#[test]
fn codex_person_clear_releases_the_waiting_crown_ask_after_the_switch() {
    codex_thread_command("/clear", ClearRoad::Person);
}

#[derive(Clone, Copy, PartialEq)]
enum ClearRoad {
    Idle,
    Restart,
    Working,
    Person,
}

fn codex_thread_command(command: &str, road: ClearRoad) {
    let restart = road == ClearRoad::Restart;
    let running = road == ClearRoad::Working;
    let person = road == ClearRoad::Person;
    let Some(h) = Fixture::boot_configured(
        "provider-bound-command",
        false,
        &[("MESIMON_COMPOSER_WAIT_MS", if restart { "20000" } else { "3000" })],
    ) else {
        return;
    };
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let crown_ticket = ticket(&mut c, "crown coordinator", None);
    let crown_id = c.spawn_claude(crown_ticket);
    h.codex_ready(&mut c, crown_id);
    assert!(matches!(c.request(Command::CrownTicket { id: crown_ticket }), Response::Ok));
    h.control(crown_id, json!({"state":{"state":"running"},"turn_id":"crown-active"}));
    c.await_state(crown_id, "crown stays in its own turn", |s| *s == SessionState::Running);

    let worker = ticket(&mut c, "worker at a full context", None);
    assert!(matches!(c.crown_start(crown_id, "T-2", "worktree"), Response::AgentStarted { .. }));
    wait_until(Duration::from_secs(15), "worker seat spawned", || {
        c.board().live_agent(worker).is_some()
    });
    let id = c.board().live_agent(worker).unwrap().id;
    h.codex_ready(&mut c, id);
    wait_until(Duration::from_secs(10), "initial brief submitted", || submits(&h, id) == 1);
    h.control(id, json!({"state":{"state":"running"},"turn_id":"initial-turn"}));
    c.await_state(id, "initial brief started", |s| *s == SessionState::Running);
    let bound = json!({
        "state":{"state":"idle","stop_reason":"end_turn"},
        "bound_input":true,"consume_rpc":true,"codex_new":true,"local_slash":command != "/new","hold_clear":restart || person
    });
    let before = input(&h, id).len();
    let old_thread = session(&mut c, id).codex_thread_id.unwrap();

    if running {
        let refuse_immediate = |c: &mut TestClient| {
            let reply = c.crown_ask(crown_id, "T-2", command, Deliver::Immediately, None);
            assert!(
                matches!(reply, Response::Err { ref message } if message.contains("no send-now")),
                "{reply:?}"
            );
        };
        refuse_immediate(&mut c);
        // A person's now queues the slash command; a forced ^y cannot
        // remove those words or turn them into a mid-turn steer.
        let reply = c.prompt(worker, command);
        assert!(matches!(reply, Response::Queued { .. }), "{reply:?}");
        assert!(matches!(
            c.request(Command::SendQueuedAsk { ticket: worker, entry: None }),
            Response::Err { .. }
        ));
        assert!(pending_of(&mut c, Some(worker))
            .iter()
            .any(|q| q.by.is_none() && q.text.as_deref() == Some(command)));
        assert_eq!(input(&h, id).len(), before);
        assert!(matches!(
            c.request(Command::DropQueuedAsk { ticket: worker, entry: None }),
            Response::Ok
        ));
        let receipt = c.crown_ask(crown_id, "T-2", command, Deliver::Now, None);
        assert!(matches!(receipt, Response::AgentAsked { .. }), "{receipt:?}");
        assert_eq!(c.agent_read(crown_id, "T-2").unwrap().asked.unwrap().status, "queued");
    }
    h.control(id, bound.clone());
    c.await_state(id, "bound worker becomes idle", |s| {
        *s == SessionState::Idle { stop_reason: StopReason::EndTurn }
    });
    let words = "read the ticket again";
    if person {
        let reply = c.prompt(worker, command);
        assert!(matches!(reply, Response::Ok), "{reply:?}");
        wait_until(Duration::from_secs(6), "clear entered", || {
            session(&mut c, id).codex_submit_sent
        });
        let receipt = c.crown_ask(crown_id, "T-2", words, Deliver::Idle, None);
        assert!(
            matches!(receipt, Response::AgentAsked { held_for_person: false, .. }),
            "{receipt:?}"
        );
        assert_eq!(c.agent_read(crown_id, "T-2").unwrap().asked.unwrap().status, "queued");
        // T-1493's receipt said held_for_person=false. The queue still
        // needs a quiet checkout when the new thread's idle audit arrives.
        let mut switched = bound;
        switched["foreground"] = json!("person-cleared");
        switched["turn_id"] = Value::Null;
        switched["hold"] = json!(true);
        h.control(id, switched.clone());
        wait_until(Duration::from_secs(5), "new thread is under observation", || {
            let rec = session(&mut c, id);
            rec.codex_thread_id.as_deref() == Some("person-cleared") && rec.observation_hold
        });
        assert_eq!(c.agent_read(crown_id, "T-2").unwrap().asked.unwrap().status, "queued");
        switched["hold"] = json!(false);
        h.control(id, switched);
    } else if !running {
        let reply = c.crown_ask(crown_id, "T-2", command, Deliver::Immediately, None);
        assert!(
            matches!(reply, Response::Err { ref message } if message.contains("no send-now")),
            "{reply:?}"
        );
        let asked =
            c.crown_ask(crown_id, "T-2", command, mesimon_core::command::Deliver::Idle, None);
        assert!(matches!(asked, Response::AgentAsked { .. }), "{asked:?}");
    }
    if command == "/new" {
        let entered = h.owner.dir.join(format!("{id}.new-entered"));
        wait_until(Duration::from_secs(10), "the `/new` pasted, then an Enter of its own", || {
            entered.exists()
        });
        let typed = input(&h, id)[before..].to_string();
        let (_, after) = typed.split_once("\x1b[200~/new\x1b[201~").expect("pasted");
        assert!(after.starts_with('\r') || after.starts_with('\n'), "{typed:?}");
        let chosen = h.owner.dir.join(format!("{id}.new-chosen"));
        wait_until(Duration::from_secs(10), "the worktree question answered once", || {
            chosen.exists()
        });
    }
    if restart || command == "/status" {
        let entered = h.owner.dir.join(format!("{id}.slash-entered"));
        wait_until(Duration::from_secs(10), "slash command entered without a model turn", || {
            entered.exists()
        });
        if restart {
            wait_until(Duration::from_secs(5), "Enter recorded", || {
                session(&mut c, id).codex_submit_sent
            });
            c = h.restart(&mut c);
        }
    }
    if !person {
        let taken = !restart && command != "/status";
        wait_until(Duration::from_secs(12), "slash command settled", || {
            c.agent_read(crown_id, "T-2")
                .unwrap()
                .asked
                .is_some_and(|a| a.status == if taken { "taken" } else { "unknown" })
        });
        let rec = session(&mut c, id);
        assert!(!rec.pending_submit && !rec.observation_hold);
        if taken {
            assert_ne!(rec.codex_thread_id.as_deref(), Some(old_thread.as_str()));
        }
        assert!(
            !h.owner.dir.join(format!("{id}.rpc")).exists(),
            "the command never went by the relay"
        );
        assert_eq!(submits(&h, id), 1, "no turn began");
        assert_eq!(fed(&h, "codex_new_in_this_checkout", worker), usize::from(command == "/new"));

        // The next words go to the new thread as a bound start.
        let next = c.crown_ask(crown_id, "T-2", words, mesimon_core::command::Deliver::Idle, None);
        assert!(matches!(next, Response::AgentAsked { .. }), "{next:?}");
    }
    let rpc = h.owner.dir.join(format!("{id}.rpc"));
    let mut request = Value::Null;
    wait_until(Duration::from_secs(10), "complete relay request for the follow-up", || {
        let Some(parsed) =
            std::fs::read(&rpc).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok())
        else {
            return false;
        };
        request = parsed;
        true
    });
    assert_eq!(request["action"]["Start"]["text"], words);
    assert_eq!(request["thread"], session(&mut c, id).codex_thread_id.unwrap());
}

#[test]
fn an_edited_codex_shell_line_releases_terminal_input_without_an_enter() {
    let Some(h) = Fixture::boot_configured(
        "provider-edited-shell",
        false,
        &[("MESIMON_COMPOSER_WAIT_MS", "1200")],
    ) else {
        return;
    };
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let ticket = ticket(&mut c, "shell input", None);
    let id = c.spawn_claude(ticket);
    h.codex_ready(&mut c, id);
    // A plain launch leaves the title in the box. Only an empty
    // editor can take the command before the simulated edit.
    h.control(id, json!({"editor":"","barrier":"empty"}));
    wait_until(Duration::from_secs(5), "cleared launch title", || {
        h.owner.dir.join(format!("{id}.paint")).exists()
    });
    assert!(matches!(c.prompt(ticket, "!"), Response::Err { .. }));
    assert!(matches!(c.prompt(ticket, "!pwd"), Response::Ok));
    wait_until(Duration::from_secs(10), "command pasted", || input(&h, id).contains("pwd"));
    h.control(id, json!({"screen":"! pwd -P","cursor":[8,0]}));
    wait_until(Duration::from_secs(10), "the changed command returned to the person", || {
        fed(&h, "prompt_submit_not_ready", ticket) == 1 && !session(&mut c, id).pending_submit
    });
    assert_eq!(submits(&h, id), 0);
}

/// A running Codex seat takes words mid-turn as its composer does (T-845):
/// pasted, then one Enter, which Codex sends as a `turn/steer`; the runtime's
/// count of taken steers is the ack. The turn goes on — no new turn, no
/// parked words waiting for its end — and the seat takes the next at once.
#[test]
fn a_steer_goes_into_a_running_codex_turn_and_is_acked_by_the_runtime() {
    let Some(h) = Fixture::boot("providersteer") else { return };
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let ticket = ticket(&mut c, "a long turn", None);
    let id = c.spawn_claude(ticket);
    h.codex_ready(&mut c, id);
    h.control(id, json!({"state":{"state":"running"},"turn_id":"long-turn"}));
    c.await_state(id, "the turn running", |s| *s == SessionState::Running);
    assert!(matches!(
        c.send(
            mesimon_core::Principal::Agent { session: id },
            Command::AgentRaiseHand { reason: "What else should I check?".into() }
        ),
        Response::AgentRaised { .. }
    ));
    let before = submits(&h, id);
    assert!(matches!(c.prompt(ticket, "also check the docs"), Response::Ok));
    wait_until(Duration::from_secs(10), "the steer taken by the running turn", || {
        fed(&h, "codex_steered", ticket) == 1
    });
    assert!(c.board().ticket(ticket).unwrap().has_open_hand(), "an accepted steer keeps the hand");
    assert_eq!(fed(&h, "prompt_submitted", ticket), 1);
    assert_eq!(submits(&h, id), before + 1, "one Enter");
    let input = std::fs::read_to_string(h.owner.dir.join(format!("{id}.input"))).unwrap();
    assert_eq!(input.matches("also check the docs").count(), 1, "{input:?}");
    let record = session(&mut c, id);
    assert_eq!(record.state, SessionState::Running);
    assert_eq!(record.codex_turn_id.as_deref(), Some("long-turn"));
    assert!(!record.pending_submit, "nothing parked for the turn's end");
    // The seat is free for the next steer straight away.
    assert!(matches!(c.prompt(ticket, "and the changelog"), Response::Ok));
    wait_until(Duration::from_secs(10), "the second steer", || {
        fed(&h, "codex_steered", ticket) == 2
    });
    assert_eq!(submits(&h, id), before + 2);
}

#[test]
fn a_command_steered_into_codex_requires_an_empty_composer() {
    let Some(h) = Fixture::boot("provider-steer-command") else { return };
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let ticket = ticket(&mut c, "command mid-turn", None);
    let id = c.spawn_claude(ticket);
    h.codex_ready(&mut c, id);
    h.control(
        id,
        json!({"state":{"state":"running"},"turn_id":"busy",
        "screen":"› my draft","cursor":[10,0]}),
    );
    c.await_state(id, "running turn", |s| *s == SessionState::Running);
    let sid = session(&mut c, id).sid16();
    let pane =
        mesimon_backend_tmux::TmuxBackend::new(h.paths.tmux_sock(), &h.owner.dir, None).unwrap();
    let wait_for_composer = |row: &str, cursor_x| {
        wait_until_says(
            Duration::from_secs(5),
            row,
            || pane.capture_input_screen(&sid).unwrap(),
            |s| s.lines.first().is_some_and(|line| line == row) && s.cursor == Some((cursor_x, 0)),
        );
    };
    wait_for_composer("› my draft", 10);
    let before = input(&h, id);
    let reply = c.prompt(ticket, "!pwd");
    assert!(
        matches!(&reply, Response::Err { message }
            if message == "the prompt box holds text ∙ a `!` line runs only from an empty box"),
        "{reply:?}"
    );

    let reply = c.prompt(ticket, "/compact");
    assert!(matches!(reply, Response::Queued { .. }), "{reply:?}");
    assert_eq!(input(&h, id), before, "the running turn keeps the draft");
    h.control(id, json!({"screen":"› \x1b[2mAsk Codex to do anything\x1b[0m","cursor":[2,0]}));
    wait_for_composer("› Ask Codex to do anything", 2);
    assert_eq!(input(&h, id), before, "an empty box mid-turn still cannot take a slash command");

    h.control(id, json!({"state":{"state":"idle","stop_reason":"end_turn"},"local_slash":true}));
    let entered = h.owner.dir.join(format!("{id}.slash-entered"));
    wait_until(Duration::from_secs(10), "the queued command entered at idle", || {
        std::fs::read_to_string(&entered).is_ok_and(|words| words == "/compact")
    });
    assert_eq!(input(&h, id)[before.len()..].matches("/compact").count(), 1);
    assert_eq!(fed(&h, "codex_steered", ticket), 0);
}

/// A running Codex turn redraws its status line with the box's cursor hidden
/// (T-907): a steer read in that frame reads again and goes in, and one that
/// never finds the box says so, never that a dialog waits on the person.
#[test]
fn a_steer_reads_past_a_redraw_and_a_missing_box_is_no_dialog() {
    let Some(h) = Fixture::boot("providersteerredraw") else { return };
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let ticket = ticket(&mut c, "a turn that redraws", None);
    let id = c.spawn_claude(ticket);
    h.codex_ready(&mut c, id);
    h.control(
        id,
        json!({"state":{"state":"running"},"turn_id":"redraw-turn",
            "screen":"• Working (3s • esc to interrupt)\r\n\r\n  ? for shortcuts","cursor":null}),
    );
    c.await_state(id, "the turn running", |s| *s == SessionState::Running);
    std::thread::sleep(Duration::from_millis(300));
    match c.prompt(ticket, "words with no box") {
        Response::Err { message } => {
            assert_eq!(message, mesimon_core::command::COMPOSER_NOT_FOUND)
        }
        response => panic!("a steer with no box: {response:?}"),
    }
    let before = submits(&h, id);
    let hidden = h.owner.dir.join(format!("{id}.hidden"));
    h.control(
        id,
        json!({"state":{"state":"running"},"turn_id":"redraw-turn",
            "screen":"• Working (4s • esc to interrupt)\r\n\r\n› \x1b[2mAsk Codex to do anything\x1b[0m\r\n\r\n  ? for shortcuts",
            "cursor":[2,2],"hide_ms":150}),
    );
    wait_until(Duration::from_secs(10), "the frame drawn with its cursor hidden", || {
        hidden.exists()
    });
    assert!(matches!(c.prompt(ticket, "words past the redraw"), Response::Ok));
    wait_until(Duration::from_secs(10), "the steer taken by the running turn", || {
        fed(&h, "codex_steered", ticket) == 1
    });
    assert_eq!(submits(&h, id), before + 1, "one Enter");
    let input = std::fs::read_to_string(h.owner.dir.join(format!("{id}.input"))).unwrap();
    assert!(!input.contains("words with no box"), "{input:?}");
    assert_eq!(input.matches("words past the redraw").count(), 1, "{input:?}");
}

/// A dialog over a running Codex turn is the person's (T-568): a steer is
/// refused in the board's words and nothing reaches the pane.
#[test]
fn a_codex_dialog_refuses_a_steer_in_the_boards_words() {
    let Some(h) = Fixture::boot("providersteerdialog") else { return };
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let ticket = ticket(&mut c, "a turn with a dialog", None);
    let id = c.spawn_claude(ticket);
    h.codex_ready(&mut c, id);
    h.control(
        id,
        json!({"state":{"state":"running"},"turn_id":"asking-turn",
            "screen":"Allow command?\r\n› 1. Yes\r\n  2. No","cursor":null}),
    );
    c.await_state(id, "the turn running", |s| *s == SessionState::Running);
    std::thread::sleep(Duration::from_millis(300));
    match c.prompt(ticket, "words for the box") {
        Response::Err { message } => {
            assert_eq!(message, mesimon_core::command::ANSWER_IN_PANE_FIRST)
        }
        response => panic!("a steer into a dialog: {response:?}"),
    }
    std::thread::sleep(Duration::from_millis(800));
    let input = std::fs::read_to_string(h.owner.dir.join(format!("{id}.input"))).unwrap();
    assert!(!input.contains("words for the box"), "{input:?}");
    assert!(!session(&mut c, id).pending_submit);
}

/// A steer the runtime never counts is pressed once — the box emptied, so
/// the words went — and given up when the presses run out, never pressed
/// into an empty box again (T-845).
#[test]
fn an_unacked_codex_steer_is_pressed_once_and_given_up() {
    let Some(h) = Fixture::boot("providersteerlost") else { return };
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let ticket = ticket(&mut c, "a turn that never says", None);
    let id = c.spawn_claude(ticket);
    h.codex_ready(&mut c, id);
    h.control(id, json!({"state":{"state":"running"},"turn_id":"quiet-turn","steer_ack":false}));
    c.await_state(id, "the turn running", |s| *s == SessionState::Running);
    let before = submits(&h, id);
    assert!(matches!(c.prompt(ticket, "are you there"), Response::Ok));
    match c.prompt(ticket, "a second while the first is owed") {
        Response::Err { message } => assert!(message.contains("already waiting"), "{message}"),
        response => panic!("a second steer: {response:?}"),
    }
    wait_until(Duration::from_secs(15), "the steer given up", || {
        fed(&h, "prompt_submit_gave_up", ticket) == 1
    });
    assert_eq!(submits(&h, id), before + 1, "one Enter, none into the empty box");
    assert_eq!(fed(&h, "codex_steered", ticket), 0);
}

/// A turn in flight across a `U` handover reads `Running` at once, never
/// `Unknown` until its next change (T-827): T-824 sat grey and "unavailable"
/// on the board through seven minutes of a test run, its own work holding
/// the observation. An open compaction also survives handover and its
/// glyph clears while the turn is still running.
#[test]
fn daemon_handover_restores_a_codex_turn_held_by_its_own_work() {
    let Some(h) = Fixture::boot("providerturnheld") else { return };
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let ticket = ticket(&mut c, "a long test run", None);
    let id = c.spawn_claude(ticket);
    h.codex_ready(&mut c, id);
    h.control(id, json!({"state":{"state":"running"},"turn_id":"long-turn","hold":true}));
    c.await_state(id, "the turn running", |s| *s == SessionState::Running);
    let card_mark = mesimon_tui::test_support::session_card_mark;
    let running_mark = card_mark(&session(&mut c, id));
    h.control(id, json!({"compacting":true,"hold":true}));
    wait_until(Duration::from_secs(5), "the compaction reaches the card", || {
        card_mark(&session(&mut c, id)) == Some('⠿')
    });
    c = h.restart(&mut c);
    c.await_state(id, "the same turn after the handover", |s| *s == SessionState::Running);
    wait_until(Duration::from_secs(5), "the same compaction after handover", || {
        card_mark(&session(&mut c, id)) == Some('⠿')
    });
    h.control(id, json!({"hold":true}));
    wait_until(Duration::from_secs(5), "compaction clears before the turn ends", || {
        let rec = session(&mut c, id);
        rec.state == SessionState::Running && !rec.compacting && card_mark(&rec) == running_mark
    });
    h.control(id, json!({"state":{"state":"idle","stop_reason":"end_turn"},"turn_id":"long-turn"}));
    c.await_state(id, "its end", |s| {
        *s == (SessionState::Idle { stop_reason: StopReason::EndTurn })
    });
}

/// T-843: a Codex seat held a minute past its turn's close is written to the
/// journal once, with the runtime's reasons, and its release once more.
#[test]
fn a_codex_seat_held_past_its_turn_and_its_release_reach_the_journal() {
    let Some(h) = Fixture::boot("providerheldturn") else { return };
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let ticket = ticket(&mut c, "a turn that ended", None);
    let id = c.spawn_claude(ticket);
    h.codex_ready(&mut c, id);
    let since = mesimon_core::clock::now_ms() - 61_000;
    h.control(
        id,
        json!({"state":{"state":"running"},"turn_id":"closed-turn","hold":true,
            "hold_reasons":{"items":["commandExecution"],"turn_closed":true,"since_ms":since,"closed_since_ms":since}}),
    );
    c.await_state(id, "the turn running", |s| *s == SessionState::Running);
    let log = h.paths.daemon_log();
    let journal = || std::fs::read_to_string(&log).unwrap_or_default();
    wait_until(Duration::from_secs(10), "the held line", || journal().contains("held "));
    let line = journal();
    assert!(line.contains("past its turn's close — items commandExecution"), "{line}");
    // The same turn, still held: said once.
    h.control(
        id,
        json!({"state":{"state":"running"},"turn_id":"closed-turn","hold":true,
            "hold_reasons":{"items":["commandExecution"],"turn_closed":true,"since_ms":since,"closed_since_ms":since},
            "screen":"Synthetic provider fixture\r\n› still"}),
    );
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(journal().matches("past its turn's close").count(), 1);
    h.control(
        id,
        json!({"state":{"state":"idle","stop_reason":"end_turn"},"turn_id":"closed-turn",
            "hold":false,"releases":1,"last_release":"items commandExecution"}),
    );
    c.await_state(id, "its end", |s| {
        *s == (SessionState::Idle { stop_reason: StopReason::EndTurn })
    });
    wait_until(Duration::from_secs(10), "the release line", || {
        journal().contains("released a turn held past its close — items commandExecution")
    });
    assert_eq!(journal().matches("released a turn").count(), 1);
}

/// Words parked for a held Codex seat reached no box, so the shutdown hands
/// them over as `unsent` and the next daemon pastes them on the seat's next
/// idle edge, with one Enter (T-849).
#[test]
fn daemon_handover_keeps_unpasted_codex_words_and_sends_them_once() {
    let Some(h) = Fixture::boot("providerunsent") else { return };
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let ticket = ticket(&mut c, "title only", None);
    let id = c.spawn_claude(ticket);
    h.codex_ready(&mut c, id);
    h.control(id, json!({"hold":true,"editor":""}));
    wait_until(Duration::from_secs(10), "observation gates input", || {
        session(&mut c, id).observation_hold
    });
    assert!(matches!(c.prompt(ticket, "handed over words"), Response::Ok));
    assert!(session(&mut c, id).pending_submit);
    c = h.restart(&mut c);
    let record = session(&mut c, id);
    assert!(record.pending_submit && record.unsent.is_none(), "{record:?}");
    wait_until(Duration::from_secs(10), "the resend on the feed", || {
        fed(&h, "prompt_resent", ticket) == 1
    });
    assert_eq!(submits(&h, id), 0, "nothing goes into a held seat");
    h.control(id, json!({"hold":false}));
    wait_until(Duration::from_secs(10), "the handed-over words submitted", || submits(&h, id) == 1);
    let input = std::fs::read_to_string(h.owner.dir.join(format!("{id}.input"))).unwrap();
    assert_eq!(input.matches("handed over words").count(), 1, "{input}");
    h.control(id, json!({"state":{"state":"running"},"turn_id":"handed-over-turn"}));
    wait_until(Duration::from_secs(10), "the new turn acks them", || {
        let record = session(&mut c, id);
        !record.pending_submit && record.state == SessionState::Running
    });
    assert_eq!(submits(&h, id), 1);
}

#[test]
fn resumed_codex_reports_native_trust_without_fresh_prefill_and_recovers_to_idle() {
    let Some(h) = Fixture::boot("provider-wake-trust") else { return };
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let ticket = ticket(&mut c, "wake trust fixture", None);
    let id = c.spawn_claude(ticket);
    h.codex_ready(&mut c, id);
    let thread = session(&mut c, id).codex_thread_id;
    assert!(matches!(c.request(Command::SleepSession { id }), Response::Ok));
    wait_until(Duration::from_secs(10), "Codex worker stopped before wake", || {
        !session(&mut c, id).codex_stopping
    });
    h.control(
        id,
        json!({"state":{"state":"idle","stop_reason":"unknown"},
        "screen":"Hooks need review\r\n1. Review hooks\r\n2. Trust all and continue", "cursor":null}),
    );
    assert!(matches!(
        c.request(Command::WakeSession { id }),
        Response::Spawned { fresh: false, .. }
    ));
    c.await_state(id, "native trust on exact resume", |state| {
        *state == SessionState::RequiresAction { reason: mesimon_core::board::Reason::Trust }
    });
    let held = session(&mut c, id);
    assert!(!held.pending_prefill, "wake must not become a fresh title submission");
    assert_eq!(held.codex_thread_id, thread);
    assert_eq!(c.board().ticket(ticket).unwrap().column, "TODO");
    h.control(
        id,
        json!({"state":{"state":"idle","stop_reason":"unknown"},
        "screen":"Synthetic provider fixture\r\n› \r\n100% context left · ? for shortcuts"}),
    );
    c.await_state(id, "native composer restored after trust", |state| {
        *state == SessionState::Idle { stop_reason: StopReason::Unknown }
    });
    assert_eq!(session(&mut c, id).codex_thread_id, thread);
    assert_eq!(
        c.board().ticket(ticket).unwrap().column,
        "TODO",
        "trust resolution cannot complete a turn"
    );
    assert!(
        !h.owner.dir.join(format!("{id}.submits")).exists(),
        "trust resolution cannot press Enter"
    );
}

/// T-1564: waking a sleeping crown-started Codex worker whose startup shows
/// Codex 0.171's `loading` splash (`cursor = [2, 4]`) and then `"Hooks need
/// review"` while the runtime is still `Spawning` (`publish: false`) must flag
/// `TRUST` (`needs_you`) immediately instead of stalling in `starting`, emit no
/// crown wake on `Trust`, keep a queued crown ask held until the person
/// confirms, and then transition cleanly to `Idle` -> `Running` to drain the ask.
#[test]
fn woken_codex_hooks_need_review_after_loading_splash_flags_trust_and_drains_queued_crown_ask() {
    let Some(h) = Fixture::boot("provider-wake-hooks-review") else { return };
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let crown_ticket = ticket(&mut c, "crown coordinator", None);
    let crown_id = c.spawn_claude(crown_ticket);
    h.codex_ready(&mut c, crown_id);
    assert!(matches!(c.request(Command::CrownTicket { id: crown_ticket }), Response::Ok));

    let worker_ticket = ticket(&mut c, "research worker", None);
    assert!(matches!(c.crown_start(crown_id, "T-2", "worktree"), Response::AgentStarted { .. }));
    wait_until(Duration::from_secs(15), "worker seat spawned", || {
        c.board().live_agent(worker_ticket).is_some()
    });
    let worker_id = c.board().live_agent(worker_ticket).unwrap().id;
    h.codex_ready(&mut c, worker_id);
    // Finish the initial brief turn so the worker can sleep cleanly with a thread id.
    wait_until(Duration::from_secs(10), "initial brief submitted", || submits(&h, worker_id) == 1);
    h.control(
        worker_id,
        json!({"state":{"state":"idle","stop_reason":"end_turn"},"turn_id":"turn-1"}),
    );
    c.await_state(worker_id, "initial turn ended", |s| {
        *s == SessionState::Idle { stop_reason: StopReason::EndTurn }
    });
    assert!(matches!(c.request(Command::SleepSession { id: worker_id }), Response::Ok));
    wait_until(Duration::from_secs(10), "Codex worker stopped before wake", || {
        !session(&mut c, worker_id).codex_stopping
            && session(&mut c, worker_id).state == SessionState::Sleeping
    });
    // Clear any prior crown wake delivery state on the crown seat.
    let _ = std::fs::remove_file(h.owner.dir.join(format!("{crown_id}.input")));

    // Stage Codex 0.171's `loading` splash with active composer cursor and `publish: false`
    // (runtime snapshot stays `Spawning`, before `thread/resume` completes).
    std::fs::write(
        h.owner.dir.join("initial-screen.json"),
        serde_json::to_vec(&json!({
            "screen": "\r\n  >_ OpenAI Codex (v0.171.0)\r\n     loading\r\n\r\n› \x1b[2mAsk Codex to do anything\x1b[0m\r\n\r\n  ? for shortcuts",
            "cursor": [2, 4]
        }))
        .unwrap(),
    )
    .unwrap();
    h.control(worker_id, json!({"publish": false}));

    // Wake the worker via crown `ask_agent`, queueing the follow-up words.
    assert!(matches!(
        c.crown_ask(
            crown_id,
            "T-2",
            "check hooks review",
            mesimon_core::command::Deliver::Idle,
            None,
        ),
        Response::AgentAsked { .. }
    ));
    wait_until(Duration::from_secs(15), "worker woken into Spawning", || {
        session(&mut c, worker_id).state == SessionState::Spawning
    });
    // Let the startup sampler observe the `loading` splash frame first.
    std::thread::sleep(Duration::from_millis(1200));

    // Codex replaces the splash with `"Hooks need review"` while still before `thread/resume`.
    h.control(
        worker_id,
        json!({
            "publish": false,
            "screen": "  Hooks need review\r\n  2 hooks are new or changed.\r\n  Hooks can run outside the sandbox after you trust them.\r\n› 1. Review hooks\r\n  2. Trust all and continue\r\n  3. Continue without trusting (hooks won't run)\r\n  enter confirm · esc skip",
            "cursor": null
        }),
    );
    c.await_state(worker_id, "Hooks need review flagged as Trust", |state| {
        *state == SessionState::RequiresAction { reason: mesimon_core::board::Reason::Trust }
    });
    let view = c.agent_read(crown_id, "T-2").expect("get_ticket on trust");
    assert_eq!(view.state.as_ref().map(|s| s.state.as_str()), Some("needs-you"));
    assert_eq!(view.needs_you.as_ref().map(|n| n.reason.as_str()), Some("trust"));
    assert!(c.board().needs_you_tickets().contains(&worker_ticket));
    assert!(
        !h.owner.dir.join(format!("{worker_id}.input")).exists()
            || !std::fs::read_to_string(h.owner.dir.join(format!("{worker_id}.input")))
                .unwrap_or_default()
                .contains("check hooks review"),
        "queued ask must not be pasted into Hooks need review"
    );
    assert!(
        !std::fs::read_to_string(h.owner.dir.join(format!("{crown_id}.input")))
            .unwrap_or_default()
            .contains("trust"),
        "Reason::Trust stays person-only and sends no trust wake to the crown"
    );

    // Person confirms `"2. Trust all and continue"`: thread resumes to idle composer,
    // session leaves Trust, and the queued crown ask drains cleanly into a running turn.
    h.control(
        worker_id,
        json!({
            "publish": true,
            "state": {"state": "idle", "stop_reason": "unknown"},
            "screen": "  >_ OpenAI Codex (v0.171.0)\r\n     /repo\r\n\r\n› \x1b[2mAsk Codex to do anything\x1b[0m\r\n\r\n  GPT-6.2-Astra default · /repo",
            "cursor": [2, 3]
        }),
    );
    c.await_state(worker_id, "queued ask drains into Running after trust confirmed", |state| {
        *state == SessionState::Running
    });
    let sent = std::fs::read_to_string(h.owner.dir.join(format!("{worker_id}.input"))).unwrap();
    assert_eq!(sent.matches("check hooks review").count(), 1, "{sent}");
}

#[test]
fn uncertain_cleanup_requires_new_human_acknowledgement_and_retains_old_evidence() {
    let Some(h) = Fixture::boot_with_spawn_failure("provideruncertainresume", true) else { return };
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let holder = ticket(&mut c, "unknown descendants hold checkout", None);
    let id = c.spawn_claude(holder);
    h.codex_ready(&mut c, id);
    let old = session(&mut c, id);
    h.control(id, json!({"stop_delay": 1, "stop_ack": false}));
    std::thread::sleep(Duration::from_millis(250));
    assert!(matches!(c.request(Command::SleepSession { id }), Response::Ok));
    match c.request(Command::ResumeSession { id, confirm: true }) {
        Response::Err { message } => assert!(message.contains("remains live"), "{message}"),
        response => panic!("live runtime cannot be replaced: {response:?}"),
    }
    select(&mut c, AgentProvider::ClaudeCode);
    let waiting = ticket(&mut c, "queued behind uncertain cleanup", None);
    assert!(matches!(
        c.request(Command::PromptSession {
            ticket: waiting,
            text: "wait".into(),
            queued: true,
            immediately: false,
            accept_plan: false,
            plan: false,
            tier: None,
            recipient: None,
            resend: false,
            uploads: Vec::new(),
        }),
        Response::Queued { .. }
    ));
    std::thread::sleep(Duration::from_millis(1500));
    assert!(session(&mut c, id).codex_stopping);
    assert!(c.board().live_agent(waiting).is_none());
    assert!(matches!(c.request(Command::WakeSession { id }), Response::Err { .. }));
    assert!(matches!(
        c.send(
            Principal::Automation { rule: "fixture recovery".into() },
            Command::ResumeSession { id, confirm: true }
        ),
        Response::Err { .. }
    ));
    let warning = |response| match response {
        Response::NeedsConfirm { message } => {
            assert!(message.contains("cleanup is unverified"), "{message}");
            assert!(message.contains("unknown child processes may remain"), "{message}");
            assert!(message.contains("resume again to acknowledge"), "{message}");
        }
        response => panic!("first confirmation must offer the risk, never bypass it: {response:?}"),
    };
    warning(c.request(Command::ResumeSession { id, confirm: true }));
    // Known owner reappearance between gestures revokes the old offer.
    let config: Value = serde_json::from_slice(
        &std::fs::read(h.paths.hooks_dir().join(format!("{id}.codex.json"))).unwrap(),
    )
    .unwrap();
    let endpoint = PathBuf::from(config["proxy_socket"].as_str().unwrap());
    let listener = std::os::unix::net::UnixListener::bind(&endpoint).unwrap();
    match c.request(Command::ResumeSession { id, confirm: true }) {
        Response::Err { message } => assert!(message.contains("endpoint"), "{message}"),
        response => panic!("an old native listener must refuse recovery: {response:?}"),
    }
    drop(listener);
    std::fs::remove_file(endpoint).unwrap();
    warning(c.request(Command::ResumeSession { id, confirm: true }));
    // A new daemon cannot inherit an unconfirmed user gesture. The queued
    // start it CAN inherit (T-418): the entry is back on the card, and it
    // keeps waiting behind the unverified cleanup exactly as before.
    c = h.restart(&mut c);
    warning(c.request(Command::ResumeSession { id, confirm: true }));
    let parked = pending_of(&mut c, Some(waiting));
    assert_eq!(parked.len(), 1, "the queued start survives the restart: {parked:?}");
    assert_eq!(parked[0].action, PendingAction::Start);
    assert!(c.board().live_agent(waiting).is_none(), "and still waits on the cleanup");
    assert_eq!(session(&mut c, id).codex_generation, old.codex_generation);
    assert!(session(&mut c, id).codex_stopping);
    h.control(id, json!({}));
    let fail_spawn = h.owner.dir.join("fail-spawn");
    std::fs::write(&fail_spawn, "synthetic failure before a native process starts").unwrap();
    match c.request(Command::ResumeSession { id, confirm: true }) {
        Response::Err { message } => {
            assert!(message.contains("resume spawn failed"), "{message}");
            assert!(!message.contains("rollback failed"), "{message}");
        }
        response => panic!("injected spawn failure must retain old generation: {response:?}"),
    }
    let restored: Value = serde_json::from_slice(
        &std::fs::read(h.paths.hooks_dir().join(format!("{id}.codex.json"))).unwrap(),
    )
    .unwrap();
    assert_eq!(restored["generation"], json!(old.codex_generation.unwrap()));
    assert!(session(&mut c, id).codex_stopping);
    std::fs::remove_file(fail_spawn).unwrap();
    warning(c.request(Command::ResumeSession { id, confirm: false }));
    assert!(matches!(
        c.request(Command::ResumeSession { id, confirm: true }),
        Response::Spawned { id: resumed, fresh: false } if resumed == id
    ));
    h.codex_ready(&mut c, id);
    let resumed = session(&mut c, id);
    assert_eq!(resumed.kind, SessionKind::Codex);
    assert_eq!(resumed.codex_thread_id, old.codex_thread_id);
    assert_ne!(resumed.codex_generation, old.codex_generation);
    assert!(!resumed.codex_stopping);
    // The checkout is proved quiet at last, and only now does the start
    // that waited through the cleanup — and the restart — go (T-418), on
    // the provider it was queued with.
    wait_until(
        Duration::from_secs(15),
        "the restored start to go once the cleanup verified",
        || c.board().live_agent(waiting).is_some(),
    );
    assert_eq!(c.board().live_agent(waiting).unwrap().kind, SessionKind::Claude);
    assert_eq!(
        c.board()
            .sessions
            .iter()
            .filter(|s| s.ticket == holder && (s.state.is_live() || s.codex_stopping))
            .count(),
        1
    );
    let feed = std::fs::read_to_string(h.paths.activity_log()).unwrap();
    assert!(feed.contains("CleanupUnverifiedResume"));
    assert!(feed.contains("unknown child processes may remain"));
    let retained = std::fs::read_dir(h.paths.hooks_dir())
        .unwrap()
        .filter_map(Result::ok)
        .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
        .filter_map(|text| serde_json::from_str::<Value>(&text).ok())
        .find(|value| value["unknown_descendants_may_remain"] == true)
        .expect("old cleanup evidence retained separately from new runtime generation");
    assert_eq!(retained["snapshot"]["generation"], json!(old.codex_generation.unwrap()));
    assert_eq!(retained["snapshot"]["stopped"], false);
}

/// T-443: a Codex seat owed a tier switch is parked at its idle, waits for
/// its runtime to confirm the stop (a Codex wake cannot acknowledge
/// unverified cleanup), and is then woken on the new tier's config — the
/// same thread resumed.
#[test]
fn a_codex_tier_switch_parks_waits_for_the_stop_and_wakes_on_the_new_tier() {
    use mesimon_core::tier::{Effort, Tier, TierScope};
    let Some(h) = Fixture::boot("providertier") else { return };
    let mut c = h.client();
    let reviewer = Tier {
        id: "01REVIEW".into(),
        name: "reviewer".into(),
        provider: AgentProvider::Codex,
        model: "gpt-6-astra".into(),
        effort: Effort::High,
        description: String::new(),
    };
    assert!(matches!(
        c.request(Command::SaveTier { scope: TierScope::Board, tier: reviewer }),
        Response::Ok
    ));
    select(&mut c, AgentProvider::Codex);
    let t = ticket(&mut c, "codex switch", None);
    let id = c.spawn_claude(t);
    h.codex_ready(&mut c, id);
    let thread = session(&mut c, id).codex_thread_id.clone();
    assert!(thread.is_some(), "a thread to resume");
    h.control(id, json!({"stop_delay":2}));
    std::thread::sleep(Duration::from_millis(250));
    assert!(matches!(
        c.request(Command::SetTicketTier {
            id: t,
            tier: Some("01REVIEW".into()),
            only_if_empty: false,
        }),
        Response::Ok
    ));
    wait_until(Duration::from_secs(15), "the park for the switch", || {
        let rec = session(&mut c, id);
        rec.tier_wake && rec.state == SessionState::Sleeping
    });
    assert!(session(&mut c, id).codex_stopping, "the stop is not confirmed yet");
    wait_until(Duration::from_secs(20), "the wake on the new tier", || {
        let rec = session(&mut c, id);
        !rec.tier_wake && rec.tier == "01REVIEW" && rec.state != SessionState::Sleeping
    });
    assert_eq!(
        c.board().ticket(t).unwrap().last_agent_wake_at,
        None,
        "the tier switch kept the age"
    );
    let rec = session(&mut c, id);
    assert_eq!(rec.codex_thread_id, thread, "the same thread");
    let config = std::fs::read_to_string(h.paths.hooks_dir().join(format!("{id}.codex.json")))
        .expect("the runtime's config");
    assert!(config.contains(r#"model=\"gpt-6-astra\""#), "{config}");
    assert!(config.contains(r#"model_reasoning_effort=\"high\""#), "{config}");
}

/// Codex 0.163.0's question dialog as the fixture paints it (T-846), the
/// cursor on `row` (1 or 2), in the pane's own line ends.
fn codex_question_screen(row: usize) -> String {
    let mark = |n: usize| if n == row { "›" } else { " " };
    format!(
        "  Question 1/1 (1 unanswered)\r\n  Choose fixture color?\r\n\r\n  {} 1. Blue               \
         Use blue for the fixture.\r\n  {} 2. Green              Use green for the fixture.\r\n    \
         3. None of the above  Optionally, add details in notes (tab)\r\n\r\n  tab to add notes | \
         enter to submit answer | esc to interrupt\r\n",
        mark(1),
        mark(2)
    )
}

/// Whether `keys` hold an Enter: the pane's tty reads tmux's `Enter` as a
/// newline under `ICRNL`, a raw one as a return.
fn entered(keys: &[u8]) -> bool {
    keys.contains(&b'\n') || keys.contains(&b'\r')
}

/// T-846: a Codex question's request rides the runtime's snapshot into the
/// card Remote Control and the crown read, the board's answer lands as the
/// keys the native dialog takes, and the stop ends on the request's
/// resolution, never on a timer. A secret question and an approval project
/// no question card, and the crown is refused in words.
#[test]
fn a_codex_question_is_carried_to_the_board_and_answered_by_keys_until_resolved() {
    let Some(h) = Fixture::boot("codex_question") else { return };
    let mut c = h.client();
    let read = |c: &mut TestClient, session: uuid::Uuid, key: &str| -> AgentTicketView {
        match c.send(
            Principal::Agent { session },
            Command::AgentReadTicket { key: key.into(), full: false, plan: false },
        ) {
            Response::AgentTicket { ticket } => ticket,
            other => panic!("read {key}: {other:?}"),
        }
    };
    // The crown is a Claude stub seat; its worker a Codex seat in a worktree
    // of its own, since the crown holds the checkout.
    select(&mut c, AgentProvider::ClaudeCode);
    let crown = ticket(&mut c, "coordinate", None);
    let worker = ticket(&mut c, "mesimon-probe-846 codex worker", None);
    let sa = c.spawn_claude(crown);
    assert!(matches!(c.request(Command::CrownTicket { id: crown }), Response::Ok));
    h.claude_idle(&mut c, sa);
    select(&mut c, AgentProvider::Codex);
    let kw = c.board().ticket(worker).unwrap().short_key.clone();
    let view = read(&mut c, sa, &kw);
    assert!(matches!(
        c.send(
            Principal::Agent { session: sa },
            Command::AgentStartTicket {
                key: kw.clone(),
                seen: view.seen,
                plan: false,
                tier: None,
                workspace: Some("worktree".into()),
                expect_secs: None,
            },
        ),
        Response::AgentStarted { .. }
    ));
    wait_until(Duration::from_secs(20), "the Codex worker's seat", || {
        c.board().live_agent(worker).is_some_and(|s| s.kind == SessionKind::Codex)
    });
    let ws = c.board().live_agent(worker).unwrap().id;
    h.codex_ready(&mut c, ws);
    let input = h.owner.dir.join(format!("{ws}.input"));
    let typed = || std::fs::read(&input).unwrap_or_default();
    let asking = |s: &SessionState| {
        *s == SessionState::RequiresAction { reason: mesimon_core::board::Reason::Question }
    };

    // ---- the question stands: the snapshot carries it, the card reads it
    let question = json!({"id":"\"q1\"","kind":"question","questions":[{
        "question":"Choose fixture color?","header":"Color","secret":false,
        "options":[
            {"label":"Blue","description":"Use blue for the fixture."},
            {"label":"Green","description":"Use green for the fixture."}
        ]
    }]});
    let at = |row: usize, request: &Value| {
        json!({"state":{"state":"requires_action","reason":"question"},"turn_id":"ask-turn",
               "hold":true,"ack":false,"request":request,
               "screen":codex_question_screen(row),"cursor":null})
    };
    h.control(ws, at(1, &question));
    c.await_state(ws, "asking", asking);
    let needs = read(&mut c, sa, &kw).needs_you.expect("the question");
    assert_eq!(needs.reason, "question");
    assert!(names_dialog(&needs.request, ws, "\"q1\""));
    assert_eq!(needs.questions.len(), 1);
    assert_eq!(needs.questions[0].text, "Choose fixture color?");
    assert_eq!(needs.questions[0].options, vec!["Blue".to_string(), "Green".to_string()]);
    assert_eq!(needs.answerable, Some(true));

    // ---- the answer walks the dialog: Down to Green, Enter -----------------
    let before = typed().len();
    let view = read(&mut c, sa, &kw);
    let cmd = Command::AgentAnswerTicket {
        key: kw.clone(),
        seen: view.seen,
        request: c.dialog(&kw, "\"q1\""),
        index: Some(1),
        text: None,
        answers: None,
    };
    let sock = h.paths.orch_sock();
    let call = std::thread::spawn(move || {
        TestClient::connect(&sock).send(Principal::Agent { session: sa }, cmd)
    });
    wait_until(Duration::from_secs(5), "Down in the Codex pane", || {
        typed()[before..].windows(3).any(|w| w == b"\x1b[B")
    });
    assert!(!entered(&typed()[before..]), "no Enter before the cursor is seen on Green");
    h.control(ws, at(2, &question));
    wait_until(Duration::from_secs(5), "Enter on Green", || entered(&typed()[before..]));
    std::thread::sleep(Duration::from_millis(1200));
    assert!(!call.is_finished(), "the receipt waits for the request to resolve, not a timer");
    assert!(asking(&session(&mut c, ws).state), "still needs you until Codex resolves it");

    // ---- Codex resolves the request: the stop ends, the receipt says so ----
    h.control(
        ws,
        json!({"state":{"state":"running"},"turn_id":"ask-turn","hold":true,"ack":false,
               "screen":"• Working (1s • esc to interrupt)\r\n\r\n› \x1b[2mAsk Codex to do anything\x1b[0m\r\n",
               "cursor":[2,2]}),
    );
    match call.join().unwrap() {
        Response::AgentAnswered { key, outcome, reason, answer, .. } => {
            assert_eq!((key.as_str(), outcome.as_str()), (kw.as_str(), "answered"));
            assert_eq!((reason, answer.as_str()), (None, "Green"));
        }
        other => panic!("answer_agent: {other:?}"),
    }
    c.await_state(ws, "working on the answer", |s| *s == SessionState::Running);
    let feed = std::fs::read_to_string(h.paths.state_dir.join("activity.jsonl")).unwrap();
    assert!(
        feed.lines().any(|l| l.contains("\"cmd\":\"answer_agent\"")
            && l.contains("\"answer\":\"Green\"")
            && l.contains("\"outcome\":\"answered\"")),
        "{feed}"
    );

    // ---- a secret question stays the pane's -------------------------------
    let secret = json!({"id":"\"q2\"","kind":"question","questions":[{
        "question":"Paste the token","header":"Token","secret":true,"options":[]
    }]});
    h.control(
        ws,
        json!({"state":{"state":"requires_action","reason":"secret"},"turn_id":"ask-turn",
               "hold":true,"ack":false,"request":secret,
               "screen":"  Paste the token\r\n  › \r\n","cursor":null}),
    );
    c.await_state(ws, "a secret", |s| {
        *s == SessionState::RequiresAction { reason: mesimon_core::board::Reason::Secret }
    });
    let needs = read(&mut c, sa, &kw).needs_you.expect("the stop");
    assert_eq!((needs.reason.as_str(), needs.request, needs.answerable), ("secret", None, None));
    assert!(needs.questions.is_empty(), "a secret's words never leave the pane");
    let view = read(&mut c, sa, &kw);
    let request = c.dialog(&kw, "\"q2\"");
    match c.send(
        Principal::Agent { session: sa },
        Command::AgentAnswerTicket {
            key: kw.clone(),
            seen: view.seen,
            request,
            index: Some(0),
            text: None,
            answers: None,
        },
    ) {
        Response::Err { message } => assert!(message.contains("secret"), "{message}"),
        other => panic!("a secret answered: {other:?}"),
    }

    // ---- an approval is a person's: the crown is refused in words --------
    let approval = json!({"id":"\"a1\"","kind":"approval","what":"command",
        "command":"printf MESIMON > out.txt","cwd":"/work","reason":"May I?",
        "decisions":["accept","decline"]});
    h.control(
        ws,
        json!({"state":{"state":"requires_action","reason":"permission"},"turn_id":"ask-turn",
               "hold":true,"ack":false,"request":approval,
               "screen":"  Would you like to run the following command?\r\n\r\n› 1. Yes, proceed (y)\r\n  \
                         2. No, and tell Codex what to do differently (esc)\r\n\r\n  Press enter to \
                         confirm or esc to cancel\r\n","cursor":null}),
    );
    c.await_state(ws, "a permission", |s| {
        *s == SessionState::RequiresAction { reason: mesimon_core::board::Reason::Permission }
    });
    let needs = read(&mut c, sa, &kw).needs_you.expect("the stop");
    assert_eq!(needs.reason, "permission");
    assert!(needs.questions.is_empty());
    let asks = needs.permission.expect("what it asks");
    assert_eq!(asks.command.as_deref(), Some("printf MESIMON > out.txt"));
    assert_eq!(asks.summary.as_deref(), Some("May I?"));
    let permission = needs.request.expect("the crown may refuse it");
    let view = read(&mut c, sa, &kw);
    let request = c.dialog(&kw, "\"a1\"");
    match c.send(
        Principal::Agent { session: sa },
        Command::AgentAnswerTicket {
            key: kw.clone(),
            seen: view.seen.clone(),
            request,
            index: Some(0),
            text: None,
            answers: None,
        },
    ) {
        Response::Err { message } => {
            assert!(
                message.contains("permission") && message.contains("never the crown"),
                "{message}"
            )
        }
        other => panic!("a permission answered by the crown: {other:?}"),
    }

    // ---- and refuses it (T-2083): one Escape, then its words -------------
    let before = typed().len();
    let words = "Print it instead of writing the file.";
    let cmd = Command::AgentDenyPermission {
        key: kw.clone(),
        seen: view.seen,
        request: permission,
        text: words.into(),
    };
    let sock = h.paths.orch_sock();
    let call = std::thread::spawn(move || {
        TestClient::connect(&sock).send(Principal::Agent { session: sa }, cmd)
    });
    wait_until(Duration::from_secs(10), "the Escape in the pane", || typed().len() > before);
    assert_eq!(&typed()[before..], b"\x1b", "one Escape and nothing else at the prompt");
    // Codex 0.177.3 ends the turn there, its box empty.
    h.control(
        ws,
        json!({"state":{"state":"idle","stop_reason":"interrupted"},"turn_id":"ask-turn",
               "hold":false,"screen":"Synthetic provider fixture\r\n› ","cursor":[2,1]}),
    );
    let reply = call.join().unwrap();
    assert!(
        matches!(&reply, Response::AgentPermissionDenied { outcome, reason: None, .. }
            if outcome == "redirected"),
        "{reply:?}"
    );
    let after = String::from_utf8_lossy(&typed()[before..]).into_owned();
    assert_eq!(after.matches(words).count(), 1, "{after:?}");
    assert!(after.ends_with('\n') && after.matches('\n').count() == 1, "its one Enter: {after:?}");
    c.await_state(ws, "going on with the words", |s| *s == SessionState::Running);
}

fn plans(h: &Fixture, id: uuid::Uuid) -> u32 {
    std::fs::read_to_string(h.owner.dir.join(format!("{id}.plans")))
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(0)
}

fn input(h: &Fixture, id: uuid::Uuid) -> String {
    std::fs::read_to_string(h.owner.dir.join(format!("{id}.input"))).unwrap_or_default()
}

fn initial(h: &Fixture, value: Value) {
    std::fs::write(h.owner.dir.join("initial-screen.json"), value.to_string()).unwrap();
}

fn plan_ask(c: &mut TestClient, ticket: ulid::Ulid, text: &str, queued: bool) -> Response {
    c.request(Command::PromptSession {
        ticket,
        text: text.into(),
        queued,
        immediately: false,
        accept_plan: false,
        plan: true,
        tier: None,
        recipient: None,
        resend: false,
        uploads: Vec::new(),
    })
}

fn planned_start(c: &mut TestClient, ticket: ulid::Ulid) -> uuid::Uuid {
    match c.request(Command::SpawnSession {
        ticket,
        kind: SessionKind::Codex,
        submit_prompt: true,
        plan: true,
    }) {
        Response::Spawned { id, .. } => id,
        response => panic!("planned start: {response:?}"),
    }
}

/// T-847: Codex has no launch flag for plan mode, so a planned start types
/// `/plan` into the composer ahead of the title, and the title and the
/// brief wait until the thread is seen planning. A `/plan` that did not take
/// is pressed again; the one that does lets the words go, once.
#[test]
fn a_planned_codex_start_types_plan_first_and_its_words_wait_for_the_mode() {
    let Some(h) = Fixture::boot("providerplan") else { return };
    initial(&h, json!({"plan_ack": false}));
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let t = ticket(&mut c, "planned start", None);
    let id = planned_start(&mut c, t);
    assert!(session(&mut c, id).codex_plan_owed);
    wait_until(Duration::from_secs(15), "the /plan line", || plans(&h, id) >= 1);
    std::thread::sleep(Duration::from_millis(1500));
    assert!(!input(&h, id).contains("planned start"), "the words wait: {:?}", input(&h, id));
    assert_eq!(submits(&h, id), 0);
    let rec = session(&mut c, id);
    assert!(rec.codex_plan_owed && rec.pending_submit && rec.pending_prefill, "{rec:?}");
    // A delayed thread/settings/updated confirms the original command.
    // The board must never retype it into a newly empty editor.
    h.control(id, json!({"mode":"plan"}));
    c.await_state(id, "the planned turn", |s| *s == SessionState::Running);
    let typed = input(&h, id);
    let (plan_at, title_at) = (typed.rfind("/plan").unwrap(), typed.find("planned start").unwrap());
    assert!(plan_at < title_at, "{typed:?}");
    assert_eq!(plans(&h, id), 1, "no second /plan after the box emptied");
    assert_eq!(submits(&h, id), 1);
    assert_eq!(typed.matches("planned start").count(), 1, "{typed:?}");
    assert!(!session(&mut c, id).codex_plan_owed);
    assert_eq!(fed(&h, "codex_plan_mode", t), 1);
}

/// T-847: a live Codex pane takes plan mode where it stands — `/plan`, then
/// the words, no relaunch — and only between turns: sent now mid-turn the
/// ask is refused as a claude's is, queued it waits for the idle. The
/// footer's `Plan mode` is witness enough where the snapshot says nothing.
#[test]
fn a_codex_pane_asked_in_plan_mode_waits_its_idle_and_types_plan_without_a_relaunch() {
    let Some(h) = Fixture::boot("providerplanpane") else { return };
    initial(&h, json!({"mode_on_snapshot": false, "plan_footer": true}));
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let t = ticket(&mut c, "pane plan", None);
    let id = c.spawn_claude(t);
    h.codex_ready(&mut c, id);
    h.control(id, json!({"state":{"state":"running"},"turn_id":"synthetic-busy"}));
    c.await_state(id, "a turn running", |s| *s == SessionState::Running);
    match plan_ask(&mut c, t, "plan the fix", false) {
        Response::Err { message } => assert!(message.contains("mid-turn"), "{message}"),
        response => panic!("plan mode mid-turn: {response:?}"),
    }
    assert!(matches!(plan_ask(&mut c, t, "plan the fix", true), Response::Queued { .. }));
    std::thread::sleep(Duration::from_millis(800));
    assert_eq!(plans(&h, id), 0, "nothing typed into a running turn");
    h.control(
        id,
        json!({"state":{"state":"idle","stop_reason":"end_turn"},"turn_id":"synthetic-busy"}),
    );
    wait_until(Duration::from_secs(20), "the planned ask lands", || submits(&h, id) >= 1);
    let typed = input(&h, id);
    assert!(typed.find("/plan").unwrap() < typed.find("plan the fix").unwrap(), "{typed:?}");
    assert_eq!(plans(&h, id), 1);
    let launches = std::fs::read_to_string(h.owner.dir.join("runtime-launches.jsonl")).unwrap();
    assert_eq!(launches.lines().count(), 1, "the pane was not relaunched");
    assert!(!session(&mut c, id).codex_plan_owed);
}

/// T-847: a parked Codex seat asked in plan mode wakes and types `/plan`
/// before the words, as a start does.
#[test]
fn a_parked_codex_seat_wakes_into_plan_mode_before_its_words() {
    let Some(h) = Fixture::boot("providerplanwake") else { return };
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let t = ticket(&mut c, "wake plan", None);
    let id = c.spawn_claude(t);
    h.codex_ready(&mut c, id);
    assert!(matches!(c.request(Command::SleepSession { id }), Response::Ok));
    wait_until(Duration::from_secs(10), "the stop confirmed", || {
        let rec = session(&mut c, id);
        rec.state == SessionState::Sleeping && !rec.codex_stopping
    });
    assert_eq!(plans(&h, id), 0);
    assert!(matches!(plan_ask(&mut c, t, "plan after the wake", false), Response::Spawned { .. }));
    wait_until(Duration::from_secs(20), "the planned wake's turn", || submits(&h, id) >= 1);
    let typed = input(&h, id);
    assert!(typed.find("/plan").unwrap() < typed.find("plan after the wake").unwrap(), "{typed:?}");
    assert_eq!(plans(&h, id), 1);
    let launches = std::fs::read_to_string(h.owner.dir.join("runtime-launches.jsonl")).unwrap();
    assert_eq!(launches.lines().count(), 2, "one start and one wake");
}

/// T-847: a `/plan` never seen to take is given up on: the words go
/// into the box unsubmitted for the person, never into a default-mode turn
/// that would do the work it was asked to plan, and the seat holds nothing.
#[test]
fn a_codex_plan_mode_never_seen_leaves_the_words_unsubmitted() {
    let Some(h) = Fixture::boot("providerplannever") else { return };
    initial(&h, json!({"plan_ack": false}));
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let t = ticket(&mut c, "never plans", None);
    let id = planned_start(&mut c, t);
    wait_until(Duration::from_secs(30), "the words in the box", || {
        input(&h, id).contains("never plans")
    });
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(plans(&h, id), 1, "no second /plan after the box emptied");
    assert_eq!(submits(&h, id), 0, "no Enter under the words");
    let rec = session(&mut c, id);
    assert!(!rec.codex_plan_owed && !rec.pending_submit && !rec.pending_prefill, "{rec:?}");
    assert_eq!(fed(&h, "codex_plan_unconfirmed", t), 1);
    assert!(c.board().live_agent(t).is_some_and(|s| !mesimon_core::quiet::is_working(s)));
}

/// The October idle composer held a placeholder with its caret at column two.
/// Drive the MCP raise, local clarification, tmux bytes and native turn receipt.
#[test]
fn phase2_codex_clarification_reaches_the_original_idle_thread_once() {
    let Some(h) = Fixture::boot("codexhand") else { return };
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let t = ticket(&mut c, "Prepare the order", None);
    let Response::Spawned { id, .. } = c.request(Command::SpawnSession {
        ticket: t,
        kind: SessionKind::Codex,
        submit_prompt: true,
        plan: false,
    }) else {
        panic!("spawn")
    };
    c.await_state(id, "original task started", |s| *s == SessionState::Running);
    h.control(id,json!({"state":{"state":"idle","stop_reason":"end_turn"},"screen":"Original conversation\r\n› \x1b[2mAsk Codex to do anything\x1b[0m","cursor":[2,1]}));
    c.await_state(id, "original thread idle", |s| matches!(s, SessionState::Idle { .. }));
    let original = session(&mut c, id).codex_thread_id.unwrap();
    let mut shim = Shim::ready(&h.paths.orch_sock(), id);
    let raised=shim.call_ok("raise_hand",json!({"reason":"Which stock?","ask":{"kind":"question","why":"The total depends on the paper."},"operation":uuid::Uuid::new_v4()}));
    let words = "What does each paper cost?";
    let command = serde_json::from_value(
        json!({"cmd":"send_hand_answers","ticket":t,"operation":uuid::Uuid::new_v4(),
        "answers":[{"id":raised["id"],"kind":"clarify","revision":1,"text":words}]}),
    )
    .unwrap();
    assert!(matches!(c.request(command), Response::HandReceipt { .. }));
    let input = h.owner.dir.join(format!("{id}.input"));
    wait_until(Duration::from_secs(15), "literal reached the original composer", || {
        std::fs::read_to_string(&input).unwrap_or_default().contains(words)
    });
    // Paint the complete submitted message before delayed Enter.
    let tail = "Update this ask or withdraw it if resolved.";
    let hand = raised["id"].as_str().unwrap();
    let sent = format!(
        "question hand {hand} · revision 2\n> Which stock?\n\nThe person asks:\n{words}\n\n{tail}"
    );
    let painted = sent.replace('\n', "\r\n  ");
    h.control(
        id,
        json!({"screen":format!("Original conversation\r\n› {painted}"),
               "cursor":[tail.len()+2,7]}),
    );
    wait_until(Duration::from_secs(15), "original native turn received the follow-up", || {
        c.board().ticket(t).unwrap().open_hands.iter().any(|h| h.status == "waiting")
    });
    assert_eq!(session(&mut c, id).codex_thread_id.as_ref(), Some(&original));
    let typed = std::fs::read_to_string(&input).unwrap();
    assert_eq!(typed.matches(words).count(), 1);
    assert_eq!(typed.replace('\r', "\n").matches(&sent).count(), 1, "{typed:?}");
    assert_eq!(typed.matches("> Which stock?").count(), 1, "{typed:?}");
    assert_eq!(
        typed.matches("Update this ask or withdraw it if resolved.").count(),
        1,
        "{typed:?}"
    );
}

/// Hold the actual bound worker's receipt. The daemon, Git refs, crown
/// commands and input mailbox all remain live while the second caller acts.
#[test]
fn bound_merge_notice_and_direct_input_keep_their_own_receipts() {
    for (ask, notice_first) in [(true, false), (true, true), (false, false), (false, true)] {
        bound_merge_order(ask, notice_first);
    }
}

fn merge_ready_worker(
    h: &Fixture,
    idle: Value,
) -> (TestClient, uuid::Uuid, ulid::Ulid, uuid::Uuid) {
    let mut c = h.client();
    select(&mut c, AgentProvider::Codex);
    let desk = ticket(&mut c, "coordinator", None);
    let crown = c.spawn_claude(desk);
    h.codex_ready(&mut c, crown);
    assert!(matches!(c.request(Command::CrownTicket { id: desk }), Response::Ok));
    h.control(crown, json!({"state":{"state":"running"},"turn_id":"crown-active"}));
    c.await_state(crown, "crown in turn", |s| *s == SessionState::Running);
    let worker = ticket(&mut c, "worker", None);
    assert!(matches!(c.crown_start(crown, "T-2", "worktree"), Response::AgentStarted { .. }));
    wait_until(Duration::from_secs(15), "worker seated", || c.board().live_agent(worker).is_some());
    let id = c.board().live_agent(worker).unwrap().id;
    h.codex_ready(&mut c, id);
    wait_until(Duration::from_secs(12), "launch brief submitted", || submits(h, id) == 1);
    h.control(id, json!({"state":{"state":"running"},"turn_id":"initial"}));
    c.await_state(id, "brief started", |s| *s == SessionState::Running);
    h.control(id, idle);
    c.await_state(id, "worker idle", |s| {
        matches!(s, SessionState::Idle { stop_reason: StopReason::EndTurn })
    });
    assert!(matches!(
        c.request(Command::SetAgentPrompt {
            which: mesimon_core::prompts::AgentPrompt::Merged,
            text: Some("M receipt".into())
        }),
        Response::Ok
    ));
    let cwd = PathBuf::from(session(&mut c, id).cwd);
    commit(&cwd, "delivered.txt");
    wait_until(Duration::from_secs(15), "ahead", || {
        c.agent_read(crown, "T-2").unwrap().merge_state.as_deref() == Some("ahead")
    });
    (c, crown, worker, id)
}

#[test]
fn bound_notice_releases_when_the_person_submits_their_draft() {
    personal_turn_ahead_of_notice(true);
}

#[test]
fn native_notice_releases_when_the_person_submits_their_draft() {
    personal_turn_ahead_of_notice(false);
}

fn personal_turn_ahead_of_notice(bound: bool) {
    let Some(h) =
        Fixture::boot_configured("codex-notice-draft", false, &[("MESIMON_WT_REFRESH_TICKS", "2")])
    else {
        return;
    };
    let idle = json!({"state":{"state":"idle","stop_reason":"end_turn"},
        "bound_input":bound,"consume_rpc":bound,"screen":"Codex\r\n› check status","cursor":[14,1]});
    let (mut c, crown, worker, id) = merge_ready_worker(&h, idle);
    let seen = c.agent_read(crown, "T-2").unwrap().seen;
    let r = c.send(
        Principal::Agent { session: crown },
        Command::AgentMergeTicket { key: "T-2".into(), seen },
    );
    assert!(matches!(r,Response::AgentMerged {ref notice,..} if notice=="sent"), "{r:?}");
    assert!(session(&mut c, id).pending_submit);
    let rpc = || std::fs::read_to_string(h.owner.dir.join(format!("{id}.rpc"))).unwrap_or_default();
    assert!(!input(&h, id).contains("M receipt") && rpc().is_empty());
    h.control(
        id,
        json!({"state":{"state":"running"},"turn_id":"personal",
        "bound_input":bound,"consume_rpc":bound,"screen":"Codex\r\n› ","cursor":[2,1]}),
    );
    c.await_state(id, "personal draft started its own turn", |s| *s == SessionState::Running);
    h.control(
        id,
        json!({"state":{"state":"idle","stop_reason":"end_turn"},"turn_id":"personal",
        "bound_input":bound,"consume_rpc":bound}),
    );
    c.await_state(id, "personal turn finished", |s| matches!(s, SessionState::Idle { .. }));
    let r = c.prompt(worker, "next prompt");
    assert!(matches!(r, Response::Ok), "{r:?}");
    wait_until(Duration::from_secs(10), "next prompt reached its own input", || {
        if bound {
            rpc().contains("next prompt")
        } else {
            input(&h, id).contains("next prompt")
        }
    });
    assert!(!input(&h, id).contains("M receipt") && !rpc().contains("M receipt"));
    let feed = std::fs::read_to_string(h.paths.activity_log()).unwrap_or_default();
    assert!(!feed.contains("merge_notice_landed"));
}

fn bound_merge_order(ask: bool, notice_first: bool) {
    use mesimon_core::command::MergeOutcome;
    let Some(h) =
        Fixture::boot_configured("bound-merge-order", false, &[("MESIMON_WT_REFRESH_TICKS", "2")])
    else {
        return;
    };
    let hold = json!({"state":{"state":"idle","stop_reason":"end_turn"},
        "bound_input":true, "consume_rpc":true, "hold_receipt":true});
    let (mut c, crown, worker, id) = merge_ready_worker(&h, hold.clone());
    let base = git(&h.repo, &["rev-parse", "HEAD"]);
    let cwd = PathBuf::from(session(&mut c, id).cwd);
    let feed = h.paths.activity_log();
    let mark = std::fs::read_to_string(&feed).unwrap_or_default().len();
    let count = |name: &str| {
        std::fs::read_to_string(&feed)
            .unwrap_or_default()
            .get(mark..)
            .unwrap_or("")
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|v| v["cmd"] == name && v["ticket"] == worker.to_string())
            .count()
    };
    let words = if ask { "A receipt" } else { "P receipt" };
    let direct = |c: &mut TestClient| {
        if ask {
            c.crown_ask(crown, "T-2", words, Deliver::Now, None)
        } else {
            c.prompt(worker, words)
        }
    };
    let merge = |c: &mut TestClient| {
        if ask {
            let seen = c.agent_read(crown, "T-2").unwrap().seen;
            c.send(
                Principal::Agent { session: crown },
                Command::AgentMergeTicket { key: "T-2".into(), seen },
            )
        } else {
            c.request(Command::MergeTicket { id: worker })
        }
    };
    let send = |c: &mut TestClient, notice| {
        let r = if notice { merge(c) } else { direct(c) };
        let accepted = match &r {
            Response::AgentMerged { notice, .. } => notice == "sent",
            Response::Merge { outcome: MergeOutcome::Merged, notified, .. } => *notified,
            Response::AgentAsked { road, .. } => {
                *road == Some(mesimon_core::command::AskRoad::SentNow)
            }
            Response::Ok => true,
            _ => false,
        };
        assert!(accepted, "{r:?}");
    };
    let log = h.owner.dir.join(format!("{id}.rpc"));
    let rpc = || {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap()["action"].clone())
            .collect::<Vec<_>>()
    };
    send(&mut c, notice_first);
    wait_until(Duration::from_secs(10), "one native request with receipt held", || {
        rpc().len() == 1
    });
    let first = if notice_first { "M receipt" } else { words };
    assert_eq!(rpc()[0]["Start"]["text"], first);
    if notice_first {
        let r = direct(&mut c);
        assert!(
            matches!(&r,Response::Err {message} if message == mesimon_core::command::PROMPT_WAITING),
            "{r:?}"
        );
        assert!(c.agent_read(crown, "T-2").unwrap().asked.is_none());
    } else {
        let r = merge(&mut c);
        assert!(
            matches!(
                r,
                Response::Err { .. } | Response::Merge { outcome: MergeOutcome::Refused, .. }
            ),
            "{r:?}"
        );
        assert_eq!(git(&h.repo, &["rev-parse", "HEAD"]), base);
    }
    let landed = "merge_notice_landed";
    let accepted = if ask { "queued_ask_delivered" } else { "prompt_submitted" };
    assert_eq!((count(landed), count(accepted)), (0, 0));
    h.control(id, json!({"bound_input":true,"consume_rpc":true}));
    c.await_state(id, "first input opens a turn", |s| *s == SessionState::Running);
    wait_until(Duration::from_secs(8), "only first receipt", || {
        count(if notice_first { landed } else { accepted }) == 1
    });
    assert_eq!(count(if notice_first { accepted } else { landed }), 0);
    assert_eq!(rpc().len(), 1);
    if !notice_first {
        h.control(id, hold.clone());
        c.await_state(id, "worker eligible to merge", |s| matches!(s, SessionState::Idle { .. }));
    } else {
        // Keep the original turn running for the retry.
        h.control(id, json!({"bound_input":true,"consume_rpc":true,"hold_receipt":true}));
    }
    send(&mut c, !notice_first);
    wait_until(Duration::from_secs(10), "second request", || rpc().len() == 2);
    let method = if notice_first { "Steer" } else { "Start" };
    assert_eq!(rpc()[1][method]["text"], if notice_first { words } else { "M receipt" });
    h.control(id, json!({"bound_input":true,"consume_rpc":true,"hold_receipt":false}));
    wait_until(Duration::from_secs(8), "both receipts", || {
        count(landed) == 1 && count(accepted) == 1
    });
    assert_eq!(git(&h.repo, &["rev-parse", "HEAD"]), git(&cwd, &["rev-parse", "HEAD"]));
    assert_eq!(rpc().len(), 2);
}
