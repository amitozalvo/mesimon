//! Project setup gates the first launch. The same folder survives failure and retry.

// Integration-test crate: `allow-unwrap-in-tests` only reaches items marked
// #[test], not the helpers beside them, so the D26 exemption is stated here.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;
use common::*;

use std::time::{Duration, Instant};

use mesimon_core::board::{SessionKind, WorkspaceStrategy};
use mesimon_core::command::{Command, Response, SetupChoice, WorktreeItem};
use mesimon_core::workspace::INIT_SCRIPT;
use mesimon_core::Principal;

/// Claude as a stub: says whether the init script's marker was there when
/// it started (the order the feature promises), then idles.
const STUB: &str = "#!/bin/sh\n\
    if [ -f \"$PWD/init-marker\" ]; then echo seen > \"$PWD/stub-saw\"; \
    else echo unseen > \"$PWD/stub-saw\"; fi\n\
    trap 'exit 0' TERM\nwhile true; do sleep 1; done\n";

fn worktree_ticket(c: &mut TestClient, title: &str) -> ulid::Ulid {
    let id = match c.request(Command::CreateTicket {
        column: "TODO".into(),
        title: title.into(),
        workspace: Some(WorkspaceStrategy::Worktree),
        tier: None,
    }) {
        Response::Created { id, .. } => id,
        other => panic!("create: {other:?}"),
    };
    assert!(matches!(
        c.request(Command::SpawnSession {
            ticket: id,
            kind: SessionKind::Claude,
            submit_prompt: false,
            plan: false
        }),
        Response::Provisioning
    ));
    id
}

/// The ticket's session id once the parked spawn replayed.
fn session_of(c: &mut TestClient, ticket: ulid::Ulid) -> uuid::Uuid {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(s) = c.board().sessions.iter().find(|s| s.ticket == ticket) {
            return s.id;
        }
        assert!(Instant::now() < deadline, "parked spawn never replayed");
        std::thread::sleep(Duration::from_millis(150));
    }
}

fn init_outcome(harness: &Harness, ticket: ulid::Ulid, expected: &str, min_secs: u64) -> String {
    let feed = std::fs::read_to_string(harness.paths.state_dir.join("activity.jsonl")).unwrap();
    let ticket_id = ticket.to_string();
    let rows: Vec<serde_json::Value> = feed
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .filter(|row: &serde_json::Value| {
            row["cmd"] == "worktree_init" && row["ticket"] == ticket_id
        })
        .collect();
    assert_eq!(rows.len(), 1, "one init outcome for {ticket}: {feed}");
    let outcome = rows[0]["outcome"].as_str().expect("init outcome is text");
    let (status, duration) = outcome.rsplit_once(" ∙ ").expect("init outcome has a duration");
    assert_eq!(status, expected);
    let seconds: u64 = duration
        .strip_suffix(" s")
        .expect("init duration is in seconds")
        .parse()
        .expect("init duration is a nonnegative integer");
    assert_eq!(duration, format!("{seconds} s"));
    assert!(seconds >= min_secs, "init finished too early: {outcome}");
    outcome.to_owned()
}

fn choice(w: &WorktreeItem, choice: SetupChoice) -> Command {
    Command::ResolveSetup {
        ticket: w.ticket,
        attempt: w.setup_failure().unwrap().attempt,
        choice,
        start: Box::new(Command::SpawnSession {
            ticket: w.ticket,
            kind: SessionKind::Claude,
            submit_prompt: false,
            plan: false,
        }),
    }
}

