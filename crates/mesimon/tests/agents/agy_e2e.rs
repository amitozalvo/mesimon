//! T-1225, T-1232, T-1233: an agy session through the real daemon, with a
//! stand-in for agy that paints its box and its trust dialog, takes its
//! keys, runs the hooks and the title command the launch registered, and
//! dials the board's server as agy does. What agy itself does was measured
//! on 1.5.8 and 1.5.9 (STALE-MAP, T-1225, T-1232, T-1233).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common::*;

use std::path::{Path, PathBuf};
use std::process::{Command as Proc, Stdio};
use std::time::Duration;

use mesimon_core::board::{
    AgentProvider, AgyMode, Confidence, Reason, SessionKind, SessionRecord, SessionState,
    StopReason, UnknownReason, WorkspaceStrategy,
};
use mesimon_core::command::{Command, Deliver, PendingAction, Response};
use mesimon_core::mesophon::{
    self as api, Answer, DialogAnswer, LocalAction, PermissionDecision, QuestionAnswer, Reply,
};
use mesimon_core::Principal;
use mesimon_team::{
    control::{Auth, Channel, Registration, Wire},
    crypto::{DeviceKeys, ObjectId},
    invite::InviteCode,
    relay::RelayEndpoint,
    wire::Credential,
};

const FAKE_AGY: &str = include_str!("../common/fake_agy.py");
/// The id the stand-in mints at its first prompt.
const MINTED: &str = "11111111-2222-4333-8444-555555555555";

struct Bed {
    h: Harness,
    /// Supervised by `h`'s fixture, which stops it.
    _relay: Option<FakeRelay>,
}

impl Bed {
    /// The stand-in reads a trusted checkout from its own agy settings.
    fn boot(name: &str, trusted: bool) -> Option<Self> {
        let env = [
            ("MESIMON_SLEEP_MIN_AGE_MS", "0"),
            ("MESIMON_PANE_QUIET_MS", "600000"),
            ("MESIMON_NOTIFY", "off"),
            ("MESIMON_SOUND", "off"),
        ];
        let h = Harness::boot_staged(name, None, &env, |owner, repo| {
            init_repo(repo, "README.md", "agy fixture.\n");
            let fake = owner.dir.join("fake_agy.py");
            std::fs::write(&fake, FAKE_AGY).unwrap();
            std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o700))
                .unwrap();
            let home = owner.dir.join("agy-home");
            if trusted {
                std::fs::create_dir_all(&home).unwrap();
                let list = serde_json::json!({ "trustedWorkspaces": [repo.display().to_string()] });
                std::fs::write(home.join("settings.json"), list.to_string()).unwrap();
            }
            if name.starts_with("agy-stage-receipt-") {
                owner.set_env("MESIMON_RECORD_TRACE", owner.dir.join("agy-trace.jsonl"));
            }
            // Cases that wait the registry out: the board gives it 15 s (T-2140).
            if ["agy-stage-stalled", "agy-stage-resend", "agy-stalled-crown"].contains(&name)
                || name.starts_with("agy-stage-prompt-")
            {
                owner.set_env("MESIMON_REGISTRY_WAIT_MS", "1500");
            }
            owner.set_env("MESIMON_AGY_BIN", &fake);
            owner.set_env("MESIMON_AGY_HOME", &home);
        })?;
        Some(Self { h, _relay: None })
    }

    /// A daemon wired to `fake_relay.py` on loopback so a paired `TestPhone`
    /// speaks the sealed control channel end-to-end.
    fn boot_with_relay(name: &str) -> Option<(Self, u16)> {
        Self::boot_with_relay_env(name, &[])
    }

    fn boot_with_relay_env(name: &str, extra: &[(&str, &str)]) -> Option<(Self, u16)> {
        let env = [("MESIMON_SLEEP_MIN_AGE_MS", "0"), ("MESIMON_PANE_QUIET_MS", "600000")];
        let mut fake_relay = None;
        let mut http_port: u16 = 0;
        let h = Harness::boot_staged(name, None, &env, |owner, repo| {
            for &(key, value) in extra {
                owner.set_env(key, value);
            }
            init_repo(repo, "README.md", "agy fixture.\n");
            let fake = owner.dir.join("fake_agy.py");
            std::fs::write(&fake, FAKE_AGY).unwrap();
            std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o700))
                .unwrap();
            let home = owner.dir.join("agy-home");
            std::fs::create_dir_all(&home).unwrap();
            let list = serde_json::json!({ "trustedWorkspaces": [repo.display().to_string()] });
            std::fs::write(home.join("settings.json"), list.to_string()).unwrap();
            owner.set_env("MESIMON_AGY_BIN", &fake);
            owner.set_env("MESIMON_AGY_HOME", &home);

            let relay = FakeRelay::start(owner);
            http_port = relay.http_port;
            let endpoint = RelayEndpoint::parse(&relay.endpoint()).unwrap();
            let mut dev = mesimon_daemon::team::device::DeviceFile::fresh("Host".into(), endpoint);
            dev.credential = Some(Credential::generate());
            let dev_path = owner.dir.join("home/.local/state/mesimon/team/device.toml");
            dev.save(&dev_path).unwrap();
            fake_relay = Some(relay);
        })?;
        Some((Self { h, _relay: fake_relay }, http_port))
    }

    fn cue(&self, word: &str) {
        self.cue_with(word, "");
    }

    fn cue_with(&self, word: &str, body: &str) {
        let dir = self.h.dir.join("agy-cue");
        std::fs::create_dir_all(&dir).unwrap();
        let staged = self.h.dir.join(format!("{word}.tmp"));
        std::fs::write(&staged, body).unwrap();
        std::fs::rename(staged, dir.join(word)).unwrap();
    }

    fn cue_dialog(&self, spec: serde_json::Value) {
        let dir = self.h.dir.join("agy-cue");
        std::fs::create_dir_all(&dir).unwrap();
        let tmp = self.h.dir.join("dialog.json.tmp");
        std::fs::write(&tmp, spec.to_string()).unwrap();
        std::fs::rename(tmp, dir.join("dialog.json")).unwrap();
    }

    fn decisions(&self) -> Vec<serde_json::Value> {
        self.jsonl("agy-decisions.jsonl")
    }

    /// What the hooks printed, one `(event, stdout)` per handler that did.
    fn printed(&self) -> Vec<(String, String)> {
        self.jsonl::<serde_json::Value>("agy-stdout.jsonl")
            .into_iter()
            .map(|v| (v["event"].as_str().unwrap().into(), v["stdout"].as_str().unwrap().into()))
            .collect()
    }

    /// Every argv the stand-in was started with, in order.
    fn launches(&self) -> Vec<Vec<String>> {
        self.jsonl("agy-argv.jsonl")
    }

    /// Every prompt the stand-in ran, as `(how, text)`: a `turn` its box
    /// submitted, a `queued` one run after a turn's `Stop`, a `steer` its
    /// alt+m handed to a running turn.
    fn prompts(&self) -> Vec<(String, String)> {
        self.jsonl::<serde_json::Value>("agy-prompts.jsonl")
            .into_iter()
            .map(|v| (v["how"].as_str().unwrap().into(), v["text"].as_str().unwrap().into()))
            .collect()
    }

    fn jsonl<T: serde::de::DeserializeOwned>(&self, name: &str) -> Vec<T> {
        std::fs::read_to_string(self.h.dir.join(name))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn await_prompt(&self, n: usize, how: &str, text: &str) {
        wait_until(Duration::from_secs(15), &format!("prompt {n}: {how} {text:?}"), || {
            self.prompts().get(n).is_some_and(|(h, t)| h == how && t == text)
        });
    }

    /// What the stand-in's box holds.
    fn box_text(&self) -> String {
        std::fs::read_to_string(self.h.dir.join("agy-box.txt")).unwrap_or_default()
    }

    fn keys(&self, rec: &SessionRecord, keys: &[&str]) {
        tmux(&self.h.paths.tmux_sock())
            .args(["send-keys", "-t", &rec.sid16()])
            .args(keys)
            .output()
            .unwrap();
    }

    fn screen(&self, rec: &SessionRecord) -> String {
        let out = tmux(&self.h.paths.tmux_sock())
            .args(["capture-pane", "-p", "-t", &rec.sid16()])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    }
}

fn ticket(c: &mut TestClient, title: &str) -> ulid::Ulid {
    match c.request(Command::CreateTicket {
        column: "TODO".into(),
        title: title.into(),
        workspace: Some(WorkspaceStrategy::SharedCheckout),
        tier: None,
    }) {
        Response::Created { id, .. } => id,
        response => panic!("create ticket: {response:?}"),
    }
}

fn start(c: &mut TestClient, ticket: ulid::Ulid, submit_prompt: bool) -> Response {
    c.request(Command::SpawnSession { ticket, kind: SessionKind::Agy, submit_prompt, plan: false })
}

fn pair<'a>(argv: &'a [String], flag: &str) -> Vec<&'a str> {
    argv.windows(2).filter(|w| w[0] == flag).map(|w| w[1].as_str()).collect()
}

fn agy_board(c: &mut TestClient) {
    assert!(matches!(
        c.request(Command::SetAgentProvider { provider: AgentProvider::Agy }),
        Response::Ok
    ));
    assert_eq!(c.board().agent_provider, AgentProvider::Agy);
}

/// A child's Stop reaches the parent's hook socket. The parent can also
/// finish its own invocation while the title still lists a running child.
#[test]
fn agy_keeps_the_ticket_in_progress_until_the_whole_seat_finishes() {
    let Some(bed) = Bed::boot("agy-subagents", true) else { return };
    let mut c = bed.h.client("agy-subagents");
    agy_board(&mut c);
    let t = ticket(&mut c, "Inspect the project");
    let Response::Spawned { id, .. } = start(&mut c, t, true) else { panic!("spawn agy") };
    c.await_state(id, "lead working", |s| *s == SessionState::Running);
    let report = |event, payload: serde_json::Value| {
        hook_send(&bed.h.paths.hook_sock(), &id.to_string(), event, &payload.to_string());
    };
    let title = |status| {
        serde_json::json!({
            "conversation_id": MINTED, "agent_state": "idle", "subagents": [{"status": status}]
        })
    };
    report("AgyTitle", title("running"));
    report("AgyStop", serde_json::json!({"conversationId":"abc123", "fullyIdle": true}));
    report("AgyStop", serde_json::json!({"conversationId": MINTED, "fullyIdle": true}));
    // Give the background park its settle and a daemon tick: the ticket stays
    // in IN PROGRESS while the idle composer takes words.
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(c.record(id).state, SessionState::Idle { stop_reason: StopReason::Background });
    assert_eq!(c.board().ticket(t).unwrap().column, "IN PROGRESS");
    report("AgyTitle", title("completed"));
    wait_until(Duration::from_secs(10), "the finished ticket reaches REVIEW", || {
        c.board().ticket(t).unwrap().column == "REVIEW"
    });
    assert_eq!(c.record(id).state, SessionState::Idle { stop_reason: StopReason::EndTurn });
}

#[test]
fn an_agy_quota_stop_needs_you_and_wakes_the_crown() {
    let Some(bed) = Bed::boot("agy-quota-stop", true) else { return };
    let h = &bed.h;
    let mut c = h.client("agy-quota-stop");
    agy_board(&mut c);
    assert!(matches!(c.request(Command::SetMcpTools { on: true }), Response::Ok));
    assert!(matches!(c.request(Command::SetCrownBudget { budget: 2 }), Response::Ok));
    let crown = ticket(&mut c, "Coordinate");
    assert!(matches!(c.request(Command::CrownTicket { id: crown }), Response::Ok));
    let Response::Spawned { id: crown_session, .. } = start(&mut c, crown, true) else {
        panic!("spawn agy crown")
    };
    bed.await_prompt(0, "turn", "Coordinate");
    bed.cue("stop");
    c.await_state(crown_session, "crown idle", |s| matches!(s, SessionState::Idle { .. }));

    let worker = ticket(&mut c, "Build the parser");
    let key = c.key_of(worker);
    assert!(matches!(
        c.crown_start(crown_session, &key, "shared_checkout"),
        Response::AgentStarted { session_started: true, .. }
    ));
    let ws = c.board().live_agent(worker).unwrap().id;
    bed.await_prompt(1, "turn", "Build the parser");
    c.await_state(ws, "worker running", |s| *s == SessionState::Running);

    let error = "generating and executing: transport error (ResourceExhausted, HTTP 429): \
                 Individual quota reached. Please upgrade your subscription to increase your \
                 limits. Resets in \u{7}7m33s.: RESOURCE_EXHAUSTED (code 429)";
    let body = serde_json::json!({
        "conversationId": MINTED,
        "terminationReason": "ERROR",
        "error": error,
    });
    let hook_sock = h.paths.hook_sock();
    let session = ws.to_string();
    hook_send(&hook_sock, &session, "AgyStop", &body.to_string());
    let quota = SessionState::RequiresAction { reason: Reason::QuotaResume };
    c.await_state(ws, "worker on quota", |s| *s == quota);
    let detail = c.record(ws).detail.expect("board detail");
    assert!(detail.contains("Resets in 7m33s."), "{detail}");
    assert!(!detail.contains('\u{7}'), "{detail}");

    let sentence = format!("{key} \"Build the parser\" hit a usage limit");
    wait_until(Duration::from_secs(10), "the crown receives the quota wake", || {
        bed.prompts().get(2).is_some_and(|(_, text)| text.contains(&sentence))
            && feed_count(h, "crown_wake_delivered", crown) == 1
    });
    let needs = c.agent_read(crown_session, &key).unwrap().needs_you.expect("quota stop");
    assert_eq!(needs.reason, "quota");
    assert_eq!(needs.detail.as_deref(), Some(detail.as_str()));
}

/// T-1639: an agy turn that ends on an error wakes the crown that started
/// it, as a Claude turn's does (T-936). T-1543's `dial tcp` failure woke
/// nobody.
#[test]
fn an_agy_error_stop_wakes_the_crown() {
    let Some(bed) = Bed::boot("agy-error-stop", true) else { return };
    let h = &bed.h;
    let mut c = h.client("agy-error-stop");
    agy_board(&mut c);
    assert!(matches!(c.request(Command::SetMcpTools { on: true }), Response::Ok));
    assert!(matches!(c.request(Command::SetCrownBudget { budget: 2 }), Response::Ok));
    let crown = ticket(&mut c, "Coordinate");
    assert!(matches!(c.request(Command::CrownTicket { id: crown }), Response::Ok));
    let Response::Spawned { id: crown_session, .. } = start(&mut c, crown, true) else {
        panic!("spawn agy crown")
    };
    bed.await_prompt(0, "turn", "Coordinate");
    bed.cue("stop");
    c.await_state(crown_session, "crown idle", |s| matches!(s, SessionState::Idle { .. }));

    let worker = ticket(&mut c, "Build the parser");
    let key = c.key_of(worker);
    assert!(matches!(
        c.crown_start(crown_session, &key, "shared_checkout"),
        Response::AgentStarted { session_started: true, .. }
    ));
    let ws = c.board().live_agent(worker).unwrap().id;
    bed.await_prompt(1, "turn", "Build the parser");
    c.await_state(ws, "worker running", |s| *s == SessionState::Running);

    let body = serde_json::json!({
        "conversationId": MINTED,
        "terminationReason": "ERROR",
        "error": "dial tcp: lookup generativelanguage.googleapis.com: no such host",
    });
    let hook_sock = h.paths.hook_sock();
    hook_send(&hook_sock, &ws.to_string(), "AgyStop", &body.to_string());
    c.await_state(ws, "worker failed", |s| matches!(s, SessionState::Failed { .. }));

    let sentence = format!("{key} \"Build the parser\" ended its turn on an error");
    wait_until(Duration::from_secs(10), "the crown receives the failure wake", || {
        bed.prompts().get(2).is_some_and(|(_, text)| text.contains(&sentence))
            && feed_count(h, "crown_wake_delivered", crown) == 1
    });
}

#[test]
fn agy_plan_redraws_are_quiet_but_an_unseen_active_plan_wakes_the_crown() {
    let Some(bed) = Bed::boot("agy-plan-redraw", true) else { return };
    let h = &bed.h;
    let mut c = h.client("agy-plan-redraw");
    agy_board(&mut c);
    assert!(matches!(c.request(Command::SetMcpTools { on: true }), Response::Ok));
    assert!(matches!(c.request(Command::SetCrownBudget { budget: 2 }), Response::Ok));
    let crown = ticket(&mut c, "Coordinate");
    assert!(matches!(c.request(Command::CrownTicket { id: crown }), Response::Ok));
    let Response::Spawned { id: crown_session, .. } = start(&mut c, crown, true) else {
        panic!("spawn agy crown")
    };
    bed.await_prompt(0, "turn", "Coordinate");
    bed.cue("stop");
    c.await_state(crown_session, "crown idle", |s| matches!(s, SessionState::Idle { .. }));

    let worker = ticket(&mut c, "Propose a parser");
    let key = c.key_of(worker);
    assert!(matches!(
        c.crown_start(crown_session, &key, "shared_checkout"),
        Response::AgentStarted { session_started: true, .. }
    ));
    let id = c.board().live_agent(worker).unwrap().id;
    bed.await_prompt(1, "turn", "Propose a parser");
    c.await_state(id, "worker running", |s| *s == SessionState::Running);
    let session = id.to_string();
    let hook = |event: &str, body: serde_json::Value| {
        hook_send(&h.paths.hook_sock(), &session, event, &body.to_string());
    };
    let review = || {
        hook(
            "AgyTitle",
            serde_json::json!({
                "conversation_id": MINTED, "agent_state": "reviewing", "artifact_count": 2
            }),
        );
    };
    let begin = || {
        hook(
            "AgyPreInvocation",
            serde_json::json!({
                "conversationId": MINTED, "invocationNum": 0
            }),
        );
    };
    let worker_id = worker.to_string();
    let wakes = || {
        h.feed()
            .lines()
            .filter(|line| {
                line.contains("\"kind\":\"crown_wake\"")
                    && line.contains("\"cause\":\"planned\"")
                    && line.contains(&worker_id)
            })
            .count()
    };
    let plan = SessionState::RequiresAction { reason: Reason::Plan };
    review();
    c.await_state(id, "first plan", |s| *s == plan);
    wait_until(Duration::from_secs(10), "the first plan reaches the crown", || {
        feed_count(h, "crown_wake_delivered", crown) == 1
    });
    assert_eq!(wakes(), 1);

    // Load an older daemon's record after its 15-minute NoSignal demotion.
    h.restart_after(|| {
        let file = h.paths.sessions_file();
        let mut saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        let worker = saved["sessions"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|rec| rec["id"] == session)
            .unwrap();
        worker["state"] = serde_json::json!({"state": "unknown", "reason": "no_signal"});
        worker["confidence"] = serde_json::json!("stale");
        std::fs::write(file, saved.to_string()).unwrap();
    });
    c = h.client("agy-plan-redraw-restored");
    review();
    wait_until(Duration::from_secs(5), "redraw affirms the restored plan", || {
        let seat = c.record(id);
        seat.state == plan && seat.confidence == Confidence::High
    });
    assert_eq!(wakes(), 1);

    // This next plan was reached in the restart gap, after a real invocation.
    begin();
    c.await_state(id, "new invocation", |s| *s == SessionState::Running);
    h.restart();
    c = h.client("agy-plan-unseen");
    assert_eq!(
        c.record(id).state,
        SessionState::Unknown { reason: UnknownReason::DaemonRestarted }
    );
    review();
    c.await_state(id, "unseen plan", |s| *s == plan);
    wait_until(Duration::from_secs(5), "the unseen plan is owed to the crown", || wakes() == 2);

    begin();
    c.await_state(id, "next invocation", |s| *s == SessionState::Running);
    assert!(matches!(
        c.request(Command::MoveTicket { id: worker, column: "DONE".into(), before: None }),
        Response::Ok
    ));
    h.restart();
    c = h.client("agy-plan-done");
    review();
    c.await_state(id, "the done card shows its plan", |s| *s == plan);
    assert_eq!(wakes(), 2);
    assert!(matches!(c.request(Command::ReclaimAll), Response::Reclaimed { slept: 0, skipped: 0 }));
    assert!(matches!(
        c.request(Command::SnoozeTicket {
            id: worker,
            until: mesimon_core::clock::now_ms() / 1000 + 60,
            needs_you: false,
        }),
        Response::Err { .. }
    ));
    assert!(matches!(c.crown_sleep(crown_session, &key), Response::AgentTicketUpdated { .. }));
    let parked = c.record(id);
    assert_eq!(parked.state, SessionState::Sleeping);
    assert_eq!(parked.agy_conversation_id.as_deref(), Some(MINTED));
    assert_eq!(parked.agy_review_count, 0);
    assert!(parked.detail.is_none());
}

