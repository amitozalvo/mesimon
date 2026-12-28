//! The first run with no git step (T-2134), through the real binary: a fresh
//! folder and a repository with no commits start their first ticket on the
//! shared checkout with worktrees left on, the first commit gives the next
//! ticket one with no setting changed, a folder that holds repositories keeps
//! its worktrees, and the home folder is asked about before a board is made
//! in it. Nothing here ever finds a `git init` or a commit mesimon made.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use mesimon_core::board::{
    AgentTools, MergeInto, SessionKind, SessionState, Template, WorkspaceStrategy,
};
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
/// offers no pull requests, Enter twice opens the board with worktrees on,
/// and the first ticket is said to run on the shared checkout: Esc makes none and
/// remembers nothing, Enter goes on to its title, and the next ticket is
/// not asked about. The folder's git is as the person left it.
#[test]
fn a_fresh_folder_says_once_where_tickets_run() {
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
        let answered = |t: &String| !t.contains("setup_pending") && t.contains("worktree");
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

/// Start `ticket`'s agent, as `c` does.
fn start(c: &mut TestClient, ticket: ulid::Ulid, kind: SessionKind) -> Response {
    c.request(Command::SpawnSession { ticket, kind, submit_prompt: false, plan: false })
}

/// The whole life of a new board (T-2134), in a folder with no repository
/// and in one with no commits. Setup leaves worktrees on; the first ticket
/// starts in the folder itself; the person makes a first commit; the next
/// tickets get worktrees, one filed before the commit included, and nothing
/// on the board was changed in between. The first ticket stays where it is:
/// asleep and awake again, and through the daemon's file.
#[test]
fn the_first_commit_turns_worktrees_on_by_itself() {
    for repository in [false, true] {
        let stage = |_: &TestFixture, repo: &Path| {
            if repository {
                git(repo, &["init", "-q", "-b", "main"]);
            }
        };
        let stub = claude_stub("#!/bin/sh\ncat >/dev/null\n");
        let Some(h) = Harness::boot_staged("first-commit", Some(&stub), &[], stage) else { return };
        let mut c = h.client("first-commit");
        assert!(matches!(c.request(setup()), Response::Ok));
        let worktree = Some(WorkspaceStrategy::Worktree);
        let laid = c.board();
        assert_eq!(laid.workspace, worktree, "Setup leaves worktrees on");
        assert_eq!(laid.merge_into, MergeInto::Main, "nowhere to open a pull request yet");
        let r = c.request(Command::SetBoardWorkspace { workspace: WorkspaceStrategy::Worktree });
        assert!(matches!(r, Response::Ok), "{r:?}");
        let root = h.repo.canonicalize().unwrap();
        let cwd = |c: &mut TestClient, id| PathBuf::from(c.record(id).cwd).canonicalize().unwrap();
        let state = |c: &mut TestClient, id| {
            c.board().ticket(id).map(|t| (t.workspace, t.workspace_defaulted)).unwrap()
        };

        let first = c.create_ticket("say hello");
        let waiting = c.create_ticket("filed before the commit");
        let shell = c.create_ticket("only a terminal");
        assert_eq!(state(&mut c, first), (worktree, true));
        let session = c.spawn_claude(first);
        assert_eq!(cwd(&mut c, session), root, "in the folder itself");
        assert!(wt_of(&mut c, first).is_none(), "and no worktree was asked for");
        let shared = (Some(WorkspaceStrategy::SharedCheckout), true);
        assert_eq!(state(&mut c, first), shared, "a shared checkout ticket from here");
        let r = start(&mut c, shell, SessionKind::Bash);
        assert!(matches!(r, Response::Spawned { .. }), "{r:?}");
        assert_eq!(state(&mut c, shell), (worktree, true), "a terminal decides nothing");
        // Words for a ticket not started yet can wait for the checkout.
        h.prompt_turn(&mut c, session);
        let queued = |ticket| Command::PromptSession {
            recipient: None,
            ticket,
            text: "after the first".into(),
            queued: true,
            immediately: false,
            accept_plan: false,
            resend: false,
            plan: false,
            tier: None,
            uploads: Vec::new(),
        };
        let r = c.request(queued(waiting));
        assert!(!matches!(r, Response::Err { .. }), "{r:?}");
        let pending = |c: &mut TestClient| match c.request(Command::Snapshot) {
            Response::Board { pending, .. } => {
                pending.iter().filter(|p| p.ticket == waiting).count()
            }
            other => panic!("{other:?}"),
        };
        assert_eq!(pending(&mut c), 1, "queued behind the agent at work");
        let r = c.request(Command::DropQueuedAsk { ticket: waiting, entry: None });
        assert!(matches!(r, Response::Ok), "{r:?}");
        // Words kept there start their ticket on the checkout in their turn.
        let behind = c.create_ticket("behind the first");
        let r = c.request(queued(behind));
        assert!(matches!(r, Response::Queued { .. }), "{r:?}");
        h.end_turn(&mut c, session);
        wait_until(WAIT, "the queued start", || c.board().live_agent(behind).is_some());
        let second = c.board().live_agent(behind).unwrap().id;
        assert_eq!(cwd(&mut c, second), root, "in the folder too");
        wait_until(WAIT, "its ticket to be shared", || state(&mut c, behind) == shared);
        assert_untouched(&h.repo, repository);

        // What the person does, and all they do.
        if !repository {
            git(&h.repo, &["init", "-q", "-b", "main"]);
        }
        std::fs::write(h.repo.join("a.txt"), "hello\n").unwrap();
        git(&h.repo, &["add", "a.txt"]);
        git(&h.repo, &["commit", "-q", "-m", "first"]);

        let next = c.create_ticket("the next one");
        for id in [waiting, next, shell] {
            let r = start(&mut c, id, SessionKind::Claude);
            assert!(matches!(r, Response::Provisioning), "{r:?}");
            let tree = PathBuf::from(wait_attached(&mut c, id).path.expect("a path"));
            assert!(tree.join("a.txt").is_file(), "a real worktree, cut from the commit");
            wait_until(WAIT, "its agent in the worktree", || {
                let board = c.board();
                board.live_agent(id).is_some_and(|s| Path::new(&s.cwd) == tree)
            });
            assert_eq!(state(&mut c, id).0, worktree);
        }
        let board = c.board();
        assert_eq!(board.workspace, laid.workspace);
        assert_eq!(board.columns, laid.columns, "no setting was changed");

        // The first ticket stays: no worktree, and its agent wakes there.
        assert_eq!(state(&mut c, first), shared);
        assert!(matches!(c.request(Command::SleepSession { id: session }), Response::Ok));
        c.await_state(session, "parked", |s| *s == SessionState::Sleeping);
        wait_until(WAIT, "the first agent awake again", || {
            let wake = Command::ResumeSession { id: session, confirm: false };
            matches!(c.request(wake), Response::Spawned { .. })
        });
        assert_eq!(cwd(&mut c, session), root, "a conversation is not moved");
        assert!(wt_of(&mut c, first).is_none());
        // A copy of it is a new ticket, and asks for what the board gives.
        let r = c.request(Command::DuplicateTicket { id: first });
        let Response::Created { id: copy } = r else { panic!("{r:?}") };
        assert_eq!(state(&mut c, copy), (worktree, true));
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
        kind: SessionKind::Claude,
        submit_prompt: false,
        plan: false,
    });
    assert!(matches!(r, Response::Provisioning), "{r:?}");
    let tree = PathBuf::from(wait_attached(&mut c, id).path.expect("a path"));
    assert!(tree.join("api/a.txt").is_file() && tree.join("web/a.txt").is_file());
    assert!(!h.repo.join(".git").exists(), "the folder itself is still no repository");
}

