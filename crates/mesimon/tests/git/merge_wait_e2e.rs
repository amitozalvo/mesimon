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
use mesimon_core::command::{Command, MergeOutcome, Response, PROTOCOL_VERSION};
use mesimon_core::Principal;

const STUB: &str =
    "#!/bin/sh\nstty -icanon 2>/dev/null\ncat | while IFS= read -r line; do :; done\n";

/// One that keeps what is typed into it, by its ticket.
const LOGGING_STUB: &str = r#"#!/usr/bin/env python3
import os, sys, tty
from pathlib import Path
tty.setcbreak(sys.stdin.fileno())
got = Path(__file__).with_name('got-' + os.environ['MESIMON_TICKET'] + '.txt')
while data := os.read(sys.stdin.fileno(), 4096):
    with got.open('ab') as output:
        output.write(data)
"#;

struct Bed {
    h: Harness,
    c: TestClient,
    ticket: ulid::Ulid,
    sid: uuid::Uuid,
    branch: String,
    /// The ticket's key, which names its worker's log.
    c_key: String,
}

/// A worker in REVIEW with one commit, and a hook that holds its merge.
fn bed(name: &str) -> Option<Bed> {
    bed_with(name, STUB, |_| {})
}

fn bed_with(name: &str, stub: &str, stage: impl FnOnce(&TestFixture)) -> Option<Bed> {
    let env = [("MESIMON_PANE_QUIET_MS", "600000"), ("MESIMON_WT_REFRESH_TICKS", "4")];
    let h = Harness::boot_staged(name, Some(&claude_stub(stub)), &env, |f, _| stage(f))?;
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
    let c_key = c.board().ticket(ticket).unwrap().short_key.clone();
    Some(Bed { h, c, ticket, sid, branch, c_key })
}

impl Bed {
    /// `command` from a board of its own, its answer to come.
    fn ask(&self, command: Command) -> Receiver<Option<Response>> {
        let mut c = TestClient::connect(&self.h.paths.orch_sock());
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let within = Duration::from_secs(30);
            let _ = tx.send(c.try_send_within(Principal::Local, command, within));
        });
        rx
    }

    /// Merge, and return once git is inside it.
    fn merge(&self) -> Receiver<Option<Response>> {
        let answer = self.ask(Command::MergeTicket { id: self.ticket });
        wait_until(Duration::from_secs(10), "git inside the merge", || self.landings() == 1);
        answer
    }

    /// The train takes the branch, and git is inside the merge.
    fn train(&mut self) {
        let arm = Command::SetAutomation { merge_train: true, merge_notice: true };
        assert!(matches!(self.c.request(arm), Response::Ok));
        wait_until(Duration::from_secs(15), "the train inside git", || self.landings() == 1);
    }

    /// How often the worker's own input had the merged notice.
    fn notices(&self) -> usize {
        let key = &self.c_key;
        let log = self.h.dir.join(format!("got-{key}.txt"));
        let words = format!("Your branch {} has been merged into main.", self.branch);
        std::fs::read_to_string(log).unwrap_or_default().matches(&words).count()
    }

    /// `kill -9` on the daemon alone, and its socket out of the next one's way.
    fn hard_kill(&mut self) {
        let hello = Command::Hello { version: PROTOCOL_VERSION, client: "kill".into() };
        let Response::Hello { daemon_pid, .. } = self.c.request(hello) else { panic!("hello") };
        let kill = |sig: &str| {
            let mut kill = std::process::Command::new("kill");
            let out = kill.args([sig, &daemon_pid.to_string()]).output().unwrap();
            out.status.success()
        };
        assert!(kill("-9"));
        wait_until(Duration::from_secs(5), "the daemon dead", || {
            !kill("-0")
                || TestClient::try_connect(&self.h.paths.orch_sock(), Duration::ZERO).is_none()
        });
        std::fs::remove_file(self.h.paths.orch_sock()).unwrap();
    }

    fn signal_bridge(&self, sig: &str) {
        let pid = self.h.dir.join(format!("mod-bridge-{}.pid", self.sid));
        let pid = std::fs::read_to_string(pid).unwrap().trim().to_owned();
        let sent = std::process::Command::new("kill").args([sig, &pid]).status().unwrap();
        assert!(sent.success(), "kill {sig} the mod's bridge");
    }

    /// The merge's record, as a daemon killed now would leave it.
    fn record(&self) -> String {
        let path = self.h.paths.merges_dir().join(format!("{}.json", self.ticket));
        std::fs::read_to_string(path).unwrap_or_default()
    }

    fn landings(&self) -> usize {
        std::fs::read_to_string(self.h.dir.join("landing")).unwrap_or_default().lines().count()
    }

    fn go(&self) {
        std::fs::write(self.h.dir.join("go"), "").unwrap();
    }
}

