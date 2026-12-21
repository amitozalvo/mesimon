//! M4a worktree e2e: real git repo → per-ticket worktree strategy → lazy
//! provisioning on spawn (stub claude records cwd) → clean merge → DONE gate
//! lifts → delete → grace → teardown removes worktree + branch. Second ticket:
//! conflicting branch → merge refuses → DONE gate blocks → discard delete.
//!
//! Same harness shape as m3_e2e: in-process daemon, real tmux, stub claude.

// Integration-test crate: `allow-unwrap-in-tests` only reaches items marked
// #[test], not the helpers beside them, so the D26 exemption is stated here.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;
use common::*;

use std::process::Command as Proc;
use std::time::{Duration, Instant};

use mesimon_core::board::{Board, MergeInto, SessionKind, WorkspaceStrategy};
use mesimon_core::command::{Command, DiffTarget, MergeOutcome, Response, WorktreeItem};

fn board_of(resp: Response) -> (Board, Vec<WorktreeItem>) {
    match resp {
        Response::Board { board, worktrees, .. } => (board, worktrees),
        other => panic!("expected board, got {other:?}"),
    }
}

/// `x` on the ticket's terminal row, once its shell is through its startup.
fn close_terminal(c: &mut TestClient, ticket: ulid::Ulid) {
    let Response::Board { terminals, .. } = c.request(Command::Snapshot) else { panic!("board") };
    let open = terminals.iter().find(|t| t.ticket == Some(ticket)).unwrap();
    let pane_key = open.pane_key.clone().unwrap();
    wait_until(Duration::from_secs(10), "the idle terminal to close", || {
        let close = Command::CloseTerminal { ticket, pane_key: pane_key.clone() };
        matches!(c.request(close), Response::Ok)
    });
}

#[test]
fn promotion_is_person_local_fast_forward_and_refuses_a_diverged_main() {
    use mesimon_core::command::{PendingAction, PromotionOutcome};
    let Some(h) = Harness::boot_staged("promotion", None, &[], |_, repo| {
        init_repo(repo, "a.txt", "base\n");
    }) else {
        return;
    };
    let mut c = h.client("promotion");
    let crown = c.create_ticket("review the batch");
    assert!(matches!(c.request(Command::CrownTicket { id: crown }), Response::Ok));
    let repo = h.repo.clone();
    // Track this setting deliberately so changing it dirties the destination.
    git(&repo, &["add", "-f", "--", ".mesimon/board/columns.toml"]);
    git(&repo, &["commit", "-qm", "track column settings"]);
    git(&repo, &["branch", "staging"]);
    assert!(matches!(
        c.request(Command::SetMergeInto { into: MergeInto::Branch("staging".into()) }),
        Response::Ok
    ));
    let original_main = git(&repo, &["rev-parse", "main"]);
    let dirty = c.request(Command::PromoteMain);
    assert!(
        matches!(dirty, Response::Promotion { outcome: PromotionOutcome::Refused, ref detail }
        if detail.contains("uncommitted")),
        "{dirty:?}"
    );
    assert_eq!(git(&repo, &["rev-parse", "main"]), original_main);
    assert!(!pending_of(&mut c, Some(crown)).iter().any(|p| p.action == PendingAction::CrownWake));

    // The tracked setting must be committed and included in the batch;
    // promotion never exempts it from the clean-destination requirement.
    git(
        &repo,
        &[
            "commit",
            "-qm",
            "select staging integration target",
            "--",
            ".mesimon/board/columns.toml",
        ],
    );
    let staging_wt = h.dir.join("staging-wt");
    git(&repo, &["worktree", "add", "-q", staging_wt.to_str().unwrap(), "staging"]);
    git(&staging_wt, &["merge", "--ff-only", "main"]);
    std::fs::write(staging_wt.join("staged.txt"), "stage\n").unwrap();
    git(&staging_wt, &["add", "staged.txt"]);
    git(&staging_wt, &["commit", "-qm", "staging batch"]);
    git(&repo, &["worktree", "remove", staging_wt.to_str().unwrap()]);
    assert!(git(&repo, &["status", "--porcelain"]).is_empty());
    let tip = git(&repo, &["rev-parse", "staging"]).trim().to_string();
    let promotion = c.request(Command::PromoteMain);
    assert!(
        matches!(promotion, Response::Promotion { outcome: PromotionOutcome::Promoted, .. }),
        "{promotion:?}"
    );
    assert_eq!(git(&repo, &["rev-parse", "main"]).trim(), tip);
    assert!(repo.join("staged.txt").exists());
    let wakes = pending_of(&mut c, Some(crown));
    assert!(
        wakes.iter().any(|p| p.action == PendingAction::CrownWake
            && p.text
                .as_deref()
                .is_some_and(|text| text.contains("staging") && text.contains(&tip))),
        "{wakes:?}"
    );

    // Owed promotion news survives a disposable daemon restart.
    drop(c);
    h.restart();
    let mut c = h.client("promotion-restarted");
    assert!(pending_of(&mut c, Some(crown)).iter().any(|p| p.action == PendingAction::CrownWake
        && p.text.as_deref().is_some_and(|text| text.contains(&tip))));
    commit(&repo, "main-only.txt");
    let before = git(&repo, &["rev-parse", "main"]);
    let refused = c.request(Command::PromoteMain);
    assert!(
        matches!(refused, Response::Promotion { outcome: PromotionOutcome::Refused, ref detail }
        if detail.contains("fast-forward")),
        "{refused:?}"
    );
    assert_eq!(git(&repo, &["rev-parse", "main"]), before);
    wait_until(Duration::from_secs(5), "promotion outcomes in the feed", || {
        let rows: Vec<serde_json::Value> = std::fs::read_to_string(h.paths.activity_log())
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        rows.iter().filter(|r| r["cmd"] == "promote_main" && r["outcome"] == "refused").count() == 2
            && rows
                .iter()
                .filter(|r| {
                    r["cmd"] == "promote_main"
                        && r["outcome"] == "promoted"
                        && r["detail"].as_str().is_some_and(|s| s.contains(&tip))
                })
                .count()
                == 1
            && rows
                .iter()
                .filter(|r| r["kind"] == "crown_wake" && r["cause"] == "promotion")
                .count()
                == 1
    });
}