/// A plain folder somewhere inside a repository with commits is no repository
/// of its own: git finds the parent's from there, and the board does not use
/// it. The first agent runs in the folder, and the parent gains no branch and
/// no worktree.
#[test]
fn a_plain_folder_inside_a_repository_leaves_the_parent_alone() {
    let stage = |fixture: &TestFixture, root: &Path| {
        let parent = &fixture.dir;
        git(parent, &["init", "-q", "-b", "main"]);
        std::fs::write(parent.join("parent.txt"), "hello\n").unwrap();
        git(parent, &["add", "parent.txt"]);
        git(parent, &["commit", "-q", "-m", "parent"]);
        std::fs::write(root.join("notes.txt"), "never added\n").unwrap();
    };
    let stub = claude_stub("#!/bin/sh\ncat >/dev/null\n");
    let Some(h) = Harness::boot_staged("first-inside", Some(&stub), &[], stage) else { return };
    let mut c = h.client("first-inside");
    assert!(matches!(c.request(setup()), Response::Ok));
    let parent = |args: &[&str]| git(&h.dir, args);
    let refs = ["for-each-ref"];
    let trees = ["worktree", "list", "--porcelain"];
    let before = (parent(&refs), parent(&trees));

    // The board's own reading of git, which starts used to go by.
    let mut read = None;
    wait_until(WAIT, "the git sample", || {
        if let Response::Board { git, .. } = c.request(Command::Snapshot) {
            read = git.sampled.then_some(git.no_worktree);
        }
        read.is_some()
    });
    assert_eq!(read, Some(true), "no worktree can be cut here");

    let id = c.create_ticket("scope");
    let session = c.spawn_claude(id);
    let cwd = PathBuf::from(c.record(session).cwd).canonicalize().unwrap();
    assert_eq!(cwd, h.repo.canonicalize().unwrap(), "in the board's folder");
    assert!(cwd.join("notes.txt").is_file(), "beside the person's file");
    assert!(wt_of(&mut c, id).is_none());
    let shared = Some(WorkspaceStrategy::SharedCheckout);
    assert_eq!(c.board().ticket(id).unwrap().workspace, shared);
    assert_eq!((parent(&refs), parent(&trees)), before, "the parent repository is untouched");
    assert!(!h.repo.join(".git").exists());
}

