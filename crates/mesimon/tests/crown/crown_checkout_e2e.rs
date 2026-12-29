//! A parked conversation releases a plain (non-Git) checkout without archive.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;
use common::*;
use mesimon_core::board::SessionState;
use mesimon_core::command::{Command, Deliver, Response};
use mesimon_core::Principal;
use std::time::Duration;

fn holders(c: &mut TestClient, crown: uuid::Uuid) -> Vec<String> {
    c.crown_board(crown).checkout_held_by
}

fn park(c: &mut TestClient, crown: uuid::Uuid, key: &str) {
    let reply = c.crown_sleep(crown, key);
    assert!(matches!(reply, Response::AgentTicketUpdated { .. }), "{reply:?}");
}

#[test]
fn a_parked_done_worker_releases_a_non_git_checkout_without_archive() {
    const STUB: &str = SILENT_STUB;
    let Some(h) = Harness::boot("crown-checkout-release", Some(STUB)) else { return };
    assert!(!h.repo.join(".git").exists(), "the reported case has no Git worktrees");
    let mut c = h.client("crown-checkout-release");
    let crown_ticket = c.create_ticket("coordinate");
    let first = c.create_ticket("first worker");
    let next = c.create_ticket("next worker");
    let first_key = c.key_of(first);
    let next_key = c.key_of(next);
    let crown = h.crown_idle(&mut c, crown_ticket);
    let reply = c.crown_start(crown, &first_key, "shared_checkout");
    assert!(matches!(reply, Response::AgentStarted { woken: false, .. }), "{reply:?}");
    let first_session = c.board().live_agent(first).unwrap().id;
    h.one_turn(&mut c, first_session);
    assert_eq!(holders(&mut c, crown), vec![first_key.clone()], "idle still owns the checkout");
    park(&mut c, crown, &first_key);
    c.await_state(first_session, "parked", |s| *s == SessionState::Sleeping);
    match c.crown_start(crown, &first_key, "shared_checkout") {
        Response::Err { message } => assert!(message.contains("still stopping"), "{message}"),
        other => panic!("same worker woke before its reaper finished: {other:?}"),
    }
    let seen = c.agent_read(crown, &first_key).unwrap().seen;
    let reply = c.send(
        Principal::Agent { session: crown },
        Command::AgentMoveTicket {
            to_column: "DONE".into(),
            key: Some(first_key.clone()),
            seen,
            before: None,
            idempotency_key: None,
        },
    );
    assert!(matches!(reply, Response::AgentMoved { .. }), "{reply:?}");
    wait_until(Duration::from_secs(10), "safe parking to release the checkout", || {
        holders(&mut c, crown).is_empty()
    });
    let board = c.board();
    assert_eq!(board.ticket(first).unwrap().column, "DONE");
    assert!(!board.ticket(first).unwrap().is_archived());
    assert_eq!(board.live_agent(first).unwrap().id, first_session);
    let reply = c.crown_start(crown, &next_key, "shared_checkout");
    assert!(matches!(reply, Response::AgentStarted { woken: false, .. }), "{reply:?}");
    let next_session = c.board().live_agent(next).unwrap().id;
    h.one_turn(&mut c, next_session);
    assert_eq!(holders(&mut c, crown), vec![next_key.clone()]);
    match c.crown_start(crown, &first_key, "shared_checkout") {
        Response::Err { message } => assert!(message.contains(&next_key), "{message}"),
        other => panic!("old worker resumed over the new owner: {other:?}"),
    }
    match c.crown_ask(crown, &first_key, "continue", Deliver::Idle, None) {
        Response::AgentAsked { held_for_person, held_because, .. } => {
            assert!(held_for_person);
            assert!(held_because.unwrap().contains(&next_key));
        }
        other => panic!("ask must not resume over the new owner: {other:?}"),
    }
    assert!(matches!(
        c.request(Command::DropQueuedAsk { ticket: first, entry: None }),
        Response::Ok
    ));
    assert_eq!(c.board().live_agent(first).unwrap().state, SessionState::Sleeping);
    park(&mut c, crown, &next_key);
    wait_until(Duration::from_secs(10), "next worker's safe parking", || {
        holders(&mut c, crown).is_empty()
    });
    let reply = c.crown_start(crown, &first_key, "shared_checkout");
    assert!(matches!(reply, Response::AgentStarted { woken: true, .. }), "{reply:?}");
    assert_eq!(c.board().live_agent(first).unwrap().id, first_session, "conversation seat kept");
}