/// `real`, held in any call with `word` while `hold-<word>` stands, 20 s at
/// most, and `at-<word>` says so.
fn held_script(dir: &std::path::Path, word: &str, real: &str) -> String {
    format!(
        "#!/bin/sh\nfor a do\nif [ \"$a\" = {word} ] && [ -e '{0}/hold-{word}' ]; then\n: > '{0}/at-{word}'\nn=0\nwhile [ -e '{0}/hold-{word}' ] && [ $n -lt 200 ]; do sleep 0.1; n=$((n+1)); done\nfi\ndone\nexec '{real}' \"$@\"\n",
        dir.display()
    )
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
    // Or `restart` could ask a stop of the daemon already leaving.
    wait_until(Duration::from_secs(10), "it to leave", || !b.h.paths.orch_sock().exists());
    b.h.restart();
    let mut c = b.h.client("after");
    assert_eq!(c.board().ticket(b.ticket).unwrap().column, "DONE");
    assert_eq!(b.landings(), 1);
    assert_eq!(feed_count(&b.h, "merge_ticket", b.ticket), 1, "{}", b.h.feed());
    let _ = c.request(Command::Shutdown);
}

/// Killed with git done and the board not told: the next daemon moves the
/// card and tells the agent, once, and the one after it says nothing more.
#[test]
fn a_daemon_killed_inside_a_merge_leaves_it_to_the_next_to_finish_once() {
    let Some(mut b) = bed_with("merge-kill", LOGGING_STUB, |_| {}) else { return };
    b.train();
    assert!(is_ancestor(&b.h.repo, &b.branch, "main"), "git has made it");
    assert_eq!(b.c.board().ticket(b.ticket).unwrap().column, "REVIEW");
    b.hard_kill();
    b.go();
    b.h.restart();
    b.c = b.h.client("after");
    wait_until(Duration::from_secs(20), "the card moved", || {
        b.c.board().ticket(b.ticket).unwrap().column == "DONE"
    });
    wait_until(Duration::from_secs(20), "the merged notice", || b.notices() == 1);
    let merge = b.ask(Command::MergeTicket { id: b.ticket });
    let r = answer(&merge);
    assert!(matches!(r, Response::Merge { outcome: MergeOutcome::AlreadyMerged, .. }), "{r:?}");
    // Killed once more, and stopped once in order: nothing is said again.
    b.hard_kill();
    b.h.restart();
    b.h.restart();
    b.c = b.h.client("last");
    std::thread::sleep(Duration::from_secs(7));
    assert_eq!(b.notices(), 1);
    assert_eq!(b.c.board().ticket(b.ticket).unwrap().column, "DONE");
    assert_eq!(b.landings(), 1);
    assert_eq!(feed_count(&b.h, "merge_train_merged", b.ticket), 1, "{}", b.h.feed());
    let _ = b.c.request(Command::Shutdown);
}

/// Recovery asks git once whether the merge was made. A git that fails every
/// time after that takes nothing back: the card moves and the agent hears.
#[test]
fn a_recovered_merge_is_not_asked_about_twice() {
    let Some(mut b) = bed_with("merge-proof", LOGGING_STUB, |f| {
        let (bin, dir) = (f.dir.join("bin"), f.dir.display().to_string());
        std::fs::create_dir_all(&bin).unwrap();
        let out = std::process::Command::new("which").arg("git").output().unwrap();
        let real = String::from_utf8(out.stdout).unwrap().trim().to_owned();
        let script = format!(
            "#!/bin/sh\ncase \"$* \" in *'merge-base --is-ancestor '*' refs/heads/main ')\nif [ -e '{dir}/fail' ] && ! mkdir '{dir}/asked' 2>/dev/null; then exit 128; fi;;\nesac\nexec '{real}' \"$@\"\n"
        );
        std::fs::write(bin.join("git"), script).unwrap();
        let mode = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(bin.join("git"), mode).unwrap();
        let path = std::env::var("PATH").unwrap();
        f.set_env("PATH", format!("{}:{path}", bin.display()));
    }) else {
        return;
    };
    b.train();
    b.hard_kill();
    b.go();
    std::fs::write(b.h.dir.join("fail"), "").unwrap();
    b.h.restart();
    b.c = b.h.client("after");
    wait_until(Duration::from_secs(20), "the merged notice", || b.notices() == 1);
    assert!(b.h.dir.join("asked").exists(), "git was asked under the fault");
    assert_eq!(b.c.board().ticket(b.ticket).unwrap().column, "DONE");
    assert_eq!(feed_count(&b.h, "merge_train_merged", b.ticket), 1, "{}", b.h.feed());
    let _ = b.c.request(Command::Shutdown);
}