/// Every pane on the private server: `(session name, cwd, dead)`.
fn list_panes(sock: &std::path::Path) -> Vec<(String, String, bool)> {
    let out = tmux(sock)
        .args(["list-panes", "-a", "-F", "#{session_name}|#{pane_current_path}|#{pane_dead}"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut it = l.splitn(3, '|');
            Some((it.next()?.to_string(), it.next()?.to_string(), it.next()? == "1"))
        })
        .collect()
}

fn git(repo: &std::path::Path, args: &[&str]) -> String {
    let out = Proc::new("git").arg("-C").arg(repo).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn wait_wt_status(
    c: &mut TestClient,
    ticket: ulid::Ulid,
    want: &str,
    timeout: Duration,
) -> WorktreeItem {
    let deadline = Instant::now() + timeout;
    loop {
        let (_, wts) = board_of(c.request(Command::Snapshot));
        let item = wts.iter().find(|w| w.ticket == ticket).cloned();
        if let Some(w) = &item {
            if w.status == want {
                return w.clone();
            }
        }
        assert!(Instant::now() < deadline, "binding never reached {want}; last: {item:?}");
        std::thread::sleep(Duration::from_millis(150));
    }
}

#[test]
fn m4_worktree_lifecycle() {
    if !common::require_tmux() {
        return;
    }
    if Proc::new("git").arg("--version").output().is_err() {
        eprintln!("git not installed; skipping");
        return;
    }
    let fixture = common::TestFixture::new("wt");
    let dir = fixture.dir.clone();
    std::fs::create_dir_all(&dir).unwrap();
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "user.email", "e2e@t"]);
    git(&repo, &["config", "user.name", "e2e"]);
    std::fs::write(repo.join("a.txt"), "hello\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "init"]);
    let main_tip = git(&repo, &["rev-parse", "main"]);
    git(&repo, &["checkout", "-qb", "staging"]);
    commit(&repo, "integration.txt");

    let paths = fixture.paths(&repo);
    let sock = paths.orch_sock();
    let repo_canon = paths.repo_root.clone();

    // Stub claude: records its cwd, dies politely on TERM.
    let cwd_log = dir.join("claude-cwd.log");
    let stub = dir.join("claude-stub.sh");
    std::fs::write(
        &stub,
        format!(
            "#!/bin/sh\npwd >> \"{}\"\ntrap 'exit 0' TERM\nwhile true; do sleep 1; done\n",
            cwd_log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();

    fixture.set_env("MESIMON_HOOK_BIN", env!("CARGO_BIN_EXE_mesimon"));
    fixture.set_env("MESIMON_CLAUDE_BIN", &stub);

    let daemon_repo = repo.clone();
    let daemon = fixture.daemon(&daemon_repo);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !sock.exists() {
        assert!(Instant::now() < deadline, "daemon socket never appeared");
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut c = TestClient::connect(&sock);
    assert!(matches!(
        c.request(Command::Hello {
            version: mesimon_core::command::PROTOCOL_VERSION,
            client: "wt".into()
        }),
        Response::Hello { .. }
    ));
    assert!(matches!(
        c.request(Command::SetMergeInto { into: MergeInto::Branch("staging".into()) }),
        Response::Ok
    ));

    // ---- ticket 1: worktree strategy, lazy provision on spawn -------------
    let _ = c.request(Command::CreateTicket {
        column: "TODO".into(),
        title: "Fix thing".into(),
        workspace: None,
        tier: None,
    });
    let (board, _) = board_of(c.request(Command::Snapshot));
    let t1 = board.tickets[0].id;
    assert!(matches!(
        c.request(Command::SetWorkspace { id: t1, workspace: Some(WorkspaceStrategy::Worktree) }),
        Response::Ok
    ));
    // First spawn queues provisioning and parks the spawn.
    assert!(matches!(
        c.request(Command::SpawnSession {
            ticket: t1,
            kind: SessionKind::Claude,
            submit_prompt: false,
            plan: false
        }),
        Response::Provisioning
    ));
    let wt = wait_wt_status(&mut c, t1, "attached", Duration::from_secs(10));
    assert_eq!(wt.branch, "msmn/T-1-fix-thing");
    // A fresh branch is trivially an ancestor of staging — that must read as
    // "no work yet", never "merged" (dogfood regression 2026-08-30).
    assert!(!wt.merged, "fresh branch must not read merged");
    // The parked spawn replayed: the session exists and its cwd is the worktree.
    let deadline = Instant::now() + Duration::from_secs(10);
    let sid = loop {
        let (b, _) = board_of(c.request(Command::Snapshot));
        if let Some(s) = b.sessions.iter().find(|s| s.ticket == t1) {
            break s.id;
        }
        assert!(Instant::now() < deadline, "parked spawn never replayed");
        std::thread::sleep(Duration::from_millis(150));
    };
    let (b, _) = board_of(c.request(Command::Snapshot));
    let rec = b.sessions.iter().find(|s| s.id == sid).unwrap();
    assert!(std::path::Path::new(&rec.cwd).join("integration.txt").exists(), "cut from staging");
    assert!(
        rec.cwd.contains("worktrees") && rec.cwd.ends_with("T-1-fix-thing"),
        "cwd should be the worktree: {}",
        rec.cwd
    );
    // The ticket's terminal (T-273) stands in the worktree too, as a named
    // tmux session that is no session of the ticket: the board lists it
    // nowhere, and the token goes back on `TerminalEnd`.
    let term1 = format!("msmn-term-{t1}");
    match c.request(Command::OpenTerminal { ticket: Some(t1) }) {
        Response::Attach { argv } => assert_eq!(argv.last().map(String::as_str), Some(&*term1)),
        other => panic!("expected the terminal's attach argv, got {other:?}"),
    }
    let panes = list_panes(&paths.tmux_sock());
    let term = panes.iter().find(|(name, _, _)| *name == term1).expect("the terminal's pane");
    assert_eq!(term.1, rec.cwd, "the terminal stands in the worktree");
    let (b, _) = board_of(c.request(Command::Snapshot));
    assert_eq!(b.sessions.len(), 1, "the terminal is no session: {:?}", b.sessions);
    assert!(matches!(c.request(Command::TerminalEnd), Response::Ok));
    // Workspace is locked now.
    assert!(matches!(
        c.request(Command::SetWorkspace { id: t1, workspace: None }),
        Response::Err { .. }
    ));
    // The stub's shell creates the file before writing its first line. Wait
    // for the cwd itself, not just file existence, before using that evidence.
    let deadline = Instant::now() + Duration::from_secs(5);
    let wt_path = loop {
        if let Ok(log) = std::fs::read_to_string(&cwd_log) {
            if let Some(cwd) = log.lines().next().filter(|line| !line.is_empty()) {
                break std::path::PathBuf::from(cwd);
            }
        }
        assert!(Instant::now() < deadline, "stub never logged cwd");
        std::thread::sleep(Duration::from_millis(100));
    };

    // ---- work + merge (clean) --------------------------------------------
    std::fs::write(wt_path.join("b.txt"), "agent work\n").unwrap();
    git(&wt_path, &["add", "."]);
    git(&wt_path, &["commit", "-qm", "agent work"]);

    // ---- M4b: the diff wire, end to end (connection-thread serving) -------
    std::fs::write(wt_path.join("stray.txt"), "never added\n").unwrap();
    match c.request(Command::DiffList { target: DiffTarget::Ticket { id: t1 } }) {
        Response::DiffList { branch, files, worktree_present, branch_oid, .. } => {
            assert_eq!(branch, "msmn/T-1-fix-thing");
            assert!(worktree_present);
            assert_eq!(branch_oid.len(), 40);
            let b = files.iter().find(|f| f.path == "b.txt").expect("committed file listed");
            assert_eq!(b.status, "A");
            assert_eq!((b.adds, b.dels), (Some(1), Some(0)));
            // The un-added agent file is invisible to git diff — the status
            // call must surface it as a display-only row.
            let stray = files.iter().find(|f| f.path == "stray.txt").expect("untracked row");
            assert!(stray.untracked);
            assert_eq!(stray.status, "");
        }
        other => panic!("expected DiffList, got {other:?}"),
    }
    match c.request(Command::DiffFile {
        target: DiffTarget::Ticket { id: t1 },
        path: "b.txt".into(),
        context: 3,
    }) {
        Response::DiffFile { file } => {
            assert_eq!(file.render, mesimon_core::diff::Render::Text);
            assert!(
                file.hunks[0]
                    .lines
                    .iter()
                    .any(|l| l.sign == mesimon_core::diff::Sign::Add && l.text == "agent work"),
                "hunks: {:?}",
                file.hunks
            );
        }
        other => panic!("expected DiffFile, got {other:?}"),
    }
    // No binding → the mesimon-worded refusal, served off the writer thread.
    match c.request(Command::DiffList { target: DiffTarget::Ticket { id: ulid::Ulid(999) } }) {
        Response::Err { message } => assert!(message.contains("no worktree"), "{message}"),
        other => panic!("expected refusal, got {other:?}"),
    }
    std::fs::remove_file(wt_path.join("stray.txt")).unwrap();

    // Merge refused while the (stub) session is Running.
    match c.request(Command::MergeTicket { id: t1 }) {
        Response::Merge { outcome, .. } => assert_eq!(outcome, MergeOutcome::Refused),
        other => panic!("expected merge refusal, got {other:?}"),
    }
    // DONE gate blocks while unmerged.
    match c.request(Command::MoveTicket { id: t1, column: "DONE".into(), before: None }) {
        Response::Err { message } => assert!(message.contains("unmerged"), "{message}"),
        other => panic!("expected DONE gate, got {other:?}"),
    }
    // Kill the session (quiet ticket), then merge cleanly.
    let _ = c.request(Command::KillSession { id: sid });
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match c.request(Command::MergeTicket { id: t1 }) {
            Response::Merge { outcome: MergeOutcome::Merged, .. } => break,
            Response::Merge { outcome: MergeOutcome::Refused, detail, .. } => {
                // Session may still be winding down through the reaper.
                assert!(Instant::now() < deadline, "merge never went through: {detail}");
                std::thread::sleep(Duration::from_millis(300));
            }
            other => panic!("unexpected merge response: {other:?}"),
        }
    }
    assert!(repo_canon.join("b.txt").is_file(), "merge must land in the staging checkout");
    assert_eq!(git(&repo, &["rev-parse", "main"]), main_tip, "main was not promoted");
    // DONE gate lifts.
    assert!(matches!(
        c.request(Command::MoveTicket { id: t1, column: "DONE".into(), before: None }),
        Response::Ok
    ));
    // Delete (merged — no discard needed) → grace → teardown.
    // The terminal opened in it above holds the delete until it is closed.
    err_containing(
        c.request(Command::DeleteTicket { id: t1, discard_worktree: false }),
        mesimon_core::quiet::TERMINAL_OPEN,
    );
    close_terminal(&mut c, t1);
    assert!(matches!(
        c.request(Command::DeleteTicket { id: t1, discard_worktree: false }),
        Response::Ok
    ));
    let deadline = Instant::now() + Duration::from_secs(25);
    loop {
        let gone_dir = !wt_path.exists();
        let gone_branch =
            !git(&repo, &["branch", "--list", "msmn/T-1-fix-thing"]).contains("T-1-fix-thing");
        if gone_dir && gone_branch {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "teardown incomplete: dir gone={gone_dir} branch gone={gone_branch}"
        );
        std::thread::sleep(Duration::from_millis(300));
    }

    // ---- ticket 2: conflict path + discard delete -------------------------
    let _ = c.request(Command::CreateTicket {
        column: "TODO".into(),
        title: "clash".into(),
        workspace: None,
        tier: None,
    });
    let (board, _) = board_of(c.request(Command::Snapshot));
    let t2 = board.tickets.iter().find(|t| t.title == "clash").unwrap().id;
    let _ =
        c.request(Command::SetWorkspace { id: t2, workspace: Some(WorkspaceStrategy::Worktree) });
    let _ = c.request(Command::SpawnSession {
        ticket: t2,
        kind: SessionKind::Bash,
        submit_prompt: false,
        plan: false,
    });
    let wt2 = wait_wt_status(&mut c, t2, "attached", Duration::from_secs(10));
    assert_eq!(wt2.branch, "msmn/T-2-clash");
    // Diverge the same file on both sides.
    std::fs::write(repo_canon.join("a.txt"), "staging side\n").unwrap();
    git(&repo, &["commit", "-aqm", "staging change"]);
    let wt2_path = {
        let out = git(&repo, &["worktree", "list", "--porcelain"]);
        out.lines()
            .filter_map(|l| l.strip_prefix("worktree "))
            .find(|p| p.ends_with("T-2-clash"))
            .unwrap()
            .to_string()
    };
    let wt2_path = std::path::PathBuf::from(wt2_path);
    std::fs::write(wt2_path.join("a.txt"), "branch side\n").unwrap();
    git(&wt2_path, &["commit", "-aqm", "branch change"]);
    // Kill the bash session so the ticket is quiet, then merge → NeedsRebase
    // (staging moved past the branch — ff-only policy sends the agent to rebase;
    // mesimon never mints merge commits).
    let (b, _) = board_of(c.request(Command::Snapshot));
    let sid2 = b.sessions.iter().find(|s| s.ticket == t2).unwrap().id;
    let _ = c.request(Command::KillSession { id: sid2 });
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match c.request(Command::MergeTicket { id: t2 }) {
            Response::Merge { outcome: MergeOutcome::NeedsRebase, .. } => break,
            Response::Merge { outcome: MergeOutcome::Refused, .. } => {
                assert!(Instant::now() < deadline, "needs-rebase verdict never arrived");
                std::thread::sleep(Duration::from_millis(300));
            }
            other => panic!("unexpected merge response: {other:?}"),
        }
    }
    // Delete without discard refuses; discard delete proceeds to teardown.
    match c.request(Command::DeleteTicket { id: t2, discard_worktree: false }) {
        Response::Err { message } => assert!(message.contains("unmerged"), "{message}"),
        other => panic!("expected delete gate, got {other:?}"),
    }
    // A terminal standing in the worktree (T-273) holds the delete until the
    // person closes it (T-2030), discard or not.
    let term2 = format!("msmn-term-{t2}");
    assert!(matches!(
        c.request(Command::OpenTerminal { ticket: Some(t2) }),
        Response::Attach { .. }
    ));
    assert!(list_panes(&paths.tmux_sock()).iter().any(|(name, _, _)| *name == term2));
    assert!(matches!(c.request(Command::TerminalEnd), Response::Ok));
    err_containing(
        c.request(Command::DeleteTicket { id: t2, discard_worktree: true }),
        mesimon_core::quiet::TERMINAL_OPEN,
    );
    close_terminal(&mut c, t2);
    assert!(matches!(
        c.request(Command::DeleteTicket { id: t2, discard_worktree: true }),
        Response::Ok
    ));
    let deadline = Instant::now() + Duration::from_secs(25);
    loop {
        let gone_dir = !wt2_path.exists();
        let gone_branch =
            !git(&repo, &["branch", "--list", "msmn/T-2-clash"]).contains("T-2-clash");
        if gone_dir && gone_branch {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "discard teardown incomplete: dir gone={gone_dir} branch gone={gone_branch}"
        );
        std::thread::sleep(Duration::from_millis(300));
    }
    assert!(
        !list_panes(&paths.tmux_sock()).iter().any(|(name, _, _)| *name == term2),
        "the worktree's terminal went with the worktree"
    );

    // ---- cleanup ----------------------------------------------------------
    let _ = c.request(Command::Shutdown);
    let _ = daemon.join();
}

/// T-683: barred bindings (`worktrees.json` a newer build wrote) refuse a
/// worktree ticket's spawn on EVERY road, and cut no tree. The three guarded
/// callers (the desk's `c`, the phone's start, the crown's) refused already;
/// the queue's `Start` — a column ask on an empty seat — and the pending-spawn
/// replay reached `queue_provision` and orphaned a tree `persist_worktrees`
/// would never record. The refusal now sits in `resolve_spawn_cwd`, under all
/// of them, and the workspace choice in `set_workspace`, under the desk, the
/// crown and the phone alike.
#[test]
fn barred_bindings_refuse_a_queued_start_and_cut_no_tree() {
    const STUB: &str = "#!/bin/sh\ntrap 'exit 0' TERM\nwhile true; do sleep 1; done\n";
    let Some(h) = Harness::boot("wtbar", Some(STUB)) else { return };
    if Proc::new("git").arg("--version").output().is_err() {
        eprintln!("git not installed; skipping");
        return;
    }
    git(&h.repo, &["init", "-q", "-b", "main"]);
    git(&h.repo, &["config", "user.email", "e2e@t"]);
    git(&h.repo, &["config", "user.name", "e2e"]);
    std::fs::write(h.repo.join("a.txt"), "hello\n").unwrap();
    git(&h.repo, &["add", "."]);
    git(&h.repo, &["commit", "-qm", "init"]);

    // A bindings file from a newer mesimon: valid bytes this build must not
    // downgrade, so the loader bars every write to it.
    let bindings = h.paths.state_dir.join("worktrees.json");
    let future = r#"{"schema_version":99,"bindings":{}}"#;
    h.restart_after(|| std::fs::write(&bindings, future).unwrap());
    let mut c = h.client("wtbar");

    let ticket = match c.request(Command::CreateTicket {
        column: "TODO".into(),
        title: "barred start".into(),
        workspace: Some(WorkspaceStrategy::Worktree),
        tier: None,
    }) {
        Response::Created { id, .. } => id,
        other => panic!("create failed: {other:?}"),
    };
    let barred = |resp: Response| match resp {
        Response::Err { message } => {
            assert!(message.contains("could not be read"), "{message}");
            assert!(message.contains("worktrees.json"), "{message}");
        }
        other => panic!("expected the barred refusal, got {other:?}"),
    };

    // The queue's `Start`: a column ask on the empty seat. A worktree ticket's
    // seat starts now whatever the toggle says, so both roads reach `deliver`.
    for queued in [false, true] {
        match c.request(Command::PromptColumn {
            requests: Default::default(),
            column: "TODO".into(),
            text: "go".into(),
            queued,
            accept_plan: false,
        }) {
            Response::Asked { started, failed, queued, .. } => {
                assert_eq!((started, failed, queued), (0, 1, 0));
            }
            other => panic!("column ask: {other:?}"),
        }
    }
    wait_until(Duration::from_secs(5), "the two refusals in the feed", || {
        feed_count(&h, "prompt_column_failed", ticket) == 2
    });
    // The desk's own `c`, and the desk's workspace choice.
    barred(c.request(Command::SpawnSession {
        ticket,
        kind: SessionKind::Claude,
        submit_prompt: false,
        plan: false,
    }));
    barred(c.request(Command::SetWorkspace { id: ticket, workspace: None }));

    // Nothing was cut, nothing was recorded, nothing was overwritten.
    let trees = std::fs::read_dir(h.paths.worktrees_root())
        .map(|d| d.filter_map(|e| e.ok()).map(|e| e.path()).collect::<Vec<_>>())
        .unwrap_or_default();
    assert!(trees.is_empty(), "a tree was cut under barred bindings: {trees:?}");
    assert_eq!(std::fs::read_to_string(&bindings).unwrap(), future);
    assert!(git(&h.repo, &["branch", "--list", "msmn/*"]).trim().is_empty());
    assert!(c.board().sessions.is_empty());
}

/// T-779: on a board whose work merges on a forge, nothing moves the local
/// base: the forge merges, a fetch moves `origin/main`, and a worktree cut
/// from the stale local `main` starts behind every merge since. Here the
/// remote moved ahead by four merges and was fetched; the remote's URL names
/// a forge; the ticket's branch starts at the remote's tip, and local `main`
/// stays put. T-786: one commit on the branch then reads `ahead` 1, counted
/// against `origin/main`, not 5 against the local `main`.
#[test]
fn a_forge_boards_worktree_starts_at_the_fetched_upstream() {
    const STUB: &str = "#!/bin/sh\ntrap 'exit 0' TERM\nwhile true; do sleep 1; done\n";
    let Some(h) = Harness::boot_with_env("wtcut", Some(STUB), &[("MESIMON_WT_REFRESH_TICKS", "4")])
    else {
        return;
    };
    if Proc::new("git").arg("--version").output().is_err() {
        eprintln!("git not installed; skipping");
        return;
    }
    let repo = &h.repo;
    git(repo, &["init", "-q", "-b", "main"]);
    git(repo, &["config", "user.email", "e2e@t"]);
    git(repo, &["config", "user.name", "e2e"]);
    std::fs::write(repo.join("a.txt"), "hello\n").unwrap();
    git(repo, &["add", "."]);
    git(repo, &["commit", "-qm", "init"]);
    let local = git(repo, &["rev-parse", "main"]).trim().to_string();

    // The remote, and a merge on it this checkout never pulled.
    let bare = h.dir.join("remote.git");
    git(&h.dir, &["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()]);
    git(repo, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git(repo, &["push", "-q", "-u", "origin", "main"]);
    let other = h.dir.join("other");
    git(&h.dir, &["clone", "-q", bare.to_str().unwrap(), other.to_str().unwrap()]);
    git(&other, &["config", "user.email", "e2e@t"]);
    git(&other, &["config", "user.name", "e2e"]);
    for n in 1..=4 {
        std::fs::write(other.join(format!("b{n}.txt")), "merged on the forge\n").unwrap();
        git(&other, &["add", "."]);
        git(&other, &["commit", "-qm", &format!("!{n}")]);
    }
    git(&other, &["push", "-q", "origin", "main"]);
    git(repo, &["fetch", "-q", "origin"]);
    let upstream = git(repo, &["rev-parse", "origin/main"]).trim().to_string();
    assert_ne!(upstream, local);
    // The URL a forge is read by; the fetch above is done with.
    git(repo, &["remote", "set-url", "origin", "https://gitlab.example.com/g/api.git"]);

    let mut c = h.client("wtcut");
    // T-810: a board whose branches land through pull requests.
    assert!(matches!(
        c.request(Command::SetMergeInto { into: MergeInto::PullRequests }),
        Response::Ok
    ));
    let ticket = match c.request(Command::CreateTicket {
        column: "TODO".into(),
        title: "starts current".into(),
        workspace: Some(WorkspaceStrategy::Worktree),
        tier: None,
    }) {
        Response::Created { id, .. } => id,
        other => panic!("create failed: {other:?}"),
    };
    assert!(matches!(
        c.request(Command::SpawnSession {
            ticket,
            kind: SessionKind::Claude,
            submit_prompt: false,
            plan: false
        }),
        Response::Provisioning
    ));
    let wt = wait_wt_status(&mut c, ticket, "attached", Duration::from_secs(10));
    assert_eq!(
        git(repo, &["rev-parse", &wt.branch]).trim(),
        upstream,
        "the branch starts at the fetched upstream"
    );
    assert!(!wt.merged, "a fresh branch is no work, never merged");
    assert_eq!(git(repo, &["rev-parse", "main"]).trim(), local, "local main never moves");

    // One commit of the ticket's own: one ahead of where it was cut from.
    let path = std::path::PathBuf::from(wt.path.clone().expect("an attached tree has a path"));
    git(&path, &["config", "user.email", "e2e@t"]);
    git(&path, &["config", "user.name", "e2e"]);
    std::fs::write(path.join("w.txt"), "the ticket's work\n").unwrap();
    git(&path, &["add", "."]);
    git(&path, &["commit", "-qm", "work"]);
    let deadline = Instant::now() + Duration::from_secs(15);
    let wt = loop {
        let (_, wts) = board_of(c.request(Command::Snapshot));
        let item = wts.iter().find(|w| w.ticket == ticket).cloned();
        if let Some(w) = item.as_ref().filter(|w| w.ahead > 0) {
            break w.clone();
        }
        assert!(Instant::now() < deadline, "the commit was never counted; last: {item:?}");
        std::thread::sleep(Duration::from_millis(150));
    };
    assert_eq!(wt.ahead, 1, "counted against origin/main, not local main: {wt:?}");
    assert_eq!(wt.counted, "origin/main");
    assert!(!wt.needs_rebase && !wt.merged, "{wt:?}");

    // T-810: on a board that merges into main the train lands a branch in
    // the local main, so that is where a branch starts and what it counts
    // against: the forge's merges are not this board's.
    assert!(matches!(c.request(Command::SetMergeInto { into: MergeInto::Main }), Response::Ok));
    let local_ticket = match c.request(Command::CreateTicket {
        column: "TODO".into(),
        title: "starts local".into(),
        workspace: Some(WorkspaceStrategy::Worktree),
        tier: None,
    }) {
        Response::Created { id, .. } => id,
        other => panic!("create failed: {other:?}"),
    };
    assert!(matches!(
        c.request(Command::SpawnSession {
            ticket: local_ticket,
            kind: SessionKind::Claude,
            submit_prompt: false,
            plan: false
        }),
        Response::Provisioning
    ));
    let wt = wait_wt_status(&mut c, local_ticket, "attached", Duration::from_secs(10));
    assert_eq!(git(repo, &["rev-parse", &wt.branch]).trim(), local, "cut at the local main");
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let (_, wts) = board_of(c.request(Command::Snapshot));
        let first = wts.iter().find(|w| w.ticket == ticket).cloned();
        if first.as_ref().is_some_and(|w| w.counted.is_empty()) {
            assert_eq!(first.unwrap().ahead, 5, "the first ticket counted against local main");
            break;
        }
        assert!(Instant::now() < deadline, "never counted against local main: {first:?}");
        std::thread::sleep(Duration::from_millis(150));
    }
}

#[test]
fn idle_standing_worktree_follows_main_while_dirty_neighbor_keeps_its_files() {
    use mesimon_core::board::SessionState;
    let Some(h) = Harness::boot_staged(
        "standing-idle",
        Some(&claude_stub(SILENT_STUB)),
        &[("MESIMON_WT_REFRESH_TICKS", "4")],
        |_, repo| init_repo(repo, "base", "original"),
    ) else {
        return;
    };
    let mut c = h.client("standing");
    let (clean, cs, _, path) = cut(&mut c, "reviewer");
    let (_, ds, _, dirty) = cut(&mut c, "dirty reviewer");
    let from = git(&dirty, &["rev-parse", "HEAD"]);
    std::fs::write(dirty.join("base"), "mine").unwrap();
    for sid in [cs, ds] {
        hook_send(
            &h.paths.hook_sock(),
            &sid.to_string(),
            "UserPromptSubmit",
            r#"{"prompt":"review"}"#,
        );
        c.await_state(sid, "working", |s| *s == SessionState::Running);
        hook_send(&h.paths.hook_sock(), &sid.to_string(), "Stop", r#"{"stop_hook_active":false}"#);
        c.await_state(sid, "idle", |s| matches!(s, SessionState::Idle { .. }));
    }
    git(&h.repo, &["checkout", "-qb", "delivery"]);
    commit(&h.repo, "delivered");
    git(&h.repo, &["checkout", "-q", "main"]);
    git(&h.repo, &["merge", "--ff-only", "delivery"]);
    wait_until(Duration::from_secs(20), "standing files at merged tip", || {
        path.join("delivered").exists()
    });
    assert_eq!(git(&dirty, &["rev-parse", "HEAD"]), from);
    assert_eq!(std::fs::read_to_string(dirty.join("base")).unwrap(), "mine");
    assert!(!wt_of(&mut c, clean).unwrap().merged);
}

#[test]
fn pending_cut_survives_restart_and_an_orphan_landing_never_reads_merged() {
    let Some(h) = Harness::boot_staged(
        "standing-restart",
        Some(&claude_stub(SILENT_STUB)),
        &[("MESIMON_WT_REFRESH_TICKS", "4")],
        |fixture, repo| {
            init_repo(repo, "base", "original");
            git(repo, &["config", "core.logAllRefUpdates", "false"]);
            let wrapper = fixture.dir.join("git");
            std::fs::write(
                &wrapper,
                r#"#!/bin/sh
case " $* " in
  *" --no-overwrite-ignore "*)
    if mkdir "$RECUT_GATE/started" 2>/dev/null; then
      # Orphaned by the restart, this shell outlives the fixture's reaper:
      # it gives up once the fixture's folder is gone.
      while [ ! -f "$RECUT_GATE/release" ]; do [ -d "$RECUT_GATE" ] || exit 1; sleep .05; done
    else
      echo "fatal: index.lock already exists" >&2
      exit 128
    fi ;;
esac
PATH="$REAL_GIT_PATH" exec git "$@"
"#,
            )
            .unwrap();
            std::fs::set_permissions(wrapper, std::os::unix::fs::PermissionsExt::from_mode(0o755))
                .unwrap();
            let path = std::env::var("PATH").unwrap();
            fixture.set_env("RECUT_GATE", fixture.dir.display().to_string());
            fixture.set_env("REAL_GIT_PATH", &path);
            fixture.set_env("PATH", format!("{}:{path}", fixture.dir.display()));
        },
    ) else {
        return;
    };
    let mut c = h.client("orphan");
    let (observer, _, _, probe) = ready(&mut c, "observer");
    let (id, sid, _, path) = cut(&mut c, "verifier");
    quiet(&mut c, id, sid);
    assert!(matches!(
        c.request(Command::MoveTicket { id, column: "REVIEW".into(), before: None }),
        Response::Ok
    ));
    commit(&h.repo, "delivered");
    wait_until(Duration::from_secs(20), "old daemon git waiting", || {
        h.dir.join("started").exists()
    });
    let binding = || mesimon_daemon::worktree::load_bindings(&h.paths).unwrap()[&id].clone();
    assert!(binding().recut.is_some());
    drop(c);
    h.restart();
    let mut c = h.client("orphan-restarted");
    wait_until(Duration::from_secs(20), "replacement git refused by lock", || {
        wt_of(&mut c, id).and_then(|w| w.detail).is_some_and(|s| s.contains("index.lock"))
    });
    assert!(binding().recut.is_some());
    assert!(
        matches!(c.prompt(id, "review the delivered files"), Response::Queued { .. }),
        "board words must wait for the orphan"
    );
    assert!(matches!(c.request(Command::DropQueuedAsk { ticket: id, entry: None }), Response::Ok));
    std::fs::write(h.dir.join("release"), "").unwrap();
    wait_until(Duration::from_secs(20), "orphan tip reconciled", || {
        assert!(!wt_of(&mut c, id).unwrap().merged);
        path.join("delivered").exists() && binding().recut.is_none()
    });
    assert_eq!(binding().base_oid, git(&path, &["rev-parse", "HEAD"]).trim());
    commit(&probe, "after-reconcile");
    wait_until(Duration::from_secs(20), "a flags pass after reconciliation", || {
        let (board, trees) = board_of(c.request(Command::Snapshot));
        assert_eq!(board.ticket(id).unwrap().column, "REVIEW");
        assert!(!trees.iter().find(|w| w.ticket == id).unwrap().merged);
        trees.iter().any(|w| w.ticket == observer && w.ahead == 2)
    });
}

fn fresh_refusal_releases_words(dirty: bool) {
    let Some(h) = Harness::boot_staged(
        if dirty { "recut-dirty-recheck" } else { "recut-index-lock" },
        Some(&claude_stub(RECORDING_STUB)),
        &[("MESIMON_WT_REFRESH_TICKS", "4")],
        |fixture, repo| {
            init_repo(repo, "base", "original");
            // Pause the worker's first status read after its intent is durable.
            let shim = fixture.dir.join("git");
            std::fs::write(
                &shim,
                r#"#!/bin/sh
case " $* " in
  *" status --porcelain=v1 --untracked-files=no "*)
    if [ -f "$GATE/bindings" ] && grep -q '"recut"' "$GATE/bindings" && mkdir "$GATE/check" 2>/dev/null; then
      n=0
      while [ ! -f "$GATE/release" ] && [ "$n" -lt 400 ]; do sleep .05; n=$((n+1)); done
    fi ;;
esac
PATH="$REAL_GIT_PATH" exec git "$@"
"#,
            )
            .unwrap();
            std::fs::set_permissions(shim, std::os::unix::fs::PermissionsExt::from_mode(0o755))
                .unwrap();
            let path = std::env::var("PATH").unwrap();
            fixture.set_env("GATE", &fixture.dir);
            fixture.set_env("REAL_GIT_PATH", &path);
            fixture.set_env("PATH", format!("{}:{path}", fixture.dir.display()));
        },
    ) else {
        return;
    };
    std::os::unix::fs::symlink(
        mesimon_daemon::worktree::bindings_file(&h.paths),
        h.dir.join("bindings"),
    )
    .unwrap();
    let mut c = h.client("fresh");
    let (id, sid, _, wt) = cut(&mut c, "standing");
    h.one_turn(&mut c, sid);
    let from = git(&wt, &["rev-parse", "HEAD"]);
    commit(&h.repo, "delivered");
    wait_until(Duration::from_secs(20), "worker rechecking a journaled cut", || {
        h.dir.join("check").exists()
    });
    let expected = if dirty {
        std::fs::write(wt.join("base"), "mine").unwrap();
        "worktree changed"
    } else {
        let dir = git(&wt, &["rev-parse", "--absolute-git-dir"]);
        std::fs::write(std::path::Path::new(dir.trim()).join("index.lock"), "held").unwrap();
        "index.lock"
    };
    let words = "review after the failed cut";
    assert!(matches!(c.prompt(id, words), Response::Queued { .. }));
    std::fs::write(h.dir.join("release"), "").unwrap();
    wait_until(Duration::from_secs(20), "fresh refusal releases the queued words", || {
        h.got().contains(words)
    });
    assert_eq!(git(&wt, &["rev-parse", "HEAD"]), from);
    let bindings = mesimon_daemon::worktree::load_bindings(&h.paths).unwrap();
    assert!(!bindings[&id].pending_recut());
    assert!(wt_of(&mut c, id).unwrap().detail.is_some_and(|s| s.contains(expected)));
}

#[test]
fn fresh_index_lock_refusal_releases_queued_words() {
    fresh_refusal_releases_words(false);
}

#[test]
fn dirty_recheck_before_git_starts_releases_queued_words() {
    fresh_refusal_releases_words(true);
}

#[test]
fn recovered_cut_retries_the_same_target_when_its_index_lock_clears() {
    use mesimon_daemon::worktree::{load_bindings, save_bindings, Recut};
    let Some(h) = Harness::boot_staged(
        "recut-retry",
        Some(&claude_stub(SILENT_STUB)),
        &[("MESIMON_WT_REFRESH_TICKS", "4")],
        |_, repo| init_repo(repo, "base", "original"),
    ) else {
        return;
    };
    let mut c = h.client("recovery");
    let (id, sid, _, wt) = cut(&mut c, "reviewer");
    quiet(&mut c, id, sid);
    drop(c);
    let dir = git(&wt, &["rev-parse", "--absolute-git-dir"]);
    let lock = std::path::Path::new(dir.trim()).join("index.lock");
    h.restart_after(|| {
        let from = git(&wt, &["rev-parse", "HEAD"]).trim().to_owned();
        commit(&h.repo, "delivered");
        let to = git(&h.repo, &["rev-parse", "main"]).trim().to_owned();
        let mut bindings = load_bindings(&h.paths).unwrap();
        bindings.get_mut(&id).unwrap().recut = Some(Recut { from, to });
        save_bindings(&h.paths, &bindings).unwrap();
        std::fs::write(&lock, "held").unwrap();
    });
    let mut c = h.client("retry");
    wait_until(Duration::from_secs(20), "recovered move refused on the held lock", || {
        wt_of(&mut c, id).and_then(|w| w.detail).is_some_and(|s| s.contains("index.lock"))
    });
    assert!(load_bindings(&h.paths).unwrap()[&id].pending_recut());
    std::fs::remove_file(lock).unwrap();
    wait_until(Duration::from_secs(20), "retry lands without a second restart", || {
        wt.join("delivered").exists() && !load_bindings(&h.paths).unwrap()[&id].pending_recut()
    });
}
