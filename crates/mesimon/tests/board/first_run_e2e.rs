//! The first run with no git step (T-2134), through the real binary: a fresh
//! folder and a repository with no commits open on the shared checkout and
//! start their first ticket there, a folder that holds repositories keeps
//! its worktrees, and the home folder is asked about before a board is made
//! in it. Nothing here ever finds a `git init` or a commit mesimon made.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use mesimon_core::board::{AgentTools, MergeInto, Template, WorkspaceStrategy};
use mesimon_core::command::{Command, Response};

use crate::common::*;

const WAIT: Duration = Duration::from_secs(20);

/// `mesimon` as a person runs it, in a terminal of its own: a tmux server
/// apart from the board's, 80 by 24, so the intro has no room to play.
struct Screen {
    sock: PathBuf,
}

impl Screen {
    fn open(fixture: &TestFixture, name: &str, cwd: &Path) -> Screen {
        let screen = Screen { sock: fixture.dir.join(format!("{name}.sock")) };
        let run = format!("'{}'; echo \"left $?\"; exec sleep 60", mesimon_binary());
        let out = tmux(&screen.sock)
            .env_clear()
            .envs(fixture.env())
            .args(["-f", "/dev/null", "new-session", "-d", "-s", "me", "-x", "80", "-y", "24"])
            .arg("-c")
            .arg(cwd)
            .args(["/bin/sh", "-c", &run])
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        screen
    }

