//! `mesimon clean` and `mesimon uninstall` (T-2133), the real binary over a
//! real daemon, its private tmux server and its locked worktrees. What git
//! calls finished is `clean/tests.rs`'s in the daemon crate; here is what
//! runs: the right processes stop, no other board's do, and a refusal or a
//! dry run changes nothing.

// Integration-test crate: `allow-unwrap-in-tests` only reaches items marked
// #[test], not the helpers beside them, so the D26 exemption is stated here.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;
use common::*;

use std::path::Path;
use std::time::Duration;

use mesimon_core::command::{Command, Response};

const STUB: &str = "#!/bin/sh\ntrap 'exit 0' TERM HUP\nwhile true; do sleep 1; done\n";

fn run(h: &Harness, args: &[&str]) -> (i32, String) {
    said(h.command(args))
}

fn said(mut cmd: std::process::Command) -> (i32, String) {
    // No terminal and no pane: what the test itself runs in is not the case.
    let out = cmd.env_remove("TMUX").stdin(std::process::Stdio::null()).output().unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    (out.status.code().unwrap_or(-1), text)
}

fn listening(sock: &Path) -> bool {
    std::os::unix::net::UnixStream::connect(sock).is_ok()
}

/// One merged ticket and one with a commit of its own, both agents running
/// in locked worktrees.
fn board(name: &str) -> Option<(Harness, [std::path::PathBuf; 2])> {
    // A repository before the daemon starts: that is when it hides the board
    // from git.
    let h = Harness::boot_staged(name, Some(&claude_stub(STUB)), &[], |_, repo| {
        init_repo(repo, "a.txt", "hello\n");
    })?;
    let mut c = h.client(name);
    let (_, _, branch, merged) = ready(&mut c, "alpha");
    git(&h.repo, &["merge", "-q", "--ff-only", &branch]);
    let (_, _, _, ahead) = ready(&mut c, "beta");
    Some((h, [merged, ahead]))
}

#[test]
fn clean_stops_its_own_board_and_no_other() {
    let Some((h, [merged, ahead])) = board("clean-one") else { return };
    let (other, other_paths) = h.sibling("other");
    let mut o = TestClient::connect(&other_paths.orch_sock());
    let (_, _, other_branch, other_tree) = cut(&mut o, "gamma");
    assert!(git(&h.repo, &["worktree", "list", "--porcelain"]).contains("locked mesimon: "));

    // The plan, and nothing else, without a yes.
    let (code, dry) = run(&h, &["clean", "--dry-run"]);
    assert_eq!(code, 0, "{dry}");
    for words in ["2 running agents", "msmn/T-1-alpha", "1 commit not in main", "Dry run"] {
        assert!(dry.contains(words), "{words}: {dry}");
    }
    let (code, asked) = run(&h, &["clean"]);
    assert!(code == 1 && asked.contains("Nothing changed"), "{asked}");
    assert!(listening(&h.paths.orch_sock()) && listening(&h.paths.tmux_sock()));
    assert!(merged.is_dir() && ahead.is_dir());

    let (code, text) = run(&h, &["clean", "--yes"]);
    assert_eq!(code, 0, "{text}");
    assert!(!h.paths.rt_dir.exists() && !merged.exists(), "{text}");
    assert!(!h.paths.sessions_file().exists());
    assert_eq!(std::fs::read_to_string(ahead.join("beta.txt")).unwrap(), "beta\n");
    assert!(branch_exists(&h.repo, "msmn/T-2-beta") && !branch_exists(&h.repo, "msmn/T-1-alpha"));
    assert!(!git(&h.repo, &["worktree", "list", "--porcelain"]).contains("locked"));
    assert_eq!(git(&h.repo, &["status", "--porcelain"]), "", "the tickets stay out of git's sight");
    assert!(h.repo.join(".mesimon/board/tickets/T-1").is_dir());

    assert!(matches!(o.request(Command::Snapshot), Response::Board { .. }), "the other answers");
    assert!(listening(&other_paths.tmux_sock()) && other_tree.is_dir());
    assert!(branch_exists(&other, &other_branch));

    // Opened again, the board finds its tickets and the work that stayed.
    h.restart();
    let mut c = h.client("again");
    let board = c.board();
    assert_eq!(board.tickets.len(), 2);
    let beta = board.tickets.iter().find(|t| t.title == "beta").unwrap().id;
    assert_eq!(wt_of(&mut c, beta).unwrap().path.as_deref(), ahead.to_str());
    drop(c);

    let (code, text) = run(&h, &["clean", "--yes", "--delete-tickets"]);
    assert_eq!(code, 0, "{text}");
    assert!(!h.repo.join(".mesimon").exists() && ahead.join("beta.txt").is_file());
    let exclude = std::fs::read_to_string(h.repo.join(".git/info/exclude")).unwrap_or_default();
    assert!(!exclude.contains(".mesimon"), "{exclude}");
}