#[test]
fn the_init_script_holds_the_agent_until_success_or_explicit_acceptance() {
    let Some(h) =
        Harness::boot_with_env("wtinit", Some(STUB), &[("MESIMON_WORKTREE_INIT_MS", "1500")])
    else {
        return;
    };
    init_repo(&h.repo, "a.txt", "hello\n");
    let mut c = h.client("wtinit");
    let script = h.repo.join(INIT_SCRIPT);

    // ---- a script that works: uncommitted, not executable ----------------
    // Read from the checkout and run under sh, in the worktree, with both
    // paths and the ticket named; what it prints goes to the journal.
    std::fs::write(
        &script,
        "printf '%s\\n%s\\n%s\\n%s\\n' \"$MESIMON_CHECKOUT\" \"$MESIMON_WORKTREE\" \"$PWD\" \
         \"$MESIMON_TICKET\" > init-marker\necho seeded the cache\n",
    )
    .unwrap();
    let t1 = worktree_ticket(&mut c, "warm start");
    let wt = wait_attached(&mut c, t1);
    assert_eq!(wt.detail, None, "a run that went well says nothing on the page");
    let path = std::path::PathBuf::from(wt.path.clone().unwrap());
    let marker = std::fs::read_to_string(path.join("init-marker")).unwrap();
    let lines: Vec<&str> = marker.lines().collect();
    assert_eq!(
        lines,
        [
            h.paths.repo_root.display().to_string().as_str(),
            path.display().to_string().as_str(),
            path.display().to_string().as_str(),
            "T-1",
        ],
        "the script sees the checkout, the worktree (its cwd) and the ticket"
    );
    // The agent started after the script, and in the same worktree.
    let s1 = session_of(&mut c, t1);
    wait_until(Duration::from_secs(10), "the stub to start", || path.join("stub-saw").exists());
    assert_eq!(std::fs::read_to_string(path.join("stub-saw")).unwrap().trim(), "seen");
    // The feed flushes on the writer's own cadence: waited for, not read.
    wait_until(Duration::from_secs(5), "the feed line", || {
        feed_count(&h, "worktree_init", t1) == 1
    });
    let success_outcome = init_outcome(&h, t1, "ok", 0);
    let journal = std::fs::read_to_string(h.paths.state_dir.join("daemon.log")).unwrap();
    assert!(journal.contains(&format!("init T-1: {success_outcome} ({INIT_SCRIPT})")), "{journal}");
    assert!(journal.contains("T-1 | seeded the cache"), "the output is in the journal: {journal}");
    // The agent reads the script on its own ticket: present, and how its
    // last run went.
    match c.send(Principal::Agent { session: s1 }, Command::AgentGetTicket { full: false }) {
        Response::AgentTicket { ticket } => {
            let init = ticket.worktree_init.expect("worktree_init on every read");
            assert_eq!(init.script, INIT_SCRIPT);
            assert!(init.present);
            assert_eq!(init.last.as_deref(), Some(success_outcome.as_str()));
            assert!(init.about.is_empty());
        }
        other => panic!("get_ticket: {other:?}"),
    }

    // ---- a script that fails: no agent until explicitly accepted --
    std::fs::write(&script, "#!/bin/sh\necho no cache here >&2\nexit 2\n").unwrap();
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let t2 = worktree_ticket(&mut c, "cold start");
    let wt = wait_attached(&mut c, t2);
    assert_eq!(wt.setup_failure().unwrap().output, ["no cache here"]);
    assert!(c.board().live_agent(t2).is_none());
    assert!(matches!(
        c.send(Principal::Agent { session: s1 }, choice(&wt, SetupChoice::StartAnyway)),
        Response::Err { .. }
    ));
    let mut upload = choice(&wt, SetupChoice::Retry);
    if let Command::ResolveSetup { start, .. } = &mut upload {
        **start = serde_json::from_value(serde_json::json!({
            "cmd": "prompt_session", "ticket": t2, "text": "picture", "queued": false,
            "uploads": [ulid::Ulid::new()]
        }))
        .unwrap();
    }
    assert!(matches!(c.request(upload), Response::Err { message } if message.contains("attach")));
    assert!(matches!(c.request(choice(&wt, SetupChoice::StartAnyway)), Response::Spawned { .. }));
    assert!(matches!(c.request(choice(&wt, SetupChoice::StartAnyway)), Response::Err { .. }));
    let path2 = std::path::PathBuf::from(wt.path.clone().unwrap());
    let s2 = session_of(&mut c, t2);
    wait_until(Duration::from_secs(10), "the second stub", || path2.join("stub-saw").exists());
    assert_eq!(std::fs::read_to_string(path2.join("stub-saw")).unwrap().trim(), "unseen");
    wait_until(Duration::from_secs(5), "the feed line", || {
        feed_count(&h, "worktree_init", t2) == 1
    });
    let failure_outcome = init_outcome(&h, t2, "failed ∙ exit 2", 0);
    let journal = std::fs::read_to_string(h.paths.state_dir.join("daemon.log")).unwrap();
    assert!(journal.contains(&format!("init T-2: {failure_outcome} ({INIT_SCRIPT})")), "{journal}");
    assert!(journal.contains("T-2 | no cache here"), "stderr is in the journal too: {journal}");
    match c.send(Principal::Agent { session: s2 }, Command::AgentGetTicket { full: false }) {
        Response::AgentTicket { ticket } => {
            let init = ticket.worktree_init.unwrap();
            assert_eq!(init.last.as_deref(), Some(failure_outcome.as_str()));
        }
        other => panic!("get_ticket: {other:?}"),
    }
    // The first ticket's own run is untouched by the second's.
    assert_eq!(wt_of(&mut c, t1).unwrap().detail, None);

    // ---- a script past the timeout: killed, and said -------------------
    std::fs::write(&script, "#!/bin/sh\nsleep 30\n").unwrap();
    let t3 = worktree_ticket(&mut c, "slow start");
    // While it runs the page says so; the seam is 1.5 s, so a poll sees it.
    let mut seen_running = false;
    let deadline = Instant::now() + Duration::from_secs(15);
    let wt = loop {
        let item = wt_of(&mut c, t3);
        if let Some(w) = &item {
            if w.status == "attached" {
                break w.clone();
            }
            if w.detail.as_deref() == Some("init script running") {
                seen_running = true;
            }
        }
        assert!(Instant::now() < deadline, "never attached: {item:?}");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(seen_running, "the page never said the script was running");
    assert!(wt.setup_failure().unwrap().timed_out);
    assert!(c.board().live_agent(t3).is_none());
    wait_until(Duration::from_secs(5), "the feed line", || {
        feed_count(&h, "worktree_init", t3) == 1
    });
    let timeout_outcome = init_outcome(&h, t3, "timed out", 2);
    let journal = std::fs::read_to_string(h.paths.state_dir.join("daemon.log")).unwrap();
    assert!(journal.contains(&format!("init T-3: {timeout_outcome} ({INIT_SCRIPT})")), "{journal}");
    std::fs::write(&script, "touch init-marker").unwrap();
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o644)).unwrap();
    assert!(matches!(c.request(choice(&wt, SetupChoice::Retry)), Response::Provisioning));
    let retry = wait_attached(&mut c, t3);
    assert_eq!((&retry.path, &retry.branch), (&wt.path, &wt.branch));
    assert!(retry.setup.is_none());
    let path = std::path::PathBuf::from(retry.path.unwrap());
    let _ = session_of(&mut c, t3);
    wait_until(Duration::from_secs(10), "retry starts once", || {
        std::fs::read_to_string(path.join("stub-saw")).is_ok_and(|s| s.trim() == "seen")
    });
    assert_eq!(c.board().sessions.iter().filter(|s| s.ticket == t3).count(), 1);
    assert_eq!(feed_count(&h, "worktree_init", t2), 1);
    assert!(!std::fs::read_to_string(h.paths.activity_log()).unwrap().contains("no cache here"));

    // ---- no script: nothing runs, and the agent is told there is none --
    std::fs::remove_file(&script).unwrap();
    let t4 = worktree_ticket(&mut c, "plain start");
    let wt = wait_attached(&mut c, t4);
    assert_eq!(wt.detail, None);
    let s4 = session_of(&mut c, t4);
    assert_eq!(feed_count(&h, "worktree_init", t4), 0);
    match c.send(Principal::Agent { session: s4 }, Command::AgentGetTicket { full: false }) {
        Response::AgentTicket { ticket } => {
            let init = ticket.worktree_init.unwrap();
            assert!(!init.present);
            assert_eq!(init.last, None);
        }
        other => panic!("get_ticket: {other:?}"),
    }
}

