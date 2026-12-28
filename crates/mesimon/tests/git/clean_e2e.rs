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

    // A person's own, put beside what mesimon keeps for the board.
    let state = &h.paths.state_dir;
    let saved = [state.join("saved/draft.txt"), state.join("open/saved/draft")];
    for file in &saved {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "words").unwrap();
    }

    // The plan, and nothing else, without a yes.
    let (code, dry) = run(&h, &["clean", "--dry-run"]);
    assert_eq!(code, 0, "{dry}");
    for words in [
        "2 running agents",
        "msmn/T-1-alpha",
        "1 commit not in main",
        "/saved\n",
        "/open/saved\n",
        "Dry run",
    ] {
        assert!(dry.contains(words), "{words}: {dry}");
    }
    let (code, asked) = run(&h, &["clean"]);
    assert!(code == 1 && asked.contains("Nothing changed"), "{asked}");
    assert!(listening(&h.paths.orch_sock()) && listening(&h.paths.tmux_sock()));
    assert!(merged.is_dir() && ahead.is_dir());

    let (code, text) = run(&h, &["clean", "--yes"]);
    assert_eq!(code, 0, "{text}");
    assert!(!h.paths.rt_dir.exists() && !merged.exists(), "{text}");
    let left = std::fs::read_dir(&h.paths.state_dir).unwrap().flatten().map(|e| e.file_name());
    let mut left: Vec<_> = left.map(|n| n.into_string().unwrap()).collect();
    left.sort();
    assert_eq!(left, ["open", "saved", "worktrees", "worktrees.json"], "all of mesimon's went");
    assert!(saved.iter().all(|f| std::fs::read_to_string(f).unwrap() == "words"));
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

    // From scratch, with the work that stayed still on mesimon's record.
    h.restart();
    assert!(h.client("fresh").board().tickets.is_empty());
    let scratch = h.repo.join(".mesimon/board/tickets/scratch.md");
    std::fs::write(&scratch, "words").unwrap();
    let (code, text) = run(&h, &["clean", "--yes", "--delete-tickets"]);
    assert!(code == 0 && ahead.join("beta.txt").is_file(), "{text}");
    assert!(text.contains("/tickets/scratch.md\n"), "{text}");
    assert_eq!(std::fs::read_to_string(&scratch).unwrap(), "words");
    assert_eq!(git(&h.repo, &["status", "--porcelain"]), "", "and out of git's sight");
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