#[test]
fn a_board_open_elsewhere_or_around_us_is_left_running() {
    let Some((h, [merged, _])) = board("clean-refuse") else { return };
    let mut tui = h.client("mesimon-tui/test");
    assert!(matches!(tui.request(Command::Subscribe), Response::Ok));
    let (code, text) = run(&h, &["clean", "--yes"]);
    assert!(code == 1 && text.contains("open in another terminal"), "{text}");
    drop(tui);

    // In one of the board's own panes, by its variable and without it.
    for (n, scrub) in ["", "-u TMUX"].iter().enumerate() {
        let out = h.dir.join(format!("inside-{n}"));
        let line = format!(
            "env {scrub} HOME='{}' '{}' clean --yes --repo '{}' > '{}' 2>&1; echo $? >> '{}'; sleep 60",
            h.dir.join("home").display(),
            mesimon_binary(),
            h.repo.display(),
            out.display(),
            out.display(),
        );
        let name = format!("inside-{n}");
        let made = tmux(&h.paths.tmux_sock())
            .args(["new-session", "-d", "-s", &name, &line])
            .status()
            .unwrap();
        assert!(made.success());
        let read = || std::fs::read_to_string(&out).unwrap_or_default();
        wait_until(Duration::from_secs(20), "the clean in the pane", || read().ends_with("1\n"));
        assert!(read().contains("this terminal is inside"), "{}", read());
    }
    assert!(listening(&h.paths.orch_sock()) && listening(&h.paths.tmux_sock()) && merged.is_dir());
}

#[test]
fn uninstall_all_takes_every_board_and_keeps_unfinished_work() {
    let Some((h, [merged, ahead])) = board("uninstall") else { return };
    let (other, other_paths) = h.sibling("other");
    let state = h.paths.state_dir.parent().unwrap().to_path_buf();
    std::fs::create_dir_all(state.join("0123456789abcdef/hooks")).unwrap();
    std::fs::write(state.join("CROWN.md"), "rules\n").unwrap();
    std::fs::write(state.join("prefs.json"), "{}").unwrap();

    let (code, dry) = run(&h, &["uninstall", "--all", "--dry-run"]);
    assert_eq!(code, 0, "{dry}");
    for words in ["2 projects", "1 leftover folder", "1 commit not in main", "rm "] {
        assert!(dry.contains(words), "{words}: {dry}");
    }
    assert!(
        listening(&other_paths.orch_sock()) && merged.is_dir() && state.join("prefs.json").exists()
    );

    let (code, text) = run(&h, &["uninstall", "--all", "--yes"]);
    assert_eq!(code, 0, "{text}");
    for paths in [&h.paths, &other_paths] {
        assert!(!paths.rt_dir.exists() && paths.board_dir.is_dir(), "{text}");
    }
    assert!(!merged.exists() && ahead.join("beta.txt").is_file());
    assert!(!other_paths.state_dir.exists() && other.join("a.txt").is_file());
    let mut left: Vec<String> = std::fs::read_dir(&state)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    let mut expected = vec![h.paths.proj16.clone(), "CROWN.md".to_string()];
    expected.sort();
    assert_eq!(left, expected, "{text}");
}
