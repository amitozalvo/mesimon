//! The board's own merge runs off the writer (T-2045). The repository's
//! `post-merge` hook holds git inside the fast-forward until the test lets it
//! go, so what the daemon does meanwhile is watched, not timed.

// Integration-test crate: `allow-unwrap-in-tests` only reaches items marked
// #[test], not the helpers beside them, so the D26 exemption is stated here.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;
use common::*;

use std::os::unix::fs::PermissionsExt;
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

use mesimon_core::board::SessionState;
use mesimon_core::command::{Command, MergeOutcome, Response};

const STUB: &str =
    "#!/bin/sh\nstty -icanon 2>/dev/null\ncat | while IFS= read -r line; do :; done\n";

struct Bed {
    h: Harness,
    c: TestClient,
    ticket: ulid::Ulid,
    branch: String,
}

/// A worker in REVIEW with one commit, and a hook that holds its merge.
fn bed(name: &str) -> Option<Bed> {
    let h = Harness::boot_with_env(name, Some(STUB), &[("MESIMON_PANE_QUIET_MS", "600000")])?;
    init_repo(&h.repo, "a.txt", "hello\n");
    let hook = h.repo.join(".git/hooks/post-merge");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    // It lets go by itself in 20 s: a red test must not hold the daemon.
    let script = format!(
        "#!/bin/sh\necho x >> '{0}/landing'\nn=0\nwhile [ ! -e '{0}/go' ] && [ $n -lt 200 ]; do sleep 0.1; n=$((n+1)); done\n",
        h.dir.display()
    );
    std::fs::write(&hook, script).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut c = h.client(name);
    let (ticket, sid, branch, _) = ready(&mut c, "alpha");
    std::thread::sleep(Duration::from_millis(500));
    h.one_turn(&mut c, sid);
    c.await_state(sid, "idle", |s| matches!(s, SessionState::Idle { .. }));
    wait_until(Duration::from_secs(5), "the worker in REVIEW", || {
        c.board().ticket(ticket).unwrap().column == "REVIEW"
    });
    Some(Bed { h, c, ticket, branch })
}

impl Bed {
    /// `command` from a board of its own, its answer to come.
    fn ask(&self, command: Command) -> Receiver<Option<Response>> {
        let mut c = TestClient::connect(&self.h.paths.orch_sock());
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let within = Duration::from_secs(30);
            let _ = tx.send(c.try_send_within(
                mesimon_core::principal::Principal::Local,
                command,
                within,
            ));
        });
        rx
    }

    /// Merge, and return once git is inside it.
    fn merge(&self) -> Receiver<Option<Response>> {
        let answer = self.ask(Command::MergeTicket { id: self.ticket });
        wait_until(Duration::from_secs(10), "git inside the merge", || self.landings() == 1);
        answer
    }

    fn landings(&self) -> usize {
        std::fs::read_to_string(self.h.dir.join("landing")).unwrap_or_default().lines().count()
    }

    fn go(&self) {
        std::fs::write(self.h.dir.join("go"), "").unwrap();
    }
}

fn answer(rx: &Receiver<Option<Response>>) -> Response {
    rx.recv_timeout(Duration::from_secs(15)).unwrap().expect("an answer, not a closed connection")
}

fn merged(rx: &Receiver<Option<Response>>) {
    let r = answer(rx);
    assert!(matches!(r, Response::Merge { outcome: MergeOutcome::Merged, .. }), "{r:?}");
}

/// Before T-2045 the first request here waited for the hook.
#[test]
fn the_board_goes_on_while_a_merge_runs() {
    let Some(mut b) = bed("merge-wait") else { return };
    let merge = b.merge();
    // Other boards, other tickets, and a look at this one.
    let other = b.c.create_ticket("beta");
    let r = b.c.request(Command::RenameTicket { id: other, title: "gamma".into() });
    assert!(matches!(r, Response::Ok), "{r:?}");
    assert_eq!(b.c.board().ticket(b.ticket).unwrap().column, "REVIEW", "not landed yet");
    // A change to the ticket waits its turn behind the merge.
    let rename = b.ask(Command::RenameTicket { id: b.ticket, title: "later".into() });
    let second = b.ask(Command::MergeTicket { id: b.ticket });
    assert!(rename.recv_timeout(Duration::from_millis(700)).is_err(), "it waits");
    assert_eq!(b.c.board().ticket(b.ticket).unwrap().title, "alpha");
    assert!(merge.try_recv().is_err(), "the answer is the outcome");

    b.go();
    merged(&merge);
    assert!(matches!(answer(&rename), Response::Ok));
    let r = answer(&second);
    assert!(matches!(r, Response::Merge { outcome: MergeOutcome::AlreadyMerged, .. }), "{r:?}");
    let t = b.c.board().ticket(b.ticket).unwrap().clone();
    assert_eq!((t.title.as_str(), t.column.as_str()), ("later", "DONE"));
    assert!(is_ancestor(&b.h.repo, &b.branch, "main"));
    assert_eq!(b.landings(), 1);
    let _ = b.c.request(Command::Shutdown);
}

/// A stop asked under a merge comes after it: git's side and the board's are
/// never parted, and the next daemon has nothing to make again.
#[test]
fn a_stop_during_a_merge_waits_for_it_and_loses_nothing() {
    let Some(b) = bed("merge-stop") else { return };
    let merge = b.merge();
    let stop = b.ask(Command::Shutdown);
    assert!(stop.recv_timeout(Duration::from_millis(700)).is_err(), "it waits");
    b.go();
    merged(&merge);
    let _ = answer(&stop);
    b.h.restart();
    let mut c = b.h.client("after");
    assert_eq!(c.board().ticket(b.ticket).unwrap().column, "DONE");
    assert_eq!(b.landings(), 1);
    assert_eq!(feed_count(&b.h, "merge_ticket", b.ticket), 1, "{}", b.h.feed());
    let _ = c.request(Command::Shutdown);
}