/// Killed with git's own transaction on the base prepared and not made: that
/// git outlives the daemon, so the next one waits for its answer.
#[test]
fn a_git_that_outlives_its_daemon_is_waited_for() {
    let Some(mut b) = bed_with("merge-orphan", LOGGING_STUB, |_| {}) else { return };
    let hook = b.h.repo.join(".git/hooks/reference-transaction");
    let script = format!(
        "#!/bin/sh\n[ \"$1\" = prepared ] && grep -q refs/heads/main || exit 0\n: > '{0}/prepared'\nn=0\nwhile [ ! -e '{0}/commit' ] && [ $n -lt 200 ]; do sleep 0.1; n=$((n+1)); done\n",
        b.h.dir.display()
    );
    std::fs::write(&hook, script).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    b.go();
    let arm = Command::SetAutomation { merge_train: true, merge_notice: true };
    assert!(matches!(b.c.request(arm), Response::Ok));
    let prepared = b.h.dir.join("prepared");
    wait_until(Duration::from_secs(15), "git at its transaction", || prepared.exists());
    b.hard_kill();
    b.h.restart();
    b.c = b.h.client("after");
    // Past the time a git with no lock to show was once given.
    std::thread::sleep(Duration::from_secs(4));
    assert!(!is_ancestor(&b.h.repo, &b.branch, "main"));
    let kill = b.ask(Command::KillSession { id: b.sid });
    assert!(kill.recv_timeout(Duration::from_millis(700)).is_err(), "it waits");
    std::fs::write(b.h.dir.join("commit"), "").unwrap();
    wait_until(Duration::from_secs(20), "the card moved", || {
        b.c.board().ticket(b.ticket).unwrap().column == "DONE"
    });
    // The kill comes after the notice recovery owes, not in its place.
    assert!(matches!(answer(&kill), Response::Ok));
    wait_until(Duration::from_secs(5), "the merged notice", || b.notices() == 1);
    assert!(is_ancestor(&b.h.repo, &b.branch, "main"));
    let _ = b.c.request(Command::Shutdown);
}

/// Killed with the notice still the board's, before any of it could reach the
/// agent: the next daemon says it, once. On the hook set tmux is held as it
/// takes the words; the mod road loads none, and its notice is queued behind
/// a bridge that has stopped.
#[test]
fn a_daemon_killed_as_the_notice_loads_leaves_it_to_the_next() {
    let tmux = mesimon_backend_tmux::tmux_bin().display().to_string();
    let Some(mut b) = bed_with("merge-load", LOGGING_STUB, |f| {
        stage_tmux(f, &held_script(&f.dir, "load-buffer", &tmux));
    }) else {
        return;
    };
    let mod_road = test_road() == "mod";
    let (hold, at) = (b.h.dir.join("hold-load-buffer"), b.h.dir.join("at-load-buffer"));
    if mod_road {
        // A ping takes the stopped bridge's poll, and it asks for no more.
        b.signal_bridge("-STOP");
        let _ = b.ask(Command::ModPing { session: b.sid });
        std::thread::sleep(Duration::from_millis(500));
    }
    b.train();
    if !mod_road {
        std::fs::write(&hold, "").unwrap();
    }
    b.go();
    if mod_road {
        wait_until(Duration::from_secs(10), "the notice queued", || {
            b.c.board().ticket(b.ticket).unwrap().column == "DONE" && !b.record().is_empty()
        });
        assert!(b.record().contains("\"landed\""), "queued is not gone: {}", b.record());
    } else {
        wait_until(Duration::from_secs(10), "tmux held", || at.exists());
    }
    let within = Duration::from_secs(1);
    let r = b.c.try_send_within(Principal::Local, Command::Snapshot, within);
    assert!(matches!(r, Some(Response::Board { .. })), "the board waits on the notice's load");
    assert_eq!(b.notices(), 0);
    b.hard_kill();
    if !mod_road {
        std::fs::remove_file(&hold).unwrap();
    }
    b.h.restart();
    if mod_road {
        b.signal_bridge("-CONT");
    }
    b.c = b.h.client("after");
    wait_until(Duration::from_secs(20), "the merged notice", || b.notices() == 1);
    b.h.restart();
    std::thread::sleep(Duration::from_secs(7));
    assert_eq!(b.notices(), 1);
    assert_eq!(feed_count(&b.h, "merge_train_merged", b.ticket), 1, "{}", b.h.feed());
    let _ = b.h.client("last").request(Command::Shutdown);
}