/// T-2134: a worktree the crown asks for in a folder that can cut none is a
/// start on the checkout: told as one, one agent at a time, refused in words
/// that offer no worktree. After the first commit the same ask cuts one.
#[test]
fn a_crown_start_that_falls_back_keeps_the_checkouts_rule() {
    let Some(h) = Harness::boot("crown-fall-back", Some(SILENT_STUB)) else { return };
    let mut c = h.client("crown-fall-back");
    let crown_ticket = c.create_ticket("coordinate");
    let first = c.create_ticket("first worker");
    let next = c.create_ticket("next worker");
    let (first_key, next_key) = (c.key_of(first), c.key_of(next));
    let crown = h.crown_idle(&mut c, crown_ticket);
    match c.crown_start(crown, &first_key, "worktree") {
        Response::AgentStarted { workspace, session_started, .. } => {
            assert_eq!((workspace.as_str(), session_started), ("shared_checkout", true));
        }
        other => panic!("{other:?}"),
    }
    let session = c.board().live_agent(first).unwrap().id;
    h.one_turn(&mut c, session);
    assert_eq!(holders(&mut c, crown), vec![first_key.clone()]);
    assert_eq!(c.agent_read(crown, &first_key).unwrap().workspace, "shared_checkout");
    match c.crown_start(crown, &next_key, "worktree") {
        Response::Err { message } => {
            assert!(message.contains(&first_key), "{message}");
            assert!(message.contains("no worktree can be cut here"), "{message}");
            assert!(!message.contains("use worktree"), "{message}");
        }
        other => panic!("a second agent on the checkout: {other:?}"),
    }
    assert!(c.board().live_agent(next).is_none());

    init_repo(&h.repo, "a.txt", "hello\n");
    match c.crown_start(crown, &next_key, "worktree") {
        Response::AgentStarted { workspace, session_started, .. } => {
            assert_eq!((workspace.as_str(), session_started), ("worktree", false));
        }
        other => panic!("{other:?}"),
    }
    wait_attached(&mut c, next);
    assert!(wt_of(&mut c, first).is_none(), "the first worker stays on the checkout");
    assert_eq!(holders(&mut c, crown), vec![first_key]);
}

#[test]
fn a_failed_reap_keeps_the_checkout_until_pane_absence_is_confirmed() {
    // The worker really survives SIGTERM; a Sleeping badge is not proof
    // that it stopped. Its private tmux session must still be removed.
    const STUB: &str = "#!/bin/sh\ntrap '' TERM\nexec sleep 300\n";
    // A marker that fails `kill-session`, one that fails `list-panes`, and
    // the failed kills' log.
    let files = |dir: &std::path::Path| {
        (dir.join("fail-kill"), dir.join("fail-list"), dir.join("attempts"))
    };
    let Some(h) =
        Harness::boot_staged("crown-reap-failure", Some(&claude_stub(STUB)), &[], |f, _| {
            let (failed, unknown, attempts) = files(&f.dir);
            let script = format!(
                "#!/bin/sh\nfor arg in \"$@\"; do\n\
         if [ \"$arg\" = kill-session ] && [ -e '{}' ]; then echo attempt >> '{}'; exit 1; fi\n\
         if [ \"$arg\" = list-panes ] && [ -e '{}' ]; then exit 1; fi\n\
         done\nexec '{}' \"$@\"\n",
                failed.display(),
                attempts.display(),
                unknown.display(),
                mesimon_backend_tmux::tmux_bin().display(),
            );
            stage_tmux(f, &script);
        })
    else {
        return;
    };
    let (failed, unknown, attempts) = files(&h.dir);
    let mut c = h.client("crown-reap-failure");
    let crown_ticket = c.create_ticket("coordinate");
    let worker = c.create_ticket("worker");
    let next = c.create_ticket("next worker");
    let key = c.key_of(worker);
    let next_key = c.key_of(next);
    let crown = h.crown_idle(&mut c, crown_ticket);
    assert!(matches!(c.crown_start(crown, &key, "shared_checkout"), Response::AgentStarted { .. }));
    let session = c.board().live_agent(worker).unwrap().id;
    h.one_turn(&mut c, session);
    let sid = c.board().live_agent(worker).unwrap().sid16();
    std::fs::write(&failed, "fail").unwrap();
    park(&mut c, crown, &key);
    let count = || std::fs::read_to_string(&attempts).unwrap_or_default().lines().count();
    wait_until(Duration::from_secs(12), "the first failed removal", || count() > 0);
    assert!(holders(&mut c, crown).contains(&key));
    let real = |args: &[&str]| tmux(&h.paths.tmux_sock()).args(args).output().unwrap();
    let pane = real(&["display-message", "-p", "-t", &sid, "#{pane_dead}"]);
    assert!(pane.status.success());
    assert_eq!(String::from_utf8_lossy(&pane.stdout).trim(), "0", "the old process is alive");
    assert!(matches!(c.crown_start(crown, &next_key, "shared_checkout"), Response::Err { .. }));

    std::fs::write(&unknown, "unavailable").unwrap();
    let before = count();
    wait_until(Duration::from_secs(12), "failed removal and unavailable inspection", || {
        count() > before
    });
    assert!(holders(&mut c, crown).contains(&key));
    // A daemon restart loses the in-memory reaper, so an unavailable
    // startup listing must reconstruct the parked worker's reservation.
    drop(c);
    h.restart();
    c = h.client("crown-reap-restarted");
    // An unreadable listing preserves the original live crown. Replacing
    // it here would leave another process holding this checkout.
    assert_eq!(c.board().live_agent(crown_ticket).unwrap().id, crown);
    assert!(holders(&mut c, crown).contains(&key));
    assert!(matches!(c.crown_start(crown, &next_key, "shared_checkout"), Response::Err { .. }));

    // An external removal is still not enough while the daemon cannot
    // inspect it. Only the next successful listing releases the hold.
    assert!(real(&["kill-session", "-t", &sid]).status.success());
    let before = count();
    wait_until(Duration::from_secs(12), "unknown absence remains held", || count() > before);
    assert!(holders(&mut c, crown).contains(&key));
    std::fs::remove_file(&unknown).unwrap();
    wait_until(Duration::from_secs(12), "confirmed absence releases a failed removal", || {
        !holders(&mut c, crown).contains(&key)
    });
    std::fs::remove_file(&failed).unwrap();
    let launch = c.crown_start(crown, &next_key, "shared_checkout");
    assert!(matches!(launch, Response::AgentStarted { .. }), "{launch:?}");
}