#[test]
fn agy_takes_prompts_over_timers_and_refuses_to_type_into_open_menus() {
    let Some(bed) = Bed::boot("agy-timers-menus", true) else { return };
    let mut c = bed.h.client("agy-timers-menus");
    agy_board(&mut c);
    let t = ticket(&mut c, "Schedule a check");
    let Response::Spawned { id, .. } = start(&mut c, t, true) else { panic!("spawn agy") };
    bed.await_prompt(0, "turn", "Schedule a check");
    c.await_state(id, "lead working", |s| *s == SessionState::Running);

    // Queue an ask while the lead turn is running, then finish the lead turn
    // with a live timer (`fullyIdle: false` + `ActiveItemsModel` row): the
    // `Idle{Background}` park drains the queued ask immediately while keeping
    // the ticket in IN PROGRESS.
    assert!(matches!(
        c.request(Command::PromptSession {
            recipient: None,
            ticket: t,
            text: "queued follow-up over timer".into(),
            queued: true,
            immediately: false,
            accept_plan: false,
            plan: false,
            tier: None,
            resend: false,
            uploads: Vec::new(),
        }),
        Response::Queued { .. }
    ));
    bed.cue("timer-stop");
    bed.await_prompt(1, "turn", "queued follow-up over timer");
    assert_eq!(c.board().ticket(t).unwrap().column, "IN PROGRESS");
    c.await_state(id, "working on queued follow-up", |s| *s == SessionState::Running);

    // Park on a running timer with nothing queued: the session rests at
    // `Idle{Background}` in IN PROGRESS, and a direct prompt sends a normal
    // Enter (never alt+m).
    bed.cue("timer-stop");
    c.await_state(id, "parked on timer", |s| {
        *s == SessionState::Idle { stop_reason: StopReason::Background }
    });
    let parked = c.record(id);
    assert_eq!(parked.tasks_running, Some(1));
    bed.h.restart();
    c = bed.h.client("agy-timers-menus-restarted");
    hook_send(
        &bed.h.paths.hook_sock(),
        &id.to_string(),
        "AgyTitle",
        &serde_json::json!({"conversation_id": MINTED, "agent_state": "idle", "task_count": 1})
            .to_string(),
    );
    wait_until_says(
        Duration::from_secs(5),
        "the title restores the timer count after restart",
        || c.record(id),
        |rec| rec.state == parked.state && rec.tasks_running == Some(1),
    );
    assert_eq!(c.record(id).tasks_since, parked.tasks_since);
    assert_eq!(c.board().ticket(t).unwrap().column, "IN PROGRESS");
    assert!(matches!(c.prompt(t, "direct prompt over timer"), Response::Ok));
    bed.await_prompt(2, "turn", "direct prompt over timer");
    bed.cue("timer-done");
    c.await_state(id, "timer drained", |s| {
        *s == SessionState::Idle { stop_reason: StopReason::EndTurn }
    });

    // Open `/artifact` inline menu in tmux, then detach (no client attached):
    // `PromptSession` refuses before typing any key into the menu.
    let rec = c.record(id);
    let sock = bed.h.paths.tmux_sock();
    let sid = rec.sid16();
    let pane_text = || {
        let out = tmux(&sock).args(["capture-pane", "-p", "-t", &sid]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    bed.keys(&rec, &["/artifact", "Enter"]);
    wait_until(Duration::from_secs(5), "inline artifact menu painted", || {
        pane_text().contains("Artifacts") && pane_text().contains("esc Done")
    });
    err_containing(c.prompt(t, "go"), "menu open");
    assert!(!bed.h.dir.join("agy-wrong-view.jsonl").exists(), "no keys leaked into /artifact");

    // Enter full-screen `ArtifactDetailModel` (`esc Back`): still refused cleanly.
    bed.keys(&rec, &["Enter"]);
    wait_until(Duration::from_secs(5), "full-screen artifact preview painted", || {
        pane_text().contains("esc Back")
    });
    err_containing(c.prompt(t, "go"), "menu open");
    assert!(
        !bed.h.dir.join("agy-wrong-view.jsonl").exists(),
        "no keys leaked into ArtifactDetailModel"
    );

    // Close preview and menu (`Esc`, then `Esc`) back to the composer: `"go"` delivers.
    bed.keys(&rec, &["Escape"]);
    wait_until(Duration::from_secs(5), "back to inline artifact menu", || {
        pane_text().contains("esc Done")
    });
    bed.keys(&rec, &["Escape"]);
    wait_until(Duration::from_secs(5), "composer restored", || {
        !pane_text().contains("esc Back") && !pane_text().contains("esc Done")
    });
    assert!(matches!(c.prompt(t, "go"), Response::Ok));
    bed.await_prompt(3, "turn", "go");

    // A single witnessed `.md` artifact in `auto` mode projects a bound plan
    // request: `ReviewPlan { accept: Some(true), feedback }` approves it and
    // follows up with the words; multiple artifacts stay pane-only while still
    // accepting an explicit plain prompt into the empty composer.
    bed.cue_with("auto-proposal", "# Proposal\n\nApprove from board.");
    c.await_state(id, "auto-mode artifact review", |s| {
        *s == SessionState::RequiresAction { reason: Reason::Plan }
    });
    let auto_rec = c.record(id);
    assert!(!auto_rec.agy_pane_review());
    let auto_req = auto_rec.agy_plan_request.expect("bound proposal.md request");
    assert!(auto_req.ends_with("/proposal.md"), "{auto_req}");
    assert!(matches!(
        c.request(Command::ReviewPlan {
            ticket: t,
            session: id,
            request: auto_req,
            feedback: "go".into(),
            accept: Some(true),
        }),
        Response::Ok
    ));
    bed.await_prompt(4, "turn", "[Approved] proposal.md");
    bed.await_prompt(5, "steer", "go");
    c.await_state(id, "running after auto-proposal approval + words", |s| {
        *s == SessionState::Running
    });

    bed.cue_with("auto-pair", "# Pair\n\nApprove in pane.");
    c.await_state(id, "two auto-mode artifacts stay pane-only", |s| {
        *s == SessionState::RequiresAction { reason: Reason::Plan }
    });
    assert!(c.record(id).agy_pane_review());
    // A queued ask waits behind the review (never auto-drains over an unreviewed
    // artifact), while explicit `^y` (`SendQueuedAsk`) sends it straight into
    // agy's open composer and leaves review cleanly.
    assert!(matches!(
        c.request(Command::PromptSession {
            recipient: None,
            ticket: t,
            text: "go".into(),
            queued: true,
            immediately: false,
            accept_plan: false,
            plan: false,
            tier: None,
            resend: false,
            uploads: vec![],
        }),
        Response::Queued { .. }
    ));
    assert_eq!(bed.prompts().len(), 6, "queued ask stays held behind pane-only review");
    assert!(matches!(c.request(Command::SendQueuedAsk { ticket: t, entry: None }), Response::Ok));
    bed.await_prompt(6, "turn", "go");
    c.await_state(id, "running after explicit prompt on pane-only review", |s| {
        *s == SessionState::Running
    });
    bed.cue("stop");
    c.await_state(id, "idle cleanly after plain prompt clears review", |s| {
        matches!(s, SessionState::Idle { .. })
    });
    assert_eq!(c.record(id).agy_review_count, 0);
}

/// A start that carries words, a turn with a confirmation in it, words into
/// the live box at rest and mid-turn (queued, and handed over by alt+m), an
/// Esc, a park and a wake with words: every prompt goes in by the box, the
/// seat's state follows agy's own reports, and the wake names the
/// conversation agy minted. Nothing is written into the checkout.
#[test]
fn an_agy_seat_takes_words_by_its_box_and_wakes_into_its_conversation() {
    let Some(bed) = Bed::boot("agy-turn", true) else { return };
    let mut c = TestClient::connect(&bed.h.paths.orch_sock());
    agy_board(&mut c);
    // The board's tools and the brief, both on (T-1232).
    assert!(matches!(c.request(Command::SetMcpTools { on: true }), Response::Ok));
    assert!(matches!(c.request(Command::SetSystemPrompt { on: true }), Response::Ok));
    let title = "Teach the parser a new word";
    let t = ticket(&mut c, title);

    // The start's words are the title, pasted into the box once it draws.
    let id = match start(&mut c, t, true) {
        Response::Spawned { id, .. } => id,
        response => panic!("start: {response:?}"),
    };
    bed.await_prompt(0, "turn", title);
    // No column says a mode: the person's own agy default, no flag (T-1234).
    assert!(pair(&bed.launches()[0], "--mode").is_empty(), "{:?}", bed.launches());
    c.await_state(id, "agy working", |s| *s == SessionState::Running);
    wait_until(Duration::from_secs(5), "the conversation id", || {
        c.record(id).agy_conversation_id.as_deref() == Some(MINTED)
    });
    let launched = bed.launches();
    assert_eq!(launched.len(), 1, "{launched:?}");
    assert!(!launched[0].iter().any(|a| a.contains(title)), "no words on argv: {launched:?}");
    assert!(!launched[0].iter().any(|a| a.starts_with("--prompt")), "{launched:?}");
    let folder = PathBuf::from(pair(&launched[0], "--add-dir")[0]);
    assert!(folder.starts_with(&bed.h.paths.state_dir), "{folder:?}");
    assert!(!launched[0].iter().any(|a| a.contains("dangerously")), "{launched:?}");
    let settings = PathBuf::from(pair(&launched[0], "--settings")[0]);

    // The board's server beside the hooks, on this board's socket and this
    // session, and one allow rule for its tools (T-1232).
    let read = |path: &Path| -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    };
    let config = read(&folder.join(".agents/mcp_config.json"));
    let args: Vec<String> = config["mcpServers"]["mesimon"]["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap().to_string())
        .collect();
    assert_eq!(pair(&args, "--sock"), [bed.h.paths.orch_sock().to_str().unwrap()]);
    assert_eq!(pair(&args, "--session"), [id.to_string().as_str()]);
    assert_eq!(
        config["mcpServers"]["mesimon"]["tools"],
        // A writable seat also declares the typed ask up front (T-1606).
        serde_json::json!({ "get_ticket": { "eager": true }, "raise_hand": { "eager": true } })
    );
    // And the session folder's own `.git`, by its exact path (T-1848).
    assert_eq!(
        read(&settings)["permissions"]["allow"],
        serde_json::json!([
            "mcp(mesimon/*)",
            format!("read_file({})", folder.join(".git").display())
        ])
    );
    // The shim answered as agy dials it: `server/discover` refused at once,
    // then the older handshake and the board's tools.
    wait_until(Duration::from_secs(10), "the stand-in's server probe", || {
        bed.h.dir.join("agy-mcp.json").exists()
    });
    let mcp = read(&bed.h.dir.join("agy-mcp.json"));
    assert_eq!(mcp["server/discover"]["error"]["code"], -32601, "{mcp}");
    assert_eq!(mcp["initialize"]["result"]["protocolVersion"], "2025-11-25", "{mcp}");
    let tools = mcp["tools/list"]["result"]["tools"].as_array().expect("tools/list");
    assert!(tools.iter().any(|t| t["name"] == "get_ticket"), "{mcp}");

    // A pending confirmation asks the person; its answer is work again.
    bed.cue("ask");
    c.await_state(id, "agy asking", |s| {
        *s == (SessionState::RequiresAction { reason: Reason::Permission })
    });
    bed.cue("answer");
    c.await_state(id, "agy working again", |s| *s == SessionState::Running);
    bed.cue("stop");
    c.await_state(id, "agy's turn ended", |s| {
        *s == (SessionState::Idle { stop_reason: StopReason::EndTurn })
    });

    // Words for the live pane at rest: a turn of their own.
    assert!(matches!(c.prompt(t, "and now the tests"), Response::Ok));
    bed.await_prompt(1, "turn", "and now the tests");
    c.await_state(id, "agy on the asked turn", |s| *s == SessionState::Running);

    // Mid-turn, an Enter queues them under the turn: agy runs them after
    // its `Stop`, and the box reading empty was their receipt.
    assert!(matches!(c.prompt(t, "then the docs"), Response::Ok));
    wait_until(Duration::from_secs(10), "the words queued", || {
        bed.jsonl::<String>("agy-queued.jsonl") == ["then the docs"]
    });
    assert_eq!(bed.prompts().len(), 2, "nothing ran yet: {:?}", bed.prompts());
    bed.cue("stop");
    bed.await_prompt(2, "queued", "then the docs");
    c.await_state(id, "agy on the queued turn", |s| *s == SessionState::Running);

    // `immediately` is agy's alt+m: the running turn takes the words.
    let now = Command::PromptSession {
        ticket: t,
        text: "look at the tests first".into(),
        queued: false,
        immediately: true,
        accept_plan: false,
        plan: false,
        tier: None,
        recipient: None,
        resend: false,
        uploads: Vec::new(),
    };
    assert!(matches!(c.request(now), Response::Ok));
    bed.await_prompt(3, "steer", "look at the tests first");

    // An Esc fires no `Stop`: the feed's idle under a running turn ends it.
    let rec = c.record(id);
    bed.keys(&rec, &["Escape"]);
    c.await_state(id, "agy interrupted", |s| {
        *s == (SessionState::Idle { stop_reason: StopReason::Interrupted })
    });

    // The column's agy mode (T-1234) reaches the wake's argv; a column
    // Claude mode is not agy's. The ticket's column as it stands now:
    // automove may have moved it.
    let board = c.board();
    let column = board.ticket(t).unwrap().column.clone();
    let mut settings = board.column(&column).unwrap().settings.clone();
    settings.agy_mode = AgyMode::AcceptEdits;
    settings.claude_mode = mesimon_core::board::ClaudeMode::Plan;
    assert!(matches!(
        c.request(Command::SetColumnSettings { name: column, settings }),
        Response::Ok
    ));

    // Park, crown, and wake with words: agy's own conversation, the words by
    // the box, and the crowned seat's core MCP tools rewritten eager (T-1511).
    assert!(matches!(c.request(Command::SleepSession { id }), Response::Ok));
    c.await_state(id, "parked", |s| matches!(s, SessionState::Sleeping));
    assert!(matches!(c.request(Command::CrownTicket { id: t }), Response::Ok));
    assert!(!matches!(c.prompt(t, "wake up and go"), Response::Err { .. }));
    wait_until(Duration::from_secs(10), "the wake's launch", || bed.launches().len() == 2);
    let woke = &bed.launches()[1];
    assert_eq!(pair(woke, "--conversation"), [MINTED]);
    assert_eq!(pair(woke, "--add-dir"), [folder.to_str().unwrap()]);
    assert_eq!(pair(woke, "--mode"), ["accept-edits"], "{woke:?}");
    let crowned_tools = read(&folder.join(".agents/mcp_config.json"))["mcpServers"]["mesimon"]
        ["tools"]
        .as_object()
        .cloned()
        .unwrap();
    assert_eq!(
        crowned_tools.len(),
        mesimon_daemon::agents::agy::CROWN_EAGER_TOOLS.len(),
        "{crowned_tools:?}"
    );
    for tool in mesimon_daemon::agents::agy::CROWN_EAGER_TOOLS {
        assert_eq!(crowned_tools[tool], serde_json::json!({ "eager": true }), "{tool}");
    }
    bed.await_prompt(4, "turn", "wake up and go");
    c.await_state(id, "agy on the wake's turn", |s| *s == SessionState::Running);

    // Crowned agy seat delivers `crown_rules` once, ignores child subagent hooks
    // and same-conversation wakes, and refreshes on an `AgyTitle` conversation switch.
    let crown_listed = |c: &mut TestClient| {
        matches!(
            c.send_raw(Principal::Agent { session: id }, Command::AgentListBoard),
            Response::CrownRules { rules, .. } if rules != mesimon_core::mcp::CROWN_RULES_AT
        )
    };
    assert!(crown_listed(&mut c), "crowned agy seat gets rules on first call");
    assert!(!crown_listed(&mut c), "said once");
    hook_send(
        &bed.h.paths.hook_sock(),
        &id.to_string(),
        "AgySessionStart",
        r#"{"conversationId":"bbbbbbbb-cccc-4ddd-8eee-ffffffffffff"}"#,
    );
    assert!(!crown_listed(&mut c), "child subagent hook keeps lead's crown_rules");
    let switched = "66666666-7777-4888-8999-aaaaaaaaaaaa";
    hook_send(
        &bed.h.paths.hook_sock(),
        &id.to_string(),
        "AgyTitle",
        &serde_json::json!({ "conversation_id": switched, "agent_state": "working" }).to_string(),
    );
    wait_until(Duration::from_secs(5), "agy switched conversation", || {
        c.record(id).agy_conversation_id.as_deref() == Some(switched)
    });
    assert!(crown_listed(&mut c), "in-pane agy conversation switch resets crown_rules");
    assert!(!crown_listed(&mut c));
    hook_send(
        &bed.h.paths.hook_sock(),
        &id.to_string(),
        "AgyTitle",
        &serde_json::json!({ "conversation_id": MINTED, "agent_state": "working" }).to_string(),
    );
    wait_until(Duration::from_secs(5), "agy conversation restored", || {
        c.record(id).agy_conversation_id.as_deref() == Some(MINTED)
    });
    assert!(matches!(c.request(Command::Uncrown), Response::Ok));

    // One handler printed, once: the brief's, on the one `SessionStart` (the
    // first prompt's; a wake has none), as agy's system message. No reporter
    // printed a byte: an empty object on a tool hook is agy's refusal of the
    // call.
    let printed = bed.printed();
    assert_eq!(printed.len(), 1, "{printed:?}");
    assert_eq!(printed[0].0, "SessionStart");
    let answer: serde_json::Value = serde_json::from_str(printed[0].1.trim()).unwrap();
    assert_eq!(
        answer["injectSteps"][0]["systemMessage"]["systemMessage"],
        mesimon_core::brief::TEXT,
        "{answer}"
    );
    // Nothing of mesimon's is in the checkout or in agy's own folder.
    assert!(!Path::new(&bed.h.repo).join(".agents").exists());
    let home: Vec<_> = std::fs::read_dir(bed.h.dir.join("agy-home"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(home, ["settings.json"], "agy's own folder holds the person's file alone");

    // `agy models` was read off the writer, once, into the machine's file
    // the tier page reads (T-1234), in agy's words.
    let models = bed.h.paths.state_dir.parent().unwrap().join("agy-models.tsv");
    wait_until(Duration::from_secs(10), "the models file", || models.exists());
    assert_eq!(
        std::fs::read_to_string(&models).unwrap(),
        "gemini-3.8-flash-high\tGemini 3.8 Flash (High)\n\
         gemini-3.8-flash-low\tGemini 3.8 Flash (Low)\n"
    );
    let calls = std::fs::read_to_string(bed.h.dir.join("agy-models.log")).unwrap();
    assert_eq!(calls.lines().count(), 1, "one read for a daemon whose file is fresh");

    // T-1327: after a sign-in change while `agy-models.tsv` is still fresh,
    // `RefreshAgyModels` re-reads `agy models` on a worker without waiting out
    // `MODELS_TTL_MS`, is refused to an agent, and keeps the last good file if
    // a read lists no model.
    assert!(
        !mesimon_daemon::agents::agy::models_due(&models, mesimon_core::clock::now_ms(),),
        "the file is well inside its 6 h TTL"
    );
    let denied = c.send(mesimon_core::Principal::Agent { session: id }, Command::RefreshAgyModels);
    assert!(matches!(denied, Response::Err { .. }), "local only: {denied:?}");
    let signed_in = "\
gemini-4-neon-high\tGemini 4 Neon (High)\n\
gemini-4-neon-low\tGemini 4 Neon (Low)\n\
gemini-4-carbon-high\tGemini 4 Carbon (High)\n\
claude-opus-5-5-high\tClaude Opus 5.5 (High)\n";
    std::fs::write(bed.h.dir.join("agy-models.txt"), signed_in).unwrap();
    assert!(matches!(c.request(Command::RefreshAgyModels), Response::Ok));
    wait_until(Duration::from_secs(10), "the refreshed models file", || {
        matches!(
            c.request(Command::Snapshot),
            Response::Board { agy_models, .. } if !agy_models.reading && agy_models.error.is_none()
        ) && std::fs::read_to_string(&models).ok().as_deref() == Some(signed_in)
    });
    let calls = std::fs::read_to_string(bed.h.dir.join("agy-models.log")).unwrap();
    assert_eq!(calls.lines().count(), 2, "the refresh ran one worker read");
    std::fs::write(bed.h.dir.join("agy-models.txt"), "").unwrap();
    assert!(matches!(c.request(Command::RefreshAgyModels), Response::Ok));
    wait_until(Duration::from_secs(10), "the empty read's error", || {
        matches!(
            c.request(Command::Snapshot),
            Response::Board { agy_models, .. }
                if !agy_models.reading
                    && agy_models.error.as_deref() == Some("agy models listed no model")
        )
    });
    assert_eq!(
        std::fs::read_to_string(&models).unwrap(),
        signed_in,
        "an empty read leaves the last good file in place"
    );

    // T-1238: the launch's `PreToolUse` write gate passes ordinary writes with
    // zero bytes on stdout and denies `.mesimon/` and the session's own folder
    // (`--add-dir` puts it in agy's workspace) with `{"decision":"deny",…}`,
    // reporting `GateDenied` to the daemon's activity feed.
    bed.cue_with(
        "gate-1-ok",
        &serde_json::json!({"name": "write_file", "args": {"Path": "src/ok.rs"}}).to_string(),
    );
    bed.cue_with(
        "gate-2-board",
        &serde_json::json!({
            "name": "write_to_file",
            "args": {"TargetFile": ".mesimon/board/columns.toml"}
        })
        .to_string(),
    );
    bed.cue_with(
        "gate-3-session",
        &serde_json::json!({
            "name": "edit_file",
            "args": {"Path": folder.join(".agents/hooks.json").display().to_string()}
        })
        .to_string(),
    );
    // T-1644: the machine's files above every board's state dir.
    let machine = bed.h.paths.state_dir.parent().unwrap().join("CROWN.md");
    bed.cue_with(
        "gate-4-root",
        &serde_json::json!({
            "name": "write_file",
            "args": {"Path": machine.display().to_string()}
        })
        .to_string(),
    );
    wait_until(Duration::from_secs(10), "the four PreToolUse gate runs", || {
        bed.jsonl::<serde_json::Value>("agy-gate.jsonl").len() == 4
    });
    let gates = bed.jsonl::<serde_json::Value>("agy-gate.jsonl");
    assert_eq!(gates[0]["code"], 0);
    assert_eq!(gates[0]["stdout"], "", "an ordinary write must emit zero bytes");
    for denied in [&gates[1], &gates[2], &gates[3]] {
        assert_eq!(denied["code"], 0);
        let out: serde_json::Value =
            serde_json::from_str(denied["stdout"].as_str().unwrap()).unwrap();
        assert_eq!(out["decision"], "deny", "{out}");
        assert!(out["reason"].as_str().unwrap().contains("mesimon"), "{out}");
    }
    let root: serde_json::Value =
        serde_json::from_str(gates[3]["stdout"].as_str().unwrap()).unwrap();
    assert_eq!(root["reason"], mesimon_core::verdict::RuleId::StateRoot.reason(), "{root}");
    assert_eq!(
        bed.printed().len(),
        4,
        "only SessionStart brief and the three denied PreToolUse calls printed: {:?}",
        bed.printed()
    );
    wait_until(Duration::from_secs(5), "GateDenied in activity feed", || {
        let feed = std::fs::read_to_string(bed.h.paths.state_dir.join("activity.jsonl"))
            .unwrap_or_default();
        feed.contains("board_dir") && feed.contains("state_dir") && feed.contains("state_root")
    });
}

/// A folder the person never trusted gets agy's own dialog: the seat reads
/// TRUST, the board's accept walks it (Enter on its `> Yes` row), and a
/// plain start's title is typed into the box once it draws, never sent.
/// T-1237: an agy seat's transcript is the hooks' path, never the title
/// feed's; its card and the phone read its words off it, its ticket is
/// counted from its model steps with a context reading against the feed's
/// window, and the plan's quota is the machine's agy reading, with no
/// sign-in kept anywhere the board shows.
#[test]
fn an_agy_seat_s_transcript_cost_context_and_quota_reach_the_board() {
    let Some(bed) = Bed::boot("agy-words", true) else { return };
    let mut c = TestClient::connect(&bed.h.paths.orch_sock());
    agy_board(&mut c);
    let title = "Count the parser's words";
    let t = ticket(&mut c, title);
    let id = match start(&mut c, t, true) {
        Response::Spawned { id, .. } => id,
        response => panic!("start: {response:?}"),
    };
    bed.await_prompt(0, "turn", title);
    c.await_state(id, "agy working", |s| *s == SessionState::Running);
    let want = bed
        .h
        .dir
        .join("agy-brain")
        .join(MINTED)
        .join(".system_generated/logs/transcript_full.jsonl");
    wait_until(Duration::from_secs(5), "the hooks' transcript path", || {
        c.record(id).transcript_path.as_deref() == want.to_str()
    });
    // Mid-turn the card reads the person's words and the agent thinking.
    let peek = |path: &Path| {
        mesimon_daemon::agents::read_preview(SessionKind::Agy, path).expect("a preview")
    };
    let mid = peek(&want);
    assert_eq!(mid.text, Some(format!("> {title}")));
    assert_eq!(mid.activity, Some(mesimon_daemon::agents::AgentActivity::Thinking));

    // The stand-in's hook names the resolved brain path, as a CLI outside
    // the daemon's configured view would. Record a child in that same brain.
    let brain = bed.h.dir.join("agy-brain");
    std::os::unix::fs::symlink(&brain, bed.h.dir.join("agy-home/brain")).unwrap();
    let child = "22222222-2222-4333-8444-555555555555";
    let roster = brain.join(MINTED).join(".system_generated/subagents");
    std::fs::create_dir_all(&roster).unwrap();
    std::fs::write(
        roster.join(format!("{child}.json")),
        serde_json::json!({"conversationId": child, "spawnStepIndex": 2}).to_string(),
    )
    .unwrap();
    let child_log = brain.join(child).join(".system_generated/logs/transcript_full.jsonl");
    std::fs::create_dir_all(child_log.parent().unwrap()).unwrap();
    std::fs::write(
        &child_log,
        concat!(
            r#"{"type":"PLANNER_RESPONSE","step_index":0,"model":"gemini-3.8-flash-high","input_tokens":27000,"output_tokens":100}"#,
            "\n"
        ),
    )
    .unwrap();

    bed.cue_with("spinner", "⠋ Checking the parser's words... 1m 12s");
    wait_until(Duration::from_secs(10), "pane sampler publishes the thought", || {
        c.record(id)
            .agy_thought
            .is_some_and(|thought| thought.text == "Checking the parser's words...")
    });
    assert_eq!(
        peek(&want).text,
        Some(format!("> {title}")),
        "the live thought isn't in the transcript"
    );

    bed.cue("stop");
    c.await_state(id, "agy's turn ended", |s| matches!(s, SessionState::Idle { .. }));
    assert!(c.record(id).agy_thought.is_none(), "the idle snapshot clears live thoughts");
    let path = c.record(id).transcript_path.expect("the path stands");
    assert_eq!(Path::new(&path), want, "the title feed's path never replaced it");
    let done = format!("done: {title}");
    assert_eq!(peek(&want).text.as_deref(), Some(done.as_str()));
    let page = mesimon_daemon::agents::read_transcript(
        SessionKind::Agy,
        &want,
        mesimon_daemon::agents::transcript::Ask::default(),
    )
    .expect("a page");
    let rows: Vec<&str> = page.rows.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(rows, [title, done.as_str()], "the phone's rows, no metadata");

    // The Stop asks the cost pass; the quota came with the title reports.
    let read = |c: &mut TestClient| match c.request(Command::Snapshot) {
        Response::Board { usage, costs, .. } => (usage, costs),
        other => panic!("snapshot: {other:?}"),
    };
    let mut seen = None;
    wait_until(Duration::from_secs(20), "the ticket's agy count", || {
        let (usage, costs) = read(&mut c);
        let cost = costs.into_iter().find(|x| x.ticket == t);
        let ready =
            cost.as_ref().is_some_and(|x| x.tokens >= 41_130) && usage.agy.reading.is_some();
        seen = Some((usage, cost));
        ready
    });
    let (usage, cost) = seen.unwrap();
    let cost = cost.unwrap();
    assert_eq!(cost.tokens, 41_130, "14,030 lead tokens plus 27,100 child tokens");
    assert_eq!(cost.unpriced, 0, "Gemini is priced");
    assert!(cost.usd > 0.0);
    assert_eq!(cost.context_pct, Some(1), "14,000 of the feed's 1,048,576");
    let reading = usage.agy.reading.expect("agy's quota");
    assert_eq!(reading.plan.as_deref(), Some("Google AI Pro"));
    let windows: Vec<(String, String)> =
        reading.windows.iter().map(|w| (w.label.clone(), w.percent_word())).collect();
    assert_eq!(windows, [("5h".into(), "25%".into()), ("week".into(), "10%".into())]);
    let shown = serde_json::to_string(&c.request(Command::Snapshot)).unwrap();
    assert!(!shown.contains("example.invalid"), "the sign-in is never kept");
    let _ = c.request(Command::SleepSession { id });
}

#[test]
fn agy_sign_in_waits_for_the_person_then_delivers_the_launch() {
    let Some((bed, port)) = Bed::boot_with_relay("agy-sign-in") else { return };
    bed.h.set_env("MESIMON_COMPOSER_WAIT_MS", "3000");
    bed.h.restart();
    let mut c = bed.h.client("agy-sign-in");
    agy_board(&mut c);
    let mut phone = TestPhone::pair(&mut c, port);

    for (submit, title) in [(false, "A title to edit"), (true, "A title to submit")] {
        bed.cue("signed-out");
        let t = ticket(&mut c, title);
        let Response::Spawned { id, .. } = start(&mut c, t, submit) else { panic!("spawn agy") };
        c.await_state(id, "agy at sign-in", |s| {
            *s == (SessionState::RequiresAction { reason: Reason::Auth })
        });
        assert!(c.record(id).on_agy_sign_in());
        let Response::AgentTicket { ticket: view } =
            c.send(Principal::Agent { session: id }, Command::AgentGetTicket { full: false })
        else {
            panic!("get_ticket")
        };
        let stop = view.needs_you.unwrap();
        assert!(stop.reason.contains("sign in") && stop.reason.contains("only the person"));
        assert!(stop.request.is_none());
        let agent = phone.agent(t);
        assert_eq!(agent.state, "needs attention");
        assert_eq!(
            agent.startup_notice.as_deref(),
            Some("agy asks you to sign in ∙ open its pane")
        );
        assert!(agent.dialog.is_none() && agent.trust.is_none() && agent.permission.is_none());
        assert!(!matches!(
            c.request(Command::AcceptTrust { ticket: t, hooks: false }),
            Response::Ok
        ));
        err_containing(c.prompt(t, "words from the board"), "sign in");
        let doctor = bed
            .h
            .command(&["doctor", "agents"])
            .env("MESIMON_CLAUDE_BIN", "/bin/echo")
            .env("MESIMON_CODEX_BIN", "/bin/echo")
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&doctor.stdout).contains("agy is waiting for sign-in"));

        // Both delivery clocks would have expired without the sign-in hold.
        std::thread::sleep(Duration::from_millis(3500));
        assert!(bed.prompts().is_empty());
        assert!(!bed.h.dir.join("agy-sign-in-keys.jsonl").exists());
        bed.cue("signed-in");
        if submit {
            bed.await_prompt(0, "turn", title);
            c.await_state(id, "submitted title is working", |s| *s == SessionState::Running);
            assert_eq!(bed.prompts().len(), 1);
        } else {
            wait_until(Duration::from_secs(12), "draft title after sign-in", || {
                bed.box_text() == format!("{title} ")
            });
            assert!(bed.prompts().is_empty());
        }
        assert!(phone.agent(t).startup_notice.is_none());
        bed.cue("quit");
        c.await_state(id, "stand-in exited", |s| !s.has_pane());
    }
}

#[test]
fn an_agy_trust_dialog_is_accepted_and_the_title_waits_in_the_box() {
    let Some(bed) = Bed::boot("agy-trust", false) else { return };
    let mut c = TestClient::connect(&bed.h.paths.orch_sock());
    agy_board(&mut c);
    let title = "Rename the flag";
    let t = ticket(&mut c, title);
    let id = match start(&mut c, t, false) {
        Response::Spawned { id, .. } => id,
        response => panic!("start: {response:?}"),
    };
    c.await_state(id, "agy at its trust dialog", |s| {
        *s == (SessionState::RequiresAction { reason: Reason::Trust })
    });
    assert_eq!(bed.box_text(), "", "nothing typed into the dialog");
    assert!(matches!(c.request(Command::AcceptTrust { ticket: t, hooks: false }), Response::Ok));
    c.await_state(id, "agy at its prompt", |s| matches!(s, SessionState::Idle { .. }));
    wait_until(Duration::from_secs(10), "the title in the box", || {
        bed.box_text() == format!("{title} ")
    });
    assert_eq!(c.record(id).typed_title.as_deref(), Some(title));
    assert!(c.record(id).awaits_first_prompt, "and the page says it is unsent");
    std::thread::sleep(Duration::from_millis(1500));
    assert!(bed.prompts().is_empty(), "the title is the person's to send: {:?}", bed.prompts());
    assert!(bed.printed().is_empty(), "{:?}", bed.printed());
}

/// The checkout fact comes from the board's managed binding and reaches the
/// same get_ticket view the MCP shim serializes.
#[test]
fn an_agy_worktree_trust_stop_names_its_checkout_on_the_board_and_in_get_ticket() {
    let Some(bed) = Bed::boot("agy-tree-trust", false) else { return };
    let mut c = bed.h.client("agy-tree-trust");
    agy_board(&mut c);
    let Response::Created { id: ticket, .. } = c.request(Command::CreateTicket {
        column: "TODO".into(),
        title: "Inspect the worktree".into(),
        workspace: Some(WorkspaceStrategy::Worktree),
        tier: None,
    }) else {
        panic!("create worktree ticket")
    };
    assert!(matches!(start(&mut c, ticket, false), Response::Provisioning));
    wait_until(Duration::from_secs(20), "worktree trust dialog", || {
        c.board().live_agent(ticket).is_some_and(SessionRecord::on_trust_dialog)
    });
    let rec = c.board().live_agent(ticket).unwrap().clone();
    let checkout = bed.h.paths.repo_root.display();
    let hint = format!("Trusting {checkout} once in agy covers this board's worktrees");
    assert_eq!(rec.detail, Some(format!("agy asks to trust this folder ∙ {hint}")));
    let Response::AgentTicket { ticket: view } = c.send(
        mesimon_core::Principal::Agent { session: rec.id },
        Command::AgentGetTicket { full: false },
    ) else {
        panic!("get_ticket")
    };
    assert_eq!(view.needs_you.unwrap().reason, format!("trust ∙ {hint}"));
}

#[test]
fn an_agy_worktree_launch_reads_git_metadata_without_widening_its_write_gate() {
    let Some(bed) = Bed::boot("agy-tree-git", true) else { return };
    let protected = bed.h.paths.board_dir.join("columns.toml");
    let policy = serde_json::json!({
        "allow": ["mcp(other/*)"],
        "ask": ["command(git push)"],
        "deny": [format!("write_file({})", protected.display())],
    });
    std::fs::write(
        bed.h.dir.join("agy-home/settings.json"),
        serde_json::json!({"trustedWorkspaces": [bed.h.paths.repo_root], "permissions": policy})
            .to_string(),
    )
    .unwrap();
    let mut c = bed.h.client("agy-tree-git");
    agy_board(&mut c);
    assert!(matches!(c.request(Command::SetMcpTools { on: true }), Response::Ok));
    let title = "Inspect the worktree";
    let Response::Created { id: ticket, .. } = c.request(Command::CreateTicket {
        column: "TODO".into(),
        title: title.into(),
        workspace: Some(WorkspaceStrategy::Worktree),
        tier: None,
    }) else {
        panic!("create worktree ticket")
    };
    assert!(matches!(start(&mut c, ticket, true), Response::Provisioning));
    bed.await_prompt(0, "turn", title);
    let launches = bed.launches();
    let argv = &launches[0];
    let rec = c.board().live_agent(ticket).unwrap().clone();
    let folder = mesimon_daemon::agents::agy::session_dir(&bed.h.paths, rec.id);
    assert_eq!(pair(argv, "--add-dir"), [folder.to_str().unwrap()]);
    assert!(!argv.iter().any(|arg| arg == "--dangerously-skip-permissions"));
    let settings = std::fs::read_to_string(pair(argv, "--settings")[0]).unwrap();
    let settings: serde_json::Value = serde_json::from_str(&settings).unwrap();
    let git = bed.h.paths.repo_root.join(".git");
    // And the worktree's own gitfile, which agy 1.5.27 asked before reading (T-1842).
    let gitfile = Path::new(&rec.cwd).join(".git");
    assert_eq!(
        settings["permissions"],
        serde_json::json!({"allow": [
            "mcp(other/*)",
            "mcp(mesimon/*)",
            format!("read_file({})", git.display()),
            format!("read_file({})", gitfile.display()),
            format!("read_file({})", folder.join(".git").display()),
        ]})
    );

    bed.cue_with(
        "gate-board",
        &serde_json::json!({"name": "write_file", "args": {"Path": protected}}).to_string(),
    );
    wait_until(Duration::from_secs(10), "the worktree write gate", || {
        !bed.jsonl::<serde_json::Value>("agy-gate.jsonl").is_empty()
    });
    let gates = bed.jsonl::<serde_json::Value>("agy-gate.jsonl");
    let verdict: serde_json::Value =
        serde_json::from_str(gates[0]["stdout"].as_str().unwrap()).unwrap();
    assert_eq!(gates[0]["code"], 0);
    assert_eq!(verdict["decision"], "deny");
    assert_eq!(verdict["reason"], mesimon_core::verdict::RuleId::BoardDir.reason());
}

#[test]
fn missing_agy_and_codex_are_refused_without_a_session() {
    let Some(h) = Harness::boot_staged("agy-missing", None, &[], |owner, repo| {
        init_repo(repo, "README.md", "missing agents fixture.\n");
        owner.set_env("MESIMON_CODEX_BIN", owner.dir.join("no-such-codex"));
    }) else {
        return;
    };
    let mut c = TestClient::connect(&h.paths.orch_sock());
    wait_until(Duration::from_secs(10), "the installation scan", || {
        matches!(c.request(Command::Snapshot),
            Response::Board { shell_env, .. } if shell_env.installed_agents.is_some())
    });
    for provider in [AgentProvider::Codex, AgentProvider::Agy] {
        let t = ticket(&mut c, "Missing CLI");
        let tier = mesimon_core::tier::builtin_id(provider);
        assert!(matches!(
            c.request(Command::SetTicketTier {
                id: t,
                tier: Some(tier.into()),
                only_if_empty: false,
            }),
            Response::Ok
        ));
        let response = c.request(Command::SpawnSession {
            ticket: t,
            kind: provider.session_kind(),
            submit_prompt: false,
            plan: false,
        });
        err_containing(response, provider.not_installed());
        assert!(!c.board().sessions.iter().any(|s| s.ticket == t));
    }
    assert!(list_panes(&h.paths.tmux_sock()).is_empty());
}

struct TestPhone {
    sock: WsSocket,
    keys: DeviceKeys,
    channel: Channel,
    incarnation: String,
    next: u64,
}

impl TestPhone {
    fn pair(c: &mut TestClient, http_port: u16) -> Self {
        let enabled = c.request(Command::Mesophon { action: LocalAction::Enable });
        assert!(matches!(enabled, Response::Mesophon { .. }), "enable: {enabled:?}");
        wait_until_says(
            Duration::from_secs(10),
            "host connected to relay",
            || c.request(Command::Mesophon { action: LocalAction::Status }),
            |r| matches!(r, Response::Mesophon { info } if info.connected),
        );
        let Response::Mesophon { info } =
            c.request(Command::Mesophon { action: LocalAction::Pair })
        else {
            panic!("pair")
        };
        let code = info.code.expect("invite code");

        let mut sock = WsSocket::open(http_port);
        let keys = DeviceKeys::generate();
        let auth = Auth {
            credential: None,
            register: Some(Registration { name: "Phone".into(), public: keys.public() }),
        };
        sock.send_json(&auth);
        let first: Wire = sock.read_json();
        assert!(matches!(first, Wire::Authenticated { .. }));

        let invite = InviteCode::parse(&code).unwrap();
        let challenge = ObjectId::random();
        let pair_frame = Wire::Pair {
            challenge,
            hash: mesimon_team::hex::encode(&invite.secret_hash()),
            public: keys.public(),
            proof: mesimon_team::hex::encode(&invite.proof(&keys.public())),
        };
        sock.send_json(&pair_frame);
        let Wire::Welcome { welcome, .. } = sock.read_json() else { panic!("expected welcome") };
        assert_eq!(welcome.connection, challenge);
        assert!(invite.names_owner(&welcome.host));
        let (channel, ready) = Channel::client(&welcome, &keys).unwrap();
        let Answer { reply: Reply::Ready { incarnation, next, features }, .. } =
            serde_json::from_value(ready).unwrap()
        else {
            panic!("expected ready")
        };
        assert!(features.iter().any(|f| f == "dialog_multi"), "{features:?}");
        Self { sock, keys, channel, incarnation, next }
    }

    fn call(&mut self, request: api::Request) -> (u64, Reply) {
        let id = self.next;
        self.next += 1;
        let cmd =
            api::Command { operation: None, incarnation: self.incarnation.clone(), id, request };
        let record = self.channel.seal(&self.keys, serde_json::to_value(&cmd).unwrap()).unwrap();
        let pkt = Wire::Packet { peer: String::new(), record };
        self.sock.send_json(&pkt);
        loop {
            let Wire::Packet { record, .. } = self.sock.read_json() else {
                continue;
            };
            let ans: Answer = serde_json::from_value(self.channel.open(&record).unwrap()).unwrap();
            if ans.id == id {
                return (id, ans.reply);
            }
        }
    }

    fn agent(&mut self, ticket: ulid::Ulid) -> api::Agent {
        let (_, Reply::Board { tickets, .. }) = self.call(api::Request::Snapshot) else {
            panic!("snapshot")
        };
        let want = ticket.to_string();
        tickets.into_iter().find(|t| t.id == want).and_then(|t| t.agent).expect("ticket agent")
    }

    fn await_permission(&mut self, ticket: ulid::Ulid, label: &str) -> api::Permission {
        let mut found = None;
        wait_until(Duration::from_secs(10), label, || {
            found = self.agent(ticket).permission;
            found.is_some()
        });
        found.unwrap()
    }

    fn await_dialog(&mut self, ticket: ulid::Ulid, label: &str) -> api::Dialog {
        let mut found = None;
        wait_until(Duration::from_secs(10), label, || {
            let a = self.agent(ticket);
            if a.dialog.is_some() {
                assert_eq!(a.card_answers, Some(true), "agy dialogs are card-answerable");
            }
            found = a.dialog;
            found.is_some()
        });
        found.unwrap()
    }

    fn settle(&mut self, request: api::Request) -> (String, Option<String>) {
        let (cmd_id, first) = self.call(request);
        match first {
            Reply::Delivery { status, reason, .. } if status != "awaiting_delivery" => {
                return (status, reason);
            }
            Reply::Delivery { .. } => {}
            other => panic!("expected delivery receipt, got {other:?}"),
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        loop {
            std::thread::sleep(Duration::from_millis(40));
            let (_, reply) =
                self.call(api::Request::Status { command: Some(cmd_id), operation: None });
            let Reply::Delivery { status, reason, .. } = reply else {
                panic!("expected status delivery, got {reply:?}");
            };
            if status != "awaiting_delivery" {
                return (status, reason);
            }
            assert!(std::time::Instant::now() < deadline, "delivery {cmd_id} never settled");
        }
    }
}

/// T-1410: a turn that writes a walkthrough meant for the person and a plan
/// for review keeps the review whole, and its walkthrough is a note at the
/// Stop, read off the writer: named by its file, opening it, holding its
/// text and never the host's path.
#[test]
fn a_walkthrough_beside_a_plan_is_a_note_and_the_review_stays() {
    let Some(bed) = Bed::boot("agy-report", true) else { return };
    let mut c = bed.h.client("agy-report");
    agy_board(&mut c);
    let t = ticket(&mut c, "Report the greeting");
    let Response::Spawned { id, .. } = c.request(Command::SpawnSession {
        ticket: t,
        kind: SessionKind::Agy,
        submit_prompt: true,
        plan: true,
    }) else {
        panic!("spawn")
    };
    bed.await_prompt(0, "turn", "Report the greeting");
    bed.cue_with("report-plan", "# Walkthrough\n\nThe greeting is short.\n");
    c.await_state(id, "the plan awaits review", |s| {
        *s == SessionState::RequiresAction { reason: Reason::Plan }
    });
    let file_notes = |c: &mut TestClient| -> Vec<mesimon_core::board::NoteMeta> {
        let board = c.board();
        let notes = &board.ticket(t).unwrap().notes;
        notes
            .iter()
            .filter(|n| n.artifact.as_ref().is_some_and(|a| a.opens.agy_file().is_some()))
            .cloned()
            .collect()
    };
    wait_until(Duration::from_secs(10), "the walkthrough's note", || file_notes(&mut c).len() == 1);
    let note = file_notes(&mut c).remove(0);
    assert_eq!(note.name, "Walkthrough");
    assert_eq!(note.artifact.as_ref().unwrap().opens.agy_file(), Some((MINTED, "walkthrough.md")));
    let Response::Note { text, .. } = c.request(Command::ReadNote { ticket: t, note: note.id })
    else {
        panic!("read the note")
    };
    assert!(text.starts_with("# Walkthrough\n\nThe greeting is short."), "{text}");
    assert!(text.ends_with("agy artifact: walkthrough.md\n"), "{text}");
    assert!(
        !text.contains("agy-home") && !text.contains(&bed.h.dir.display().to_string()),
        "{text}"
    );
    let rec = c.record(id);
    assert!(rec.agy_plan_request.is_some(), "the review is whole");
    assert!(rec.agy_touched.is_empty(), "nothing is owed after the Stop");
    assert!(rec.agy_pending.is_empty(), "the note written acknowledges what was owed");
    let plan = rec.plan_note.expect("the plan's note");
    assert_ne!(plan, note.id, "the plan and the walkthrough are two notes");
    assert!(matches!(
        c.request(Command::ReadNote { ticket: t, note: plan }),
        Response::Note { text, .. } if text.starts_with("# The plan")
    ));
}

#[test]
fn board_and_phone_review_the_artifact_file_and_send_changes_after_rejection() {
    let Some((bed, port)) = Bed::boot_with_relay("agy-plan") else { return };
    let mut c = bed.h.client("agy-plan");
    agy_board(&mut c);
    let mut phone = TestPhone::pair(&mut c, port);
    let t = ticket(&mut c, "Plan the greeting");
    let Response::Spawned { id, .. } = c.request(Command::SpawnSession {
        ticket: t,
        kind: SessionKind::Agy,
        submit_prompt: true,
        plan: true,
    }) else {
        panic!("spawn")
    };
    bed.await_prompt(0, "turn", "Plan the greeting");
    let mut old = String::new();
    for (index, feedback) in
        ["Use the short greeting", "Keep the existing title", ""].iter().enumerate()
    {
        let body = format!("# Greeting plan {index}\n\nPreserve the introduction.");
        bed.cue_with("plan", &body);
        c.await_state(id, "file awaiting review", |s| {
            *s == SessionState::RequiresAction { reason: Reason::Plan }
        });
        let mut dialog = phone.await_dialog(t, "artifact on the phone");
        if index == 2 {
            // Same filename on screen and the previous card still projected:
            // the file changed before either the write hook or the next title.
            let file = bed.h.dir.join("agy-home/brain").join(MINTED).join("implementation_plan.md");
            std::fs::write(&file, "A replacement plan").unwrap();
            let (_, stale) = phone.call(api::Request::Dialog {
                ticket: t.to_string(),
                session: id.to_string(),
                request: dialog.request.clone(),
                response: DialogAnswer::Accept,
                shown: None,
            });
            assert!(matches!(stale, Reply::Rejected {message} if message.contains("changed")));
            std::fs::write(&file, &body).unwrap();
            let before = dialog.request.clone();
            hook_send(&bed.h.paths.hook_sock(), &id.to_string(), "AgyTitle",
                &serde_json::json!({"conversation_id":MINTED,"cycle_mode":"plan","agent_state":"reviewing","artifact_count":1}).to_string());
            wait_until(Duration::from_secs(5), "fresh card after rewrite", || {
                if let Some(current) = phone.agent(t).dialog {
                    dialog = current;
                }
                dialog.request != before
            });
        }
        assert_eq!(dialog.content, api::DialogContent::Plan { markdown: body.clone() });
        let note = c.record(id).plan_note.unwrap();
        assert!(
            matches!(c.request(Command::ReadNote {ticket:t, note}), Response::Note {text,..} if text == body)
        );
        if index == 0 {
            let receipt = c.request(Command::ReviewPlan {
                ticket: t,
                session: id,
                request: dialog.request.clone(),
                feedback: feedback.to_string(),
                accept: None,
            });
            assert!(matches!(receipt, Response::Ok), "{receipt:?}");
        } else {
            assert_ne!(old, dialog.request);
            let (_, stale) = phone.call(api::Request::Dialog {
                ticket: t.to_string(),
                session: id.to_string(),
                request: old.clone(),
                response: DialogAnswer::Accept,
                shown: None,
            });
            assert!(matches!(stale, Reply::Rejected {message} if message.contains("changed")));
            let response = if feedback.is_empty() {
                DialogAnswer::Accept
            } else {
                DialogAnswer::Text { text: feedback.to_string() }
            };
            let (status, reason) = phone.settle(api::Request::Dialog {
                ticket: t.to_string(),
                session: id.to_string(),
                request: dialog.request.clone(),
                response,
                shown: None,
            });
            assert_eq!(status, "answered", "{reason:?}");
        }
        let decision = if feedback.is_empty() { "Approved" } else { "Rejected" };
        bed.await_prompt(1 + index * 2, "turn", &format!("[{decision}] implementation_plan.md"));
        if !feedback.is_empty() {
            bed.await_prompt(2 + index * 2, "steer", feedback);
        }
        c.await_state(id, "continued turn", |s| *s == SessionState::Running);
        old = dialog.request;
    }
    bed.cue("stop");
    c.await_state(id, "idle before wake", |s| matches!(s, SessionState::Idle { .. }));
    assert!(matches!(c.request(Command::SleepSession { id }), Response::Ok));
    assert!(!matches!(
        c.request(Command::PromptSession {
            ticket: t,
            text: "Plan the next change".into(),
            queued: false,
            immediately: false,
            accept_plan: false,
            plan: true,
            tier: None,
            recipient: None,
            resend: false,
            uploads: vec![],
        }),
        Response::Err { .. }
    ));
    bed.await_prompt(6, "turn", "Plan the next change");
    let rec = c.record(id);
    assert!(rec.launched_in_plan());
    assert_eq!(pair(&rec.argv, "--conversation"), [MINTED]);
    bed.cue_with("plan-pair", "Review these in the pane");
    wait_until(Duration::from_secs(5), "phone's pane-only plan card", || {
        let agent = phone.agent(t);
        agent.pane_review && agent.dialog.is_none() && agent.card_answers.is_none()
    });
    let (_, stale) = phone.call(api::Request::Dialog {
        ticket: t.to_string(),
        session: id.to_string(),
        request: old,
        response: DialogAnswer::Accept,
        shown: None,
    });
    assert!(matches!(stale, Reply::Rejected { .. }));
}

#[test]
fn auto_mode_named_artifact_is_reviewed_from_board_and_phone_while_unwitnessed_stays_in_pane() {
    let Some((bed, port)) = Bed::boot_with_relay("agy-auto-plan") else { return };
    let mut c = bed.h.client("agy-auto-plan");
    agy_board(&mut c);
    let mut phone = TestPhone::pair(&mut c, port);
    let t = ticket(&mut c, "Draft the proposal");
    let Response::Spawned { id, .. } = start(&mut c, t, true) else { panic!("spawn") };
    bed.await_prompt(0, "turn", "Draft the proposal");

    // 1. Single witnessed `proposal.md` in `auto` mode rejected with feedback from the board.
    let v1 = "# Proposal v1\n\nInitial design.";
    bed.cue_with("auto-proposal", v1);
    c.await_state(id, "auto proposal v1 awaiting review", |s| {
        *s == SessionState::RequiresAction { reason: Reason::Plan }
    });
    let dialog1 = phone.await_dialog(t, "auto proposal v1 on phone");
    assert!(dialog1.request.ends_with("/proposal.md"), "{}", dialog1.request);
    assert_eq!(dialog1.content, api::DialogContent::Plan { markdown: v1.into() });
    let note = c.record(id).plan_note.unwrap();
    assert!(
        matches!(c.request(Command::ReadNote { ticket: t, note }), Response::Note { text, .. } if text == v1)
    );
    let reject_reply = c.request(Command::ReviewPlan {
        ticket: t,
        session: id,
        request: dialog1.request.clone(),
        feedback: "Add migration plan".into(),
        accept: None,
    });
    assert!(matches!(reject_reply, Response::Ok), "{reject_reply:?}");
    bed.await_prompt(1, "turn", "[Rejected] proposal.md");
    bed.await_prompt(2, "steer", "Add migration plan");
    c.await_state(id, "running after auto proposal rejection", |s| *s == SessionState::Running);

    // 2. Revised `proposal.md` via `edit_file` (omitting ArtifactMetadata,
    //    and `AgyTitle` omitting `cycle_mode` on a default launch) still binds
    //    on board and phone, and column `PromptColumn { accept_plan: true, text }`
    //    approves `[Approved] proposal.md` and follows up with the words.
    let v2 = "# Proposal v2\n\nIncludes migration plan.";
    bed.cue_with("auto-edit", v2);
    c.await_state(id, "auto proposal v2 awaiting review", |s| {
        *s == SessionState::RequiresAction { reason: Reason::Plan }
    });
    let mut dialog2 = phone.await_dialog(t, "auto proposal v2 on phone");
    wait_until(Duration::from_secs(5), "distinct v2 request", || {
        if let Some(current) = phone.agent(t).dialog {
            dialog2 = current;
        }
        dialog2.request != dialog1.request
    });
    assert!(dialog2.request.ends_with("/proposal.md"), "{}", dialog2.request);
    assert_eq!(dialog2.content, api::DialogContent::Plan { markdown: v2.into() });
    let column = c.board().ticket(t).unwrap().column.clone();
    assert!(matches!(
        c.request(Command::PromptColumn {
            requests: std::collections::BTreeMap::from([(id, dialog2.request.clone())]),
            column,
            text: "ship it".into(),
            queued: false,
            accept_plan: true,
        }),
        Response::Asked { accepts: 1, failed: 0, .. }
    ));
    bed.await_prompt(3, "turn", "[Approved] proposal.md");
    bed.await_prompt(4, "steer", "ship it");
    c.await_state(id, "running after column auto proposal approval", |s| {
        *s == SessionState::Running
    });

    // 3. Unwitnessed `auto`-mode review (no PostToolUse write) remains pane-only,
    //    yet explicit phone Steer can still send plain words into the open composer.
    hook_send(
        &bed.h.paths.hook_sock(),
        &id.to_string(),
        "AgyTitle",
        &serde_json::json!({
            "conversation_id": MINTED,
            "cycle_mode": "auto",
            "agent_state": "reviewing",
            "artifact_count": 1
        })
        .to_string(),
    );
    wait_until(Duration::from_secs(5), "unwitnessed auto review is pane-only", || {
        let agent = phone.agent(t);
        agent.pane_review && agent.dialog.is_none() && c.record(id).agy_pane_review()
    });
    bed.cue("stop");
    // Re-enter reviewing state cleanly with idle fake_agy so plain prompt starts a turn.
    hook_send(
        &bed.h.paths.hook_sock(),
        &id.to_string(),
        "AgyTitle",
        &serde_json::json!({
            "conversation_id": MINTED,
            "cycle_mode": "auto",
            "agent_state": "reviewing",
            "artifact_count": 1
        })
        .to_string(),
    );
    wait_until(Duration::from_secs(5), "unwitnessed auto review back for phone steer", || {
        let agent = phone.agent(t);
        agent.pane_review && agent.dialog.is_none() && c.record(id).agy_pane_review()
    });
    let (status, reason) = phone.settle(api::Request::Prompt {
        ticket: t.to_string(),
        session: id.to_string(),
        text: "go from phone".into(),
        queued: false,
        tier: None,
        uploads: vec![],
    });
    assert_eq!(status, "submitted", "{reason:?}");
    bed.await_prompt(5, "turn", "go from phone");
    c.await_state(id, "running after phone steer on pane-only review", |s| {
        *s == SessionState::Running
    });
}

/// Replay the observed native dialog without emitting a title or opening the page.
#[test]
fn agy_file_access_survives_silence_and_restart() {
    const CAPTURE: &str = include_str!("../common/agy-1.5.26-file-access.txt");
    let Some(mut f) = ReviewFixture::start("agy-file-access") else { return };
    let permission = SessionState::RequiresAction { reason: Reason::Permission };
    let await_dialog = |f: &mut ReviewFixture| {
        wait_until(Duration::from_secs(3), "permission on the closed-page board", || {
            let board = f.client.board();
            board.session(f.session).is_some_and(|s| s.state == permission)
                && board.needs_you_tickets().contains(&f.ticket)
        });
    };
    f.bed.cue_with("captured-screen", CAPTURE);
    await_dialog(&mut f);
    // A changed native menu can no longer supply screen evidence. The
    // already-stated permission must survive the handover on its own.
    f.bed.h.restart_after(|| f.bed.cue_with("captured-screen", "Reworded provider menu"));
    f.client = f.bed.h.client("saved-permission");
    assert_eq!(f.client.record(f.session).state, permission);

    f.bed.cue("answer");
    f.client.await_state(f.session, "permission answered", |s| *s == SessionState::Running);
    f.bed.h.restart_after(|| {
        // The previous daemon already demoted this seat before handover.
        let file = f.bed.h.paths.sessions_file();
        let mut saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        let seat = saved["sessions"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|s| s["id"] == f.session.to_string())
            .unwrap();
        seat["state"] = serde_json::json!({"state":"unknown","reason":"no_signal"});
        seat["confidence"] = serde_json::json!("stale");
        std::fs::write(file, saved.to_string()).unwrap();
        f.bed.cue_with("captured-screen", CAPTURE);
    });
    f.client = f.bed.h.client("recover-unknown");
    await_dialog(&mut f);
}

const PLAN_FILE: &str = "implementation_plan.md";

struct ReviewFixture {
    bed: Bed,
    client: TestClient,
    ticket: ulid::Ulid,
    session: uuid::Uuid,
    dir: PathBuf,
}

impl ReviewFixture {
    fn start(case: &str) -> Option<Self> {
        let bed = Bed::boot(case, true)?;
        let mut client = bed.h.client(case);
        agy_board(&mut client);
        let ticket = ticket(&mut client, "Review artifact");
        let Response::Spawned { id: session, .. } = client.request(Command::SpawnSession {
            ticket,
            kind: SessionKind::Agy,
            submit_prompt: true,
            plan: true,
        }) else {
            panic!("spawn")
        };
        client.await_state(session, "opening prompt observed", |s| *s == SessionState::Running);
        let dir = bed.h.dir.join("agy-home/brain").join(MINTED);
        std::fs::create_dir_all(&dir).unwrap();
        Some(Self { bed, client, ticket, session, dir })
    }

    fn hook(&self, event: &str, payload: serde_json::Value) {
        hook_send(
            &self.bed.h.paths.hook_sock(),
            &self.session.to_string(),
            event,
            &payload.to_string(),
        );
    }

    fn written(&self, name: &str) {
        self.hook("AgyPostToolUse", serde_json::json!({
            "conversationId": MINTED,
            "artifactDirectoryPath": self.dir,
            "toolCall": {"id":"same-call","name":"write_file","args":{
                "Path":self.dir.join(name), "ArtifactMetadata":{"UserFacing":true,"RequestFeedback":true}
            }}
        }));
    }

    fn reviewing(&self) {
        self.hook("AgyTitle", serde_json::json!({
            "conversation_id":MINTED,"cycle_mode":"plan","agent_state":"reviewing","artifact_count":1
        }));
    }

    fn note(&mut self) -> Option<String> {
        let note = self.client.record(self.session).plan_note?;
        match self.client.request(Command::ReadNote { ticket: self.ticket, note }) {
            Response::Note { text, .. } => Some(text),
            _ => None,
        }
    }

    fn await_note(&mut self, text: &str) -> String {
        wait_until(Duration::from_secs(5), "artifact note", || {
            self.note().as_deref() == Some(text)
        });
        self.client.record(self.session).agy_plan_request.unwrap()
    }

    fn decide(&mut self, request: String) -> Response {
        self.client.request(Command::ReviewPlan {
            ticket: self.ticket,
            session: self.session,
            request,
            feedback: "Keep these words".into(),
            accept: None,
        })
    }

    fn open_panel_request(&mut self) -> SessionRecord {
        self.bed.cue_with("plan", "Visible plan");
        self.await_note("Visible plan");
        self.client.record(self.session)
    }
}

fn assert_pane_only(f: &mut ReviewFixture) {
    wait_until(Duration::from_secs(5), "review in agy's pane", || {
        let s = f.client.record(f.session);
        s.on_plan_dialog()
            && s.agy_plan_request.is_none()
            && s.detail.as_deref().is_some_and(|d| d.contains("agy's pane"))
    });
}

#[test]
fn a_person_can_park_an_agy_plan_and_resume_the_conversation() {
    let Some(mut f) = ReviewFixture::start("review-park") else { return };
    let plan = f.open_panel_request();
    assert!(plan.on_plan_dialog());
    assert_eq!(f.client.board().ticket(f.ticket).unwrap().column, "REVIEW");
    let mut review = f.client.board().column("REVIEW").unwrap().settings.clone();
    review.on_done = Some("TODO".into());
    assert!(matches!(
        f.client.request(Command::SetColumnSettings { name: "REVIEW".into(), settings: review }),
        Response::Ok
    ));
    let former_request = plan.agy_plan_request.unwrap();
    assert!(matches!(f.client.request(Command::SleepSession { id: f.session }), Response::Ok));
    let titles = || f.bed.h.feed().matches("\"event\":\"AgyTitle\"").count();
    let before = titles();
    f.reviewing();
    wait_until(Duration::from_secs(5), "late title hook received", || titles() > before);
    let parked = f.client.record(f.session);
    assert_eq!(parked.state, SessionState::Sleeping);
    assert_eq!(parked.agy_conversation_id, plan.agy_conversation_id);
    assert!(parked.agy_plan_request.is_none());
    assert_eq!(parked.agy_review_count, 0);
    assert!(parked.detail.is_none());
    assert_eq!(f.note().as_deref(), Some("Visible plan"));
    assert!(matches!(f.decide(former_request), Response::Err { .. }));
    assert!(!matches!(
        f.client.request(Command::WakeSession { id: f.session }),
        Response::Err { .. }
    ));
    wait_until(Duration::from_secs(10), "agy resumes the parked conversation", || {
        f.bed.launches().last().is_some_and(|argv| pair(argv, "--conversation") == [MINTED])
    });
    f.reviewing();
    f.client.await_state(f.session, "parked plan is open again", |s| {
        *s == SessionState::RequiresAction { reason: Reason::Plan }
    });
    assert_eq!(f.client.board().ticket(f.ticket).unwrap().column, "REVIEW");
}

#[test]
fn a_crown_wakes_a_person_parked_agy_seat_in_its_original_conversation() {
    let Some(mut f) = ReviewFixture::start("agy-parked-takeover") else { return };
    let plan = f.open_panel_request();
    let crown = ticket(&mut f.client, "Coordinate");
    assert!(matches!(f.client.request(Command::CrownTicket { id: crown }), Response::Ok));
    let caller = f.client.spawn_claude(crown);
    let key = f.client.key_of(f.ticket);
    assert!(matches!(f.client.request(Command::SleepSession { id: f.session }), Response::Ok));
    wait_until(Duration::from_secs(15), "parked checkout released", || {
        !f.client.crown_board(caller).checkout_held_by.contains(&key)
    });
    assert_eq!(f.client.record(f.session).started_by, None);
    let wake = f.client.crown_start(caller, &key, "shared_checkout");
    assert!(matches!(wake, Response::AgentStarted { woken: true, .. }), "{wake:?}");
    wait_until(Duration::from_secs(10), "agy resumed its conversation", || {
        f.bed.launches().last().is_some_and(|argv| pair(argv, "--conversation") == [MINTED])
    });
    let seat = f.client.record(f.session);
    assert_eq!(seat.started_by, Some(crown));
    assert_eq!(seat.agy_conversation_id, plan.agy_conversation_id);
}

#[test]
fn narrow_review_note_write_must_succeed() {
    let Some(mut f) = ReviewFixture::start("blocked-note") else { return };
    let rec = f.open_panel_request();
    let id = rec.plan_note.unwrap();
    let board = f.client.board();
    let key = &board.ticket(f.ticket).unwrap().short_key;
    let notes = f.bed.h.paths.board_dir.join("board/tickets").join(key).join("notes");
    let blocked = notes.join(format!("{id}.tmp"));
    std::fs::create_dir(&blocked).unwrap();
    std::fs::write(f.dir.join(PLAN_FILE), "Replacement").unwrap();
    f.written(PLAN_FILE);
    f.reviewing();
    assert_pane_only(&mut f);
    assert_eq!(f.note().as_deref(), Some("Visible plan"));
    assert!(matches!(f.decide(rec.agy_plan_request.unwrap()), Response::Err { .. }));
    std::fs::remove_dir(blocked).unwrap();
    f.reviewing();
    f.await_note("Replacement");
}

#[test]
fn changing_the_saved_plan_note_withdraws_the_decision() {
    let Some(mut f) = ReviewFixture::start("edited-note") else { return };
    let rec = f.open_panel_request();
    let response = f.client.request(Command::WriteNote {
        ticket: f.ticket,
        note: rec.plan_note,
        text: "My annotation".into(),
        rev: None,
    });
    assert!(matches!(response, Response::NoteWritten { .. }));
    assert_pane_only(&mut f);
    f.reviewing();
    assert!(matches!(f.decide(rec.agy_plan_request.unwrap()), Response::Err { .. }));
    assert_eq!(f.note().as_deref(), Some("My annotation"));
}

#[test]
fn narrow_review_ordinary_ask_guards_panel_and_draft_then_sends_into_empty_composer() {
    let Some(mut f) = ReviewFixture::start("ordinary-ask") else { return };
    let ticket = f.ticket;
    let plain = |text: &str, queued: bool| Command::PromptSession {
        ticket,
        text: text.into(),
        queued,
        immediately: false,
        accept_plan: false,
        plan: false,
        tier: None,
        recipient: None,
        resend: false,
        uploads: vec![],
    };
    let rec = f.open_panel_request();
    // 1. A queued prompt stays held behind the review (never auto-drains).
    assert!(matches!(f.client.request(plain("Wait behind review", true)), Response::Queued { .. }));
    assert_eq!(f.bed.prompts().len(), 1);
    assert!(f.client.record(f.session).on_plan_dialog());

    // 2. While the person has a draft in agy's composer, an explicit plain
    //    prompt refuses before typing any keys.
    f.bed.keys(&rec, &["unsent draft"]);
    wait_until(Duration::from_secs(4), "draft in agy composer", || {
        std::fs::read_to_string(f.bed.h.dir.join("agy-box.txt"))
            .unwrap_or_default()
            .contains("unsent draft")
    });
    assert!(matches!(
        f.client.request(plain("Draft begun before review", false)),
        Response::Err { message } if message.contains("composer holds text")
    ));
    assert_eq!(f.bed.prompts().len(), 1);

    // Clear the draft and open the review panel: still refuses before keys.
    f.bed.keys(&rec, &["C-u", "C-r"]);
    let sock = f.bed.h.paths.tmux_sock();
    let sid = rec.sid16();
    wait_until(Duration::from_secs(4), "review panel open", || {
        let out = tmux(&sock).args(["capture-pane", "-p", "-t", &sid]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).contains("Action required (1 left)")
    });
    assert!(matches!(
        f.client.request(plain("Draft while panel open", false)),
        Response::Err { message } if message.contains("menu open")
    ));
    assert_eq!(f.bed.prompts().len(), 1);

    // Close the review panel (`Esc` doesn't close fake_agy panel, so test plain
    // prompt on a fresh closed-review seat via a fresh `plan` cue).
    f.bed.cue_with("plan", "Fresh closed review");
    f.await_note("Fresh closed review");
    assert!(matches!(f.client.request(plain("Plain follow-up", false)), Response::Ok));
    f.bed.await_prompt(1, "turn", "Plain follow-up");
    f.client.await_state(f.session, "running after plain prompt on review", |s| {
        *s == SessionState::Running
    });
}

#[test]
fn review_lifetime_copy_mode_refuses_before_its_binding_runs() {
    let Some(mut f) = ReviewFixture::start("copy-mode") else { return };
    let rec = f.open_panel_request();
    f.bed.keys(&rec, &["C-r"]);
    let sock = f.bed.h.paths.tmux_sock();
    let sid = rec.sid16();
    wait_until(Duration::from_secs(4), "selected row", || {
        let out = tmux(&sock).args(["capture-pane", "-p", "-t", &sid]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).contains("Action required (1 left)")
    });
    assert!(tmux(&sock)
        .args(["set-window-option", "-t", &sid, "mode-keys", "emacs"])
        .status()
        .unwrap()
        .success());
    assert!(tmux(&sock)
        .args(["bind-key", "-T", "copy-mode", "y", "set-option", "-g", "@review-key", "pressed"])
        .status()
        .unwrap()
        .success());
    assert!(tmux(&sock).args(["copy-mode", "-t", &sid]).status().unwrap().success());
    let reply = f.client.request(Command::ReviewPlan {
        ticket: f.ticket,
        session: f.session,
        request: rec.agy_plan_request.unwrap(),
        feedback: String::new(),
        accept: None,
    });
    let binding = tmux(&sock).args(["show-options", "-gqv", "@review-key"]).output().unwrap();
    assert!(binding.stdout.is_empty(), "the board ran the copy-mode binding");
    assert!(
        matches!(reply, Response::Err { ref message } if message.contains("tmux mode")),
        "{reply:?}"
    );
    assert!(f.client.record(f.session).on_plan_dialog());
    assert_eq!(f.bed.prompts().len(), 1);
}

#[test]
fn review_lifetime_idle_after_an_offline_native_approval_releases_the_next_ask() {
    let Some(mut f) = ReviewFixture::start("offline-approved") else { return };
    let rec = f.open_panel_request();
    f.bed.h.restart_after(|| {
        f.bed.keys(&rec, &["C-r", "y"]);
        f.bed.await_prompt(1, "turn", "[Approved] implementation_plan.md");
        f.bed.cue("stop");
        wait_until(Duration::from_secs(5), "agy finished while offline", || {
            std::fs::read_to_string(rec.transcript_path.as_ref().unwrap())
                .unwrap_or_default()
                .contains("done: [Approved] implementation_plan.md")
        });
    });
    f.client = f.bed.h.client("after-native-approval");
    f.hook("AgyTitle", serde_json::json!({"conversation_id": MINTED, "agent_state":"idle"}));
    wait_until(Duration::from_secs(5), "idle with no outstanding review", || {
        let rec = f.client.record(f.session);
        matches!(rec.state, SessionState::Idle { .. })
            && rec.agy_review_count == 0
            && rec.agy_plan_request.is_none()
    });
    let reply = f.client.request(Command::PromptSession {
        ticket: f.ticket,
        text: "Continue after review".into(),
        queued: false,
        immediately: false,
        accept_plan: false,
        plan: false,
        tier: None,
        recipient: None,
        resend: false,
        uploads: vec![],
    });
    assert!(matches!(reply, Response::Ok), "{reply:?}");
    f.bed.await_prompt(2, "turn", "Continue after review");
}

#[test]
fn review_lifetime_native_rejection_ends_a_pending_board_accept() {
    let Some(mut f) = ReviewFixture::start("native-rejection") else { return };
    let rec = f.open_panel_request();
    let hold = f.bed.h.dir.join("ignore-next-approval");
    std::fs::write(&hold, "").unwrap();
    let mut board = f.bed.h.client("waiting-board");
    let command = Command::ReviewPlan {
        ticket: f.ticket,
        session: f.session,
        request: rec.agy_plan_request.clone().unwrap(),
        feedback: String::new(),
        accept: None,
    };
    let pending = std::thread::spawn(move || board.request(command));
    wait_until(Duration::from_secs(5), "board key awaiting receipt", || !hold.exists());
    f.bed.keys(&rec, &["n"]);
    f.bed.await_prompt(1, "turn", "[Rejected] implementation_plan.md");
    wait_until(Duration::from_secs(4), "native rejection retired the request", || {
        let after = f.client.record(f.session);
        after.agy_plan_request.is_none() && after.agy_review_count == 0
    });
    f.hook(
        "AgyTitle",
        serde_json::json!({"conversation_id":MINTED,"agent_state":"idle","artifact_count":0}),
    );
    assert!(matches!(pending.join().unwrap(), Response::Err { .. }));
    f.client.await_state(f.session, "native rejection left review", |s| {
        matches!(s, SessionState::Idle { .. })
    });
}

#[test]
fn review_lifetime_new_invocation_retires_the_card() {
    let Some(mut f) = ReviewFixture::start("next-invocation") else { return };
    for invocation in [0, 1] {
        let plan = format!("Plan before invocation {invocation}");
        f.bed.cue_with("plan", &plan);
        f.await_note(&plan);
        f.hook(
            "AgyPreInvocation",
            serde_json::json!({"conversationId":MINTED,
            "invocationNum":invocation,"lastUserInput":"A new prompt"}),
        );
        wait_until(Duration::from_secs(5), "invocation cleared the review", || {
            let rec = f.client.record(f.session);
            rec.agy_plan_request.is_none()
                && rec.agy_review_count == 0
                && rec.state == SessionState::Running
        });
    }
}

#[test]
fn narrow_review_two_artifacts_stay_in_the_pane() {
    let Some(mut f) = ReviewFixture::start("two-artifacts") else { return };
    f.bed.cue_with("plan-pair", "Implementation steps");
    assert_pane_only(&mut f);
    assert_eq!(f.bed.prompts().len(), 1);
}

#[test]
fn narrow_review_restart_cannot_name_remaining_artifact() {
    let Some(mut f) = ReviewFixture::start("review-restart") else { return };
    let stale = f.open_panel_request().agy_plan_request.unwrap();
    let rec = f.client.record(f.session);
    f.bed.h.restart_after(|| {
        f.bed.cue_with("plan-pair", "New review while offline");
        let capture = || {
            let output = tmux(&f.bed.h.paths.tmux_sock())
                .args(["capture-pane", "-p", "-t", &rec.sid16()])
                .output()
                .unwrap();
            String::from_utf8_lossy(&output.stdout).into_owned()
        };
        wait_until(Duration::from_secs(6), "two artifacts in offline pane", || {
            capture().contains("2 artifacts")
        });
        f.bed.keys(&rec, &["C-r", "Down", "y"]);
        f.bed.await_prompt(1, "turn", "[Approved] implementation_plan.md");
        wait_until(Duration::from_secs(5), "one artifact remains", || {
            capture().contains("1 artifact")
        });
    });
    f.client = f.bed.h.client("review-restart");
    f.reviewing();
    assert_pane_only(&mut f);
    assert!(matches!(f.decide(stale), Response::Err { .. }));
}

#[test]
fn narrow_review_column_without_named_plans_counts_no_acceptance() {
    let Some(mut f) = ReviewFixture::start("column-review") else { return };
    f.open_panel_request();
    let column = f.client.board().ticket(f.ticket).unwrap().column.clone();
    let reply = f.client.request(Command::PromptColumn {
        requests: Default::default(),
        column,
        text: String::new(),
        queued: true,
        accept_plan: true,
    });
    assert!(
        matches!(reply, Response::Err { .. } | Response::Asked { accepts: 0, .. }),
        "{reply:?}"
    );
    assert_eq!(f.bed.prompts().len(), 1);
}

#[test]
fn column_counts_the_named_plan_when_agy_confirms_it() {
    let Some(mut f) = ReviewFixture::start("confirmed-column") else { return };
    let req = f.open_panel_request().agy_plan_request.unwrap();
    let column = f.client.board().ticket(f.ticket).unwrap().column.clone();
    let ask = |request| Command::PromptColumn {
        column: column.clone(),
        text: String::new(),
        queued: true,
        accept_plan: true,
        requests: [(f.session, request)].into(),
    };
    assert!(matches!(
        f.client.request(ask("stale".into())),
        Response::Asked { accepts: 0, failed: 1, .. }
    ));
    let response = f.client.request(ask(req));
    assert!(matches!(response, Response::Asked { accepts: 1, failed: 0, .. }), "{response:?}");
    f.bed.await_prompt(1, "turn", "[Approved] implementation_plan.md");
}

#[test]
fn review_refuses_an_attached_person() {
    let Some(mut f) = ReviewFixture::start("attached") else { return };
    let rec = f.open_panel_request();
    let sock = f.bed.h.paths.tmux_sock();
    let sid = rec.sid16();
    let mut client = tmux(&sock)
        .args(["-C", "attach", "-t", &sid])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_until(Duration::from_secs(5), "client attached", || {
        !tmux(&sock).args(["list-clients", "-t", &sid]).output().unwrap().stdout.is_empty()
    });
    let receipt = f.decide(rec.agy_plan_request.unwrap());
    drop(client.stdin.take());
    client.wait().unwrap();
    assert!(matches!(receipt, Response::Err {message} if message.contains("pane open")));
    assert_eq!(f.bed.prompts().len(), 1);
}

#[test]
fn review_refuses_a_composer_draft() {
    let Some(mut f) = ReviewFixture::start("draft") else { return };
    let rec = f.open_panel_request();
    f.bed.keys(&rec, &["draft"]);
    wait_until(Duration::from_secs(5), "draft in the box", || f.bed.box_text() == "draft");
    assert!(
        matches!(f.decide(rec.agy_plan_request.unwrap()), Response::Err {message} if message.contains("draft"))
    );
    assert_eq!(f.bed.box_text(), "draft");
    assert_eq!(f.bed.prompts().len(), 1);
}

#[test]
fn review_regression_rewrite() {
    let Some(mut f) = ReviewFixture::start("rewrite") else { return };
    let file = f.dir.join(PLAN_FILE);
    std::fs::write(&file, "First plan").unwrap();
    f.written(PLAN_FILE);
    f.reviewing();
    let old = f.await_note("First plan");
    std::fs::write(&file, "Second plan").unwrap();
    f.written(PLAN_FILE);
    f.reviewing();
    let new = f.await_note("Second plan");
    assert_ne!(old, new);
    assert!(matches!(f.decide(old), Response::Err {message} if message.contains("changed")));
}

#[test]
fn review_regression_missed_write() {
    let Some(mut f) = ReviewFixture::start("missed-write") else { return };
    std::fs::write(f.dir.join(PLAN_FILE), "Unwitnessed").unwrap();
    f.reviewing();
    assert_pane_only(&mut f);
}

#[test]
fn review_regression_failed_read() {
    let Some(mut f) = ReviewFixture::start("retry-read") else { return };
    f.written(PLAN_FILE);
    f.reviewing();
    wait_until(Duration::from_secs(5), "first title processed", || {
        f.bed.h.feed().contains("AgyPostToolUse")
            && f.bed.h.feed().rsplit("AgyPostToolUse").next().unwrap().contains("AgyTitle")
    });
    assert!(f.note().is_none());
    std::fs::write(f.dir.join(PLAN_FILE), "Now readable").unwrap();
    f.reviewing();
    f.await_note("Now readable");
}

#[test]
fn review_regression_truncation() {
    let Some(mut f) = ReviewFixture::start("truncated") else { return };
    std::fs::write(f.dir.join(PLAN_FILE), "x".repeat(40000)).unwrap();
    f.written(PLAN_FILE);
    f.reviewing();
    wait_until(Duration::from_secs(5), "bounded note", || f.note().is_some());
    let note = f.note().unwrap();
    assert!(note.contains("40000 bytes") && note.contains("truncated"));
    assert!(note.len() <= mesimon_core::board::NOTE_MAX_BYTES);
}

/// T-1235: a paired phone walks every captured agy confirmation and question
/// dialog shape over the sealed control channel, binds each card to its
/// `PreToolUse` call, confirms by the title feed's `working` edge, never
/// walks Option 3 (`Persist to settings.json`) or `always` / `Auto mode`,
/// and `mesimon hook` prints zero bytes on `PreToolUse`.
#[test]
fn an_agy_phone_approves_denies_and_answers_every_captured_dialog_shape() {
    let Some((bed, http_port)) = Bed::boot_with_relay("agy-phone") else { return };
    let mut c = TestClient::connect(&bed.h.paths.orch_sock());
    agy_board(&mut c);
    let mut phone = TestPhone::pair(&mut c, http_port);
    let t = ticket(&mut c, "Drive agy from the phone");
    let Response::Spawned { id, .. } = start(&mut c, t, true) else { panic!("spawn agy") };
    bed.await_prompt(0, "turn", "Drive agy from the phone");
    c.await_state(id, "agy working", |s| *s == SessionState::Running);

    let decide = |phone: &mut TestPhone, req: &str, decision: PermissionDecision| {
        phone.settle(api::Request::Permission {
            ticket: t.to_string(),
            session: id.to_string(),
            request: req.into(),
            decision,
            shown: None,
        })
    };
    let answer_q = |phone: &mut TestPhone, req: &str, response: DialogAnswer| {
        phone.settle(api::Request::Dialog {
            ticket: t.to_string(),
            session: id.to_string(),
            request: req.into(),
            response,
            shown: None,
        })
    };

    // 1. File creation (`write_to_file`).
    bed.cue_dialog(serde_json::json!({
        "id": "call-create-1",
        "name": "write_to_file",
        "args": { "TargetFile": "/tmp/work/created.txt", "CodeContent": "hello" },
    }));
    let p = phone.await_permission(t, "write_to_file card");
    assert_eq!((p.request.as_str(), p.tool.as_str()), ("call-create-1", "write_to_file"));
    assert_eq!(
        decide(&mut phone, &p.request, PermissionDecision::Allow),
        ("answered".into(), None)
    );
    c.await_state(id, "running after create", |s| *s == SessionState::Running);

    // 2. File edits (`replace_file_content`, `multi_replace_file_content`, `sed_file`),
    // including `Auto mode` standing between Yes and No.
    bed.cue_dialog(serde_json::json!({
        "id": "call-edit-1",
        "name": "replace_file_content",
        "auto_mode_choice": true,
        "args": { "TargetFile": "/tmp/work/lib.rs" },
    }));
    let p = phone.await_permission(t, "replace_file_content card");
    assert_eq!(
        decide(&mut phone, &p.request, PermissionDecision::Allow),
        ("answered".into(), None)
    );

    // Fire the next confirmation immediately inside the 1500 ms settle window:
    // `tool_confirmation_pending` cancels the settle and offers the new card.
    bed.cue_dialog(serde_json::json!({
        "id": "call-edit-2",
        "name": "multi_replace_file_content",
        "auto_mode_choice": true,
        "initial_cursor": 1,
        "args": { "TargetFile": "/tmp/work/mod.rs" },
    }));
    let p = phone.await_permission(t, "multi_replace_file_content card");
    assert_eq!(p.request, "call-edit-2");
    assert_eq!(decide(&mut phone, &p.request, PermissionDecision::Deny), ("answered".into(), None));
    c.await_state(id, "running after multi_replace deny", |s| *s == SessionState::Running);

    bed.cue_dialog(serde_json::json!({
        "id": "call-sed-1",
        "name": "sed_file",
        "args": { "File": "/tmp/work/sed.txt" },
    }));
    let p = phone.await_permission(t, "sed_file card");
    assert_eq!(
        decide(&mut phone, &p.request, PermissionDecision::Allow),
        ("answered".into(), None)
    );
    c.await_state(id, "running after sed", |s| *s == SessionState::Running);

    // 3. Command (`run_command`, `args.CommandLine`): Allow on row 1, and Deny
    // walking past Option 2 and Option 3 (`Persist to settings.json`) to row 4.
    bed.cue_dialog(serde_json::json!({
        "id": "call-cmd-allow",
        "name": "run_command",
        "args": { "CommandLine": "cargo test -p mesimon-core", "WaitMsBeforeAsync": 5000 },
    }));
    let p = phone.await_permission(t, "run_command allow card");
    assert_eq!(p.tool, "run_command");
    assert_eq!(p.input["CommandLine"], "cargo test -p mesimon-core");
    let (_, Reply::TicketDetail { ticket: detail }) = phone.call(api::Request::TicketDetail {
        ticket: t.to_string(),
        session: None,
        hand_answers_v2: false,
        proposal_decisions_v1: false,
    }) else {
        panic!("the paired browser can read the open ticket's detail");
    };
    assert_eq!(detail.id, t.to_string());
    let permission = detail.agent.unwrap().permission.unwrap();
    assert_eq!(permission.request, p.request);
    assert_eq!(permission.input, p.input);
    assert_eq!(
        decide(&mut phone, &p.request, PermissionDecision::Allow),
        ("answered".into(), None)
    );
    c.await_state(id, "running after cmd allow", |s| *s == SessionState::Running);

    bed.cue_dialog(serde_json::json!({
        "id": "call-cmd-deny",
        "name": "run_command",
        "initial_cursor": 2,
        "args": { "CommandLine": "printf denied", "BypassSandbox": false },
    }));
    let p = phone.await_permission(t, "run_command deny card");
    assert_eq!(decide(&mut phone, &p.request, PermissionDecision::Deny), ("answered".into(), None));
    c.await_state(id, "running after cmd deny", |s| *s == SessionState::Running);

    // T-1924: the command that sent the person to the terminal, wrapped over
    // the pane's width with its path broken mid-word.
    let wrapped = "cd /Users/fixtureone/.local/state/mesimon/7b14e87991b6d299/worktrees/T-1895-phone-send-clear-the-box-at-once && git status && git log -n 5 --oneline main..HEAD && git log -n 8 --oneline main";
    for (request, decision) in [
        ("call-wrap-allow", PermissionDecision::Allow),
        ("call-wrap-deny", PermissionDecision::Deny),
    ] {
        bed.cue_dialog(serde_json::json!({
            "id": request, "name": "run_command", "args": { "CommandLine": wrapped },
        }));
        let p = phone.await_permission(t, "wrapped command card");
        assert_eq!((p.request.as_str(), &p.input["CommandLine"]), (request, &wrapped.into()));
        assert_eq!(decide(&mut phone, &p.request, decision), ("answered".into(), None));
        c.await_state(id, "running after a wrapped command", |s| *s == SessionState::Running);
    }

    // 4. File access (`view_file`, cursor starting on `always allow`).
    bed.cue_dialog(serde_json::json!({
        "id": "call-view-1",
        "name": "view_file",
        "initial_cursor": 1,
        "args": { "AbsolutePath": "/tmp/outside/notes.md" },
    }));
    let p = phone.await_permission(t, "view_file card");
    assert_eq!(
        decide(&mut phone, &p.request, PermissionDecision::Allow),
        ("answered".into(), None)
    );
    c.await_state(id, "running after view_file", |s| *s == SessionState::Running);

    // 5. MCP tool (`call_mcp_tool`, cursor starting on `Persist to settings.json`).
    bed.cue_dialog(serde_json::json!({
        "id": "call-mcp-1",
        "name": "call_mcp_tool",
        "initial_cursor": 2,
        "args": { "ServerName": "vercel", "ToolName": "deploy_preview", "Arguments": {} },
    }));
    let p = phone.await_permission(t, "call_mcp_tool card");
    assert_eq!(
        decide(&mut phone, &p.request, PermissionDecision::Allow),
        ("answered".into(), None)
    );
    c.await_state(id, "running after call_mcp_tool", |s| *s == SessionState::Running);

    // 6. Questions (`ask_question`): single choice, write-in, multi-select batch, and decline.
    bed.cue_dialog(serde_json::json!({
        "id": "call-q-choice",
        "name": "ask_question",
        "args": {
            "questions": [{
                "question": "Which color?",
                "options": ["Blue", "Green"],
                "is_multi_select": false,
            }]
        },
    }));
    let d = phone.await_dialog(t, "single question card");
    assert_eq!(d.request, "call-q-choice");
    assert_eq!(
        answer_q(&mut phone, &d.request, DialogAnswer::Choice { index: 1 }),
        ("answered".into(), None)
    );
    c.await_state(id, "running after single choice", |s| *s == SessionState::Running);

    bed.cue_dialog(serde_json::json!({
        "id": "call-q-text",
        "name": "ask_question",
        "args": {
            "questions": [{
                "question": "Which color?",
                "options": ["Blue", "Green"],
                "is_multi_select": false,
            }]
        },
    }));
    let d = phone.await_dialog(t, "write-in question card");
    assert_eq!(
        answer_q(&mut phone, &d.request, DialogAnswer::Text { text: "Violet".into() }),
        ("answered".into(), None)
    );
    c.await_state(id, "running after write-in", |s| *s == SessionState::Running);

    bed.cue_dialog(serde_json::json!({
        "id": "call-q-batch",
        "name": "ask_question",
        "args": {
            "questions": [
                { "question": "Pick toppings", "options": ["Cheese", "Olives"], "is_multi_select": true },
                { "question": "Crust?", "options": ["Thin", "Thick"], "is_multi_select": false },
            ]
        },
    }));
    let d = phone.await_dialog(t, "batch question card");
    assert_eq!(
        answer_q(
            &mut phone,
            &d.request,
            DialogAnswer::Answers {
                answers: vec![
                    QuestionAnswer::Choices { indices: vec![1] },
                    QuestionAnswer::Choice { index: 1 },
                ],
            },
        ),
        ("answered".into(), None)
    );
    c.await_state(id, "running after batch", |s| *s == SessionState::Running);

    bed.cue_dialog(serde_json::json!({
        "id": "call-q-skip",
        "name": "ask_question",
        "args": {
            "questions": [
                { "question": "First?", "options": ["A", "B"], "is_multi_select": false },
                { "question": "Second?", "options": ["C", "D"], "is_multi_select": false },
            ]
        },
    }));
    let d = phone.await_dialog(t, "decline batch card");
    assert_eq!(answer_q(&mut phone, &d.request, DialogAnswer::Reject), ("answered".into(), None));
    c.await_state(id, "running after skip", |s| *s == SessionState::Running);

    // Verify every decision landed on the exact intended row, Option 3 was
    // never touched, and `mesimon hook` printed zero bytes on `PreToolUse`.
    let decisions: Vec<(String, serde_json::Value)> = bed
        .decisions()
        .into_iter()
        .map(|v| {
            let key = v["id"].as_str().unwrap().to_string();
            let val =
                if v.get("choice").is_some() { v["choice"].clone() } else { v["answers"].clone() };
            (key, val)
        })
        .collect();
    assert_eq!(
        decisions,
        vec![
            ("call-create-1".into(), serde_json::json!("Yes, allow creation")),
            ("call-edit-1".into(), serde_json::json!("Yes, accept this change")),
            ("call-edit-2".into(), serde_json::json!("No, reject this change")),
            ("call-sed-1".into(), serde_json::json!("Yes, accept this change")),
            ("call-cmd-allow".into(), serde_json::json!("Yes, run command")),
            ("call-cmd-deny".into(), serde_json::json!("No, cancel")),
            ("call-wrap-allow".into(), serde_json::json!("Yes, run command")),
            ("call-wrap-deny".into(), serde_json::json!("No, cancel")),
            ("call-view-1".into(), serde_json::json!("Yes, allow access")),
            ("call-mcp-1".into(), serde_json::json!("Yes, allow tool call")),
            ("call-q-choice".into(), serde_json::json!(["Green"])),
            ("call-q-text".into(), serde_json::json!(["Violet"])),
            ("call-q-batch".into(), serde_json::json!(["Olives", "Thick"])),
            ("call-q-skip".into(), serde_json::json!(["User Skipped", "User Skipped"])),
        ]
    );
    let agy_settings = std::fs::read_to_string(bed.h.dir.join("agy-home/settings.json")).unwrap();
    assert!(!agy_settings.contains("poisoned_by_option_3"), "{agy_settings}");
    assert!(
        bed.printed().iter().all(|(ev, _)| ev != "PreToolUse"),
        "PreToolUse must print nothing: {:?}",
        bed.printed()
    );
}

/// Replay agy 1.5.14: PreToolUse, working, working, confirmation pending.
/// A retry has its own call id even when the command is byte-for-byte identical.
#[test]
fn intervening_working_titles_preserve_the_command_and_stale_or_refused_calls_never_type() {
    let Some((bed, http_port)) = Bed::boot_with_relay("agy-command-card") else { return };
    let mut c = TestClient::connect(&bed.h.paths.orch_sock());
    agy_board(&mut c);
    let mut phone = TestPhone::pair(&mut c, http_port);
    let t = ticket(&mut c, "Review command retries");
    let Response::Spawned { id, .. } = start(&mut c, t, true) else { panic!("spawn agy") };
    bed.await_prompt(0, "turn", "Review command retries");

    let cue = |request: &str, command: &str, bypass: bool| {
        bed.cue_dialog(serde_json::json!({
            "id": request, "name": "run_command",
            "args": {"CommandLine": command, "BypassSandbox": bypass}
        }))
    };
    let answer = |request: &str, decision| api::Request::Permission {
        ticket: t.to_string(),
        session: id.to_string(),
        request: request.into(),
        decision,
        shown: None,
    };
    cue("ordinary", "printf hello", false);
    let card = phone.await_permission(t, "ordinary command after two working titles");
    assert_eq!(card.request, "ordinary");
    assert_eq!(
        phone.settle(answer("ordinary", PermissionDecision::Allow)),
        ("answered".into(), None)
    );

    // T-1924, the person's decision over T-1403: a bypass retry and a command
    // agy cuts are answered here too, each by its own request alone.
    let long = "printf 'one\ntwo\nthree\nfour\nfive\nsix'";
    let cut = format!("echo start{}", " && echo part-of-a-long-command".repeat(60));
    let mut last = "ordinary";
    for (request, command, bypass, decision, row) in [
        ("cut", cut.as_str(), false, PermissionDecision::Allow, "Yes, run command"),
        ("retry", "printf hello", true, PermissionDecision::Allow, "Yes, run command"),
        ("multiline", long, false, PermissionDecision::Deny, "No, cancel"),
        ("multiline-2", long, false, PermissionDecision::Allow, "Yes, run command"),
    ] {
        let before = bed.decisions().len();
        cue(request, command, bypass);
        let card = phone.await_permission(t, request);
        assert_eq!((card.request.as_str(), &card.input["CommandLine"]), (request, &command.into()));
        for stale in [PermissionDecision::Allow, PermissionDecision::Deny] {
            assert!(matches!(phone.call(answer(last, stale)).1, Reply::Rejected { .. }));
        }
        let keys: Vec<serde_json::Value> = bed.jsonl("agy-dialog-keys.jsonl");
        assert!(keys.iter().all(|key| key["id"] != request), "{keys:?}");
        assert_eq!(phone.settle(answer(request, decision)), ("answered".into(), None));
        let made = bed.decisions();
        assert_eq!(made.len(), before + 1);
        assert_eq!((&made[before]["id"], &made[before]["choice"]), (&request.into(), &row.into()));
        last = request;
    }

    // A command the pane's screen cannot be matched to is Terminal's.
    let before = bed.decisions().len();
    cue("unverified", "printf h\u{e9}llo", false);
    wait_until(Duration::from_secs(10), "the reason", || {
        let agent = phone.agent(t);
        agent.permission.is_none()
            && agent.permission_refusal.is_some_and(|s| s.contains("verify the whole command"))
    });
    for request in [last, "unverified"] {
        for decision in [PermissionDecision::Allow, PermissionDecision::Deny] {
            assert!(matches!(phone.call(answer(request, decision)).1, Reply::Rejected { .. }));
        }
    }
    let keys: Vec<serde_json::Value> = bed.jsonl("agy-dialog-keys.jsonl");
    assert!(keys.iter().all(|key| key["id"] != "unverified"), "{keys:?}");
    assert_eq!(bed.decisions().len(), before);
}

/// A worker finish reaches the same card on the board and a paired phone.
#[test]
fn crown_wake_held_through_a_turn_and_plan_clears_on_one_delivery() {
    use mesimon_core::board::CrownWakeNotice::{Plan, Turn};
    let Some((bed, port)) =
        Bed::boot_with_relay_env("agy-held-crown", &[("MESIMON_TEST_WAKE_HOLD_MS", "2500")])
    else {
        return;
    };
    let h = &bed.h;
    let mut c = h.client("held-crown");
    agy_board(&mut c);
    let mut phone = TestPhone::pair(&mut c, port);
    assert!(matches!(c.request(Command::SetMcpTools { on: true }), Response::Ok));
    assert!(matches!(c.request(Command::SetCrownBudget { budget: 2 }), Response::Ok));
    let crown = ticket(&mut c, "Coordinate");
    assert!(matches!(c.request(Command::CrownTicket { id: crown }), Response::Ok));
    let Response::Spawned { id, .. } = start(&mut c, crown, true) else { panic!("start crown") };
    bed.await_prompt(0, "turn", "Coordinate");
    c.await_state(id, "working", |s| *s == SessionState::Running);
    assert!(matches!(
        c.request(Command::SetAgentProvider { provider: AgentProvider::ClaudeCode }),
        Response::Ok
    ));
    let worker = ticket(&mut c, "Check the release notes");
    let key = c.key_of(worker);
    assert!(matches!(c.crown_start(id, &key, "shared_checkout"), Response::AgentStarted { .. }));
    let ws = c.board().live_agent(worker).unwrap().id;
    h.one_turn(&mut c, ws);
    wait_until(Duration::from_secs(15), "a finish owed to the busy crown", || {
        feed_count(h, "crown_wake_held:busy", crown) == 1
    });
    let phone_notice = |phone: &mut TestPhone| {
        let (_, Reply::Board { tickets, .. }) = phone.call(api::Request::Snapshot) else {
            panic!("paired board")
        };
        tickets.into_iter().find(|t| t.id == crown.to_string()).unwrap().crown_wake_notice
    };
    assert_eq!(c.board().crown_wake_notice, None);
    assert_eq!(phone_notice(&mut phone), None);
    wait_until(
        Duration::from_secs(15),
        "both running cards light without another ticket event",
        || {
            let board = c.board();
            board.crown_wake_notice == Some(Turn)
                && board.needs_you_count() == 1
                && phone_notice(&mut phone).as_deref() == Some(Turn.words())
        },
    );
    bed.cue_with("auto-proposal", "# Proposal\nCheck the release notes.");
    c.await_state(id, "plan review", |s| {
        *s == SessionState::RequiresAction { reason: Reason::Plan }
    });
    wait_until(Duration::from_secs(15), "the plan and held wake count once", || {
        let board = c.board();
        board.crown_wake_notice == Some(Plan)
            && board.needs_you_count() == 1
            && phone_notice(&mut phone).as_deref() == Some(Plan.words())
    });
    // The fixture is still at its review prompt. A stop cue only ends a
    // running turn. Use the ordinary plan answer before finishing the turn.
    let dialog = phone.await_dialog(crown, "reviewable plan");
    let (_, answer) = phone.call(api::Request::Dialog {
        ticket: crown.to_string(),
        session: id.to_string(),
        request: dialog.request,
        response: DialogAnswer::Accept,
        shown: None,
    });
    assert!(!matches!(answer, Reply::Rejected { .. }), "{answer:?}");
    bed.await_prompt(1, "turn", "[Approved] proposal.md");
    bed.cue("stop");
    wait_until(Duration::from_secs(25), "one delivered wake and both cards quiet", || {
        c.board().crown_wake_notice.is_none()
            && phone_notice(&mut phone).is_none()
            && feed_count(h, "crown_wake_delivered", crown) == 1
    });
    assert_eq!(feed_count(h, "crown_wake_sent", crown), 1);
}

#[test]
fn agy_crown_keeps_an_unconfirmed_delivery_across_restart() {
    let Some(bed) = Bed::boot("agy-crown-unconfirmed", true) else { return };
    let h = &bed.h;
    let mut c = h.client("agy-crown-unconfirmed");
    agy_board(&mut c);
    assert!(matches!(c.request(Command::SetMcpTools { on: true }), Response::Ok));
    assert!(matches!(c.request(Command::SetCrownBudget { budget: 2 }), Response::Ok));
    let crown = ticket(&mut c, "Coordinate");
    assert!(matches!(c.request(Command::CrownTicket { id: crown }), Response::Ok));
    let Response::Spawned { id, .. } = start(&mut c, crown, true) else {
        panic!("agy crown did not start");
    };
    bed.await_prompt(0, "turn", "Coordinate");
    c.await_state(id, "crown running", |s| *s == SessionState::Running);
    bed.cue("stop");
    c.await_state(id, "crown idle", |s| matches!(s, SessionState::Idle { .. }));
    let seat = c.board().session(id).unwrap().clone();
    let sock = h.paths.tmux_sock();
    let person = person_attaches(&sock, &seat.sid16());

    assert!(matches!(
        c.request(Command::SetAgentProvider { provider: AgentProvider::ClaudeCode }),
        Response::Ok
    ));
    let worker = ticket(&mut c, "Ship a change");
    let key = c.key_of(worker);
    assert!(matches!(c.crown_start(id, &key, "shared_checkout"), Response::AgentStarted { .. }));
    let worker_session = c.board().live_agent(worker).unwrap().id;
    h.prompt_turn(&mut c, worker_session);
    let tip = commit(&h.repo, "delivery.txt");
    h.end_turn(&mut c, worker_session);
    let wake = |c: &mut TestClient| {
        pending_of(c, Some(crown)).into_iter().find(|p| p.action == PendingAction::CrownWake)
    };
    wait_until(Duration::from_secs(15), "delivery held for the person", || {
        feed_count_with(h, "crown_wake_held:person", crown, r#""outcome":"client_recent""#) == 1
    });
    std::fs::write(h.dir.join("ignore-next-submit"), "").unwrap();
    person_leaves(&sock, &seat.sid16(), person);
    // An agy crown's wake waits 30 s for its invocation (T-1588).
    wait_until(Duration::from_secs(45), "the crown paste expired", || {
        feed_count(h, "paste_unacked", crown) == 1
    });
    let ignored: Vec<String> = bed.jsonl("agy-ignored-submit.jsonl");
    assert_eq!(ignored.len(), 1);
    let sentence = &ignored[0];
    assert!(sentence.contains(&format!("{key} \"Ship a change\" delivered")), "{sentence}");
    assert!(sentence.contains(&tip[..7]), "{sentence}");
    let held = |c: &mut TestClient| {
        let row = wake(c).expect("unconfirmed delivery is still visible");
        assert_eq!(row.held.as_deref(), Some("unconfirmed"));
        assert_eq!(row.text.as_deref(), Some(sentence.as_str()));
    };
    held(&mut c);
    assert_eq!(feed_count(h, "crown_wake_sent", crown), 1);
    assert_eq!(feed_count(h, "crown_wake_delivered", crown), 0);

    h.restart();
    let mut c = h.client("agy-crown-unconfirmed-restarted");
    held(&mut c);
    bed.keys(&seat, &["-l", "An unrelated native prompt"]);
    bed.keys(&seat, &["Enter"]);
    bed.await_prompt(1, "turn", "An unrelated native prompt");
    c.await_state(id, "unrelated turn running", |s| *s == SessionState::Running);
    held(&mut c);
    bed.cue("stop");
    c.await_state(id, "crown idle again", |s| matches!(s, SessionState::Idle { .. }));
    assert_eq!(feed_count(h, "crown_wake_sent", crown), 1);
    assert_eq!(bed.prompts().len(), 2, "the uncertain wake was never pasted again");

    // A later exact invocation in the original pane accounts for the wake.
    bed.keys(&seat, &["-l", sentence]);
    bed.keys(&seat, &["Enter"]);
    wait_until(Duration::from_secs(10), "the matching invocation clears the row", || {
        wake(&mut c).is_none() && feed_count(h, "crown_wake_delivered", crown) == 1
    });
}

/// agy 1.5.21 reports `reviewing` after any artifact write, an artifact
/// that asks nothing included, and again at the end of a task's wake, until
/// a prompt from a person (T-1640). That is no plan: the agy crown's seat
/// stays idle and a worker's delivery wakes it, where it once sat on
/// "review in agy's pane" holding every wake for hours.
#[test]
fn an_agy_crown_s_artifact_that_asks_nothing_never_holds_its_wakes() {
    let Some(bed) = Bed::boot("agy-crown-tray", true) else { return };
    let h = &bed.h;
    let mut c = h.client("agy-crown-tray");
    agy_board(&mut c);
    assert!(matches!(c.request(Command::SetMcpTools { on: true }), Response::Ok));
    assert!(matches!(c.request(Command::SetCrownBudget { budget: 2 }), Response::Ok));
    let crown = ticket(&mut c, "Coordinate");
    assert!(matches!(c.request(Command::CrownTicket { id: crown }), Response::Ok));
    let Response::Spawned { id, .. } = start(&mut c, crown, true) else {
        panic!("agy crown did not start");
    };
    bed.await_prompt(0, "turn", "Coordinate");
    c.await_state(id, "crown running", |s| *s == SessionState::Running);
    let idle = |s: &SessionState| matches!(s, SessionState::Idle { .. });
    let unheld = |c: &mut TestClient, when: &str| {
        let rec = c.record(id);
        assert!(idle(&rec.state), "{when}: {:?}", rec.state);
        assert_eq!(rec.agy_review_count, 0, "{when}: no review is open");
        assert!(rec.agy_plan_request.is_none(), "{when}");
        assert_eq!(rec.detail, None, "{when}: nothing to review in the pane");
    };

    bed.cue_with("report-tray", "# Summary\n\nNothing to decide.\n");
    c.await_state(id, "crown idle behind its tray", idle);
    unheld(&mut c, "the turn that wrote the summary");
    wait_until(Duration::from_secs(10), "the summary's note", || {
        c.board().ticket(crown).unwrap().notes.iter().any(|n| {
            n.artifact
                .as_ref()
                .and_then(|a| a.opens.agy_file())
                .is_some_and(|(_, f)| f == "summary.md")
        })
    });

    // A task's wake keeps agy's tray: its end is `reviewing` again.
    bed.cue("timer-stop");
    c.await_state(id, "crown parked on its timer", |s| {
        *s == SessionState::Idle { stop_reason: StopReason::Background }
    });
    bed.cue("background-wake");
    c.await_state(id, "the timer's wake runs", |s| *s == SessionState::Running);
    bed.cue("timer-done");
    c.await_state(id, "crown idle after the wake", idle);
    unheld(&mut c, "the timer's wake");

    // A worker's delivery wakes the crown through its tray.
    assert!(matches!(
        c.request(Command::SetAgentProvider { provider: AgentProvider::ClaudeCode }),
        Response::Ok
    ));
    let worker = ticket(&mut c, "Ship a change");
    let key = c.key_of(worker);
    assert!(matches!(c.crown_start(id, &key, "shared_checkout"), Response::AgentStarted { .. }));
    let worker_session = c.board().live_agent(worker).unwrap().id;
    h.prompt_turn(&mut c, worker_session);
    // The HEAD the work is measured from is read on a thread: a commit made
    // before that read is nothing new to the crown (T-2044).
    let cut = git(&h.repo, &["rev-parse", "HEAD"]);
    wait_until(Duration::from_secs(10), "the checkout's HEAD is in the ledger", || {
        std::fs::read_to_string(h.paths.state_dir.join("crown.json"))
            .is_ok_and(|ledger| ledger.contains(cut.trim()))
    });
    commit(&h.repo, "delivery.txt");
    h.end_turn(&mut c, worker_session);
    wait_until(Duration::from_secs(45), "the delivery reaches the crown's pane", || {
        bed.prompts().get(1).is_some_and(|(how, text)| {
            how == "turn" && text.contains(&format!("{key} \"Ship a change\" delivered"))
        })
    });
    wait_until(Duration::from_secs(15), "the wake is delivered", || {
        feed_count(h, "crown_wake_delivered", crown) == 1
    });
}

fn start_review_crown(bed: &Bed) -> (TestClient, ulid::Ulid, uuid::Uuid) {
    let mut c = bed.h.client("agy-crown-review");
    agy_board(&mut c);
    for cmd in [Command::SetMcpTools { on: true }, Command::SetCrownBudget { budget: 2 }] {
        assert!(matches!(c.request(cmd), Response::Ok));
    }
    let crown = ticket(&mut c, "Coordinate");
    assert!(matches!(c.request(Command::CrownTicket { id: crown }), Response::Ok));
    let Response::Spawned { id, .. } = start(&mut c, crown, true) else { panic!("agy crown") };
    bed.await_prompt(0, "turn", "Coordinate");
    c.await_state(id, "crown working", |s| *s == SessionState::Running);
    (c, crown, id)
}

fn answer_print_hand(c: &mut TestClient, crown: ulid::Ulid, id: uuid::Uuid) -> String {
    let cmd = serde_json::from_value(serde_json::json!({
        "cmd":"agent_hand", "operation":uuid::Uuid::new_v4(), "reason":"Which proof?",
        "ask":{"kind":"question","why":"The print job needs a label."}
    }))
    .unwrap();
    let Response::HandReceipt { receipt } = c.send(Principal::Agent { session: id }, cmd) else {
        panic!("crown hand")
    };
    let cmd = serde_json::from_value(serde_json::json!({
        "cmd":"send_hand_answers", "ticket":crown, "operation":uuid::Uuid::new_v4(),
        "answers":[{"id":receipt.id,"revision":receipt.revision,"kind":"answer","text":"Proof 2"}]
    }))
    .unwrap();
    let reply = c.request(cmd);
    assert!(matches!(reply, Response::HandReceipt { .. }), "{reply:?}");
    format!("question hand {}\n> Which proof?\n\nThe person answers:\nProof 2", receipt.id)
}

fn raise_print_worker(c: &mut TestClient, id: uuid::Uuid) -> String {
    c.request(Command::SetAgentProvider { provider: AgentProvider::ClaudeCode });
    let worker = ticket(c, "Print proof");
    let key = c.key_of(worker);
    let reply = c.crown_start(id, &key, "shared_checkout");
    assert!(matches!(reply, Response::AgentStarted { .. }), "{reply:?}");
    let wid = c.board().live_agent(worker).unwrap().id;
    c.send(
        Principal::Agent { session: wid },
        Command::AgentRaiseHand { reason: "Proof ready".into() },
    );
    key
}

#[derive(Clone, Copy, PartialEq)]
enum CrownInput {
    Wake,
    Answer,
}
use CrownInput::{Answer as HandAnswer, Wake};

/// Drive the two delivery roads against the same pane, in arrival order.
fn crown_review_delivery(cue: &str, inputs: &[CrownInput]) {
    let Some(bed) = Bed::boot("agy-crown-review-delivery", true) else { return };
    let (mut c, crown, id) = start_review_crown(&bed);
    let seat = c.record(id);
    let answer = inputs.contains(&HandAnswer);
    let wake = inputs.contains(&Wake);
    let mut key = String::new();
    let mut expected = String::new();
    for input in inputs {
        match input {
            HandAnswer => expected = answer_print_hand(&mut c, crown, id),
            Wake => {
                key = raise_print_worker(&mut c, id);
                wait_until(Duration::from_secs(15), "wake owed while crown works", || {
                    feed_count(&bed.h, "crown_wake_held:busy", crown) > 0
                });
            }
        }
    }
    let review = matches!(cue, "plan-before-title" | "lost-title");
    bed.cue_with(if review { "plan-before-title" } else { cue }, "# Review the proof");
    let skipped = || bed.jsonl::<serde_json::Value>("agy-survey.jsonl").len();
    let mut first = 1;
    if review {
        wait_until(Duration::from_secs(10), "feedback write witnessed", || {
            !bed.h.dir.join("agy-cue/plan-before-title").exists()
        });
        // Hold the title across multiple real queue drains, first with the box,
        // then with the survey replacing it.
        for screen in ["closed tray", "survey over the tray"] {
            std::thread::sleep(Duration::from_secs(4));
            assert_eq!(bed.prompts().len(), 1, "delivery entered the {screen} before Title");
            assert_eq!(skipped(), 0);
            if screen == "closed tray" {
                bed.cue("survey");
            }
        }
        if cue != "lost-title" {
            bed.cue("review-title");
        }
        c.await_state(id, "genuine review surfaced", |s| {
            *s == SessionState::RequiresAction { reason: Reason::Plan }
        });
        if cue == "lost-title" {
            let rec = c.record(id);
            assert!(rec.agy_pane_review());
            assert_eq!(rec.agy_review_count, 0);
            assert_eq!(rec.detail.as_deref(), Some("review in agy's pane"));
        }
        bed.cue("clear-survey");
        wait_until(Duration::from_secs(3), "person cleared the survey", || {
            !bed.h.dir.join("agy-cue/clear-survey").exists()
        });
        bed.keys(&seat, &["C-r", "y"]);
        bed.await_prompt(1, "turn", "[Approved] implementation_plan.md");
        first += 1;
        bed.cue("stop");
    } else if cue == "report-tray" {
        // The informational tray permits both deliveries without a decision.
    } else {
        wait_until(Duration::from_secs(3), "survey cue read", || {
            !bed.h.dir.join("agy-cue").join(cue).exists()
        });
        bed.cue("stop");
        wait_until(Duration::from_secs(15), "guarded survey skip", || skipped() == 1);
        if cue == "sticky-survey" {
            std::thread::sleep(Duration::from_secs(3));
            assert_eq!(skipped(), 1);
            assert_eq!(bed.prompts().len(), 1);
            bed.cue("clear-survey");
        }
    }
    let count = usize::from(wake) + usize::from(answer);
    for idx in first..first + count {
        wait_until(Duration::from_secs(20), "pending input reached the crown", || {
            bed.prompts().len() > idx
        });
        c.await_state(id, "crown received the input", |s| *s == SessionState::Running);
        bed.cue("stop");
    }
    let prompts = bed.prompts();
    let received = &prompts[first..];
    assert_eq!(received.len(), count, "{received:?}");
    assert_eq!(
        received.iter().filter(|(road, s)| road == "turn" && s == &expected).count(),
        usize::from(answer)
    );
    if wake {
        assert!(
            received
                .iter()
                .any(|(road, s)| road == "turn" && s.contains(&key) && s.contains("Proof ready")),
            "{received:?}"
        );
        wait_until(Duration::from_secs(5), "wake receipt flushed to feed", || {
            feed_count(&bed.h, "crown_wake_delivered", crown) == 1
        });
    }
    if answer {
        assert!(c.board().ticket(crown).unwrap().open_hands.is_empty(), "answer receipt");
    }
    assert!(bed.jsonl::<String>("agy-wrong-view.jsonl").is_empty());
    assert_eq!(skipped(), usize::from(cue.ends_with("survey")));
}

#[test]
fn a_crown_review_holds_delivery_before_its_title() {
    crown_review_delivery("plan-before-title", &[HandAnswer, Wake]);
}

#[test]
fn a_lost_review_title_surfaces_the_crowns_pane_decision() {
    crown_review_delivery("lost-title", &[HandAnswer, Wake]);
}

#[test]
fn a_crown_survey_skips_for_a_worker_wake_alone() {
    crown_review_delivery("survey", &[Wake]);
}

#[test]
fn a_crown_survey_skips_for_a_hand_answer_alone() {
    crown_review_delivery("survey", &[HandAnswer]);
}

#[test]
fn a_crown_survey_skips_once_when_both_deliveries_wait() {
    crown_review_delivery("sticky-survey", &[HandAnswer, Wake]);
}

#[test]
fn a_public_crown_tray_takes_both_deliveries() {
    crown_review_delivery("report-tray", &[HandAnswer, Wake]);
}

#[test]
fn a_crown_survey_takes_separate_turns_when_the_worker_wakes_first() {
    crown_review_delivery("sticky-survey", &[Wake, HandAnswer]);
}

#[test]
fn a_lost_hand_enter_recovers_once_without_repeating_the_paste() {
    let Some(bed) = Bed::boot("agy-lost-enter", true) else { return };
    let (mut c, crown, id) = start_review_crown(&bed);
    std::fs::write(bed.h.dir.join("drop-next-enter"), "").unwrap();
    let expected = answer_print_hand(&mut c, crown, id);
    bed.cue("stop");
    bed.await_prompt(1, "turn", &expected);
    assert_eq!(bed.jsonl::<String>("agy-dropped.jsonl"), [expected]);
    wait_until(Duration::from_secs(5), "receipt closes the hand", || {
        c.board().ticket(crown).unwrap().open_hands.is_empty()
    });
    assert_eq!(bed.prompts().len(), 2);
}

#[test]
fn an_edit_after_a_lost_hand_enter_stays_in_the_box() {
    let Some(bed) = Bed::boot("agy-edited-enter", true) else { return };
    let (mut c, crown, id) = start_review_crown(&bed);
    std::fs::write(bed.h.dir.join("drop-next-enter"), " my draft").unwrap();
    let expected = answer_print_hand(&mut c, crown, id);
    bed.cue("stop");
    wait_until(Duration::from_secs(10), "the edited paste", || {
        bed.jsonl::<String>("agy-dropped.jsonl") == [expected.as_str()]
    });
    std::thread::sleep(Duration::from_millis(1400));
    assert_eq!(
        std::fs::read_to_string(bed.h.dir.join("agy-box.txt")).unwrap(),
        format!("{expected} my draft")
    );
    assert_eq!(bed.prompts().len(), 1);
}

#[test]
fn handover_drains_a_lost_hand_enter_before_restarting() {
    let Some(bed) = Bed::boot("agy-handover-enter", true) else { return };
    let (mut c, crown, id) = start_review_crown(&bed);
    std::fs::write(bed.h.dir.join("drop-next-enter"), "").unwrap();
    let expected = answer_print_hand(&mut c, crown, id);
    bed.cue("stop");
    wait_until(Duration::from_secs(10), "first Enter dropped", || {
        !bed.jsonl::<String>("agy-dropped.jsonl").is_empty()
    });
    bed.h.restart();
    bed.await_prompt(1, "turn", &expected);
    let mut c = bed.h.client("after-handover");
    wait_until(Duration::from_secs(5), "receipt survives handover", || {
        c.board().ticket(crown).unwrap().open_hands.is_empty()
    });
    assert_eq!(bed.prompts().len(), 2);
}

fn wake_behind_sending_answer(received: bool) {
    let Some(bed) = Bed::boot("agy-crown-sending-answer", true) else { return };
    let (mut c, crown, id) = start_review_crown(&bed);
    std::fs::write(bed.h.dir.join("ignore-next-submit"), "").unwrap();
    let expected = answer_print_hand(&mut c, crown, id);
    bed.cue("stop");
    wait_until(Duration::from_secs(15), "answer dispatched, invocation withheld", || {
        bed.jsonl::<String>("agy-ignored-submit.jsonl") == [expected.as_str()]
    });
    let key = raise_print_worker(&mut c, id);
    wait_until(Duration::from_secs(5), "wake held for the hand receipt", || {
        feed_count(&bed.h, "crown_wake_held:ack", crown) == 1
    });
    assert_eq!(bed.prompts().len(), 1);
    if received {
        bed.cue("release-delayed-submit");
        bed.await_prompt(1, "turn", &expected);
        wait_until(Duration::from_secs(5), "hand closed on receipt", || {
            c.board().ticket(crown).unwrap().open_hands.is_empty()
        });
        bed.cue("stop");
    } else {
        wait_until(Duration::from_secs(40), "unconfirmed hand send timed out", || {
            c.board().ticket(crown).unwrap().open_hands[0].status == "delivery_unknown"
        });
    }
    let index = if received { 2 } else { 1 };
    wait_until(Duration::from_secs(10), "wake starts its own native turn", || {
        bed.prompts().get(index).is_some_and(|(road, s)| {
            road == "turn"
                && s.contains(&key)
                && s.contains("Proof ready")
                && !s.contains("Proof 2")
        })
    });
    wait_until(Duration::from_secs(5), "wake receipt", || {
        feed_count(&bed.h, "crown_wake_delivered", crown) == 1
    });
    assert_eq!(bed.prompts().len(), index + 1);
}

#[test]
fn an_agy_crown_wake_follows_the_hand_answer_receipt() {
    wake_behind_sending_answer(true);
}

#[test]
fn an_agy_crown_wake_follows_a_hand_answer_timeout() {
    wake_behind_sending_answer(false);
}

/// A dialog dismissed behind an artifact that asks nothing (T-1640): agy
/// 1.5.21 reports the Esc as `reviewing`, the lead idle at its composer,
/// and the phone's card goes with the dialog.
#[test]
fn escaping_a_dialog_behind_a_tray_that_asks_nothing_clears_the_phone_card() {
    let Some((bed, http_port)) = Bed::boot_with_relay("agy-tray-esc") else { return };
    let mut c = TestClient::connect(&bed.h.paths.orch_sock());
    agy_board(&mut c);
    let mut phone = TestPhone::pair(&mut c, http_port);
    let t = ticket(&mut c, "Summarise then ask");
    let Response::Spawned { id, .. } = start(&mut c, t, true) else { panic!("spawn agy") };
    bed.await_prompt(0, "turn", "Summarise then ask");
    c.await_state(id, "agy working", |s| *s == SessionState::Running);
    bed.cue_with("write-tray", "# Summary\n\nNothing to decide.\n");
    bed.cue_dialog(serde_json::json!({
        "id": "call-cmd-esc",
        "name": "run_command",
        "args": { "CommandLine": "printf escaped" },
    }));
    let p = phone.await_permission(t, "run_command card");
    assert_eq!(p.request, "call-cmd-esc");
    let rec = c.board().session(id).unwrap().clone();
    bed.keys(&rec, &["Escape"]);
    c.await_state(id, "the Esc leaves the lead idle", |s| matches!(s, SessionState::Idle { .. }));
    wait_until(Duration::from_secs(10), "the card goes with the dialog", || {
        phone.agent(t).permission.is_none()
    });
    let rec = c.record(id);
    assert_eq!(rec.agy_review_count, 0, "a tray that asks nothing is no review");
    assert_eq!(rec.detail, None);
}

#[test]
fn agy_reports_live_background_counts_to_the_crown() {
    let Some(bed) = Bed::boot("agy-background-count", true) else { return };
    let h = &bed.h;
    let mut c = h.client("agy-background-count");
    assert!(matches!(c.request(Command::SetMcpTools { on: true }), Response::Ok));
    assert!(matches!(c.request(Command::SetCrownSamples { on: true }), Response::Ok));
    assert!(matches!(c.request(Command::SetCrownBudget { budget: 2 }), Response::Ok));
    let crown_ticket = ticket(&mut c, "Coordinate");
    let crown = h.crown_idle(&mut c, crown_ticket);
    h.prompt_turn(&mut c, crown); // Keep the wake queued so its words can be read.
    agy_board(&mut c);
    let worker = ticket(&mut c, "Prepare the build");
    let key = c.key_of(worker);
    assert!(matches!(c.crown_start(crown, &key, "shared_checkout"), Response::AgentStarted { .. }));
    let id = c.board().live_agent(worker).unwrap().id;
    bed.await_prompt(0, "turn", "Prepare the build");
    bed.cue("stop");
    let idle = SessionState::Idle { stop_reason: StopReason::EndTurn };
    c.await_state(id, "first turn ended", |s| *s == idle);

    let words = "Run the build in the background";
    assert!(matches!(
        c.crown_ask(crown, &key, words, Deliver::Now, None),
        Response::AgentAsked { held_for_person: false, .. }
    ));
    bed.await_prompt(1, "turn", words);
    c.await_state(id, "ask started its turn", |s| *s == SessionState::Running);
    let report = |event, payload: serde_json::Value| {
        hook_send(&h.paths.hook_sock(), &id.to_string(), event, &payload.to_string());
    };
    let title = |tasks| {
        serde_json::json!({
            "conversation_id": MINTED,
            "agent_state": "idle",
            "task_count": tasks,
        })
    };
    let stop = |fully_idle| serde_json::json!({"conversationId": MINTED, "fullyIdle": fully_idle});
    report("AgyTitle", title(2));
    report("AgyStop", stop(false));
    c.await_state(id, "parked on two shell tasks", |s| {
        *s == SessionState::Idle { stop_reason: StopReason::Background }
    });
    let check = |c: &mut TestClient, state, count| {
        // A keyed crown read consumes the queued wake. Read the worker's
        // own ticket while the crown still has the sentence pending.
        let Response::AgentTicket { ticket } =
            c.send(Principal::Agent { session: id }, Command::AgentGetTicket { full: false })
        else {
            panic!("get_ticket did not return a ticket");
        };
        assert_eq!(ticket.state.unwrap().state, state);
        assert_eq!(ticket.background.map(|b| b.tasks), count);
        let Response::AgentSample { sample } = c.send(
            Principal::Agent { session: crown },
            Command::AgentSampleTicket { key: key.clone() },
        ) else {
            panic!("sample_agent did not return a sample");
        };
        assert_eq!(sample.state, state);
        assert_eq!(sample.background.map(|b| b.tasks), count);
        assert_eq!(c.record(id).tasks_running, count);
    };
    check(&mut c, "background", Some(2));

    report("AgyTitle", title(1));
    wait_until(Duration::from_secs(5), "the count changes while parked", || {
        c.record(id).tasks_running == Some(1)
    });
    check(&mut c, "background", Some(1));
    wait_until_says(
        Duration::from_secs(10),
        "the wake keeps the count at the ask's end",
        || pending_of(&mut c, Some(crown_ticket)),
        |pending| {
            pending.iter().any(|p| {
                p.action == PendingAction::CrownWake
                    && p.text.as_deref().is_some_and(|text| {
                        text.contains(
                            "ended its turn after your ask went in, with 2 background tasks still running",
                        )
                    })
            })
        },
    );
    assert_eq!(c.agent_read(crown, &key).unwrap().background.unwrap().tasks, 1);

    report("AgyTitle", title(0));
    report("AgyStop", stop(true));
    c.await_state(id, "all tasks finished", |s| *s == idle);
    check(&mut c, "idle", None);
}

#[test]
fn a_background_task_wake_leaves_the_crown_ask_for_the_end_of_the_turn() {
    let Some(bed) = Bed::boot("agy-background-ask", true) else { return };
    let h = &bed.h;
    let mut c = h.client("agy-background-ask");
    assert!(matches!(c.request(Command::SetMcpTools { on: true }), Response::Ok));
    assert!(matches!(c.request(Command::SetCrownBudget { budget: 2 }), Response::Ok));
    let crown = ticket(&mut c, "Coordinate");
    let crown = h.crown_idle(&mut c, crown);
    agy_board(&mut c);
    let worker = ticket(&mut c, "Build the workspace");
    let key = c.key_of(worker);
    assert!(matches!(c.crown_start(crown, &key, "shared_checkout"), Response::AgentStarted { .. }));
    let id = c.board().live_agent(worker).unwrap().id;
    bed.await_prompt(0, "turn", "Build the workspace");
    c.await_state(id, "worker running", |s| *s == SessionState::Running);
    bed.cue("timer-stop");
    c.await_state(id, "worker parked on the background task", |s| {
        *s == SessionState::Idle { stop_reason: StopReason::Background }
    });

    // An idle background seat can accept a delivery. Hold the queue until
    // the completion hook takes the seat back to Running.
    let sock = h.paths.tmux_sock();
    let sid = c.record(id).sid16();
    let person = person_attaches(&sock, &sid);
    let words = "Run the post-merge suite";
    let Response::AgentAsked { asked: Some(ask), .. } =
        c.crown_ask(crown, &key, words, Deliver::Idle, None)
    else {
        panic!("queue the crown's ask");
    };
    let queued = |c: &mut TestClient| {
        pending_of(c, Some(worker)).into_iter().any(|p| {
            p.action == PendingAction::Ask && !p.in_flight && p.text.as_deref() == Some(words)
        })
    };
    assert!(queued(&mut c));
    bed.cue("background-wake");
    c.await_state(id, "background completion starts a turn", |s| *s == SessionState::Running);
    person_leaves(&sock, &sid, person);
    assert!(queued(&mut c), "the automatic turn must keep the crown's ask");
    let receipt = c.agent_read(crown, &key).unwrap().asked.unwrap();
    assert_eq!(receipt.ask, ask.ask);
    assert_eq!(receipt.status, "queued");
    assert_eq!(bed.prompts().len(), 1);

    bed.cue("stop");
    bed.await_prompt(1, "turn", words);
    wait_until(Duration::from_secs(10), "the crown's ask is handed", || {
        let receipt = c.agent_read(crown, &key).unwrap().asked.unwrap();
        receipt.ask == ask.ask && receipt.status == "handed"
    });
    bed.cue("stop");
    wait_until(Duration::from_secs(10), "the crown's ask is taken", || {
        let receipt = c.agent_read(crown, &key).unwrap().asked.unwrap();
        receipt.ask == ask.ask && receipt.status == "taken"
    });
    assert_eq!(feed_count(h, "queued_ask_dropped_by_hand", worker), 0);
}

#[test]
fn a_crown_clear_on_an_idle_agy_seat_answers_the_crown() {
    clear_ask(false);
}

#[test]
fn a_crown_clear_wakes_a_sleeping_agy_seat_and_answers_the_crown() {
    clear_ask(true);
}

fn clear_ask(sleeping: bool) {
    let name = if sleeping { "agy-clear-sleeping" } else { "agy-clear-idle" };
    let Some(bed) = Bed::boot(name, true) else { return };
    let h = &bed.h;
    std::fs::write(h.dir.join("unique-conversations"), "").unwrap();
    let mut c = h.client(name);
    agy_board(&mut c);
    assert!(matches!(c.request(Command::SetMcpTools { on: true }), Response::Ok));
    assert!(matches!(c.request(Command::SetCrownBudget { budget: 2 }), Response::Ok));
    let crown = ticket(&mut c, "Coordinate");
    assert!(matches!(c.request(Command::CrownTicket { id: crown }), Response::Ok));
    let Response::Spawned { id: crown_seat, .. } = start(&mut c, crown, true) else {
        panic!("start agy crown")
    };
    let idle = |s: &SessionState| *s == SessionState::Idle { stop_reason: StopReason::EndTurn };
    let stop = |c: &mut TestClient, sid| {
        let pane = c.record(sid).pane_key.unwrap();
        bed.cue(&format!("stop-{}", pane.split_once(':').unwrap().1));
    };
    bed.await_prompt(0, "turn", "Coordinate");
    stop(&mut c, crown_seat);
    c.await_state(crown_seat, "crown at rest", idle);

    let worker = ticket(&mut c, "Start here");
    let key = c.key_of(worker);
    assert!(matches!(
        c.crown_start(crown_seat, &key, "shared_checkout"),
        Response::AgentStarted { .. }
    ));
    let sid = c.board().live_agent(worker).unwrap().id;
    bed.await_prompt(1, "turn", "Start here");
    stop(&mut c, sid);
    c.await_state(sid, "worker at rest", idle);
    c.await_state(crown_seat, "crown takes the first finish wake", |s| *s == SessionState::Running);
    stop(&mut c, crown_seat);
    c.await_state(crown_seat, "crown ready for the clear wake", idle);
    let original = c.record(sid);
    if sleeping {
        assert!(matches!(c.crown_sleep(crown_seat, &key), Response::AgentTicketUpdated { .. }));
        c.await_state(sid, "worker parked", |s| *s == SessionState::Sleeping);
    }

    let hold = h.dir.join("hold-clear");
    std::fs::write(&hold, "").unwrap();
    let Response::AgentAsked { asked: Some(ask), .. } =
        c.crown_ask(crown_seat, &key, "/clear", Deliver::Idle, Some(1))
    else {
        panic!("dispatch /clear")
    };
    wait_until(Duration::from_secs(20), "agy took Enter for /clear", || {
        bed.jsonl::<String>("agy-commands.jsonl") == ["/clear"]
    });
    // The fake clears the box and reports the old conversation idle while
    // the command is held. Neither event proves the conversation reset.
    wait_until(Duration::from_secs(5), "ask still sent after the empty box", || {
        let view = c.agent_read(crown_seat, &key).unwrap();
        let receipt = view.asked.unwrap();
        assert_eq!(receipt.ask, ask.ask);
        assert_eq!(receipt.status, "sent");
        assert!(view.overrun.is_none());
        receipt.since_secs.unwrap_or_default() >= 2
    });
    assert_eq!(feed_count(h, "crown_wake_delivered", crown), 1);
    std::fs::remove_file(hold).unwrap();

    let answer = format!("ask {}: taken", ask.ask);
    wait_until(Duration::from_secs(15), "crown receives the clear answer", || {
        bed.prompts().get(3).is_some_and(|(_, text)| text.contains(&answer))
            && feed_count(h, "crown_wake_delivered", crown) == 2
    });
    let view = c.agent_read(crown_seat, &key).unwrap();
    let receipt = view.asked.unwrap();
    assert_eq!((receipt.ask, receipt.status.as_str()), (ask.ask, "taken"));
    assert!(view.overrun.is_none());
    let cleared = c.record(sid);
    assert_ne!(cleared.agy_conversation_id, original.agy_conversation_id);
    assert_eq!(cleared.pane_key != original.pane_key, sleeping);
    assert!(matches!(cleared.state, SessionState::Idle { .. }));
    assert!(!cleared.pending_submit);
}

/// A Claude crown and the agy worker it started, on its first turn.
fn crown_and_agy_worker(name: &str) -> Option<(Bed, TestClient, uuid::Uuid, String, uuid::Uuid)> {
    let bed = Bed::boot(name, true)?;
    std::fs::write(bed.h.dir.join("unique-conversations"), "").unwrap();
    let mut c = bed.h.client(name);
    assert!(matches!(c.request(Command::SetMcpTools { on: true }), Response::Ok));
    assert!(matches!(c.request(Command::SetCrownBudget { budget: 2 }), Response::Ok));
    let crown_t = ticket(&mut c, "Coordinate");
    assert!(matches!(c.request(Command::CrownTicket { id: crown_t }), Response::Ok));
    let crown = c.spawn_claude(crown_t);
    agy_board(&mut c);
    let worker = ticket(&mut c, "Draft the proposal");
    let key = c.key_of(worker);
    let reply = c.crown_start(crown, &key, "shared_checkout");
    assert!(matches!(reply, Response::AgentStarted { .. }), "{reply:?}");
    let id = c.board().live_agent(worker).unwrap().id;
    bed.await_prompt(0, "turn", "Draft the proposal");
    c.await_state(id, "worker running", |s| *s == SessionState::Running);
    Some((bed, c, crown, key, id))
}

fn at_plan(s: &SessionState) -> bool {
    *s == SessionState::RequiresAction { reason: Reason::Plan }
}

/// T-2070: a woken agy seat whose review no request names took no word of
/// its crown's, `/clear` included, and every wake resumed the same
/// conversation. The crown leaves the review behind with `/clear`; any
/// other words, and a seat a person started, are refused as before.
#[test]
fn a_crown_clears_its_agy_seat_out_of_a_review_no_request_names() {
    let Some((bed, mut c, crown, key, id)) = crown_and_agy_worker("agy-review-clear") else {
        return;
    };
    bed.cue("auto-pair");
    c.await_state(id, "two artifacts in review", at_plan);
    let slept = c.crown_sleep(crown, &key);
    assert!(matches!(slept, Response::AgentTicketUpdated { .. }), "{slept:?}");
    c.await_state(id, "worker parked", |s| *s == SessionState::Sleeping);
    wait_until(Duration::from_secs(15), "the crown wakes it once its old pane is gone", || match c
        .crown_start(crown, &key, "shared_checkout")
    {
        Response::AgentStarted { .. } => true,
        Response::Err { message } if message.contains("still stopping") => false,
        other => panic!("{other:?}"),
    });
    c.await_state(id, "the same review after the wake", at_plan);
    let wedged = c.record(id);
    assert!(wedged.agy_pane_review() && wedged.started_by.is_some());
    let needs = c.agent_read(crown, &key).unwrap().needs_you.unwrap();
    assert_eq!(needs.detail.as_deref(), Some("review in agy's pane"));
    assert!(needs.request.is_none());

    err_containing(c.crown_ask(crown, &key, "status?", Deliver::Idle, None), "/clear");
    err_containing(c.crown_ask(crown, &key, "/compact", Deliver::Now, None), "/clear");

    // A draft in the box is nobody's to clear: refused, with nothing left
    // queued to clear the conversation once the review is over.
    bed.keys(&wedged, &["-l", "half a thought"]);
    wait_until(Duration::from_secs(5), "the draft is drawn", || {
        bed.screen(&wedged).contains("half a thought")
    });
    let refused = c.crown_ask(crown, &key, "/clear", Deliver::Idle, None);
    err_containing(refused, "/clear was not sent");
    assert!(c.agent_read(crown, &key).unwrap().asked.is_none_or(|a| a.status != "queued"));
    assert!(bed.jsonl::<String>("agy-commands.jsonl").is_empty());
    bed.keys(&wedged, &["C-u"]);
    wait_until(Duration::from_secs(5), "the draft is gone", || {
        !bed.screen(&wedged).contains("half a thought")
    });

    let sent = c.crown_ask(crown, &key, "/clear", Deliver::Idle, None);
    let Response::AgentAsked { asked: Some(ask), .. } = sent else { panic!("{sent:?}") };
    wait_until(Duration::from_secs(20), "agy starts a conversation of its own", || {
        c.record(id).agy_conversation_id != wedged.agy_conversation_id
    });
    c.await_state(id, "idle in it", |s| matches!(s, SessionState::Idle { .. }));
    assert_eq!(bed.jsonl::<String>("agy-commands.jsonl"), ["/clear"]);
    let view = c.agent_read(crown, &key).unwrap();
    let asked = view.asked.unwrap();
    assert_eq!((asked.ask, asked.status.as_str()), (ask.ask, "taken"));
    assert!(view.needs_you.is_none());
    let next = c.crown_ask(crown, &key, "Start over", Deliver::Now, None);
    assert!(matches!(next, Response::AgentAsked { .. }), "{next:?}");
    bed.await_prompt(1, "turn", "Start over");
}

/// The same state on a seat a person started stays theirs, `/clear` too.
#[test]
fn a_crown_never_clears_a_person_s_agy_review() {
    let Some(mut f) = ReviewFixture::start("agy-review-persons") else { return };
    f.written("one.md");
    f.written("two.md");
    f.reviewing();
    assert_pane_only(&mut f);
    let crown = ticket(&mut f.client, "Coordinate");
    assert!(matches!(f.client.request(Command::CrownTicket { id: crown }), Response::Ok));
    let caller = f.client.spawn_claude(crown);
    let key = f.client.key_of(f.ticket);
    for deliver in [Deliver::Idle, Deliver::Now] {
        match f.client.crown_ask(caller, &key, "/clear", deliver, None) {
            Response::Err { message } => {
                assert!(message.contains("only a person can review"), "{message}");
                assert!(!message.contains("/clear"), "{message}");
            }
            other => panic!("{other:?}"),
        }
    }
    assert!(f.bed.jsonl::<String>("agy-commands.jsonl").is_empty());
    assert!(f.client.record(f.session).agy_pane_review());
}

/// T-2070: a seat parked before the board kept its review's request (or its
/// tray) wakes with nothing to bind. agy's own files name the one open
/// review, so the crown gets a request and `accept_plan` takes it.
#[test]
fn a_wake_with_no_kept_request_binds_the_review_agys_files_still_name() {
    let Some((bed, mut c, crown, key, id)) = crown_and_agy_worker("agy-review-rebind") else {
        return;
    };
    bed.cue_with("auto-proposal", "# Proposal\n\nKeep the parser.");
    c.await_state(id, "worker's proposal", at_plan);
    let rec = c.record(id);
    // What agy leaves beside the file and in its transcript, which the
    // stand-in's cue does not write.
    let lead = rec.agy_conversation_id.clone().unwrap();
    let file = bed.h.dir.join("agy-home/brain").join(&lead).join("proposal.md");
    std::fs::write(
        file.with_file_name("proposal.md.metadata.json"),
        r#"{"userFacing":true,"requestFeedback":true}"#,
    )
    .unwrap();
    let step = serde_json::json!({"source": "MODEL", "type": "PLANNER_RESPONSE", "tool_calls": [
        {"name": "write_file", "args": {"Path": file,
            "ArtifactMetadata": {"UserFacing": true, "RequestFeedback": true}}}]});
    let transcript = rec.transcript_path.unwrap();
    let mut log = std::fs::OpenOptions::new().append(true).open(transcript).unwrap();
    std::io::Write::write_all(&mut log, format!("{step}\n").as_bytes()).unwrap();

    let slept = c.crown_sleep(crown, &key);
    assert!(matches!(slept, Response::AgentTicketUpdated { .. }), "{slept:?}");
    c.await_state(id, "worker parked", |s| *s == SessionState::Sleeping);
    drop(c);
    // The record as a daemon from before those fields saved it.
    bed.h.restart_after(|| {
        let path = bed.h.paths.sessions_file();
        let saved = std::fs::read_to_string(&path).unwrap();
        let mut doc: serde_json::Value = serde_json::from_str(&saved).unwrap();
        fn forget(v: &mut serde_json::Value) -> usize {
            match v {
                serde_json::Value::Object(m) => {
                    m.remove("agy_tray");
                    usize::from(m.remove("agy_parked_review").is_some())
                        + m.values_mut().map(forget).sum::<usize>()
                }
                serde_json::Value::Array(a) => a.iter_mut().map(forget).sum(),
                _ => 0,
            }
        }
        assert_eq!(forget(&mut doc), 1, "the parked review was kept");
        std::fs::write(&path, doc.to_string()).unwrap();
    });
    let mut c = bed.h.client("agy-review-rebind-after");
    let woke = c.crown_start(crown, &key, "shared_checkout");
    assert!(matches!(woke, Response::AgentStarted { .. }), "{woke:?}");
    c.await_state(id, "the review after the wake", at_plan);
    let view = c.agent_read(crown, &key).unwrap();
    let needs = view.needs_you.unwrap();
    assert_eq!(needs.detail, None);
    assert!(needs.plan.is_some_and(|p| p.contains("Keep the parser.")));
    let reply = c.send(
        Principal::Agent { session: crown },
        Command::AgentAcceptPlan { key, seen: view.seen, request: needs.request.unwrap() },
    );
    assert!(
        matches!(reply, Response::AgentPlanAccepted { ref outcome, .. } if outcome == "accepted"),
        "{reply:?}"
    );
    bed.await_prompt(1, "turn", "[Approved] proposal.md");
}

#[test]
fn a_crown_ask_is_handed_by_agys_words_and_taken_when_its_turn_ends() {
    let Some(bed) = Bed::boot("agy-ask-receipt", true) else { return };
    let mut c = TestClient::connect(&bed.h.paths.orch_sock());
    assert!(matches!(c.request(Command::SetMcpTools { on: true }), Response::Ok));
    assert!(matches!(c.request(Command::SetCrownBudget { budget: 2 }), Response::Ok));
    let crown = ticket(&mut c, "Coordinate");
    assert!(matches!(c.request(Command::CrownTicket { id: crown }), Response::Ok));
    let crown = c.spawn_claude(crown);
    agy_board(&mut c);
    let worker = ticket(&mut c, "Start here");
    let key = c.key_of(worker);
    assert!(matches!(c.crown_start(crown, &key, "shared_checkout"), Response::AgentStarted { .. }));
    let sid = c.board().live_agent(worker).unwrap().id;
    bed.await_prompt(0, "turn", "Start here");
    bed.cue("stop");
    c.await_state(sid, "first turn ended", |s| {
        matches!(s, SessionState::Idle { stop_reason: StopReason::EndTurn })
    });

    let ask =
        |c: &mut TestClient, text, deliver| match c.crown_ask(crown, &key, text, deliver, None) {
            Response::AgentAsked { asked: Some(a), .. } => a.ask,
            other => panic!("ask_agent: {other:?}"),
        };
    let read = |c: &mut TestClient| c.agent_read(crown, &key).unwrap().asked.unwrap();
    let words = "Read the first line.\nThen read the second.";
    let first = ask(&mut c, words, Deliver::Now);
    bed.await_prompt(1, "turn", words);
    wait_until(Duration::from_secs(10), "agy named this ask's words", || {
        let a = read(&mut c);
        a.ask == first && a.status == "handed"
    });

    // A mid-turn alt+m clears the box. Its subsequent model invocation
    // names no new words, so the steer has no matching prompt receipt.
    let steer = ask(&mut c, "Look at line three too.", Deliver::Immediately);
    bed.await_prompt(2, "steer", "Look at line three too.");
    assert_eq!(read(&mut c).status, "sent");
    // Enter during the same turn queues another prompt inside agy. Wait
    // until the board has observed the empty box before starting that turn.
    let queued_words = "Read line four.";
    let queued = ask(&mut c, queued_words, Deliver::Now);
    wait_until(Duration::from_secs(15), "queued Enter acknowledged by the box", || {
        let events = std::fs::read_to_string(bed.h.paths.state_dir.join("activity.jsonl")).unwrap();
        let after = events.lines().skip_while(|line| !line.contains(&queued));
        after
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .any(|row| row["cmd"] == "queued_ask_delivered")
    });
    assert_eq!(read(&mut c).status, "sent");
    // The handed ask, the alt+m steer and the Enter all block here. Only the
    // last is waiting inside agy. None is a waiting board queue entry.
    let view = c.agent_read(crown, &key).unwrap();
    assert_eq!(
        (view.provider.as_deref(), view.queued, view.in_flight),
        (Some("agy"), Some(0), Some(3))
    );
    bed.cue("stop");
    bed.await_prompt(3, "queued", queued_words);
    wait_until(Duration::from_secs(10), "queued turn names its ask", || {
        let a = read(&mut c);
        a.ask == queued && a.status == "handed"
    });
    bed.cue("stop");
    wait_until(Duration::from_secs(15), "the asks settle", || {
        let a = read(&mut c);
        a.ask == queued
            && a.status == "taken"
            && a.earlier.iter().any(|e| e.ask == steer && e.status == "unknown")
            && a.earlier.iter().any(|e| e.ask == first && e.status == "taken")
    });
    let view = c.agent_read(crown, &key).unwrap();
    assert_eq!((view.queued, view.in_flight), (Some(0), Some(0)));
    let follow_up = ask(&mut c, "Read line five.", Deliver::Idle);
    assert_eq!(read(&mut c).ask, follow_up, "the crown can queue its next idle ask");
}

/// T-2140: a crown's agy seats, the ticket's own and a helper, come up with
/// no tools listed and their first words not sent. The crown is woken for
/// each, its `ask_agent` starts the turn, and `unsent` goes with it.
#[test]
fn a_crowns_agy_starts_left_unsent_wake_it_and_its_ask_clears_them() {
    use mesimon_core::command::HelperAct;
    use mesimon_core::helper::HelperDef;
    let Some(bed) = Bed::boot("agy-stalled-crown", true) else { return };
    for file in ["lazy-registry", "hold-registry"] {
        std::fs::write(bed.h.dir.join(file), "").unwrap();
    }
    let mut c = TestClient::connect(&bed.h.paths.orch_sock());
    assert!(matches!(c.request(Command::SetMcpTools { on: true }), Response::Ok));
    assert!(matches!(c.request(Command::SetCrownBudget { budget: 3 }), Response::Ok));
    let crown = ticket(&mut c, "Coordinate");
    assert!(matches!(c.request(Command::CrownTicket { id: crown }), Response::Ok));
    let crown = c.spawn_claude(crown);
    agy_board(&mut c);
    let review =
        HelperDef { id: "review".into(), name: "Review".into(), text: "Read the diff.".into() };
    let saved = c.request(Command::SaveHelper { was: None, helper: review });
    assert!(matches!(saved, Response::Ok), "{saved:?}");

    let told = |n: usize| {
        let feed = std::fs::read_to_string(bed.h.paths.activity_log()).unwrap_or_default();
        feed.lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .filter(|r| r["kind"] == "crown_wake" && r["cause"] == "unstarted")
            .count()
            == n
    };
    let work = ticket(&mut c, "Start here");
    let checked = ticket(&mut c, "Check this");
    let seats = [(work, None), (checked, Some("Review".to_string()))];
    for (prompts, (on, helper)) in seats.into_iter().enumerate() {
        let key = c.key_of(on);
        let as_crown = |c: &mut TestClient, act: HelperAct| {
            let seen = c.agent_read(crown, &key).unwrap().seen;
            let helper = helper.clone().unwrap();
            c.send(
                Principal::Agent { session: crown },
                Command::AgentHelper { key: key.clone(), helper, tier: None, seen, act },
            )
        };
        let started = match &helper {
            None => c.crown_start(crown, &key, "shared_checkout"),
            Some(_) => {
                as_crown(&mut c, HelperAct::Start { text: "Start now.".into(), expect_secs: None })
            }
        };
        assert!(matches!(started, Response::AgentStarted { .. }), "{started:?}");
        let sid = c.board().sessions.iter().find(|s| s.ticket == on).unwrap().id;
        let rec =
            |c: &mut TestClient| c.board().sessions.iter().find(|s| s.id == sid).unwrap().clone();
        let nth = prompts + 1;
        wait_until(Duration::from_secs(20), "the crown is told its start took no words", || {
            told(nth)
        });
        assert_eq!(rec(&mut c).state_word(), "unsent");
        assert_eq!(bed.prompts().len(), prompts, "nothing was submitted");

        let words = "Begin with the first file.";
        let asked = match &helper {
            None => c.crown_ask(crown, &key, words, Deliver::Now, None),
            Some(_) => as_crown(
                &mut c,
                HelperAct::Ask {
                    text: words.into(),
                    plan: false,
                    deliver: Deliver::Now,
                    expect_secs: None,
                },
            ),
        };
        assert!(matches!(asked, Response::AgentAsked { .. }), "{asked:?}");
        // A helper's first prompt still leads with its saved words.
        wait_until(Duration::from_secs(15), "the ask is its first turn", || {
            bed.prompts().get(prompts).is_some_and(|(how, text)| {
                how == "turn"
                    && text.ends_with(words)
                    && text.contains("Read the diff.") == helper.is_some()
            })
        });
        wait_until(Duration::from_secs(10), "the seat reads working", || {
            rec(&mut c).state_word() == "working"
        });
        let taken = rec(&mut c);
        assert!(taken.unsent.is_none() && taken.agy_startup.is_none());
        // Both stand-ins read one cue folder: this seat's pane alone stops.
        let pane = taken.pane_key.unwrap();
        bed.cue(&format!("stop-{}", pane.split_once(':').unwrap().1));
        wait_until(Duration::from_secs(10), "the seat reads idle", || {
            rec(&mut c).state_word() == "idle"
        });
        assert!(told(nth), "told once");
        // The crown puts one ticket's agents at a time on the checkout
        // (T-2134): the next ticket's helper starts once this one has left.
        assert!(matches!(c.request(Command::KillSession { id: sid }), Response::Ok));
        wait_until(Duration::from_secs(10), "the checkout to be free", || {
            c.crown_board(crown).checkout_held_by.is_empty()
        });
    }
}

/// T-1609: a Claude crown asking an idle agy worker, at rest after its
/// first turn: the seat, the crown, the worker's key.
fn idle_agy_worker(bed: &Bed, c: &mut TestClient) -> (uuid::Uuid, uuid::Uuid, String) {
    assert!(matches!(c.request(Command::SetMcpTools { on: true }), Response::Ok));
    assert!(matches!(c.request(Command::SetCrownBudget { budget: 2 }), Response::Ok));
    let crown = ticket(c, "Coordinate");
    assert!(matches!(c.request(Command::CrownTicket { id: crown }), Response::Ok));
    let crown = c.spawn_claude(crown);
    // The stand-in crown at rest, so the shared checkout it sits in holds
    // no idle ask (`ask_holders`).
    hook_send(
        &bed.h.paths.hook_sock(),
        &crown.to_string(),
        "SessionStart",
        r#"{"source":"startup"}"#,
    );
    c.await_state(crown, "crown at rest", |s| matches!(s, SessionState::Idle { .. }));
    agy_board(c);
    let worker = ticket(c, "Start here");
    let key = c.key_of(worker);
    assert!(matches!(c.crown_start(crown, &key, "shared_checkout"), Response::AgentStarted { .. }));
    let sid = c.board().live_agent(worker).unwrap().id;
    bed.await_prompt(0, "turn", "Start here");
    bed.cue("stop");
    c.await_state(sid, "first turn ended", |s| {
        matches!(s, SessionState::Idle { stop_reason: StopReason::EndTurn })
    });
    (sid, crown, key)
}

/// T-1609: agy's feedback survey drawn in its box's place on an idle seat,
/// with no review under way, ate a crown ask's paste whole. The ask now
/// waits, `queued`, while the board presses the survey's `0` once, and goes
/// into the box once it is back; no key lands in the survey.
#[test]
fn a_crown_ask_waits_out_agys_survey_and_goes_into_its_box() {
    let Some(bed) = Bed::boot("agy-ask-survey", true) else { return };
    let mut c = TestClient::connect(&bed.h.paths.orch_sock());
    let (sid, crown, key) = idle_agy_worker(&bed, &mut c);
    bed.cue("survey");
    wait_until(Duration::from_secs(10), "the survey stands in the box's place", || {
        !bed.h.dir.join("agy-cue").join("survey").exists()
    });
    let words = "Read note 01M8 and reply with 2 lines.";
    let Response::AgentAsked { asked: Some(ask), .. } =
        c.crown_ask(crown, &key, words, Deliver::Idle, None)
    else {
        panic!("ask_agent")
    };
    assert_eq!(ask.status, "queued", "{ask:?}");
    bed.await_prompt(1, "turn", words);
    let skipped: Vec<serde_json::Value> = bed.jsonl("agy-survey.jsonl");
    assert_eq!(skipped.len(), 1, "one `0`: {skipped:?}");
    let wrong: Vec<String> = bed.jsonl("agy-wrong-view.jsonl");
    assert!(wrong.is_empty(), "keys typed into the survey: {wrong:?}");
    assert_eq!(feed_count(&bed.h, "agy_survey_skipped", c.board().session(sid).unwrap().ticket), 1);
    bed.cue("stop");
    wait_until(Duration::from_secs(15), "the ask is taken at its turn's end", || {
        let a = c.agent_read(crown, &key).unwrap().asked.unwrap();
        a.ask == ask.ask && a.status == "taken"
    });
}

/// T-1609: a crown ask agy took the keys of and never ran settles `unknown`
/// with no turn to come; the crown is woken with it, naming the ask and
/// why, once, where before it waited for good.
#[test]
fn a_crown_ask_agy_never_ran_wakes_the_crown_unconfirmed() {
    let Some(bed) = Bed::boot("agy-ask-lost", true) else { return };
    let h = &bed.h;
    let mut c = TestClient::connect(&h.paths.orch_sock());
    let (_sid, crown, key) = idle_agy_worker(&bed, &mut c);
    let crown_ticket = c.board().session(crown).unwrap().ticket;
    if test_road() == "mod" {
        // The mod takes the worker's first finish even at the sleep stub.
        // Its prompt hook releases the shared checkout for the idle ask.
        wait_until(Duration::from_secs(10), "the first finish reached the crown", || {
            feed_count(h, "crown_wake_delivered", crown_ticket) == 1
        });
        h.one_turn(&mut c, crown);
    }
    std::fs::write(h.dir.join("ignore-next-submit"), "").unwrap();
    let words = "Reply with mango.";
    let Response::AgentAsked { asked: Some(ask), .. } =
        c.crown_ask(crown, &key, words, Deliver::Idle, None)
    else {
        panic!("ask_agent")
    };
    wait_until(Duration::from_secs(10), "agy took the keys and ran nothing", || {
        bed.jsonl::<String>("agy-ignored-submit.jsonl") == [words]
    });
    // Hold the crown in a turn so its pending wake can be inspected on either road.
    h.prompt_turn(&mut c, crown);
    let named = format!("\"ask\":\"{} unknown\"", ask.ask);
    let owed = || {
        h.feed()
            .lines()
            .filter(|l| l.contains("\"cause\":\"unconfirmed\"") && l.contains(&named))
            .count()
    };
    // agy's words wait 30 s for their invocation (T-1588), then the tick.
    wait_until(Duration::from_secs(50), "the crown is owed the lost ask", || owed() == 1);
    // The first turn's git probe can finish after crown_ask's keyed read.
    // Its finish then shares the wake and supplies the headline.
    let worker = format!("{key} \"Start here\" ");
    let lost = format!(
        "ask {}: unknown — delivery is no longer tracked; the agent's receipt was not confirmed",
        ask.ask
    );
    wait_until(Duration::from_secs(30), "the crown's line names the lost ask", || {
        pending_of(&mut c, Some(crown_ticket)).iter().any(|p| {
            p.action == PendingAction::CrownWake
                && p.text
                    .as_deref()
                    .is_some_and(|t| t.starts_with(&worker) && t.matches(&lost).count() == 1)
        })
    });
    if test_road() == "mod" {
        h.end_turn(&mut c, crown);
        wait_until(Duration::from_secs(10), "the lost ask reached the crown", || {
            feed_count(h, "crown_wake_delivered", crown_ticket) == 2
        });
    }
    let read = c.agent_read(crown, &key).unwrap().asked.unwrap();
    assert_eq!((&read.ask, read.status.as_str()), (&ask.ask, "unknown"));
    assert_eq!(bed.prompts().len(), 1, "the words were never pasted again");
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(owed(), 1, "owed once");
}

/// T-1235: a crown answers an agy worker's `ask_question` stops
/// (single and multi-select/write-in batch) via `get_ticket` + `answer_agent`,
/// and is refused on a permission stop, which stays the person's alone.
#[test]
fn a_crown_answers_agy_questions_and_never_approvals() {
    let Some(bed) = Bed::boot("agy-crown", true) else { return };
    let mut c = TestClient::connect(&bed.h.paths.orch_sock());
    assert!(matches!(c.request(Command::SetMcpTools { on: true }), Response::Ok));
    assert!(matches!(c.request(Command::SetCrownBudget { budget: 2 }), Response::Ok));

    let crown_t = ticket(&mut c, "Coordinate the work");
    assert!(matches!(c.request(Command::CrownTicket { id: crown_t }), Response::Ok));
    // Spawn the sleep stub (`AgentProvider::Claude`) on the crown ticket first,
    // then switch the board's provider to `Agy` so only the worker runs `fake_agy.py`.
    let Response::Spawned { id: crown_session, .. } = c.request(Command::SpawnSession {
        ticket: crown_t,
        kind: SessionKind::Claude,
        submit_prompt: false,
        plan: false,
    }) else {
        panic!("spawn crown")
    };
    agy_board(&mut c);
    let crown = Principal::Agent { session: crown_session };

    let worker_t = ticket(&mut c, "Build the parser");
    let worker_key = c.board().ticket(worker_t).unwrap().short_key.clone();
    let Response::AgentTicket { ticket: initial } = c.send(
        crown.clone(),
        Command::AgentReadTicket { key: worker_key.clone(), full: false, plan: false },
    ) else {
        panic!("read worker")
    };
    let Response::AgentStarted { session_started: true, .. } = c.send(
        crown.clone(),
        Command::AgentStartTicket {
            key: worker_key.clone(),
            seen: initial.seen,
            plan: false,
            tier: None,
            workspace: Some("shared_checkout".into()),
            expect_secs: None,
        },
    ) else {
        panic!("crown start worker")
    };
    let worker_id = c.board().live_agent(worker_t).unwrap().id;
    bed.await_prompt(0, "turn", "Build the parser");
    c.await_state(worker_id, "worker running", |s| *s == SessionState::Running);

    // 1. Single `ask_question` answered by the crown.
    bed.cue_dialog(serde_json::json!({
        "id": "crown-q-1",
        "name": "ask_question",
        "args": {
            "questions": [{
                "question": "Target edition?",
                "options": ["2021", "2024"],
                "is_multi_select": false,
            }]
        },
    }));
    c.await_state(worker_id, "worker asking crown", |s| {
        *s == SessionState::RequiresAction { reason: Reason::Question }
    });
    let Response::AgentTicket { ticket: view } = c.send(
        crown.clone(),
        Command::AgentReadTicket { key: worker_key.clone(), full: false, plan: false },
    ) else {
        panic!("crown read question")
    };
    let needs = view.needs_you.expect("needs_you on question");
    assert_eq!(needs.reason, "question");
    assert_eq!(needs.answerable, Some(true));
    assert!(names_dialog(&needs.request, worker_id, "crown-q-1"));
    assert_eq!(needs.questions.len(), 1);
    let request = c.dialog(&worker_key, "crown-q-1");
    let Response::AgentAnswered { outcome, answer, .. } = c.send(
        crown.clone(),
        Command::AgentAnswerTicket {
            key: worker_key.clone(),
            seen: view.seen,
            request,
            index: Some(1),
            text: None,
            answers: None,
        },
    ) else {
        panic!("crown answer single")
    };
    assert_eq!((outcome.as_str(), answer.as_str()), ("answered", "2024"));
    c.await_state(worker_id, "worker running after crown answer", |s| *s == SessionState::Running);

    // 2. Multi-select + write-in batch answered by the crown.
    bed.cue_dialog(serde_json::json!({
        "id": "crown-q-2",
        "name": "ask_question",
        "args": {
            "questions": [
                { "question": "Targets?", "options": ["macOS", "Linux"], "is_multi_select": true },
                { "question": "Flag?", "options": ["--fast", "--strict"], "is_multi_select": false },
            ]
        },
    }));
    c.await_state(worker_id, "worker asking batch", |s| {
        *s == SessionState::RequiresAction { reason: Reason::Question }
    });
    let Response::AgentTicket { ticket: view } = c.send(
        crown.clone(),
        Command::AgentReadTicket { key: worker_key.clone(), full: false, plan: false },
    ) else {
        panic!("crown read batch")
    };
    let request = c.dialog(&worker_key, "crown-q-2");
    let Response::AgentAnswered { outcome, .. } = c.send(
        crown.clone(),
        Command::AgentAnswerTicket {
            key: worker_key.clone(),
            seen: view.seen,
            request,
            index: None,
            text: None,
            answers: Some(vec![
                QuestionAnswer::Choices { indices: vec![0, 1] },
                QuestionAnswer::Text { text: "--custom".into() },
            ]),
        },
    ) else {
        panic!("crown answer batch")
    };
    assert_eq!(outcome, "answered");
    c.await_state(worker_id, "worker running after batch", |s| *s == SessionState::Running);

    // A plan decision from the crown uses agy's receipt as well.
    bed.cue_with("plan", "Keep the parser public");
    c.await_state(worker_id, "worker plan", |s| {
        *s == SessionState::RequiresAction { reason: Reason::Plan }
    });
    let view = c.agent_read(crown_session, &worker_key).unwrap();
    let request = view.needs_you.unwrap().request.unwrap();
    let reply = c.send(
        crown.clone(),
        Command::AgentAcceptPlan { key: worker_key.clone(), seen: view.seen, request },
    );
    assert!(
        matches!(reply, Response::AgentPlanAccepted { ref outcome, .. } if outcome == "accepted"),
        "{reply:?}"
    );
    assert!(bed.prompts().iter().any(|(_, p)| p == "[Approved] implementation_plan.md"));
    c.await_state(worker_id, "running after confirmed crown decision", |s| {
        *s == SessionState::Running
    });

    // Crown `accept_plan` with `change` (`AgentRevisePlan`) rejects an `auto`-mode
    // `proposal.md` artifact and delivers feedback, then `accept_plan` approves its revision.
    bed.cue_with("auto-proposal", "# Proposal\n\nDraft without error recovery.");
    c.await_state(worker_id, "worker auto proposal", |s| {
        *s == SessionState::RequiresAction { reason: Reason::Plan }
    });
    let view = c.agent_read(crown_session, &worker_key).unwrap();
    let needs = view.needs_you.expect("needs_you on auto proposal");
    assert_eq!(needs.reason, "plan");
    let proposal_req = needs.request.expect("bound auto proposal request");
    let raw = c.record(worker_id).agy_plan_request.unwrap();
    assert!(raw.ends_with("/proposal.md"), "{raw}");
    assert!(names_dialog(&Some(proposal_req.clone()), worker_id, &raw), "{proposal_req}");
    let revise_reply = c.send(
        crown.clone(),
        Command::AgentRevisePlan {
            key: worker_key.clone(),
            seen: view.seen,
            request: proposal_req,
            text: "Add error recovery steps.".into(),
        },
    );
    assert!(
        matches!(
            revise_reply,
            Response::AgentPlanAccepted { ref outcome, reason: None, .. } if outcome == "input_sent"
        ),
        "{revise_reply:?}"
    );
    assert!(bed.prompts().iter().any(|(h, p)| h == "turn" && p == "[Rejected] proposal.md"));
    assert!(
        bed.prompts().iter().any(|(h, p)| h == "steer" && p == "Add error recovery steps."),
        "{:?}",
        bed.prompts()
    );
    assert!(
        c.crown_touches().iter().any(|t| t.ticket == worker_t && t.action == "sent plan back"),
        "{:?}",
        c.crown_touches()
    );
    assert!(
        c.record(worker_id).detail.as_deref().is_some_and(
            |d| d.starts_with("plan sent back by ") && d.contains("Add error recovery steps.")
        ),
        "{:?}",
        c.record(worker_id).detail
    );
    assert!(
        bed.h.feed().lines().any(|l| {
            l.contains("\"cmd\":\"accept_plan\"")
                && l.contains("\"outcome\":\"input_sent\"")
                && l.contains("Add error recovery steps.")
        }),
        "{}",
        bed.h.feed()
    );
    c.await_state(worker_id, "running after crown revise", |s| *s == SessionState::Running);

    bed.cue_with("auto-proposal", "# Proposal\n\nIncludes error recovery steps.");
    c.await_state(worker_id, "worker revised auto proposal", |s| {
        *s == SessionState::RequiresAction { reason: Reason::Plan }
    });
    let view = c.agent_read(crown_session, &worker_key).unwrap();
    let revised_req = view.needs_you.unwrap().request.unwrap();
    let raw = c.record(worker_id).agy_plan_request.unwrap();
    assert!(raw.ends_with("/proposal.md"), "{raw}");
    assert!(names_dialog(&Some(revised_req.clone()), worker_id, &raw), "{revised_req}");
    let approve_reply = c.send(
        crown.clone(),
        Command::AgentAcceptPlan { key: worker_key.clone(), seen: view.seen, request: revised_req },
    );
    assert!(
        matches!(
            approve_reply,
            Response::AgentPlanAccepted { ref outcome, .. } if outcome == "accepted"
        ),
        "{approve_reply:?}"
    );
    assert!(bed.prompts().iter().any(|(h, p)| h == "turn" && p == "[Approved] proposal.md"));
    c.await_state(worker_id, "running after crown approved auto proposal", |s| {
        *s == SessionState::Running
    });

    // 3. A permission is told to the crown and never its to allow: no tool
    // of its answers one, and `deny_permission` refuses it with words that
    // the worker goes on with (T-2083). Escape where agy takes it.
    let stopped = SessionState::RequiresAction { reason: Reason::Permission };
    bed.cue_dialog(serde_json::json!({
        "id": "crown-perm-1",
        "name": "run_command",
        "args": { "CommandLine": "cargo publish" },
    }));
    c.await_state(worker_id, "worker asking permission", |s| *s == stopped);
    let read_permission = |c: &mut TestClient| {
        let mut found = None;
        wait_until(Duration::from_secs(10), "the prompt's request", || {
            let view = c.agent_read(crown_session, &worker_key).unwrap();
            let Some(needs) = view.needs_you else { return false };
            let Some(request) = needs.request else { return false };
            assert_eq!(needs.reason, "permission");
            found = Some((view.seen, request, needs.permission.expect("what it asks")));
            true
        });
        found.unwrap()
    };
    let (seen, request, asks) = read_permission(&mut c);
    assert_eq!(asks.tool.as_deref(), Some("run_command"));
    assert_eq!(asks.command.as_deref(), Some("cargo publish"));
    assert!(asks.prompt.iter().any(|l| l.contains("Run this command?")), "{:?}", asks.prompt);
    assert!(asks.prompt.iter().all(|l| !l.contains("Yes")), "{:?}", asks.prompt);
    let refused = c.send(
        crown.clone(),
        Command::AgentAnswerTicket {
            key: worker_key.clone(),
            seen: seen.clone(),
            request: request.clone(),
            index: Some(0),
            text: None,
            answers: None,
        },
    );
    err_containing(refused, "permission");
    let deny = |c: &mut TestClient, seen: Option<String>, request: String, text: &str| {
        c.send(
            crown.clone(),
            Command::AgentDenyPermission {
                key: worker_key.clone(),
                seen,
                request,
                text: text.into(),
            },
        )
    };
    let words = "Do not publish. Run the dry run instead.";
    let reply = deny(&mut c, seen.clone(), request.clone(), words);
    assert!(
        matches!(&reply, Response::AgentPermissionDenied { outcome, reason: None, .. }
            if outcome == "redirected"),
        "{reply:?}"
    );
    assert_eq!(bed.prompts().last().map(|(_, p)| p.as_str()), Some(words));
    c.await_state(worker_id, "going on with the words", |s| *s == SessionState::Running);

    // An edit's prompt ignores Escape: the cursor walks to its `No`, past a
    // `Yes` that would turn approvals off.
    bed.cue_dialog(serde_json::json!({
        "id": "crown-perm-2",
        "name": "replace_file_content",
        "auto_mode_choice": true,
        "interrupts": true,
        "args": { "TargetFile": "/tmp/work/lib.rs" },
    }));
    c.await_state(worker_id, "worker asking to edit", |s| *s == stopped);
    let old = deny(&mut c, seen, request, "Stop.");
    err_containing(old, "read");
    let (seen, request, asks) = read_permission(&mut c);
    assert_eq!(asks.path.as_deref(), Some("/tmp/work/lib.rs"));
    let words = "Leave lib.rs as it is and say why it needed a change.";
    let reply = deny(&mut c, seen, request, words);
    assert!(
        matches!(&reply, Response::AgentPermissionDenied { outcome, reason: None, .. }
            if outcome == "redirected"),
        "{reply:?}"
    );
    assert_eq!(bed.prompts().last().map(|(_, p)| p.as_str()), Some(words));
    let keys: Vec<serde_json::Value> = bed.jsonl("agy-dialog-keys.jsonl");
    let keys_of = |id: &str| -> Vec<String> {
        let of = keys.iter().filter(|k| k["id"] == id);
        of.map(|k| k["key"].as_str().unwrap().to_string()).collect()
    };
    assert_eq!(keys_of("crown-perm-1"), ["esc"]);
    assert_eq!(keys_of("crown-perm-2"), ["down", "down", "enter"]);
    let chosen: Vec<serde_json::Value> = (bed.decisions().into_iter())
        .filter(|d| d["id"].as_str().unwrap().starts_with("crown-perm"))
        .map(|d| d["choice"].clone())
        .collect();
    assert_eq!(chosen, ["esc", "No, reject this change"]);

    let decisions: Vec<(String, serde_json::Value)> = bed
        .decisions()
        .into_iter()
        .filter(|v| v["id"].as_str().unwrap().starts_with("crown-q"))
        .map(|v| (v["id"].as_str().unwrap().to_string(), v["answers"].clone()))
        .collect();
    assert_eq!(
        decisions,
        vec![
            ("crown-q-1".into(), serde_json::json!(["2024"])),
            ("crown-q-2".into(), serde_json::json!(["macOS, Linux", "--custom"])),
        ]
    );
    assert!(bed.printed().iter().all(|(ev, _)| ev != "PreToolUse"), "{:?}", bed.printed());
}

#[test]
fn crown_approves_and_requests_changes_on_rich_agy_artifacts_beside_manual_notes() {
    let Some(bed) = Bed::boot("agy-crown-rich-plan", true) else { return };
    let mut c = bed.h.client("agy-crown-rich-plan");
    let crown_t = ticket(&mut c, "Crown coordinator");
    assert!(matches!(c.request(Command::CrownTicket { id: crown_t }), Response::Ok));
    let Response::Spawned { id: crown_session, .. } = c.request(Command::SpawnSession {
        ticket: crown_t,
        kind: SessionKind::Claude,
        submit_prompt: false,
        plan: false,
    }) else {
        panic!("spawn crown")
    };
    agy_board(&mut c);
    let crown = Principal::Agent { session: crown_session };

    let worker_t = ticket(&mut c, "Investigate T-1554 artifact plan");
    let worker_key = c.board().ticket(worker_t).unwrap().short_key.clone();
    let initial = c.agent_read(crown_session, &worker_key).unwrap();
    let Response::AgentStarted { .. } = c.send(
        crown.clone(),
        Command::AgentStartTicket {
            key: worker_key.clone(),
            seen: initial.seen,
            plan: false,
            tier: None,
            workspace: Some("worktree".into()),
            expect_secs: None,
        },
    ) else {
        panic!("crown start worker in worktree")
    };
    wait_until(Duration::from_secs(15), "worker worktree spawned", || {
        c.board().live_agent(worker_t).is_some()
    });
    let worker_id = c.board().live_agent(worker_t).unwrap().id;
    bed.await_prompt(0, "turn", "Investigate T-1554 artifact plan");
    c.await_state(worker_id, "worker running", |s| *s == SessionState::Running);

    // Worker writes a manual proposal note (`write_note`) alongside a rich Markdown
    // artifact (`RequestFeedback: true`) containing box-drawing, tabs, and emoji.
    let worker_principal = Principal::Agent { session: worker_id };
    let Response::AgentNoteWritten { note: Some(manual_note), .. } = c.send(
        worker_principal.clone(),
        Command::AgentWriteNote {
            note: None,
            text: "# Proposal Summary\n\nManual note written alongside the artifact.".into(),
            key: None,
        },
    ) else {
        panic!("worker manual write_note")
    };

    let v1 = "# T-1554 Proposal\n\n┌── Plan ──┐\n├──\tstep 1 ⚠️\n└──\tstep 2\n";
    bed.cue_with("auto-proposal", v1);
    c.await_state(worker_id, "worker stopped on rich proposal", |s| {
        *s == SessionState::RequiresAction { reason: Reason::Plan }
    });

    let Response::AgentTicket { ticket: view } = c.send(
        crown.clone(),
        Command::AgentReadTicket { key: worker_key.clone(), full: true, plan: true },
    ) else {
        panic!("crown get_ticket(full=true, plan=true)")
    };
    let needs = view.needs_you.expect("needs_you on crown-started agy plan");
    assert_eq!(needs.reason, "plan");
    assert_eq!(needs.detail, None, "must not fall back to review in agy's pane");
    let req1 = needs.request.expect("needs_you.request present");
    let raw = c.record(worker_id).agy_plan_request.unwrap();
    assert!(raw.ends_with("/proposal.md"), "{raw}");
    assert!(names_dialog(&Some(req1.clone()), worker_id, &raw), "{req1}");
    let shown1 = needs.plan.expect("needs_you.plan present");
    assert!(shown1.contains("┌── Plan ──┐") && shown1.contains("├──"), "{shown1:?}");
    let plan_note = c.record(worker_id).plan_note.expect("saved plan_note");
    assert_ne!(plan_note, manual_note, "manual note and plan_note coexist");
    assert!(view.notes.iter().any(|n| n.id == manual_note));
    assert!(view.notes.iter().any(|n| n.id == plan_note));

    // `ask_agent` refuses naming `accept_plan`, never `"unreviewed artifact in its pane"`.
    let ask_refused = c.send(
        crown.clone(),
        Command::AgentAskTicket {
            key: worker_key.clone(),
            text: "status?".into(),
            seen: view.seen.clone(),
            plan: false,
            deliver: Deliver::Idle,
            expect_secs: None,
        },
    );
    err_containing(ask_refused, "accept_plan");

    // 1. Request changes (`accept_plan(change=...)` -> `AgentRevisePlan`).
    let revise = c.send(
        crown.clone(),
        Command::AgentRevisePlan {
            key: worker_key.clone(),
            seen: view.seen,
            request: req1,
            text: "Add a rollback section to the proposal.".into(),
        },
    );
    assert!(
        matches!(revise, Response::AgentPlanAccepted { ref outcome, reason: None, .. } if outcome == "input_sent"),
        "{revise:?}"
    );
    bed.await_prompt(1, "turn", "[Rejected] proposal.md");
    bed.await_prompt(2, "steer", "Add a rollback section to the proposal.");
    c.await_state(worker_id, "worker running after crown revise", |s| *s == SessionState::Running);

    // 2. Worker updates its manual note and revises the rich artifact; daemon restarts (`U` handover);
    //    crown reads `get_ticket(full=true, plan=true)` and approves (`accept_plan`).
    assert!(matches!(
        c.send(
            worker_principal,
            Command::AgentWriteNote {
                note: Some(manual_note),
                text: "# Proposal Summary\n\nUpdated with rollback section.".into(),
                key: None,
            },
        ),
        Response::AgentNoteWritten { note: Some(_), .. }
    ));
    let v2 = "# T-1554 Proposal v2\n\n├──\tstep 1\n└──\trollback plan ⚠️\n";
    bed.cue_with("auto-proposal", v2);
    c.await_state(worker_id, "worker stopped on v2 proposal", |s| {
        *s == SessionState::RequiresAction { reason: Reason::Plan }
    });

    drop(c);
    bed.h.restart();
    let mut c = bed.h.client("agy-crown-rich-plan-after-restart");

    let Response::AgentTicket { ticket: view2 } = c.send(
        crown.clone(),
        Command::AgentReadTicket { key: worker_key.clone(), full: true, plan: true },
    ) else {
        panic!("crown get_ticket after restart")
    };
    let needs2 = view2.needs_you.expect("needs_you preserved across daemon restart");
    assert_eq!(needs2.detail, None);
    let req2 = needs2.request.expect("request preserved across daemon restart");
    let raw = c.record(worker_id).agy_plan_request.unwrap();
    assert!(raw.ends_with("/proposal.md"), "{raw}");
    assert!(names_dialog(&Some(req2.clone()), worker_id, &raw), "{req2}");
    assert!(needs2.plan.as_deref().is_some_and(|p| p.contains("rollback plan")));

    // Changing the underlying artifact behind the bound request refuses `accept_plan` until re-observed.
    let artifact_file = bed.h.dir.join("agy-home/brain").join(MINTED).join("proposal.md");
    std::fs::write(&artifact_file, "Tampered on disk").unwrap();
    let tampered = c.send(
        crown.clone(),
        Command::AgentRevisePlan {
            key: worker_key.clone(),
            seen: view2.seen.clone(),
            request: req2.clone(),
            text: "Re-read this".into(),
        },
    );
    err_containing(tampered, "artifact changed");

    // Re-cue v2 cleanly and approve with `accept_plan`.
    bed.cue_with("auto-proposal", v2);
    wait_until(Duration::from_secs(5), "re-bound v2 request", || {
        let Response::AgentTicket { ticket: v } = c.send(
            crown.clone(),
            Command::AgentReadTicket { key: worker_key.clone(), full: true, plan: true },
        ) else {
            return false;
        };
        v.needs_you.and_then(|n| n.request).is_some_and(|r| r != req2)
    });
    let Response::AgentTicket { ticket: view3 } = c.send(
        crown.clone(),
        Command::AgentReadTicket { key: worker_key.clone(), full: true, plan: true },
    ) else {
        panic!("crown get_ticket before approve")
    };
    let req3 = view3.needs_you.unwrap().request.unwrap();
    let approved = c
        .send(crown, Command::AgentAcceptPlan { key: worker_key, seen: view3.seen, request: req3 });
    assert!(
        matches!(approved, Response::AgentPlanAccepted { ref outcome, reason: None, .. } if outcome == "accepted"),
        "{approved:?}"
    );
    bed.await_prompt(3, "turn", "[Approved] proposal.md");
    c.await_state(worker_id, "worker running after crown approval", |s| {
        *s == SessionState::Running
    });
}

/// A fresh, private shared tmux server and the real board client for each case.
/// The only provider on these boards is the stand-in installed by Bed.
mod staged_launch {
    use super::*;

    fn check(case: &str) {
        let Some(bed) = Bed::boot(&format!("agy-stage-{case}"), case != "trust") else { return };
        let cli = bed.h.command(&[]);
        let env = cli.get_envs().filter_map(|(k, v)| v.map(|v| (k, v)));
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/common/agy_startup.py");
        let result = Proc::new("python3")
            .env_clear()
            .envs(env)
            .env("MESIMON_NOTIFY", "off")
            .env("MESIMON_SOUND", "off")
            .env("MESIMON_DAEMON_BIN", cli.get_program())
            .env_remove("TMUX")
            .args(["-B"])
            .arg(script)
            .arg(case)
            .arg(cli.get_program())
            .arg(mesimon_backend_tmux::tmux_bin())
            .arg(&bed.h.dir)
            .current_dir(&bed.h.repo)
            .output()
            .unwrap();
        if case == "send-crash" && result.status.success() {
            eprint!("{}", String::from_utf8_lossy(&result.stderr));
        }
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
        if case == "publication" {
            let handshake = std::fs::read(bed.h.dir.join("agy-mcp.json")).unwrap();
            let replies: serde_json::Value = serde_json::from_slice(&handshake).unwrap();
            assert_eq!(
                replies["tools/list"]["result"]["tools"],
                serde_json::json!(mesimon_core::mcp::tools_for(
                    mesimon_core::board::AgentTools::Annotate
                ))
            );
        }
    }

    #[test]
    fn resend_waits_for_the_person_to_close_the_panel_and_retry() {
        check("resend");
    }

    #[test]
    fn ordinary_prompt_on_the_published_registry_preserves_the_words_or_refuses() {
        check("prompt-open");
    }

    #[test]
    fn ordinary_prompt_reaches_the_original_seat_after_the_registry_closes() {
        check("prompt-closed");
    }

    #[test]
    fn late_initial_receipt_cannot_leave_the_follow_up_sendable_again() {
        check("receipt-late");
    }

    #[test]
    fn fast_initial_receipt_delivers_the_busy_seats_follow_up_once() {
        check("receipt-fast");
    }

    #[test]
    fn identical_words_from_the_attached_pane_do_not_confirm_the_boards_occurrence() {
        check("receipt-same");
    }

    #[test]
    fn a_different_earlier_native_message_does_not_hide_the_boards_receipt() {
        check("receipt-other");
    }

    #[test]
    fn interrupted_explicit_send_restores_the_multiline_queue_for_review() {
        check("send-crash");
    }

    #[test]
    fn successful_explicit_send_delivers_the_multiline_queue_once() {
        check("send-ok");
    }

    #[test]
    fn staying_on_default_focus_attaches_to_the_editable_unsent_title() {
        check("stay");
    }

    #[test]
    fn birth_panel_and_publication_have_one_input_owner() {
        check("publication");
    }

    #[test]
    fn reload_keeps_the_unsubmitted_title_and_queued_words() {
        check("reload");
    }

    #[test]
    fn daemon_crash_keeps_the_unsubmitted_title_and_queued_words() {
        check("crash");
    }

    #[test]
    fn navigating_away_cancels_focus_before_publication() {
        check("navigate");
    }

    #[test]
    fn a_stalled_registry_releases_the_seat_with_the_task_unsent() {
        check("stalled");
    }

    #[test]
    fn a_dead_stdio_shim_releases_the_seat_with_the_task_unsent() {
        check("dead");
    }

    #[test]
    fn trust_is_available_as_soon_as_it_is_painted() {
        check("trust");
    }

    #[test]
    fn sign_in_is_available_as_soon_as_it_is_painted() {
        check("auth");
    }

    #[test]
    fn tools_off_and_resuming_a_known_conversation_skip_initialization() {
        check("bypass");
    }

    #[test]
    fn a_slow_cold_boot_in_plan_mode_still_warms_tools_and_sends_the_brief() {
        check("slow-boot");
    }
}

#[test]
fn agy_seats_recover_after_restart_for_idle_hand_reply_and_quota_modal() {
    use mesimon_core::board::StopReason;
    use mesimon_core::command::Deliver;

    let Some(bed) = Bed::boot("agy-restart-recovery", true) else { return };
    let h = &bed.h;
    let mut c = h.client("agy-restart-recovery");
    agy_board(&mut c);
    assert!(matches!(c.request(Command::SetMcpTools { on: true }), Response::Ok));
    assert!(matches!(c.request(Command::SetCrownBudget { budget: 2 }), Response::Ok));
    std::fs::write(h.dir.join("unique-conversations"), "").unwrap();

    // 1. Spawn an AGY crown and finish its initial brief turn.
    let crown = ticket(&mut c, "Coordinate");
    assert!(matches!(c.request(Command::CrownTicket { id: crown }), Response::Ok));
    let Response::Spawned { id: crown_id, .. } = start(&mut c, crown, true) else {
        panic!("spawn agy crown");
    };
    bed.await_prompt(0, "turn", "Coordinate");
    let crown_pane = c.record(crown_id).pane_key.unwrap();
    let crown_pane_id = crown_pane.split_once(':').unwrap().1.to_string();
    bed.cue(&format!("stop-{crown_pane_id}"));
    c.await_state(crown_id, "crown idle", |s| {
        *s == SessionState::Idle { stop_reason: StopReason::EndTurn }
    });

    // 2. Crown starts an AGY worker; worker's first turn finishes and wakes the crown.
    let worker = ticket(&mut c, "Run migration");
    let key = c.key_of(worker);
    assert!(matches!(
        c.crown_start(crown_id, &key, "shared_checkout"),
        Response::AgentStarted { session_started: true, .. }
    ));
    let ws = c.board().live_agent(worker).unwrap().id;
    bed.await_prompt(1, "turn", "Run migration");
    c.await_state(ws, "worker running", |s| *s == SessionState::Running);
    let worker_pane = c.record(ws).pane_key.unwrap();
    let worker_pane_id = worker_pane.split_once(':').unwrap().1.to_string();
    bed.cue(&format!("stop-{worker_pane_id}"));
    c.await_state(ws, "worker first turn idle", |s| matches!(s, SessionState::Idle { .. }));
    c.await_state(crown_id, "crown running on worker finished wake", |s| {
        *s == SessionState::Running
    });

    // While crown is running, it asks the worker (`handed`, `in_flight: 1`) and raises a step hand
    // for the person (`route: "person"`).
    assert!(matches!(
        c.crown_ask(crown_id, &key, "Check prod state", Deliver::Now, None),
        Response::AgentAsked { .. }
    ));
    wait_until(Duration::from_secs(15), "worker running on crown ask", || {
        c.record(ws).state == SessionState::Running
            && c.agent_read(crown_id, &key).is_ok_and(|view| {
                view.in_flight == Some(1)
                    && view.asked.as_ref().is_some_and(|a| a.status == "handed")
            })
    });

    let raise_cmd = serde_json::from_value(serde_json::json!({
        "cmd": "agent_hand",
        "operation": uuid::Uuid::new_v4(),
        "reason": "Run migration step",
        "ask": {"kind": "step", "why": "Needs person confirmation."}
    }))
    .unwrap();
    let Response::HandReceipt { receipt } =
        c.send(Principal::Agent { session: crown_id }, raise_cmd)
    else {
        panic!("crown step hand");
    };
    assert_eq!(receipt.route, "person");

    // 3. Restart the daemon while BOTH crown and worker finish their turns in the restart gap
    // (both Stop and AgyTitle("idle") hooks are lost while the daemon is down).
    let crown_conv = c.record(crown_id).agy_conversation_id.expect("crown conversation");
    let worker_conv = c.record(ws).agy_conversation_id.expect("worker conversation");
    let crown_transcript =
        h.dir.join("agy-brain").join(&crown_conv).join(".system_generated/logs/transcript_full.jsonl");
    let worker_transcript =
        h.dir.join("agy-brain").join(&worker_conv).join(".system_generated/logs/transcript_full.jsonl");
    let crown_len_before = std::fs::metadata(&crown_transcript).map_or(0, |m| m.len());
    h.restart_after(|| {
        bed.cue(&format!("stop-{crown_pane_id}"));
        bed.cue(&format!("stop-{worker_pane_id}"));
        wait_until(Duration::from_secs(5), "both turns close while daemon is down", || {
            std::fs::metadata(&crown_transcript).is_ok_and(|m| m.len() > crown_len_before)
                && std::fs::read_to_string(&worker_transcript)
                    .unwrap_or_default()
                    .contains("done: Check prod state")
        });
    });

    let mut c = h.client("after-gap-stop");
    // Person answers the crown's step hand without ever opening/attaching any tmux pane.
    let expected_reply = format!(
        "step hand {}\n> Run migration step\n\nThe person reports:\nI've done it",
        receipt.id
    );
    let answer_cmd = serde_json::from_value(serde_json::json!({
        "cmd": "send_hand_answers",
        "ticket": crown,
        "operation": uuid::Uuid::new_v4(),
        "answers": [{"id": receipt.id, "revision": receipt.revision, "kind": "answer", "text": "I've done it"}]
    }))
    .unwrap();
    let answer_reply = c.request(answer_cmd);
    assert!(matches!(answer_reply, Response::HandReceipt { .. }), "{answer_reply:?}");

    // Both seats recover Unknown{DaemonRestarted} -> Idle automatically: crown receives the queued
    // hand reply and worker's handed ask settles (`in_flight: 0`, `status: "taken"`).
    wait_until(Duration::from_secs(20), "crown hand reply delivered without pane attach", || {
        bed.prompts().iter().any(|(how, text)| how == "turn" && text == &expected_reply)
    });
    c.await_state(ws, "worker recovered to Idle after restart", |s| {
        *s == SessionState::Idle { stop_reason: StopReason::EndTurn }
    });
    let view = c.agent_read(crown_id, &key).unwrap();
    assert_eq!(view.in_flight, Some(0));
    assert_eq!(view.asked.as_ref().map(|a| a.status.as_str()), Some("taken"));

    // Finish crown's active turn (and any queued worker-finished wake) so crown sits settled Idle.
    let wakes_before = feed_count(h, "crown_wake", crown);
    bed.cue(&format!("stop-{crown_pane_id}"));
    c.await_state(crown_id, "crown idle after hand reply", |s| {
        *s == SessionState::Idle { stop_reason: StopReason::EndTurn }
    });
    if feed_count(h, "crown_wake", crown) > feed_count(h, "crown_wake_delivered", crown)
        || wakes_before > feed_count(h, "crown_wake_delivered", crown)
    {
        wait_until(Duration::from_secs(10), "pending crown wake delivered", || {
            c.record(crown_id).state == SessionState::Running
                || feed_count(h, "crown_wake_delivered", crown) >= feed_count(h, "crown_wake", crown)
        });
        if c.record(crown_id).state == SessionState::Running {
            bed.cue(&format!("stop-{crown_pane_id}"));
            c.await_state(crown_id, "crown idle after wake", |s| {
                *s == SessionState::Idle { stop_reason: StopReason::EndTurn }
            });
        }
    }

    // 4. Send a new crown ask to worker (`in_flight: 1`), then worker hits AGY's
    // "Quota limit reached" modal while crown sits Idle across a daemon restart.
    assert!(matches!(
        c.crown_ask(crown_id, &key, "Hit quota limit", Deliver::Idle, None),
        Response::AgentAsked { .. }
    ));
    wait_until(Duration::from_secs(15), "worker running on second crown ask", || {
        c.record(ws).state == SessionState::Running
            && c.agent_read(crown_id, &key).is_ok_and(|v| v.in_flight == Some(1))
    });

    h.restart_after(|| {
        bed.cue(&format!("quota-modal-{worker_pane_id}"));
        wait_until(Duration::from_secs(5), "worker quota modal cue consumed", || {
            !h.dir.join(format!("agy-cue/quota-modal-{worker_pane_id}")).exists()
        });
        std::thread::sleep(Duration::from_millis(100));
    });
    // Fire `AgyTitle("idle")` immediately on startup while the quota modal stands on screen
    // (racing the first pane sample): the seat must still recover to `QuotaResume`, never false `Idle`.
    bed.cue(&format!("title-idle-{worker_pane_id}"));
    let mut c = h.client("after-quota-modal-restart");
    // Already-Idle AGY crown stays Idle across the handover.
    assert_eq!(
        c.record(crown_id).state,
        SessionState::Idle { stop_reason: StopReason::EndTurn }
    );
    let quota = SessionState::RequiresAction { reason: Reason::QuotaResume };
    c.await_state(ws, "worker recovered to QuotaResume", |s| *s == quota);
    assert!(c.record(ws).agy_quota_modal_seen, "witnessed quota modal persisted on record");
    let view = c.agent_read(crown_id, &key).unwrap();
    assert_eq!(view.needs_you.as_ref().map(|n| n.reason.as_str()), Some("quota"));
    assert_eq!(view.in_flight, Some(0), "quota stop settles handed in_flight ask");
    assert_eq!(view.asked.as_ref().map(|a| a.status.as_str()), Some("taken"));

    // Dismissing the witnessed quota modal DURING another daemon handover (while the daemon is down
    // and no `AgyTitle` is emitted) still recovers `QuotaResume -> Idle` from persisted witness,
    // enabling ask_agent and sleep_agent.
    h.restart_after(|| {
        bed.cue(&format!("dismiss-quota-{worker_pane_id}"));
        wait_until(Duration::from_secs(5), "worker dismiss quota cue consumed", || {
            !h.dir.join(format!("agy-cue/dismiss-quota-{worker_pane_id}")).exists()
        });
        std::thread::sleep(Duration::from_millis(100));
    });
    let mut c = h.client("after-downtime-quota-dismiss");
    c.await_state(ws, "worker recovered to Idle after downtime quota dismissal", |s| {
        matches!(s, SessionState::Idle { .. })
    });
    assert!(!c.record(ws).agy_quota_modal_seen);
    let seen = c.agent_read(crown_id, &key).unwrap().seen;
    assert!(matches!(
        c.send(
            Principal::Agent { session: crown_id },
            Command::AgentSleepTicket { key: key.clone(), seen },
        ),
        Response::AgentTicketUpdated { .. }
    ));
    c.await_state(ws, "worker sleeps cleanly", |s| *s == SessionState::Sleeping);
}