/// A kill of the worker asked during the train's merge comes after the notice
/// it is owed, not in its place.
#[test]
fn a_kill_during_a_merge_waits_until_its_agent_has_heard() {
    let Some(mut b) = bed_with("merge-kill-agent", LOGGING_STUB, |_| {}) else { return };
    b.train();
    let kill = b.ask(Command::KillSession { id: b.sid });
    assert!(kill.recv_timeout(Duration::from_millis(700)).is_err(), "it waits");
    b.go();
    let r = answer(&kill);
    assert!(matches!(r, Response::Ok), "{r:?}");
    wait_until(Duration::from_secs(5), "the notice", || b.notices() == 1);
    // The feed reaches its file on the daemon's next flush.
    wait_until(Duration::from_secs(5), "the notice in the feed", || {
        feed_count(&b.h, "merge_train_notified", b.ticket) == 1
    });
    assert_eq!(b.c.board().ticket(b.ticket).unwrap().column, "DONE");
    let _ = b.c.request(Command::Shutdown);
}

/// The last of a merge is off the writer too: a tmux that hangs under the
/// notice, and a git that hangs under a tree's unlock, hold no other board.
/// The mod road asks tmux nothing for a notice: there it is the mod that
/// hangs, with the words taken and not yet its agent's.
#[test]
fn a_stalled_notice_or_unlock_leaves_the_board_free() {
    let bin = |f: &TestFixture| f.dir.join("bin");
    let real = |name: &str| {
        let out = std::process::Command::new("which").arg(name).output().unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    let tmux = mesimon_backend_tmux::tmux_bin().display().to_string();
    let Some(mut b) = bed_with("merge-stall", LOGGING_STUB, |f| {
        std::fs::create_dir_all(bin(f)).unwrap();
        let git = bin(f).join("git");
        std::fs::write(&git, held_script(&f.dir, "unlock", &real("git"))).unwrap();
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = std::env::var("PATH").unwrap();
        f.set_env("PATH", format!("{}:{path}", bin(f).display()));
        stage_tmux(f, &held_script(&f.dir, "list-clients", &tmux));
    }) else {
        return;
    };
    let dir = b.h.dir.clone();
    let file = |name: &str| dir.join(name);
    let (hold_tmux, at_tmux) = (file("hold-list-clients"), file("at-list-clients"));
    let (hold_git, at_git) = (file("hold-unlock"), file("at-unlock"));
    let free = |b: &mut Bed, during: &str| {
        for _ in 0..5 {
            let within = Duration::from_secs(1);
            let r = b.c.try_send_within(Principal::Local, Command::Snapshot, within);
            assert!(matches!(r, Some(Response::Board { .. })), "the board waits on {during}");
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let mod_road = test_road() == "mod";
    b.train();
    std::fs::write(if mod_road { file("mod-hold-submit") } else { hold_tmux.clone() }, "").unwrap();
    b.go();
    wait_until(Duration::from_secs(10), "the card moved", || {
        b.c.board().ticket(b.ticket).unwrap().column == "DONE"
    });
    if mod_road {
        let taken = file(&format!("mod-{}.ndjson", b.sid));
        wait_until(Duration::from_secs(10), "the mod held", || {
            std::fs::read_to_string(&taken).unwrap_or_default().contains("has been merged into")
        });
    } else {
        wait_until(Duration::from_secs(10), "tmux held", || at_tmux.exists());
    }
    free(&mut b, "the notice's road");
    assert_eq!(b.notices(), 0);
    assert_eq!(feed_count(&b.h, "merge_train_notified", b.ticket), 0, "{}", b.h.feed());
    std::fs::write(file("mod-release-submit"), "").unwrap();
    let _ = std::fs::remove_file(&hold_tmux);
    wait_until(Duration::from_secs(10), "the notice", || b.notices() == 1);

    std::fs::write(&hold_git, "").unwrap();
    assert!(matches!(b.c.request(Command::KillSession { id: b.sid }), Response::Ok));
    wait_until(Duration::from_secs(15), "git held at the unlock", || at_git.exists());
    free(&mut b, "the tree's unlock");
    std::fs::remove_file(&hold_git).unwrap();
    let _ = b.c.request(Command::Shutdown);
}