/// Links reach nothing: not a file outside mesimon's folder, not another
/// board's tmux server.
#[test]
fn a_link_in_mesimons_folders_stops_it_before_anything_does() {
    let Some((h, [merged, _])) = board("clean-links") else { return };
    let state = h.paths.state_dir.parent().unwrap().to_path_buf();
    let theirs = h.dir.join("theirs");
    std::fs::create_dir(&theirs).unwrap();
    std::fs::write(theirs.join("device.toml"), "mine").unwrap();
    std::os::unix::fs::symlink(&theirs, state.join("team")).unwrap();
    let (code, text) = run(&h, &["uninstall", "--all", "--yes"]);
    assert!(code == 1 && text.contains("is a link"), "{text}");
    assert!(theirs.join("device.toml").is_file() && merged.is_dir());
    assert!(listening(&h.paths.orch_sock()) && listening(&h.paths.tmux_sock()));
    std::fs::remove_file(state.join("team")).unwrap();
    // The daemon would read the links to other boards through this one.
    let pair = format!("[[pairs]]\na = \"{}\"\nb = \"/sibling\"\n", h.repo.display());
    std::fs::write(h.dir.join("links.toml"), &pair).unwrap();
    std::os::unix::fs::symlink(h.dir.join("links.toml"), state.join("links.toml")).unwrap();
    for verb in [&["clean"][..], &["uninstall", "--all"]] {
        let (code, text) = run(&h, &[verb, &["--delete-tickets", "--yes"]].concat());
        assert!(code == 1 && text.contains("links.toml is a link"), "{text}");
        assert!(merged.is_dir() && h.repo.join(".mesimon/board/tickets/T-1").is_dir());
        assert!(h.paths.sessions_file().is_file());
        assert!(listening(&h.paths.orch_sock()) && listening(&h.paths.tmux_sock()));
        assert_eq!(std::fs::read_to_string(h.dir.join("links.toml")).unwrap(), pair);
    }
    std::fs::remove_file(state.join("links.toml")).unwrap();

    let (_, other) = h.sibling("other");
    let mut o = TestClient::connect(&other.orch_sock());
    cut(&mut o, "gamma");
    let (ours, theirs) = (h.paths.tmux_sock(), other.tmux_sock());
    let real = h.paths.rt_dir.join("real.sock");
    std::fs::rename(&ours, &real).unwrap();
    let refused = |words: &str| {
        let (code, text) = run(&h, &["clean", "--yes"]);
        assert!(code == 1 && text.contains(words), "{text}");
        assert!(merged.is_dir());
    };
    std::os::unix::fs::symlink(&theirs, &ours).unwrap();
    refused("is not a socket");
    std::fs::remove_file(&ours).unwrap();
    std::fs::hard_link(&theirs, &ours).unwrap();
    refused("is not a socket");
    std::fs::remove_file(&ours).unwrap();
    // Moved here whole, only the server itself can say whose it is.
    std::fs::rename(&theirs, &ours).unwrap();
    refused("is another board's");
    std::fs::rename(&ours, &theirs).unwrap();
    assert!(listening(&theirs));
    std::fs::rename(&real, &ours).unwrap();
    let (orch, their_orch) = (h.paths.orch_sock(), other.orch_sock());
    let aside = h.paths.rt_dir.join("aside.sock");
    std::fs::rename(&orch, &aside).unwrap();
    std::fs::rename(&their_orch, &orch).unwrap();
    refused("is another board's");
    std::fs::rename(&orch, &their_orch).unwrap();
    std::fs::rename(&aside, &orch).unwrap();
    assert!(listening(&their_orch));
}