    fn text(&self) -> String {
        let out = tmux(&self.sock).args(["capture-pane", "-p", "-t", "me"]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn shows(&self, words: &str) {
        let what = format!("the screen to show {words:?}");
        wait_until_says(WAIT, &what, || self.text(), |text| text.contains(words));
    }

    fn hides(&self, words: &str) {
        let what = format!("the screen to drop {words:?}");
        wait_until_says(WAIT, &what, || self.text(), |text| !text.contains(words));
    }

    fn press(&self, key: &str) {
        let ok = tmux(&self.sock).args(["send-keys", "-t", "me", key]).status().unwrap();
        assert!(ok.success(), "send {key}");
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        kill_tmux(&self.sock);
    }
}

/// Everything directly in `dir`, by name.
fn listing(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// The titles of the tickets on `root`'s board, sorted.
fn titles(root: &Path) -> Vec<String> {
    let Ok(dir) = std::fs::read_dir(root.join(".mesimon/board/tickets")) else { return vec![] };
    let mut out: Vec<String> = dir
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path().join("ticket.toml")).ok())
        .filter_map(|t| {
            let line = t.lines().find_map(|l| l.strip_prefix("title = "))?;
            Some(line.trim_matches('"').to_string())
        })
        .collect();
    out.sort();
    out
}

fn columns_file(root: &Path) -> String {
    std::fs::read_to_string(root.join(".mesimon/board/columns.toml")).unwrap_or_default()
}

/// Every way out of the home folder's question, Enter twice included, leaves
/// the folder as it was: no board, no daemon.
#[test]
fn leaving_the_home_folder_question_makes_nothing() {
    if !require_tmux() {
        return;
    }
    let fixture = TestFixture::new("home-leave");
    let home = fixture.dir.join("home");
    let sock = fixture.paths(&home).orch_sock();
    let before = listing(&home);
    for (i, keys) in
        [&["q"][..], &["Escape"], &["Enter", "Enter"], &["j", "C-c"]].iter().enumerate()
    {
        let screen = Screen::open(&fixture, &format!("s{i}"), &home);
        screen.shows("Are you sure you want to open mesimon here?");
        assert_eq!(listing(&home), before, "asked before anything is made");
        for key in *keys {
            screen.press(key);
        }
        screen.shows("left 0");
        screen.shows("nothing made here");
        assert_eq!(listing(&home), before, "{keys:?} leaves the folder as it was");
        assert!(!sock.exists(), "{keys:?}: no daemon was started");
    }
}

/// Choosing the second row makes the board there, and it is asked once: the
/// home folder is a board then, and opens as one.
#[test]
fn choosing_it_makes_the_home_folder_a_board() {
    if !require_tmux() {
        return;
    }
    let fixture = TestFixture::new("home-make");
    let home = fixture.dir.join("home");
    let _paths = fixture.paths(&home);
    let screen = Screen::open(&fixture, "a", &home);
    screen.shows("Are you sure you want to open mesimon here?");
    screen.press("j");
    screen.shows("› Yes");
    screen.press("Enter");
    screen.shows("How do you usually work?");
    assert!(home.join(".mesimon/board").is_dir());
    screen.press("C-c");
    screen.shows("left 0");
    let again = Screen::open(&fixture, "b", &home);
    again.shows("How do you usually work?");
    again.press("C-c");
    again.shows("left 0");
}

/// `mkdir demo && cd demo && mesimon`, and the same after `git init`: Setup
/// offers no pull requests, Enter twice opens the board on the shared
/// checkout, and the first ticket is said to run there: Esc makes none and
/// remembers nothing, Enter goes on to its title, and the next ticket is
/// not asked about. The folder's git is as the person left it.
#[test]
fn a_fresh_folder_opens_on_the_shared_checkout() {
    if !require_tmux() {
        return;
    }
    let fixture = TestFixture::new("first-run");
    for (name, says) in [("demo", "needs a git repository"), ("empty", "needs a first commit")] {
        let root = fixture.dir.join(name);
        std::fs::create_dir_all(&root).unwrap();
        if name == "empty" {
            git(&root, &["init", "-q", "-b", "main"]);
        }
        let _paths = fixture.paths(&root);
        let screen = Screen::open(&fixture, name, &root);
        screen.shows("How do you usually work?");
        screen.shows(says);
        screen.press("Enter");
        screen.shows("Your board is ready");
        screen.press("Enter");
        let answered = |t: &String| !t.contains("setup_pending") && t.contains("shared_checkout");
        wait_until_says(WAIT, "Setup's answers on disk", || columns_file(&root), answered);
        let notice = "Tickets here run on the shared checkout.";
        screen.press("o");
        screen.shows(notice);
        screen.press("Escape");
        screen.hides(notice);
        assert!(!columns_file(&root).contains("shared_folder_seen"), "Esc remembers nothing");
        assert_eq!(titles(&root), Vec::<String>::new(), "and makes nothing");
        screen.press("o");
        screen.shows(notice);
        screen.press("Enter");
        screen.hides(notice);
        for (n, title) in ["first", "second"].iter().enumerate() {
            if n > 0 {
                screen.press("o");
            }
            screen.press(title);
            screen.press("Enter");
            wait_until_says(WAIT, title, || titles(&root), |t| t.len() == n + 1);
        }
        assert_eq!(titles(&root), ["first", "second"], "every letter typed is in the title");
        assert!(columns_file(&root).contains("shared_folder_seen = true"));
        assert_untouched(&root, name == "empty");
        screen.press("C-c");
        screen.shows("left 0");
    }
}

/// No `git init` where there was no repository, no commit where there was.
fn assert_untouched(root: &Path, repository: bool) {
    assert_eq!(root.join(".git").exists(), repository, "mesimon made no repository");
    if repository {
        assert_eq!(git(root, &["rev-list", "--all", "--count"]).trim(), "0", "nor a commit");
    }
}

fn setup() -> Command {
    Command::ApplySetup {
        template: Template::PullRequests,
        noun: "PR".into(),
        merge_into: MergeInto::PullRequests,
        // What a Setup that did not look would ask.
        workspace: WorkspaceStrategy::Worktree,
        agent_tools: AgentTools::Full,
    }
}

/// The first ticket's agent starts in the folder itself, with no git step,
/// whatever workspace Setup asked for; where there is no repository it gets
/// no pull requests either.
#[test]
fn the_first_ticket_starts_with_no_git_step() {
    for repository in [false, true] {
        let stage = |_: &TestFixture, repo: &Path| {
            if repository {
                git(repo, &["init", "-q", "-b", "main"]);
            }
        };
        let stub = claude_stub("#!/bin/sh\ncat >/dev/null\n");
        let Some(h) = Harness::boot_staged("first-ticket", Some(&stub), &[], stage) else { return };
        let mut c = h.client("first-ticket");
        assert!(matches!(c.request(setup()), Response::Ok));
        let board = c.board();
        assert_eq!(board.workspace, Some(WorkspaceStrategy::SharedCheckout));
        let merges = if repository { MergeInto::PullRequests } else { MergeInto::Main };
        assert_eq!(board.merge_into, merges);
        let id = c.create_ticket("say hello");
        c.spawn_claude(id);
        let root = h.repo.canonicalize().unwrap();
        let panes = || list_panes(&h.paths.tmux_sock());
        wait_until_says(WAIT, "the agent's pane in the folder itself", panes, |panes| {
            panes.iter().any(|(_, cwd, dead)| Path::new(cwd) == root && !dead)
        });
        assert!(wt_of(&mut c, id).is_none(), "no worktree was asked for");
        assert_untouched(&h.repo, repository);
        // Asked for outright, a worktree is refused in words that say why.
        let r = c.request(Command::SetBoardWorkspace { workspace: WorkspaceStrategy::Worktree });
        err_containing(r, if repository { "make a first commit" } else { "no git repository" });
    }
}

/// A folder that is no repository but holds some (T-368) keeps a worktree
/// per ticket, cut from each repository in it.
#[test]
fn a_folder_of_repositories_keeps_its_worktrees() {
    let stage = |_: &TestFixture, root: &Path| {
        for name in ["api", "web"] {
            init_repo(&root.join(name), "a.txt", "hello\n");
        }
    };
    let stub = claude_stub("#!/bin/sh\ncat >/dev/null\n");
    let Some(h) = Harness::boot_staged("first-multi", Some(&stub), &[], stage) else { return };
    let mut c = h.client("first-multi");
    assert!(matches!(c.request(setup()), Response::Ok));
    let board = c.board();
    assert_eq!(board.workspace, Some(WorkspaceStrategy::Worktree));
    assert_eq!(board.merge_into, MergeInto::PullRequests);
    let id = c.create_ticket("touch both");
    let r = c.request(Command::SpawnSession {
        ticket: id,
        kind: mesimon_core::board::SessionKind::Claude,
        submit_prompt: false,
        plan: false,
    });
    assert!(matches!(r, Response::Provisioning), "{r:?}");
    let tree = PathBuf::from(wait_attached(&mut c, id).path.expect("a path"));
    assert!(tree.join("api/a.txt").is_file() && tree.join("web/a.txt").is_file());
    assert!(!h.repo.join(".git").exists(), "the folder itself is still no repository");
}
