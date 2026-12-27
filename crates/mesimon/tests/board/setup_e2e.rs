//! Setup (T-816) end to end against a real daemon: a fresh board waits for
//! it, `ApplySetup` writes the template's columns, the workflow, the
//! workspace a new ticket is stamped with, the agents' tools and the brief
//! in one turn, and a board that already has a ticket keeps its columns.
//!
//! No tmux and no agent: Setup is board state, so this runs everywhere.

// Integration-test crate: `allow-unwrap-in-tests` only reaches items marked
// #[test], not the helpers beside them, so the D26 exemption is stated here.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::{Duration, Instant};

use mesimon_core::board::{AgentTools, Board, MergeInto, Template, WorkspaceStrategy};
use mesimon_core::command::{Command, Response};
use mesimon_core::structure::{Like, Parts};

use crate::common;
use common::*;

fn names(b: &Board) -> Vec<String> {
    b.sorted_columns().iter().map(|c| c.name.clone()).collect()
}

fn setup(template: Template, noun: &str, workspace: WorkspaceStrategy) -> Command {
    Command::ApplySetup {
        template,
        noun: noun.into(),
        merge_into: template.merge_into(),
        workspace,
        agent_tools: AgentTools::Annotate,
    }
}

/// The digest Setup or Import would have shown for `folder`, every part on.
fn shown(folder: &std::path::Path, repo: &std::path::Path) -> String {
    let repo = std::fs::canonicalize(repo).unwrap();
    let src = mesimon_daemon::store::read_source(&folder.to_string_lossy(), &repo).unwrap();
    mesimon_core::structure::digest(&src.board, Parts::default())
}