/// A team board joined without a checkout has its tickets in mesimon's own
/// folder: they are listed, and go only for the word.
#[test]
fn a_joined_team_boards_tickets_are_listed_and_take_the_word() {
    let Some(h) = Harness::boot("clean-team", Some(STUB)) else { return };
    let state = h.paths.state_dir.parent().unwrap().to_path_buf();
    let joined = state.join("team/boards/0123456789abcdef");
    std::fs::create_dir_all(joined.join(".mesimon/board/tickets/T-1/attachments")).unwrap();
    let ticket = joined.join(".mesimon/board/tickets/T-1");
    std::fs::write(ticket.join("ticket.toml"), "").unwrap();
    let picture = "attachments/01MAYM5SHDYJQQA784DFHWFWJZ.png";
    std::fs::write(ticket.join(picture), "x").unwrap();
    std::fs::write(joined.join(".mesimon/CROWN.md"), "rules\n").unwrap();

    let sock = h.dir.join("person.sock");
    let ask = |answer: &str, meanwhile: &dyn Fn()| {
        let line = format!(
            "HOME='{}' '{}' uninstall --all --delete-tickets; echo exit $?; sleep 60",
            h.dir.join("home").display(),
            mesimon_binary(),
        );
        let ok = tmux(&sock)
            .args(["new-session", "-d", "-x", "120", "-y", "80", "-s", answer, &line])
            .status();
        assert!(ok.unwrap().success());
        let pane = || {
            let out = tmux(&sock).args(["capture-pane", "-p", "-t", answer]).output().unwrap();
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        wait_until(Duration::from_secs(20), "the question", || pane().contains("Type delete"));
        meanwhile();
        assert!(tmux(&sock).args(["send-keys", "-t", answer, "-l", answer]).status().is_ok());
        assert!(tmux(&sock).args(["send-keys", "-t", answer, "Enter"]).status().is_ok());
        wait_until(Duration::from_secs(30), "the end", || pane().contains("exit "));
        pane()
    };
    let said = ask("y", &|| ());
    assert!(said.contains("1 ticket, with notes and columns, 1 attachment, its crown"), "{said}");
    assert!(said.contains("Nothing changed.") && joined.join(".mesimon/CROWN.md").is_file());
    assert!(listening(&h.paths.orch_sock()));
    // `team/` moved away at the question, its old name a link back to it.
    let (team, moved) = (state.join("team"), h.dir.join("moved"));
    let said = ask("delete", &|| {
        std::fs::rename(&team, &moved).unwrap();
        std::os::unix::fs::symlink(&moved, &team).unwrap();
    });
    assert!(said.contains("exit 1") && h.repo.join(".mesimon").is_dir(), "{said}");
    let board = moved.join("boards/0123456789abcdef/.mesimon");
    assert!(board.join("CROWN.md").is_file() && board.join("board/tickets/T-1").is_dir());
    assert!(listening(&h.paths.orch_sock()));
    std::fs::remove_file(&team).unwrap();
    std::fs::rename(&moved, &team).unwrap();
    let _ = tmux(&sock).args(["kill-session", "-t", "delete"]).status();
    let said = ask("delete", &|| ());
    let _ = tmux(&sock).arg("kill-server").status();
    assert!(said.contains("exit 0") && !state.join("team").exists(), "{said}");
    assert!(!h.repo.join(".mesimon").exists());
}

/// What `uninstall --all` cannot trust, it neither removes nor takes for
/// nothing: a board whose record cannot be read, links a newer mesimon wrote,
/// and links that are not a plain file where there is no board at all.
#[test]
fn uninstall_all_stops_at_a_record_it_cannot_read_and_keeps_newer_links() {
    use std::os::unix::fs::PermissionsExt;
    let Some((h, [merged, _])) = board("clean-records") else { return };
    let state = h.paths.state_dir.parent().unwrap().to_path_buf();
    let mode = |file: &Path, mode| {
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    let record = h.paths.state_dir.join("worktrees.json");
    mode(&record, 0);
    for args in [
        &["clean", "--dry-run"][..],
        &["clean", "--delete-tickets", "--yes"],
        &["uninstall", "--all", "--dry-run"],
        &["uninstall", "--all", "--delete-tickets", "--yes"],
    ] {
        let (code, text) = run(&h, args);
        assert!(code == 1 && text.contains("worktrees.json cannot be read"), "{args:?}: {text}");
        assert!(merged.is_dir() && record.is_file() && h.paths.sessions_file().is_file());
        assert!(h.repo.join(".mesimon/board/tickets/T-1").is_dir());
        assert!(listening(&h.paths.orch_sock()) && listening(&h.paths.tmux_sock()));
    }
    mode(&record, 0o600);

    let links = state.join("links.toml");
    let newer = format!(
        "schema_version = 99\n[[pairs]]\na = \"{}\"\nb = \"/x\"\n[[pairs]]\na = \"/x\"\nb = \"/y\"\n",
        h.repo.display()
    );
    std::fs::write(&links, &newer).unwrap();
    let (code, text) = run(&h, &["uninstall", "--all", "--yes"]);
    assert_eq!(code, 0, "{text}");
    for words in ["written by a newer mesimon", "Left the links between boards", "links.toml."] {
        assert!(text.contains(words), "{words}: {text}");
    }
    assert!(!merged.exists() && !h.paths.sessions_file().exists());
    assert_eq!(std::fs::read_to_string(&links).unwrap(), newer);

    // A computer with no board on it.
    let home = h.dir.join("empty");
    let state = home.join(".local/state/mesimon");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("prefs.json"), "{}").unwrap();
    let all = |more: &str| {
        let mut cmd = h.command(&["uninstall", "--all", more]);
        cmd.env("HOME", &home);
        said(cmd)
    };
    let file = state.join("links.toml");
    for linked in [true, false] {
        if linked {
            std::os::unix::fs::symlink(&links, &file).unwrap();
        } else {
            std::fs::remove_file(&file).unwrap();
            std::fs::write(&file, "").unwrap();
            mode(&file, 0);
        }
        for more in ["--dry-run", "--yes"] {
            let (code, text) = all(more);
            assert!(code == 1 && text.contains("links.toml"), "{text}");
            assert!(file.symlink_metadata().is_ok() && state.join("prefs.json").is_file());
        }
    }
    mode(&file, 0o600);
    let (code, text) = all("--yes");
    assert!(code == 0 && !state.exists(), "{text}");
}