/// A flick and a held arrow reach the terminal as one read (T-2153): every
/// step in it is taken, and the Enter behind them opens the card they ended
/// on.
#[test]
fn a_burst_of_steps_in_one_write_is_taken_whole_and_in_order() {
    if !require_tmux() {
        return;
    }
    let fixture = TestFixture::new("nav-burst");
    let root = fixture.dir.join("repo");
    std::fs::create_dir_all(&root).unwrap();
    let paths = fixture.paths(&root);
    let _daemon = fixture.daemon(&root);
    let mut c = TestClient::connect(&paths.orch_sock());
    let version = mesimon_core::command::PROTOCOL_VERSION;
    c.request(Command::Hello { version, client: "nav-burst".into() });
    assert!(matches!(c.request(setup()), Response::Ok));
    for n in 10..22 {
        c.create_ticket(&format!("card-{n}"));
    }
    let board = c.board();
    let column = board.columns.iter().find(|c| !board.column_tickets(&c.name).is_empty()).unwrap();
    let cards: Vec<String> =
        board.column_tickets(&column.name).iter().map(|t| t.title.clone()).collect();
    assert_eq!(cards.len(), 12);
    let screen = Screen::open(&fixture, "burst", &root);
    screen.shows(&cards[0]);
    let send = |keys: &[&str]| {
        let sent = tmux(&screen.sock).args(["send-keys", "-t", "me"]).args(keys).status();
        assert!(sent.unwrap().success());
    };
    // Only the open ticket's title is on its page.
    let opened = || {
        let one = |text: &String| cards.iter().filter(|card| text.contains(*card)).count() == 1;
        wait_until_says(WAIT, "one ticket's page", || screen.text(), one);
        let text = screen.text();
        cards.iter().position(|card| text.contains(card)).unwrap()
    };
    // Down to `Add a crown`, under the last card, and back. The top is no
    // place to compare at: a held `up` stops on the first card by the clock.
    let mut keys = vec!["Down"; 20];
    keys.extend(["Up"; 5]);
    for key in &keys {
        send(&[key]);
        std::thread::sleep(Duration::from_millis(40));
    }
    send(&["Enter"]);
    let singly = opened();
    assert_eq!(singly, 7, "five up from under the last of twelve");
    send(&["Escape"]);
    screen.shows("IN PROGRESS");
    keys.push("Enter");
    send(&keys);
    assert_eq!(opened(), singly);
}