#[test]
fn setup_writes_the_board_once_and_keeps_a_ticket_s_columns() {
    let fixture = common::TestFixture::new("setup");
    let repo = fixture.dir.join("repo");
    // With a commit: a worktree can be cut from it (T-2134).
    init_repo(&repo, "a.txt", "hello\n");
    let paths = fixture.paths(&repo);
    let sock = paths.orch_sock();
    let cols_path = repo.join(".mesimon/board/columns.toml");

    let _daemon = fixture.daemon(&repo);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !sock.exists() {
        assert!(Instant::now() < deadline, "daemon socket never appeared");
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut c = TestClient::connect(&sock);
    assert!(matches!(
        c.request(Command::Hello {
            version: mesimon_core::command::PROTOCOL_VERSION,
            client: "setup".into()
        }),
        Response::Hello { .. }
    ));

    // ---- a fresh board waits for Setup, on today's defaults ----------------
    let board = board_of(c.request(Command::Snapshot));
    assert!(board.setup_pending);
    assert!(board.system_prompt, "the brief is on by default");
    assert_eq!(board.workspace, None);
    assert_eq!(names(&board), ["TODO", "IN PROGRESS", "REVIEW", "DONE"]);

    // ---- one command writes every answer -----------------------------------
    let r = c.request(setup(Template::PullRequestsProduction, "MR", WorkspaceStrategy::Worktree));
    assert!(matches!(r, Response::Ok), "{r:?}");
    let board = board_of(c.request(Command::Snapshot));
    assert!(!board.setup_pending);
    assert!(board.system_prompt, "Setup showed the brief, and it stays on");
    assert_eq!(board.merge_into, MergeInto::PullRequests);
    assert_eq!(board.workspace, Some(WorkspaceStrategy::Worktree));
    assert_eq!(names(&board), ["TODO", "IN PROGRESS", "MR OPEN", "MERGED", "PRODUCTION"]);
    assert!(board.columns.iter().all(|c| c.settings.agent_tools == AgentTools::Annotate));
    let text = std::fs::read_to_string(&cols_path).unwrap();
    assert!(!text.contains("setup_pending"), "{text}");
    assert!(text.contains("workspace = \"worktree\""), "{text}");
    assert!(text.contains("arrives_env = \"production\""), "{text}");

    // ---- a ticket minted with nothing chosen gets the board's workspace -----
    let id = match c.request(Command::CreateTicket {
        column: "TODO".into(),
        title: "Fix the login redirect".into(),
        workspace: None,
        tier: None,
    }) {
        Response::Created { id, .. } => id,
        other => panic!("create: {other:?}"),
    };
    let board = board_of(c.request(Command::Snapshot));
    assert_eq!(board.ticket(id).unwrap().workspace, Some(WorkspaceStrategy::Worktree));

    // ---- once a ticket exists the columns stay ------------------------------
    let r = c.request(setup(Template::Kanban, "PR", WorkspaceStrategy::SharedCheckout));
    assert!(matches!(r, Response::Ok), "{r:?}");
    let board = board_of(c.request(Command::Snapshot));
    assert_eq!(names(&board), ["TODO", "IN PROGRESS", "MR OPEN", "MERGED", "PRODUCTION"]);
    assert_eq!(board.merge_into, MergeInto::Main);
    assert_eq!(board.workspace, Some(WorkspaceStrategy::SharedCheckout));
    assert_eq!(
        board.ticket(id).unwrap().workspace,
        Some(WorkspaceStrategy::Worktree),
        "never retroactive"
    );
}

/// A folder with no repository cannot cut a worktree: Setup's worktree
/// answer lands as the shared checkout there.
#[test]
fn a_folder_with_no_repository_keeps_worktrees_on() {
    let fixture = common::TestFixture::new("setup-norepo");
    let repo = fixture.dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let sock = fixture.paths(&repo).orch_sock();
    let _daemon = fixture.daemon(&repo);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !sock.exists() {
        assert!(Instant::now() < deadline, "daemon socket never appeared");
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut c = TestClient::connect(&sock);
    let _ = c.request(Command::Hello {
        version: mesimon_core::command::PROTOCOL_VERSION,
        client: "setup".into(),
    });
    let r = c.request(setup(Template::Kanban, "PR", WorkspaceStrategy::Worktree));
    assert!(matches!(r, Response::Ok), "{r:?}");
    let board = board_of(c.request(Command::Snapshot));
    assert_eq!(board.workspace, Some(WorkspaceStrategy::Worktree));
    assert!(!board.setup_pending);
}

/// Another board's settings and columns ask for worktrees, and a folder that
/// can cut none yet takes them whole (T-2134): the start falls back, so the
/// first commit needs no setting changed. Pull requests come along only
/// where there is a repository.
#[test]
fn like_another_board_keeps_its_worktrees_where_none_can_be_cut_yet() {
    for repository in [false, true] {
        let fixture = common::TestFixture::new("setup-like-bare");
        let repo = fixture.dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        if repository {
            git(&repo, &["init", "-q"]);
        }
        let src = fixture.dir.join("mesimon");
        let text = other_board(&src, &["DOING"], &[("BUG", 1)]);
        let cols = src.join(".mesimon/board/columns.toml");
        let text = text
            .replace("order = \"1\"\n", "order = \"1\"\nworkspace = \"worktree\"\n")
            .replace("next_key", "merge_into = \"pull_requests\"\nnext_key");
        std::fs::write(&cols, &text).unwrap();
        let sock = fixture.paths(&repo).orch_sock();
        let _daemon = fixture.daemon(&repo);
        wait_until(Duration::from_secs(5), "the daemon socket", || sock.exists());
        let mut c = TestClient::connect(&sock);
        let _ = c.request(Command::Hello {
            version: mesimon_core::command::PROTOCOL_VERSION,
            client: "setup".into(),
        });
        let read = mesimon_daemon::store::read_source(
            &src.to_string_lossy(),
            &std::fs::canonicalize(&repo).unwrap(),
        )
        .unwrap();
        assert_eq!(read.board.columns[0].settings.workspace, Some(WorkspaceStrategy::Worktree));
        assert_eq!(read.board.merge_into, MergeInto::PullRequests);
        let r = c.request(Command::ApplySetupLike {
            template: Template::Kanban,
            noun: "PR".into(),
            merge_into: MergeInto::Main,
            workspace: WorkspaceStrategy::Worktree,
            agent_tools: AgentTools::Annotate,
            like: Like {
                folder: src.to_string_lossy().into_owned(),
                parts: Parts::default(),
                digest: shown(&src, &repo),
            },
            read: None,
        });
        assert!(matches!(r, Response::Ok), "{r:?}");
        let board = board_of(c.request(Command::Snapshot));
        assert_eq!(names(&board), ["DOING"]);
        let worktree = Some(WorkspaceStrategy::Worktree);
        assert_eq!(board.workspace, worktree);
        let doing = &board.columns[0].settings;
        assert_eq!(doing.workspace, worktree, "repository: {repository}");
        let merges = if repository { MergeInto::PullRequests } else { MergeInto::Main };
        assert_eq!(board.merge_into, merges, "repository: {repository}");
    }
}

/// A board folder with its own structure and no daemon: what Setup's "Like
/// another board" and Settings' Import read (T-1532).
fn other_board(dir: &std::path::Path, columns: &[&str], tags: &[(&str, u8)]) -> String {
    let folder = dir.to_path_buf();
    let mut text = "schema_version = 9\nnext_key = 77\n\
                    workspace = \"worktree\"\n"
        .to_string();
    for (i, name) in columns.iter().enumerate() {
        text.push_str(&format!("\n[[columns]]\nname = \"{name}\"\norder = \"{}\"\n", i + 1));
    }
    if columns.len() > 1 {
        text.push_str(&format!("on_working = \"{}\"\n", columns[0]));
    }
    for (name, group) in tags {
        text.push_str(&format!("\n[[tags]]\nname = \"{name}\"\ngroup = {group}\ncolor = 4\n"));
    }
    let cols = folder.join(".mesimon/board/columns.toml");
    std::fs::create_dir_all(cols.parent().unwrap()).unwrap();
    std::fs::write(&cols, &text).unwrap();
    text
}

/// Setup like another board lays its columns, tags and settings on a fresh
/// board and none of its tickets' counter; Import later adds tags, refuses
/// columns a ticket would lose its column to, and never writes the source.
#[test]
fn like_another_board_and_import_copy_its_structure() {
    let fixture = common::TestFixture::new("setup-like");
    let repo = fixture.dir.join("repo");
    // With a commit: a worktree can be cut from it (T-2134).
    init_repo(&repo, "a.txt", "hello\n");
    let src = fixture.dir.join("mesimon");
    let src_text = other_board(&src, &["BACKLOG", "TODO", "DOING"], &[("BUG", 1), ("RESEARCH", 2)]);
    let narrow = fixture.dir.join("narrow");
    other_board(&narrow, &["TODO"], &[("BUG", 1), ("P1", 2)]);

    let sock = fixture.paths(&repo).orch_sock();
    let _daemon = fixture.daemon(&repo);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !sock.exists() {
        assert!(Instant::now() < deadline, "daemon socket never appeared");
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut c = TestClient::connect(&sock);
    let _ = c.request(Command::Hello {
        version: mesimon_core::command::PROTOCOL_VERSION,
        client: "setup".into(),
    });

    // ---- Setup, like the other board -----------------------------------------
    let r = c.request(Command::ApplySetupLike {
        template: Template::Kanban,
        noun: "PR".into(),
        merge_into: MergeInto::Main,
        workspace: WorkspaceStrategy::SharedCheckout,
        agent_tools: AgentTools::Annotate,
        like: Like {
            folder: src.to_string_lossy().into_owned(),
            parts: Parts::default(),
            digest: shown(&src, &repo),
        },
        read: None,
    });
    assert!(matches!(r, Response::Ok), "{r:?}");
    let board = board_of(c.request(Command::Snapshot));
    assert!(!board.setup_pending);
    assert_eq!(names(&board), ["BACKLOG", "TODO", "DOING"]);
    let tags: Vec<&str> = board.tags.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(tags, ["BUG", "RESEARCH"], "the starters give way");
    assert_eq!(board.workspace, Some(WorkspaceStrategy::Worktree), "its settings over Setup's");
    assert!(
        board.columns.iter().all(|c| c.settings.agent_tools == AgentTools::Full),
        "its columns keep their own agent rules"
    );
    let id = match c.request(Command::CreateTicket {
        column: "DOING".into(),
        title: "Fix the login redirect".into(),
        workspace: None,
        tier: None,
    }) {
        Response::Created { id, .. } => id,
        other => panic!("create: {other:?}"),
    };
    let key = board_of(c.request(Command::Snapshot)).ticket(id).unwrap().short_key.clone();
    assert_eq!(key, "T-1", "the counter is this board's");

    // ---- Import refuses columns a ticket would lose its column to ------------
    let folder = narrow.to_string_lossy().into_owned();
    let digest = shown(&narrow, &repo);
    let r = c.request(Command::ImportBoard {
        folder: folder.clone(),
        parts: Parts::default(),
        digest: digest.clone(),
        read: None,
    });
    let Response::Err { message } = r else { panic!("{r:?}") };
    assert_eq!(message, "T-1 is in DOING, which narrow has no column for");
    assert_eq!(names(&board_of(c.request(Command::Snapshot))), ["BACKLOG", "TODO", "DOING"]);

    // ---- and takes its tags, keeping this board's own ------------------------
    let parts = Parts { columns: false, tags: true, settings: false };
    let repo_c = std::fs::canonicalize(&repo).unwrap();
    let narrowed = mesimon_daemon::store::read_source(&folder, &repo_c).unwrap();
    let digest = mesimon_core::structure::digest(&narrowed.board, parts);
    let r = c.request(Command::ImportBoard { folder, parts, digest, read: None });
    assert!(matches!(r, Response::Ok), "{r:?}");
    let board = board_of(c.request(Command::Snapshot));
    let tags: Vec<&str> = board.tags.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(tags, ["BUG", "RESEARCH", "P1"]);
    assert_eq!(names(&board), ["BACKLOG", "TODO", "DOING"]);

    // ---- never this board, and never a write to the source --------------------
    let r = c.request(Command::ImportBoard {
        folder: repo.to_string_lossy().into_owned(),
        parts: Parts::default(),
        digest: String::new(),
        read: None,
    });
    assert!(matches!(r, Response::Err { ref message } if message == "that is this board"), "{r:?}");
    let after = std::fs::read_to_string(src.join(".mesimon/board/columns.toml")).unwrap();
    assert_eq!(after, src_text, "the source is read, never written");
}