#[test]
fn failures_release_both_slots_and_retry_only_the_failed_repo() {
    let Some(h) = Harness::boot("setup_legs", Some(STUB)) else { return };
    init_repo(&h.repo, ".gitignore", "*/\n");
    let api = h.repo.join("api");
    init_repo(&api, "server", "one\n");
    std::fs::write(
        h.repo.join(INIT_SCRIPT),
        "echo run >> runs\nwhile [ ! -e \"$MESIMON_CHECKOUT/open\" ]; do sleep 0.05; done\n",
    )
    .unwrap();
    std::fs::write(api.join(INIT_SCRIPT), "echo run >> runs\ntest -f \"$MESIMON_CHECKOUT/ok\"\n")
        .unwrap();
    let mut c = h.client("legs");
    let tickets = ["one", "two", "three"].map(|title| worktree_ticket(&mut c, title));
    assert_eq!(wt_of(&mut c, tickets[2]).unwrap().status, "queued");
    std::fs::write(h.repo.join("open"), "").unwrap();
    for id in tickets {
        let w = wait_attached(&mut c, id);
        assert!(!w.path.unwrap_or_default().is_empty());
        assert_eq!(w.setup.unwrap().failed, ["api"]);
        assert!(c.board().live_agent(id).is_none());
    }
    let id = tickets[2];
    let before = wt_of(&mut c, id).unwrap();
    h.restart();
    let mut c = h.client("after");
    std::fs::write(api.join("ok"), "").unwrap();
    // An explicit legacy start has no dialog. It retries once.
    assert!(matches!(
        c.request(Command::SpawnSession {
            ticket: id,
            kind: SessionKind::Claude,
            submit_prompt: false,
            plan: false
        }),
        Response::Provisioning
    ));
    let after = wait_attached(&mut c, id);
    assert_eq!((&after.path, &after.branch), (&before.path, &before.branch));
    assert!(after.setup.is_none());
    let path = std::path::PathBuf::from(after.path.unwrap());
    assert_eq!(std::fs::read_to_string(path.join("runs")).unwrap(), "run\n");
    assert_eq!(std::fs::read_to_string(path.join("api/runs")).unwrap(), "run\nrun\n");
    assert_eq!(
        git(&h.repo, &["worktree", "list", "--porcelain"])
            .matches(&format!("branch refs/heads/{}\n", after.branch))
            .count(),
        1
    );
    session_of(&mut c, id);
}
