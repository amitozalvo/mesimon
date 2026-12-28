//! The clean against real repositories, with state and runtime directories of
//! its own: no test here reads or writes the developer's. The daemon and the
//! agents are `clean_e2e`'s.

use std::io::{BufRead as _, BufReader};
use std::os::unix::net::UnixListener;

use super::*;
use crate::testrepo::{commit, init, read, run, workspace_scratch};

struct Bed {
    _dir: tempfile::TempDir,
    board: Board,
}

impl Bed {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        init(&root.join("repo"), "a.txt", "one\n");
        Self::on(root.join("repo"), &root, dir)
    }

    fn on(repo: PathBuf, base: &Path, dir: tempfile::TempDir) -> Self {
        let key = project_key(&repo);
        let paths = Paths {
            board_dir: repo.join(".mesimon"),
            rt_dir: base.join("rt").join(&key),
            state_dir: base.join("state").join(&key),
            proj16: key,
            repo_root: repo.clone(),
        };
        paths.ensure_dirs().unwrap();
        std::fs::write(paths.state_dir.join("sessions.json"), "{}").unwrap();
        std::fs::write(paths.board_dir.join("CROWN.md"), "rules\n").unwrap();
        worktree::ensure_root(&paths).unwrap();
        Self { _dir: dir, board: Board { root: Some(repo), was: None, paths } }
    }

    fn repo(&self) -> &Path {
        &self.board.paths.repo_root
    }

    /// A ticket's worktree as the daemon cuts and locks one, in its record.
    fn ticket(&self, key: &str) -> PathBuf {
        let id = ulid::Ulid::new();
        let trees = self.board.paths.worktrees_root();
        let b = worktree::provision(self.repo(), &trees, id, key, "work", false, None).unwrap();
        worktree::lock(self.repo(), &b.path, key, uuid::Uuid::new_v4(), 1).unwrap();
        self.record(id, b)
    }

    fn record(&self, id: ulid::Ulid, b: Binding) -> PathBuf {
        let mut all = worktree::load_bindings(&self.board.paths).unwrap();
        let path = b.path.clone();
        all.insert(id, b);
        worktree::save_bindings(&self.board.paths, &all).unwrap();
        path
    }

    /// What a folder of `worktrees/` that is no ticket's is kept for.
    fn stray(&self, name: &str) -> String {
        let plan = self.look();
        plan.work.iter().find(|w| w.name == name).expect(name).keep.join(", ")
    }

    fn exclude(&self) -> PathBuf {
        self.repo().join(".git/info/exclude")
    }

    fn merge(&self, key: &str) {
        run(self.repo(), &["merge", "-q", "--ff-only", &format!("msmn/{key}-work")]);
    }

    fn look(&self) -> Plan {
        look(&self.board).unwrap()
    }

    fn branches(&self) -> String {
        read(self.repo(), &["for-each-ref", "--format=%(refname:short)", "refs/heads/msmn"])
    }

    fn registered(&self) -> usize {
        worktree::list_worktrees(self.repo()).unwrap().len()
    }
}

fn why(plan: &Plan, key: &str) -> String {
    let name = format!("msmn/{key}-work");
    let work = plan.work.iter().find(|w| w.name == name).unwrap_or_else(|| {
        panic!("no {name} in {:?}", plan.work);
    });
    work.keep.join(", ")
}

/// Every path under `dir`, with its size: what "changed nothing" is read off.
fn listing(dir: &Path) -> Vec<(PathBuf, u64)> {
    let mut out = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            let meta = e.path().symlink_metadata().unwrap();
            if meta.is_dir() {
                todo.push(e.path());
            }
            out.push((e.path(), if meta.is_dir() { 0 } else { meta.len() }));
        }
    }
    out.sort();
    out
}

#[test]
fn merged_work_goes_and_unfinished_work_stays() {
    let bed = Bed::new();
    let merged = bed.ticket("T-1");
    commit(&merged, "b.txt", "two\n", "b");
    bed.merge("T-1");
    let untouched = bed.ticket("T-2");
    let ahead = bed.ticket("T-3");
    commit(&ahead, "c.txt", "three\n", "c");
    let dirty = bed.ticket("T-4");
    std::fs::write(dirty.join("new.txt"), "x").unwrap();
    std::fs::write(dirty.join("a.txt"), "changed\n").unwrap();

    let before = listing(bed._dir.path());
    let plan = bed.look();
    assert_eq!(listing(bed._dir.path()), before, "looking changes nothing");
    assert_eq!(why(&plan, "T-1"), "");
    assert_eq!(why(&plan, "T-2"), "");
    assert_eq!(why(&plan, "T-3"), "1 commit not in main");
    assert_eq!(why(&plan, "T-4"), "2 uncommitted files");

    let done = clean(&plan, false).unwrap();
    assert_eq!((done.removed.len(), done.kept.len()), (2, 2));
    assert!(!merged.exists() && !untouched.exists());
    assert_eq!(std::fs::read_to_string(ahead.join("c.txt")).unwrap(), "three\n");
    assert_eq!(std::fs::read_to_string(dirty.join("a.txt")).unwrap(), "changed\n");
    assert_eq!(bed.branches(), "msmn/T-3-work\nmsmn/T-4-work\n");
    assert_eq!(bed.registered(), 3, "git has the checkout and the two that stay");
    let rows = worktree::list_worktrees(bed.repo()).unwrap();
    assert!(rows.iter().all(|r| r.locked_reason.is_none() && !r.prunable), "{rows:?}");

    // The tickets stay with git blind to them, and kept work stays tied to
    // its tickets; nothing else of the state does.
    let paths = &bed.board.paths;
    assert!(paths.board_dir.join("CROWN.md").is_file());
    assert_eq!(read(bed.repo(), &["status", "--porcelain"]), "");
    assert_eq!(worktree::load_bindings(paths).unwrap().len(), 2);
    assert!(!paths.sessions_file().exists() && !paths.rt_dir.exists());

    // Asked again, there is nothing to do; once the work lands, there is.
    assert!(bed.look().is_clean());
    bed.merge("T-3");
    let plan = bed.look();
    assert!(!plan.is_clean());
    assert_eq!(clean(&plan, false).unwrap().removed.len(), 1);
    assert!(dirty.exists() && !ahead.exists());
}

#[test]
fn nothing_kept_leaves_no_state_and_deleting_tickets_is_asked_for() {
    let bed = Bed::new();
    bed.ticket("T-1");
    let paths = bed.board.paths.clone();
    std::fs::write(
        bed.repo().join(".git/info/exclude"),
        "# mine\n /.mesimon/\n/.mesimon/\n/scratch/\n",
    )
    .unwrap();
    let tickets = bed.look().tickets.unwrap();
    assert!(tickets.crown() && tickets.count() == 0, "{tickets:?}");
    clean(&bed.look(), false).unwrap();
    assert!(!paths.state_dir.exists() && paths.board_dir.is_dir());
    let exclude = || std::fs::read_to_string(bed.repo().join(".git/info/exclude")).unwrap();
    assert!(exclude().contains("/.mesimon/"));

    let done = clean(&bed.look(), true).unwrap();
    assert!(done.tickets_deleted && !paths.board_dir.exists());
    assert_eq!(exclude(), "# mine\n /.mesimon/\n/scratch/\n", "that line alone");
    assert_eq!(read(bed.repo(), &["status", "--porcelain"]), "");
}

#[test]
fn a_ticket_folder_that_is_a_link_is_not_followed() {
    let bed = Bed::new();
    let paths = &bed.board.paths;
    let real = bed._dir.path().join("elsewhere");
    std::fs::rename(&paths.board_dir, &real).unwrap();
    std::os::unix::fs::symlink(&real, &paths.board_dir).unwrap();
    assert!(look(&bed.board).unwrap_err().to_string().contains("is a link"));
    assert!(real.join("CROWN.md").is_file());
}

/// Everything git's own `worktree remove` would let go, and a branch's
/// commits would not show.
#[test]
fn work_git_does_not_list_as_a_change_stays() {
    let bed = Bed::new();
    let detached = bed.ticket("T-1");
    run(&detached, &["checkout", "-q", "--detach"]);
    commit(&detached, "d.txt", "d\n", "only on HEAD");
    let hidden = bed.ticket("T-2");
    run(&hidden, &["update-index", "--assume-unchanged", "a.txt"]);
    std::fs::write(hidden.join("a.txt"), "hidden\n").unwrap();
    let locked = bed.ticket("T-3");
    worktree::unlock(bed.repo(), &locked).unwrap();
    run(bed.repo(), &["worktree", "lock", "--reason", "mine", locked.to_str().unwrap()]);
    let elsewhere = bed.ticket("T-4");
    run(&elsewhere, &["checkout", "-q", "-b", "feature"]);
    let unmarked = bed.board.paths.worktrees_root().join("T-5-work");
    run(bed.repo(), &["worktree", "add", "-q", "-b", "msmn/T-5-work", unmarked.to_str().unwrap()]);
    let stray = bed.board.paths.worktrees_root().join("notes");
    std::fs::create_dir(&stray).unwrap();
    std::fs::write(stray.join("n.txt"), "n").unwrap();
    // `status.showUntrackedFiles` must not hide a new file.
    let new = bed.ticket("T-6");
    run(bed.repo(), &["config", "status.showUntrackedFiles", "no"]);
    std::fs::write(new.join("n.txt"), "n").unwrap();

    let plan = bed.look();
    assert!(why(&plan, "T-1").contains("on no branch"), "{}", why(&plan, "T-1"));
    assert_eq!(why(&plan, "T-2"), "1 uncommitted file");
    assert_eq!(why(&plan, "T-3"), "locked in git, not by mesimon");
    assert_eq!(why(&plan, "T-4"), "on the branch feature");
    assert_eq!(bed.stray("T-5-work"), "mesimon has no record of it");
    assert_eq!(bed.stray("notes"), "mesimon has no record of it");
    assert_eq!(why(&plan, "T-6"), "1 uncommitted file");
    assert_eq!(plan.finished().count(), 0, "{:?}", plan.work);
    clean(&plan, true).unwrap();
    for dir in [&detached, &hidden, &locked, &elsewhere, &unmarked, &stray, &new] {
        assert!(dir.exists(), "{}", dir.display());
    }
    assert_eq!(bed.branches().lines().count(), 6);
    let rows = worktree::list_worktrees(bed.repo()).unwrap();
    assert!(rows.iter().any(|r| r.locked_reason.as_deref() == Some("mine")));
}

#[test]
fn work_that_appears_after_the_question_stays() {
    let bed = Bed::new();
    let late_file = bed.ticket("T-1");
    let late_commit = bed.ticket("T-2");
    let plan = bed.look();
    assert_eq!(plan.finished().count(), 2);
    std::fs::write(late_file.join("late.txt"), "x").unwrap();
    commit(&late_commit, "late.txt", "x\n", "late");
    bed.merge("T-2");
    let done = clean(&plan, false).unwrap();
    assert!(done.removed.is_empty());
    assert!(late_file.join("late.txt").is_file() && late_commit.is_dir());
    let kept = done.kept.iter().find(|w| w.name == "msmn/T-2-work").unwrap();
    assert_eq!(kept.keep, ["changed since you were asked"], "merged, but not what was agreed to");
}

#[test]
fn a_branch_alone_is_judged_like_its_worktree() {
    let bed = Bed::new();
    let freed = |key: &str, file: Option<&str>| {
        let tree = bed.ticket(key);
        if let Some(file) = file {
            commit(&tree, file, "x\n", file);
        }
        worktree::remove(bed.repo(), &tree).unwrap();
    };
    freed("T-1", None);
    freed("T-2", Some("b.txt"));
    // Squashed: main has the change, and nothing but the branch the commit.
    let squashed = bed.ticket("T-4");
    commit(&squashed, "s.txt", "s\n", "s");
    run(bed.repo(), &["merge", "-q", "--squash", "msmn/T-4-work"]);
    run(bed.repo(), &["commit", "-qm", "squash"]);
    // A person has this one checked out in the project itself.
    freed("T-5", None);
    run(bed.repo(), &["checkout", "-q", "msmn/T-5-work"]);

    let plan = bed.look();
    assert_eq!(why(&plan, "T-1"), "");
    assert_eq!(why(&plan, "T-2"), "1 commit not in main");
    assert_eq!(why(&plan, "T-4"), "1 commit not in main");
    assert!(why(&plan, "T-5").starts_with("checked out in "));
    clean(&plan, false).unwrap();
    assert_eq!(bed.branches(), "msmn/T-2-work\nmsmn/T-4-work\nmsmn/T-5-work\n");
    assert_eq!(bed.registered(), 2, "the project and T-4");
}

#[test]
fn merged_means_into_the_branch_the_board_merges_into_or_its_remote() {
    let bed = Bed::new();
    let paths = &bed.board.paths;
    run(bed.repo(), &["branch", "integration"]);
    let a = bed.ticket("T-1");
    commit(&a, "b.txt", "b\n", "b");
    run(bed.repo(), &["branch", "-f", "integration", "msmn/T-1-work"]);
    // Only a forge merged this one: `origin/main` has it, `main` does not.
    let b = bed.ticket("T-2");
    commit(&b, "c.txt", "c\n", "c");
    run(bed.repo(), &["update-ref", "refs/remotes/origin/main", "msmn/T-2-work"]);
    // Pushed is not merged.
    let c = bed.ticket("T-3");
    commit(&c, "d.txt", "d\n", "d");
    run(bed.repo(), &["update-ref", "refs/remotes/origin/msmn/T-3-work", "msmn/T-3-work"]);

    let plan = bed.look();
    assert_eq!(why(&plan, "T-1"), "1 commit not in main", "no board setting names integration");
    assert_eq!(
        (why(&plan, "T-2").as_str(), why(&plan, "T-3").as_str()),
        ("", "1 commit not in main")
    );
    let board = mesimon_core::board::Board {
        merge_into: MergeInto::Branch("integration".into()),
        ..Default::default()
    };
    crate::store::save_columns(paths, &board).unwrap();
    let plan = bed.look();
    assert_eq!(why(&plan, "T-1"), "");
    assert_eq!(why(&plan, "T-3"), "1 commit not in integration");
}

/// A project of several repositories: one ticket, one answer.
#[test]
fn a_workspace_ticket_is_all_or_nothing() {
    let Some(root) = workspace_scratch("clean") else { return };
    let root = root.canonicalize().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let bed = Bed::on(root.clone(), &base, dir);
    let paths = &bed.board.paths;
    let cut = |key: &str| {
        let id = ulid::Ulid::new();
        let b = worktree::provision_workspace(
            &root,
            &paths.worktrees_root(),
            &crate::gitstatus::census(&root),
            true,
            id,
            key,
            "work",
            false,
            None,
            &mut |_, _| {},
        );
        bed.record(id, b.unwrap())
    };
    let done = cut("T-1");
    let half = cut("T-2");
    // T-3 merged into a branch of its own and nowhere else; T-1 did not, but
    // T-4's work is there too, and T-4 merges into main.
    let (own, pooled) = (cut("T-3"), cut("T-4"));
    let web = root.join("web");
    commit(&own.join("web"), "o.txt", "o\n", "o");
    run(&web, &["branch", "integration", "msmn/T-3-work"]);
    run(&pooled.join("web"), &["merge", "-q", "--ff-only", "integration"]);
    let mut all = worktree::load_bindings(paths).unwrap();
    let t3 = all.values_mut().find(|b| b.branch == "msmn/T-3-work").unwrap();
    let leg = t3.repos.iter_mut().find(|r| r.name == "web").unwrap();
    (leg.base, leg.default_base) = ("integration".into(), String::new());
    worktree::save_bindings(paths, &all).unwrap();
    std::fs::write(half.join("api/server.ts"), "changed\n").unwrap();
    let plan = bed.look();
    assert_eq!(why(&plan, "T-1"), "");
    assert_eq!(why(&plan, "T-2"), "1 uncommitted file");
    assert_eq!(why(&plan, "T-3"), "");
    assert_eq!(why(&plan, "T-4"), "1 commit not in main", "another ticket's target is not its own");
    clean(&plan, false).unwrap();
    assert!(!done.exists() && !own.exists() && pooled.join("web/o.txt").is_file());
    assert_eq!(std::fs::read_to_string(half.join("api/server.ts")).unwrap(), "changed\n");
    for repo in [root.clone(), root.join("web"), root.join("api")] {
        let left = read(&repo, &["for-each-ref", "--format=%(refname:short)", "refs/heads/msmn"]);
        assert_eq!(left, "msmn/T-2-work\nmsmn/T-4-work\n", "{}", repo.display());
    }
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn two_boards_on_one_repository_leave_each_other_alone() {
    let bed = Bed::new();
    bed.ticket("T-1");
    let base = bed.repo().parent().unwrap().to_path_buf();
    let other = base.join("state/ffffffffffffffff/worktrees/T-1-other");
    std::fs::create_dir_all(other.parent().unwrap()).unwrap();
    run(bed.repo(), &["worktree", "add", "-q", "-b", "msmn/T-1-other", other.to_str().unwrap()]);
    run(bed.repo(), &["branch", "msmn/T-2-other"]);
    let plan = bed.look();
    assert_eq!(plan.work.len(), 1, "{:?}", plan.work);
    clean(&plan, true).unwrap();
    assert!(other.is_dir());
    assert_eq!(bed.branches(), "msmn/T-1-other\nmsmn/T-2-other\n");
}

#[test]
fn a_board_is_found_by_its_key_and_one_with_no_project_keeps_its_worktrees() {
    let bed = Bed::new();
    let paths = &bed.board.paths;
    let tree = bed.ticket("T-1");
    let of = || Board::of_state_dir(&paths.state_dir, &paths.proj16);
    assert_eq!(of().root.as_deref(), Some(bed.repo()), "by the worktree's gitfile");
    let log = |repo: &Path| {
        let line =
            format!("2026 started pid 1 build x exe unknown repo {} detached\n", repo.display());
        std::fs::write(paths.daemon_log(), line).unwrap();
    };
    log(Path::new("/not/this/one"));
    assert_eq!(of().root.as_deref(), Some(bed.repo()), "a path of another key is refused");

    log(bed.repo());
    let moved = bed.repo().with_file_name("moved");
    std::fs::rename(bed.repo(), &moved).unwrap();
    let mut gone = of();
    assert_eq!((gone.root.clone(), gone.was.as_deref()), (None, Some(bed.repo())));
    gone.paths.rt_dir = paths.rt_dir.clone();
    let plan = look(&gone).unwrap();
    assert_eq!(plan.finished().count(), 0);
    clean(&plan, true).unwrap();
    assert!(tree.join("a.txt").is_file() && !paths.sessions_file().exists());
    assert!(moved.join(".mesimon/CROWN.md").is_file(), "tickets are deleted only where found");
}

fn names(left: Vec<PathBuf>) -> Vec<String> {
    left.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect()
}

/// A state root with everything the whole computer has, and one team board
/// joined without a checkout.
fn machine() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap().join("mesimon");
    std::fs::create_dir_all(root.join("0123456789abcdef/hooks")).unwrap();
    for f in ["agy-models.tsv", "links.toml", "prefs.json", "tiers.toml", "update-check.json"] {
        std::fs::write(root.join(f), "x").unwrap();
    }
    for f in ["usage.json", "usage.lock", "welcomed"] {
        std::fs::write(root.join(f), "x").unwrap();
    }
    let helper = root.join(format!("notifications/app-{:064x}/Mesimon.app/Contents", 1));
    std::fs::create_dir_all(&helper).unwrap();
    std::fs::write(helper.join("PkgInfo"), "x").unwrap();
    std::fs::write(root.join(format!("notifications/shin-{:064x}.png", 1)), "x").unwrap();
    std::fs::write(root.join("tiers.toml.quarantine-1"), "x").unwrap();
    std::fs::write(root.join("CROWN.md"), "rules\n").unwrap();
    std::fs::write(root.join("mine.txt"), "x").unwrap();
    let joined = root.join("team/boards/b1/.mesimon/board/tickets/T-1");
    std::fs::create_dir_all(&joined).unwrap();
    std::fs::write(joined.join(TICKET_FILE), "").unwrap();
    for f in ["assistants.json", "assistants.lock", "device.toml", "device.lock"] {
        std::fs::write(root.join("team").join(f), "x").unwrap();
    }
    (dir, root)
}

#[test]
fn the_whole_computer_keeps_what_a_person_wrote() {
    let (_dir, root) = machine();
    let found = discover_at(&root).unwrap();
    assert_eq!((found.boards.len(), found.scrap.len()), (1, 1), "the team board is a board");
    assert_eq!(names(clean_machine_at(&found, false).unwrap()), ["CROWN.md", "mine.txt", "team"]);
    assert_eq!(names(subdirs(&root.join("team"))), ["boards"]);
    assert!(root.join("team/boards/b1/.mesimon/board/tickets/T-1").is_dir());

    // Its tickets are listed like any board's, and go only as that board's.
    let found = discover_at(&root).unwrap();
    assert_eq!(names(clean_machine_at(&found, true).unwrap()), ["mine.txt", "team"]);
    let plan = look(&found.boards[0]).unwrap();
    assert_eq!(plan.tickets.as_ref().unwrap().count(), 1);
    assert!(clean(&plan, true).unwrap().tickets_deleted);
    assert_eq!(names(clean_machine_at(&found, true).unwrap()), ["mine.txt"]);
    std::fs::remove_file(root.join("mine.txt")).unwrap();
    let found = discover_at(&root).unwrap();
    assert!(clean_machine_at(&found, true).unwrap().is_empty() && !root.exists());
}

#[test]
fn what_the_whole_computer_gained_since_it_asked_stays() {
    let (_dir, root) = machine();
    std::fs::remove_file(root.join("CROWN.md")).unwrap();
    let found = discover_at(&root).unwrap();
    std::fs::write(root.join("CROWN.md"), "new\n").unwrap();
    std::fs::create_dir_all(root.join("team/boards/b2/.mesimon")).unwrap();
    clean_machine_at(&found, true).unwrap();
    assert!(root.join("CROWN.md").is_file() && root.join("team/boards/b2/.mesimon").is_dir());

    std::fs::write(root.join("prefs.json"), "x").unwrap();
    std::fs::create_dir(root.join("fedcba9876543210")).unwrap();
    std::fs::write(root.join("fedcba9876543210/sessions.json"), "{}").unwrap();
    let why = clean_machine_at(&found, true).unwrap_err().to_string();
    assert!(why.contains("a board was opened"), "{why}");
    assert!(root.join("prefs.json").is_file() && root.join("fedcba9876543210").is_dir());
}

// ---- links: nothing outside mesimon's own folders ---------------------------

use std::os::unix::fs::symlink;

/// `path` becomes a link to a folder elsewhere with what it held.
fn swap_for_a_link(path: &Path, to: &Path) {
    std::fs::rename(path, to).unwrap();
    symlink(to, path).unwrap();
}

#[test]
fn a_linked_machine_folder_is_refused_before_and_after_the_question() {
    for name in ["team", "team/boards"] {
        let (dir, root) = machine();
        let found = discover_at(&root).unwrap();
        let out = dir.path().join("elsewhere");
        swap_for_a_link(&root.join(name), &out);
        std::fs::write(out.join("device.toml"), "theirs").unwrap();
        let before = listing(dir.path());
        assert!(clean_machine_at(&found, true).unwrap_err().to_string().contains("is a link"));
        let again = discover_at(&root).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(again.contains("is a link"), "{name}: {again}");
        assert_eq!(listing(dir.path()), before, "{name}");
    }
    let (dir, root) = machine();
    swap_for_a_link(&root, &dir.path().join("elsewhere"));
    assert!(discover_at(&root).is_err());
}

#[test]
fn a_linked_board_folder_is_refused_before_and_after_the_question() {
    let folders: [fn(&Paths) -> PathBuf; 6] = [
        |p| p.state_dir.clone(),
        |p| p.worktrees_root(),
        |p| p.rt_dir.clone(),
        |p| p.board_dir.clone(),
        |p| p.board_dir.join("board"),
        |p| p.state_dir.parent().unwrap().to_path_buf(),
    ];
    for folder in folders {
        let bed = Bed::new();
        let tree = bed.ticket("T-1");
        let plan = bed.look();
        assert_eq!(plan.finished().count(), 1);
        let path = folder(&bed.board.paths);
        swap_for_a_link(&path, &bed._dir.path().join("elsewhere"));
        let before = listing(bed._dir.path());
        assert!(clean(&plan, true).unwrap_err().to_string().contains("is a link"));
        assert!(look(&bed.board).unwrap_err().to_string().contains("is a link"));
        assert_eq!(listing(bed._dir.path()), before, "{}", path.display());
        assert!(tree.join("a.txt").is_file());
    }
}

#[test]
fn a_folder_put_in_the_place_of_the_one_shown_stays() {
    let bed = Bed::new();
    let plan = bed.look();
    let dir = &bed.board.paths.board_dir;
    std::fs::rename(dir, bed.repo().join("old")).unwrap();
    std::fs::create_dir(dir).unwrap();
    std::fs::write(dir.join("CROWN.md"), "another\n").unwrap();
    assert!(clean(&plan, true).unwrap_err().to_string().contains("changed since"));
    assert!(dir.join("CROWN.md").is_file() && bed.board.paths.sessions_file().is_file());
}

#[test]
fn an_exclude_file_that_is_not_only_this_repositorys_is_left() {
    for link in [true, false] {
        let bed = Bed::new();
        let theirs = bed._dir.path().join("shared-exclude");
        std::fs::write(&theirs, "/.mesimon/\n").unwrap();
        std::fs::remove_file(bed.exclude()).unwrap();
        if link {
            symlink(&theirs, bed.exclude()).unwrap();
        } else {
            std::fs::hard_link(&theirs, bed.exclude()).unwrap();
        }
        let done = clean(&bed.look(), true).unwrap();
        assert!(done.tickets_deleted && done.notes.len() == 1, "{:?}", done.notes);
        assert_eq!(std::fs::read_to_string(&theirs).unwrap(), "/.mesimon/\n");
    }
}

#[test]
fn a_git_directory_that_is_a_link_keeps_its_exclude_line_and_says_so() {
    let bed = Bed::new();
    let theirs = bed._dir.path().join("their-git");
    swap_for_a_link(&bed.repo().join(".git"), &theirs);
    let before = std::fs::read(theirs.join("info/exclude")).unwrap();
    let done = clean(&bed.look(), true).unwrap();
    assert!(done.tickets_deleted && done.notes.len() == 1, "{:?}", done.notes);
    assert_eq!(std::fs::read(theirs.join("info/exclude")).unwrap(), before);
}

#[test]
fn the_exclude_line_stays_while_another_checkout_has_a_board_or_none_was_here() {
    let bed = Bed::new();
    let sibling = bed._dir.path().join("sibling");
    run(bed.repo(), &["worktree", "add", "-q", "-b", "side", sibling.to_str().unwrap()]);
    std::fs::create_dir_all(sibling.join(".mesimon/board/tickets")).unwrap();
    std::fs::write(sibling.join(".mesimon/CROWN.md"), "x").unwrap();
    let line = || std::fs::read_to_string(bed.exclude()).unwrap().contains("/.mesimon/");
    clean(&bed.look(), true).unwrap();
    assert!(line());
    assert_eq!(read(&sibling, &["status", "--porcelain"]), "", "its board is still hidden");

    // No board here any more: asking again is not a reason to touch it.
    let done = clean(&bed.look(), true).unwrap();
    assert!(!done.tickets_deleted && line());

    // The checkout with a gitfile is the last to have one.
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let last = Bed::on(sibling.canonicalize().unwrap(), &base, dir);
    clean(&last.look(), true).unwrap();
    assert!(!sibling.join(".mesimon").exists() && !line());
    assert_eq!(read(&sibling, &["status", "--porcelain"]), "");
}

#[test]
fn a_linked_socket_is_never_spoken_to() {
    for name in ["tmux.sock", "orch.sock"] {
        let bed = Bed::new();
        let plan = bed.look();
        let theirs = bed._dir.path().join("s");
        let sibling = UnixListener::bind(&theirs).unwrap();
        sibling.set_nonblocking(true).unwrap();
        let sock = bed.board.paths.rt_dir.join(name);
        for hard in [false, true] {
            if hard {
                std::fs::hard_link(&theirs, &sock).unwrap();
            } else {
                symlink(&theirs, &sock).unwrap();
            }
            assert!(!mesimon_backend_tmux::listening(&sock));
            assert!(mesimon_backend_tmux::running_panes(&sock).unwrap().is_empty());
            mesimon_backend_tmux::stop_server(&sock).unwrap();
            for ran in [look(&bed.board).err(), clean(&plan, false).err()] {
                let why = format!("{:#}", ran.unwrap());
                assert!(why.contains("is not a socket"), "{why}");
            }
            assert!(sibling.accept().is_err(), "{name}, hard {hard}: nobody called");
            assert!(bed.board.paths.sessions_file().is_file());
            std::fs::remove_file(&sock).unwrap();
        }
    }
}

/// Git follows a link in the path of a worktree it removes, and empties what
/// is behind it.
#[test]
fn a_checkout_that_became_a_link_keeps_its_files_and_its_place_in_git() {
    for before in [true, false] {
        let bed = Bed::new();
        let tree = bed.ticket("T-1");
        let theirs = bed._dir.path().join("mine-now");
        let agreed = bed.look();
        assert_eq!(agreed.finished().count(), 1);
        swap_for_a_link(&tree, &theirs);
        let plan = if before { bed.look() } else { agreed };
        let done = clean(&plan, true).unwrap();
        assert_eq!((done.removed.len(), done.kept.len()), (0, 1), "{:?}", done.removed);
        assert_eq!(std::fs::read_to_string(theirs.join("a.txt")).unwrap(), "one\n");
        assert_eq!((bed.registered(), bed.branches().as_str()), (2, "msmn/T-1-work\n"));
        assert_eq!(why(&bed.look(), "T-1"), NOT_A_FOLDER);
    }
}

/// The last moment there is: judged, agreed to, and swapped before git runs.
#[test]
fn a_checkout_is_asked_again_right_before_git_removes_it() {
    let bed = Bed::new();
    let (tree, other) = (bed.ticket("T-1"), bed.ticket("T-2"));
    let plan = bed.look();
    let theirs = bed._dir.path().join("mine-now");
    swap_for_a_link(&tree, &theirs);
    assert!(remove_trees(&plan.work[0], &plan).is_err());
    assert!(release_lock(&plan.work[0].legs[0], &plan).is_err());
    // Another real folder under the name is not it either.
    std::fs::rename(&other, bed._dir.path().join("aside")).unwrap();
    std::fs::create_dir(&other).unwrap();
    assert!(remove_trees(&plan.work[1], &plan).is_err());
    assert!(theirs.join("a.txt").is_file() && other.is_dir());
    let rows = worktree::list_worktrees(bed.repo()).unwrap();
    assert_eq!(rows.iter().filter(|r| r.locked_reason.is_some()).count(), 2);
}

/// A folder above everything a pin names can be swapped too: `team/` moved
/// away and its old name left as a link back to it.
#[test]
fn a_joined_board_whose_team_folder_moved_is_not_touched() {
    let (dir, root) = machine();
    let found = discover_at(&root).unwrap();
    let plan = look(&found.boards[0]).unwrap();
    assert_eq!(plan.tickets.as_ref().unwrap().count(), 1);
    swap_for_a_link(&root.join("team"), &dir.path().join("elsewhere"));
    let before = listing(dir.path());
    assert!(found.hold(std::slice::from_ref(&plan)).is_err());
    let why = clean(&plan, true).unwrap_err().to_string();
    assert!(why.contains("changed since"), "{why}");
    assert_eq!(listing(dir.path()), before);
}

// ---- what mesimon did not make ----------------------------------------------

#[test]
fn a_branch_that_is_only_named_like_ours_stays() {
    // In a repository that never had a board.
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let repo = base.join("repo");
    init(&repo, "a.txt", "one\n");
    run(&repo, &["branch", "msmn/personal"]);
    let paths = Paths {
        board_dir: repo.join(".mesimon"),
        rt_dir: base.join("rt/k"),
        state_dir: base.join("state/k"),
        proj16: "k".into(),
        repo_root: repo.clone(),
    };
    let plan = look(&Board { root: Some(repo.clone()), was: None, paths }).unwrap();
    assert!(plan.is_clean() && plan.work.is_empty() && plan.tickets.is_none());
    clean(&plan, true).unwrap();
    assert_eq!(read(&repo, &["for-each-ref", "refs/heads/msmn"]).lines().count(), 1);

    // And beside a board's own.
    let bed = Bed::new();
    bed.ticket("T-1");
    run(bed.repo(), &["branch", "msmn/personal"]);
    run(bed.repo(), &["symbolic-ref", "refs/heads/msmn/alias", "refs/heads/main"]);
    let plan = bed.look();
    assert_eq!((plan.unowned, plan.work.len()), (1, 1));
    clean(&plan, true).unwrap();
    assert!(bed.branches().contains("msmn/personal"));
    assert_eq!(read(bed.repo(), &["rev-parse", "main"]), read(bed.repo(), &["rev-parse", "HEAD"]));
}

#[test]
fn a_checkout_moved_by_hand_keeps_its_place_in_git() {
    let bed = Bed::new();
    let tree = bed.ticket("T-1");
    let theirs = bed._dir.path().join("mine-now");
    std::fs::rename(&tree, &theirs).unwrap();
    // And one git was told of, with a lock of the person's.
    let second = bed.ticket("T-2");
    worktree::unlock(bed.repo(), &second).unwrap();
    let moved = bed._dir.path().canonicalize().unwrap().join("moved");
    run(bed.repo(), &["worktree", "move", second.to_str().unwrap(), moved.to_str().unwrap()]);
    run(bed.repo(), &["worktree", "lock", "--reason", "mine", moved.to_str().unwrap()]);
    let gone = bed._dir.path().canonicalize().unwrap().join("unmounted");
    std::fs::rename(&moved, &gone).unwrap();

    let plan = bed.look();
    let still = "its folder was moved or deleted, and git still lists it";
    assert_eq!((why(&plan, "T-1").as_str(), why(&plan, "T-2").as_str()), (still, still));
    clean(&plan, true).unwrap();
    for tree in [&theirs, &gone] {
        assert_eq!(read(tree, &["status", "--porcelain"]), "", "its gitfile still answers");
    }
    let rows = worktree::list_worktrees(bed.repo()).unwrap();
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().any(|r| r.locked_reason.as_deref() == Some("mine")));
    assert_eq!(bed.branches().lines().count(), 2);
}

/// Git deletes the branch and checks its commit in one step.
#[test]
fn a_branch_that_moved_on_is_not_deleted_at_its_old_commit() {
    let bed = Bed::new();
    let tree = bed.ticket("T-1");
    let mut leg = bed.look().work[0].legs[0].clone();
    commit(&tree, "b.txt", "b\n", "b");
    worktree::remove(bed.repo(), &tree).unwrap();
    assert!(delete_branch(&leg).is_err());
    assert_eq!(bed.branches(), "msmn/T-1-work\n");
    leg.branch = Some(("main".into(), leg.branch.unwrap().1));
    assert!(delete_branch(&leg).is_err(), "never one that is not ours");
}

#[test]
fn a_draft_in_a_leftover_folder_and_a_nested_board_stay() {
    let bed = Bed::new();
    let trees = bed.board.paths.worktrees_root();
    let draft = trees.join(".evicted-notes");
    std::fs::create_dir(&draft).unwrap();
    std::fs::write(draft.join("draft.md"), "words\n").unwrap();
    std::fs::create_dir(trees.join(".evicted-empty")).unwrap();
    std::fs::write(bed.repo().join(".gitignore"), "scratch/\n").unwrap();
    run(bed.repo(), &["add", ".gitignore"]);
    run(bed.repo(), &["commit", "-qm", "ignore"]);
    let tree = bed.ticket("T-1");
    let nested = tree.join("scratch/demo/.mesimon");
    std::fs::create_dir_all(nested.join("board/tickets/T-1")).unwrap();
    std::fs::write(nested.join("CROWN.md"), "rules\n").unwrap();
    assert_eq!(read(&tree, &["status", "--porcelain"]), "", "git does not see it");

    let plan = bed.look();
    assert_eq!(bed.stray(".evicted-notes"), "left by an earlier cleanup that did not finish");
    assert_eq!(why(&plan, "T-1"), "has a mesimon board of its own inside");
    clean(&plan, true).unwrap();
    assert!(draft.join("draft.md").is_file() && nested.join("CROWN.md").is_file());
    assert!(!trees.join(".evicted-empty").exists());
}

/// `path` leads to a clone with the same branch at the same commit.
fn a_twin(of: &Path, to: &Path) {
    run(of, &["clone", "-q", ".", to.to_str().unwrap()]);
    run(to, &["branch", "msmn/T-1-work", "origin/msmn/T-1-work"]);
}

#[test]
fn a_repository_swapped_for_its_twin_keeps_its_branch_and_exclude_file() {
    let bed = Bed::new();
    worktree::remove(bed.repo(), &bed.ticket("T-1")).unwrap();
    let plan = bed.look();
    let leg = plan.finished().next().unwrap().legs[0].clone();
    let twin = bed._dir.path().join("twin");
    a_twin(bed.repo(), &twin);
    std::fs::write(twin.join(".git/info/exclude"), "/.mesimon/\n").unwrap();
    std::fs::rename(bed.repo().join(".git"), bed._dir.path().join("git-aside")).unwrap();
    std::fs::write(bed.repo().join(".git"), format!("gitdir: {}/.git\n", twin.display())).unwrap();

    for refused in [clean(&plan, true).map(drop), delete_branch(&leg), unhide(&plan)] {
        let why = refused.unwrap_err().to_string();
        assert!(why.contains("another repository"), "{why}");
    }
    assert!(read(&twin, &["branch", "--list", "msmn/*"]).contains("msmn/T-1-work"));
    assert_eq!(std::fs::read_to_string(twin.join(".git/info/exclude")).unwrap(), "/.mesimon/\n");
    assert!(bed.board.paths.board_dir.join("CROWN.md").is_file());
}

#[test]
fn a_workspace_repository_swapped_for_its_twin_keeps_its_branch() {
    let Some(root) = workspace_scratch("clean-twin") else { return };
    let root = root.canonicalize().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let bed = Bed::on(root.clone(), &base, dir);
    let (id, trees) = (ulid::Ulid::new(), bed.board.paths.worktrees_root());
    let census = crate::gitstatus::census(&root);
    let b = worktree::provision_workspace(
        &root,
        &trees,
        &census,
        true,
        id,
        "T-1",
        "work",
        false,
        None,
        &mut |_, _| {},
    );
    let tree = bed.record(id, b.unwrap());
    for name in ["web", "api"] {
        worktree::remove(&root.join(name), &tree.join(name)).unwrap();
    }
    worktree::remove(&root, &tree).unwrap();
    // Whichever repository is there, and whenever it was put there.
    let kept = |plan: &Plan| {
        assert!(why(plan, "T-1").is_empty() && plan.work[0].unproven, "merged, and still kept");
        assert!(clean(plan, false).unwrap().removed.is_empty());
    };
    let agreed = bed.look();
    let twin = base.join("twin");
    a_twin(&root.join("web"), &twin);
    std::fs::rename(root.join("web"), base.join("web-aside")).unwrap();
    symlink(&twin, root.join("web")).unwrap();
    kept(&agreed);
    kept(&bed.look());
    for repo in [&twin, &base.join("web-aside"), &root.join("api"), &root] {
        assert!(read(repo, &["branch", "--list", "msmn/*"]).contains("msmn/T-1-work"));
    }
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn what_a_person_wrote_about_a_branch_in_their_git_config_stays() {
    let bed = Bed::new();
    bed.ticket("T-1");
    run(bed.repo(), &["config", "branch.msmn/T-1-work.description", "why I did this"]);
    let before = std::fs::read(bed.repo().join(".git/config")).unwrap();
    assert_eq!(clean(&bed.look(), true).unwrap().removed.len(), 1);
    assert_eq!(bed.branches(), "");
    assert_eq!(std::fs::read(bed.repo().join(".git/config")).unwrap(), before);
}

// ---- only what the preview listed -------------------------------------------

#[test]
fn tickets_filed_after_the_question_are_not_deleted() {
    let bed = Bed::new();
    let paths = &bed.board.paths;
    let merged = bed.ticket("T-1");
    let plan = bed.look();
    file_ticket(paths, "T-9", ulid::Ulid(9));
    assert!(format!("{:#}", clean(&plan, true).unwrap_err()).contains("changed since"));
    assert!(paths.board_dir.join("board/tickets/T-9").is_dir() && merged.is_dir());

    // A board that was not there at all when it was asked.
    let aside = bed._dir.path().join("aside");
    std::fs::rename(&paths.board_dir, &aside).unwrap();
    let plan = bed.look();
    assert!(plan.tickets.is_none());
    std::fs::rename(&aside, &paths.board_dir).unwrap();
    assert!(clean(&plan, true).unwrap_err().to_string().contains("changed since"));
    assert!(paths.board_dir.join("CROWN.md").is_file());
}

/// A machine file the promises list and this one does not would be left
/// behind by an uninstall that says it is done.
#[test]
fn every_machine_file_the_promises_name_is_removed() {
    let promises = include_str!("../../../../docs/PROMISES.md");
    let named: Vec<&str> = promises
        .split("| `~/.local/state/mesimon/")
        .skip(1)
        .filter_map(|r| r.split('`').next())
        .map(|n| n.trim_end_matches('/'))
        .filter(|n| !n.is_empty() && !n.starts_with('<'))
        .collect();
    assert!(named.len() > 5, "{named:?}");
    for name in named {
        assert!(
            shape::knows(shape::MACHINE, name) || ["CROWN.md", "team"].contains(&name),
            "{name}"
        );
    }
}

#[test]
fn an_empty_state_folder_is_told_from_a_board() {
    let dir = tempfile::tempdir().unwrap();
    assert!(is_scrap(dir.path()));
    std::fs::create_dir(dir.path().join("hooks")).unwrap();
    assert!(is_scrap(dir.path()));
    let settings = format!("hooks/{}.json", uuid::Uuid::new_v4());
    std::fs::write(dir.path().join(settings), "").unwrap();
    assert!(is_scrap(dir.path()), "launch settings alone");
    std::fs::write(dir.path().join("hooks/x.json"), "").unwrap();
    assert!(!is_scrap(dir.path()), "not one of those");
    std::fs::remove_file(dir.path().join("hooks/x.json")).unwrap();
    std::fs::create_dir_all(dir.path().join("worktrees/T-1-x")).unwrap();
    assert!(!is_scrap(dir.path()));
    assert!(is_key("7b14e87991b6d299") && !is_key("7B14e87991b6d299") && !is_key("team"));
}

fn note(id: u128) -> String {
    format!("notes/{}.md", ulid::Ulid(id))
}

/// A ticket on disk, as far as a clean reads one.
fn file_ticket(paths: &Paths, key: &str, id: ulid::Ulid) -> PathBuf {
    let dir = paths.board_dir.join("board/tickets").join(key);
    std::fs::create_dir_all(dir.join("notes")).unwrap();
    std::fs::write(dir.join("ticket.toml"), format!("id = \"{id}\"\n")).unwrap();
    dir
}

#[test]
fn another_ticket_under_a_listed_key_is_not_the_one_that_was_listed() {
    let bed = Bed::new();
    let paths = &bed.board.paths;
    let merged = bed.ticket("T-1");
    let dir = file_ticket(paths, "T-1", ulid::Ulid(1));
    let changes: [&dyn Fn(); 3] = [
        &|| drop(file_ticket(paths, "T-1", ulid::Ulid(2))),
        &|| std::fs::write(dir.join(note(9)), "words").unwrap(),
        &|| std::fs::write(paths.board_dir.join("CROWN.md"), "other rules\n").unwrap(),
    ];
    for change in changes {
        let plan = bed.look();
        change();
        let why = format!("{:#}", clean(&plan, true).unwrap_err());
        assert!(why.contains("nothing was removed") && why.contains("changed since"), "{why}");
        assert!(dir.join("ticket.toml").is_file() && merged.is_dir());
    }
    assert!(clean(&bed.look(), true).unwrap().tickets_deleted);
}

/// Git runs the hook as the clean deletes the merged branch: after the first
/// look at the tickets, before they go.
#[test]
fn a_ticket_filed_while_git_cleans_up_stays() {
    let bed = Bed::new();
    let paths = &bed.board.paths;
    bed.ticket("T-1");
    file_ticket(paths, "T-1", ulid::Ulid(1));
    let new = paths.board_dir.join("board/tickets/T-2");
    let hooks = bed._dir.path().join("hooks");
    std::fs::create_dir(&hooks).unwrap();
    let hook = hooks.join("reference-transaction");
    std::fs::write(
        &hook,
        format!("#!/bin/sh\nmkdir -p '{0}' && : > '{0}/ticket.toml'\n", new.display()),
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    run(bed.repo(), &["config", "core.hooksPath", hooks.to_str().unwrap()]);

    let plan = bed.look();
    assert!(!new.exists());
    let why = format!("{:#}", clean(&plan, true).unwrap_err());
    assert!(why.contains("changed since"), "{why}");
    assert_eq!(bed.branches(), "", "the hook ran as the branch went");
    let old = paths.board_dir.join("board/tickets/T-1/ticket.toml");
    assert!(new.is_dir() && old.is_file() && paths.board_dir.join("CROWN.md").is_file());
    assert!(paths.sessions_file().is_file(), "the board is still whole enough to ask again");
    assert!(clean(&bed.look(), true).unwrap().tickets_deleted);
}

#[test]
fn an_edit_under_the_same_name_is_not_the_file_that_was_listed() {
    let bed = Bed::new();
    let paths = &bed.board.paths;
    let dir = file_ticket(paths, "T-1", ulid::Ulid(1));
    std::fs::create_dir(dir.join("attachments")).unwrap();
    let picture = format!("attachments/{}.png", ulid::Ulid(2));
    for file in [note(1).as_str(), &picture, TICKET_FILE] {
        std::fs::write(dir.join(file), format!("id = \"{}\"\n", ulid::Ulid(1))).unwrap();
        let plan = bed.look();
        // As long as it was: only when it was written tells.
        std::fs::write(dir.join(file), format!("id = \"{}\"\n", ulid::Ulid(1))).unwrap();
        let why = format!("{:#}", clean(&plan, true).unwrap_err());
        assert!(why.contains("nothing was removed") && why.contains("changed since"), "{why}");
        assert!(dir.join(file).is_file() && paths.sessions_file().is_file());
    }
    assert!(clean(&bed.look(), true).unwrap().tickets_deleted);
}

// ---- what a person put in mesimon's folders -----------------------------------

/// A worktree with work in it that a person moved beside `worktrees/`.
#[test]
fn work_moved_elsewhere_in_the_state_folder_stays() {
    for place in ["saved", "open/saved", "sessions.json.quarantine-1"] {
        let bed = Bed::new();
        let paths = &bed.board.paths;
        let tree = bed.ticket("T-1");
        std::fs::write(tree.join("draft.txt"), "words").unwrap();
        std::fs::write(tree.join("a.txt"), "changed\n").unwrap();
        std::fs::create_dir_all(paths.state_dir.join("open")).unwrap();
        let saved = paths.state_dir.join(place);
        let to = saved.to_str().unwrap();
        run(bed.repo(), &["worktree", "move", "-f", "-f", tree.to_str().unwrap(), to]);

        let plan = bed.look();
        assert_eq!(plan.strangers, [paths.state_dir.join(place)]);
        let done = clean(&plan, true).unwrap();
        assert_eq!((done.removed.len(), done.kept.len()), (0, 1), "{place}");
        assert_eq!(std::fs::read_to_string(saved.join("draft.txt")).unwrap(), "words");
        assert_eq!(std::fs::read_to_string(saved.join("a.txt")).unwrap(), "changed\n");
        assert_eq!(bed.registered(), 2, "and git still answers for it");
        assert!(!paths.sessions_file().exists() && !paths.rt_dir.exists());
        assert!(bed.look().is_clean(), "nothing of mesimon's is left to remove");
    }
}

#[test]
fn a_worktrees_folder_renamed_at_the_question_stops_everything() {
    let bed = Bed::new();
    let paths = &bed.board.paths;
    let draft = bed.ticket("T-1").join("draft.txt");
    std::fs::write(&draft, "words").unwrap();
    let plan = bed.look();
    let backup = paths.state_dir.join("worktrees.backup");
    std::fs::rename(paths.worktrees_root(), &backup).unwrap();
    let before = listing(bed._dir.path());
    let why = clean(&plan, true).unwrap_err().to_string();
    assert!(why.contains("worktrees is gone since you were asked"), "{why}");
    assert_eq!(listing(bed._dir.path()), before);

    // Asked again it is a folder like any other, and stays.
    clean(&bed.look(), true).unwrap();
    assert!(backup.join("T-1-work/draft.txt").is_file() && !paths.sessions_file().exists());
}

#[test]
fn a_persons_files_in_the_runtime_and_ticket_folders_stay() {
    let bed = Bed::new();
    let paths = &bed.board.paths;
    std::fs::write(paths.board_dir.join("board/columns.toml"), "").unwrap();
    std::fs::write(paths.rt_dir.join("daemon.lock"), "").unwrap();
    std::fs::write(paths.rt_dir.join("cdx-0123456789abcdef.json"), "").unwrap();
    std::fs::write(paths.state_dir.join("daemon.log.1"), "").unwrap();
    std::fs::write(paths.state_dir.join("sessions.tmp"), "").unwrap();
    let mine = [
        paths.state_dir.join("mine.txt"),
        paths.state_dir.join("open/saved/draft"),
        paths.state_dir.join(format!("open/{}/draft.md", uuid::Uuid::new_v4())),
        paths.state_dir.join("sessions.json.quarantine-personal/draft"),
        paths.state_dir.join("sessions.json.quarantine-1/draft"),
        paths.state_dir.join("sessions.json.quarantine-1b"),
        paths.state_dir.join("queue.tmp/draft"),
        paths.state_dir.join("hooks/mine.json"),
        paths.state_dir.join("merges/plan.json"),
        paths.state_dir.join("agy/notes/draft"),
        paths.state_dir.join("mod/load-probe/hooks/mine.ts"),
        paths.rt_dir.join("cdx-mine/a.txt"),
        paths.rt_dir.join("cdx-personal.md"),
        paths.rt_dir.join("shellenv.env.quarantine-backup/draft"),
        paths.rt_dir.join("hook.sock"), // A file, which that is not.
        paths.board_dir.join("plan.md"),
        paths.board_dir.join("board/old/T-1.md"),
        paths.board_dir.join("board/tickets/scratch.md"),
        paths.board_dir.join("board/tickets/review-artifacts/draft"),
        paths.board_dir.join("board/tickets/T-7/no-ticket-here.md"),
        paths.board_dir.join("board/tickets/T-1/draft.md"),
        paths.board_dir.join("board/tickets/T-1/notes/draft.md"),
        paths.board_dir.join("board/tickets/T-1/attachments/draft/a.png"),
    ];
    let ticket = file_ticket(paths, "T-1", ulid::Ulid(1));
    std::fs::write(ticket.join(note(1)), "").unwrap();
    for file in &mine {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "words").unwrap();
    }
    let plan = bed.look();
    assert_eq!(plan.tickets.as_ref().unwrap().count(), 1);
    for file in &mine {
        let told = plan.strangers.iter().any(|s| file.starts_with(s));
        assert!(told, "the preview names {}", file.display());
    }
    let done = clean(&plan, true).unwrap();
    assert!(done.tickets_deleted && done.notes.is_empty(), "{:?}", done.notes);
    let mut left = Vec::new();
    for dir in [&paths.state_dir, &paths.rt_dir, &paths.board_dir] {
        left.extend(listing(dir).into_iter().map(|(p, _)| p).filter(|p| p.is_file()));
    }
    left.sort();
    let mut mine = mine.to_vec();
    mine.sort();
    assert_eq!(left, mine);
    let exclude = std::fs::read_to_string(bed.exclude()).unwrap();
    assert!(exclude.contains("/.mesimon/"), "git stays blind to what is left there");
}

/// A name `paths.rs` or another writer gains and the shapes do not would be
/// left behind by a clean that says it is done.
#[test]
fn every_file_mesimon_keeps_for_a_board_has_a_shape() {
    fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
        for path in std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()) {
            if path.is_dir() {
                sources(&path, out);
            } else if !path.to_string_lossy().contains("test") {
                out.push(path);
            }
        }
    }
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for name in ["mesimon-daemon", "mesimon-tui", "mesimon"] {
        sources(&crates.join(name).join("src"), &mut files);
    }
    let mut seen = [0, 0];
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let text = text.split("\nmod tests {").next().unwrap();
        let folders = [("state_dir", shape::STATE), ("rt_dir", shape::RUNTIME)];
        for (i, (dir, shapes)) in folders.into_iter().enumerate() {
            for rest in text.split(&format!("{dir}.join(\"")).skip(1) {
                let name = rest.split('"').next().unwrap();
                let known = shape::knows(shapes, name) || name == "mod-log";
                assert!(known, "{name}, in {}", file.display());
                seen[i] += 1;
            }
        }
    }
    assert!(seen[0] > 25 && seen[1] > 5, "{seen:?}");
    use crate::hostupdate::PAIRED_MARK;
    assert!(shape::knows(shape::STATE, PAIRED_MARK));
}

/// The shapes are what the writers really make, down to the file: each one
/// here writes with its own code, and nothing of it is left.
#[test]
fn what_the_writers_make_is_what_the_shapes_say() {
    use mesimon_core::attachment::{Attachment, Kind};
    let bed = Bed::new();
    let paths = &bed.board.paths;
    let session = uuid::Uuid::new_v4();
    let id = ulid::Ulid::new();
    crate::modroad::lay(paths).unwrap();
    crate::modroad::lay_load_probe(paths).unwrap();
    std::fs::create_dir_all(paths.hooks_dir()).unwrap();
    crate::hook_settings::write_private(
        &paths.hooks_dir().join(format!("{session}.json")),
        &serde_json::json!({}),
    )
    .unwrap();
    let snapshot = crate::agents::codex::snapshot_path(paths, session);
    crate::agents::codex::write_json(&snapshot, &1).unwrap();
    std::fs::write(crate::agents::codex::dispatch::mailbox(&snapshot, 0x1f), "").unwrap();
    for n in 0..2 {
        std::fs::write(paths.sessions_file(), format!("{n}")).unwrap();
        crate::store::quarantine(&paths.sessions_file()).unwrap();
    }
    let (brain, lead) = (bed._dir.path().join("agy/brain"), session.to_string());
    std::fs::create_dir_all(brain.join(&lead)).unwrap();
    std::fs::write(brain.join(&lead).join("My plan.md"), "words").unwrap();
    let open = paths.state_dir.join("open");
    crate::agents::agy::private_copy(&brain, &lead, "My plan.md", &open).unwrap();
    let ticket = file_ticket(paths, "T-1", id);
    std::fs::write(ticket.join(note(1)), "").unwrap();
    crate::store::quarantine(&ticket.join(note(1))).unwrap();
    let picture = Attachment { kind: Kind::Png, id, width: 1, height: 1, bytes: 1 };
    crate::attachments::save(paths, "T-1", &picture, b"x").unwrap();
    for dir in [&ticket, ticket.parent().unwrap(), &paths.hooks_dir()] {
        std::fs::write(dir.join(".DS_Store"), "Finder's").unwrap();
    }
    let plan = bed.look();
    assert!(plan.strangers.is_empty(), "{:?}", plan.strangers);
    assert_eq!(plan.tickets.as_ref().unwrap().attachments(), 1);
    clean(&plan, true).unwrap();
    for dir in [&paths.state_dir, &paths.rt_dir, &paths.board_dir] {
        assert!(!dir.exists(), "{:?}", listing(dir));
    }
}

/// A folder of mesimon's that became a link since it was read leads nowhere.
#[test]
fn a_folder_swapped_for_a_link_as_it_is_emptied_removes_nothing_behind_it() {
    let bed = Bed::new();
    let hooks = bed.board.paths.hooks_dir();
    std::fs::create_dir_all(&hooks).unwrap();
    std::fs::write(hooks.join(format!("{}.json", uuid::Uuid::new_v4())), "").unwrap();
    let sorted = sort(&bed.board.paths.state_dir, shape::STATE);
    let theirs = bed._dir.path().join("theirs");
    std::fs::rename(&hooks, &theirs).unwrap();
    std::os::unix::fs::symlink(&theirs, &hooks).unwrap();
    assert!(sorted.remove(&[]).is_err());
    assert_eq!(listing(&theirs).len(), 1);
}

/// A name in `state` that leads to a person's draft, by a link of each kind.
fn draft_behind(name: &Path, kind: &str) -> PathBuf {
    let draft = name.ancestors().nth(3).unwrap().join(format!("draft-{kind}.md"));
    std::fs::write(&draft, "words").unwrap();
    match kind {
        "soft" => symlink(&draft, name).unwrap(),
        _ => std::fs::hard_link(&draft, name).unwrap(),
    }
    draft
}

/// What stays is written into the record again, and the project taken off the
/// board links: neither may go through what is at the name of a cut-off save.
#[test]
fn a_draft_behind_a_link_at_a_saves_temp_name_is_never_written() {
    for kind in ["soft", "hard"] {
        for late in [false, true] {
            let bed = Bed::new();
            let paths = &bed.board.paths;
            let tree = bed.ticket("T-1");
            std::fs::write(tree.join("draft.txt"), "words").unwrap();
            bed.ticket("T-2"); // Merged, so the record really changes.
            let root = paths.state_dir.parent().unwrap();
            let me = bed.repo().display();
            let links = format!("[[pairs]]\na = \"{me}\"\nb = \"/other\"\n");
            std::fs::write(root.join("links.toml"), links).unwrap();
            let temps = [paths.state_dir.join("worktrees.tmp"), root.join("links.tmp")];
            let plant = || temps.each_ref().map(|t| draft_behind(t, kind));
            let mut drafts = None;
            if !late {
                drafts = Some(plant());
            }
            let plan = bed.look();
            assert_eq!(plan.links, 1);
            for draft in drafts.unwrap_or_else(plant) {
                assert_eq!(std::fs::read_to_string(&draft).unwrap(), "words");
            }
            let done = clean(&plan, false).unwrap();
            assert_eq!((done.removed.len(), done.kept.len()), (1, 1));
            for draft in [&temps[0], &temps[1]].map(|t| t.ancestors().nth(3).unwrap()) {
                let text = std::fs::read_to_string(draft.join(format!("draft-{kind}.md"))).unwrap();
                assert_eq!(text, "words", "{kind}, late: {late}");
            }
            for temp in temps.iter().filter(|_| kind == "soft") {
                assert!(temp.is_symlink(), "the link is a person's too, and stays");
            }
            let left = worktree::load_bindings(paths).unwrap();
            assert_eq!(left.len(), 1, "the record is still written");
            assert!(read_links(root).pairs.is_empty());
            let odd = listing(root).into_iter().filter(|(p, _)| {
                let name = p.file_name().unwrap().to_string_lossy();
                name.starts_with('.') && name.ends_with(".tmp")
            });
            assert_eq!(odd.count(), 0, "no temp file is left");
        }
    }
}

/// The daemon follows a link at `links.toml` and a clean does not: one that was
/// there all along is no "no links", nor is a file that cannot be read.
#[test]
fn links_that_cannot_be_rewritten_stop_the_clean_before_it_begins() {
    let _ = crate::paths::own_private_dir(&crate::paths::runtime_root());
    for (kind, words) in [
        ("soft", "is a link, or a file used elsewhere"),
        ("hard", "is a link, or a file used elsewhere"),
        ("dangling", "is a link, or a file used elsewhere"),
        ("unreadable", "cannot be read"),
    ] {
        let bed = Bed::new();
        let paths = &bed.board.paths;
        let merged = bed.ticket("T-1");
        let ticket = file_ticket(paths, "T-1", ulid::Ulid(1));
        let file = paths.state_dir.parent().unwrap().join(LINKS_FILE);
        let agreed = bed.look();
        assert_eq!(agreed.links, 0);
        let me = bed.repo().to_string_lossy().into_owned();
        let pair = format!("[[pairs]]\na = \"{me}\"\nb = \"/sibling\"\n");
        let theirs = bed._dir.path().join("theirs.toml");
        std::fs::write(&theirs, &pair).unwrap();
        match kind {
            "soft" => symlink(&theirs, &file).unwrap(),
            "hard" => std::fs::hard_link(&theirs, &file).unwrap(),
            "dangling" => symlink("/nowhere/links.toml", &file).unwrap(),
            _ => {
                std::fs::write(&file, &pair).unwrap();
                unreadable(&file);
            }
        }
        if kind == "soft" {
            let daemons = crate::store::load_machine_file::<Links>(&file).body;
            assert_eq!(daemons.partners(&me).len(), 1, "the daemon does see the pair");
        }
        let heard = a_daemon(paths, hello_from(bed.repo()), || ());
        let before = listing(bed._dir.path());
        // Never previewed, and agreed to before the link was there.
        for ran in [look(&bed.board).err(), clean(&agreed, true).err()] {
            let why = format!("{:#}", ran.expect(kind));
            assert!(why.contains(words), "{kind}: {why}");
        }
        assert!(!heard_shutdown(&heard), "{kind}: nothing is stopped");
        assert_eq!(listing(bed._dir.path()), before, "{kind}: nothing is removed");
        assert!(merged.is_dir() && ticket.is_dir());
        assert_eq!(std::fs::read_to_string(&theirs).unwrap(), pair);
    }
}

fn unreadable(file: &Path) {
    let none = std::os::unix::fs::PermissionsExt::from_mode(0o000);
    std::fs::set_permissions(file, none).unwrap();
}

/// A record that cannot be read is no empty one: the branch it alone ties to
/// a ticket, with no worktree left, would lose its ticket for good.
#[test]
fn a_record_that_cannot_be_read_stops_the_clean_before_it_begins() {
    let _ = crate::paths::own_private_dir(&crate::paths::runtime_root());
    let bed = Bed::new();
    let paths = &bed.board.paths;
    let tree = bed.ticket("T-1");
    std::fs::write(tree.join("draft.txt"), "words").unwrap();
    run(&tree, &["add", "."]);
    run(&tree, &["commit", "-qm", "work"]);
    run(bed.repo(), &["worktree", "unlock", tree.to_str().unwrap()]);
    run(bed.repo(), &["worktree", "remove", tree.to_str().unwrap()]);
    let ticket = file_ticket(paths, "T-1", ulid::Ulid(1));
    let agreed = bed.look();
    assert_eq!(agreed.kept().count(), 1, "the branch alone");
    unreadable(&worktree::bindings_file(paths));
    let heard = a_daemon(paths, hello_from(bed.repo()), || ());
    let before = listing(bed._dir.path());
    // Never previewed, and agreed to while it could still be read.
    for ran in [look(&bed.board).err(), clean(&agreed, true).err()] {
        let why = format!("{:#}", ran.unwrap());
        assert!(why.contains("worktrees.json cannot be read"), "{why}");
    }
    assert!(!heard_shutdown(&heard), "nothing is stopped");
    assert_eq!(listing(bed._dir.path()), before, "nothing is removed");
    assert!(ticket.is_dir());
}

/// One that can be read and not understood stays as it is, and is told, with
/// or without a folder in `worktrees/` to keep it for.
#[test]
fn a_record_that_is_not_understood_stays() {
    for text in ["{\"schema_version\": 99, \"trees\": []}", "not a record"] {
        for folder in [false, true] {
            let bed = Bed::new();
            let paths = &bed.board.paths;
            if folder {
                bed.ticket("T-1");
            }
            let record = worktree::bindings_file(paths);
            std::fs::write(&record, text).unwrap();
            let plan = bed.look();
            assert_eq!(plan.record.as_ref(), Some(&record));
            let done = clean(&plan, true).unwrap();
            assert_eq!(std::fs::read_to_string(&record).unwrap(), text);
            assert!(done.notes.iter().any(|n| n.contains("worktrees.json")), "{:?}", done.notes);
            assert!(!paths.sessions_file().exists());
        }
    }
}

/// With no board to ask it for, the links are still checked: at the preview,
/// and when they changed while the question was open.
#[test]
fn links_that_cannot_be_trusted_stop_the_machine_with_no_board_in_it() {
    for kind in ["soft", "hard", "dangling", "unreadable"] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("mesimon");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("prefs.json"), "{}").unwrap();
        let agreed = discover_at(&root).unwrap();
        assert!(agreed.boards.is_empty());
        let (file, theirs) = (root.join(LINKS_FILE), dir.path().join("theirs.toml"));
        std::fs::write(&theirs, "[[pairs]]\na = \"/x\"\nb = \"/y\"\n").unwrap();
        match kind {
            "soft" => symlink(&theirs, &file).unwrap(),
            "hard" => std::fs::hard_link(&theirs, &file).unwrap(),
            "dangling" => symlink("/nowhere/links.toml", &file).unwrap(),
            _ => {
                std::fs::copy(&theirs, &file).unwrap();
                unreadable(&file);
            }
        }
        let before = listing(dir.path());
        let whys = [
            discover_at(&root).err(),
            agreed.hold(&[]).err(),
            clean_machine_at(&agreed, true).err(),
        ];
        for why in whys {
            let why = why.expect(kind).to_string();
            assert!(why.contains("links.toml"), "{kind}: {why}");
        }
        assert_eq!(listing(dir.path()), before, "{kind}");
    }
}

/// Links from a newer mesimon stay through the end, and are named before:
/// found there, or written while the question was open, in a shape this one
/// cannot read either.
#[test]
fn links_from_a_newer_mesimon_outlive_the_machine_clean() {
    for late in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("mesimon");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("prefs.json"), "{}").unwrap();
        let file = root.join(LINKS_FILE);
        let text = "schema_version = 99\npairs = \"elsewhere\"\n";
        let write = |then: bool| {
            if late == then {
                std::fs::write(&file, text).unwrap();
            }
        };
        write(false);
        let found = discover_at(&root).unwrap();
        assert_eq!(found.links.is_some(), !late);
        write(true);
        assert_eq!(names(clean_machine_at(&found, true).unwrap()), [LINKS_FILE]);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    }
}

/// A pair made after the preview goes with the project all the same, a
/// sibling's own stays, and a file from a newer mesimon is said to stay.
#[test]
fn a_project_leaves_the_links_whatever_the_preview_counted() {
    for (stamp, goes) in [(1, true), (99, false)] {
        let bed = Bed::new();
        let root = bed.board.paths.state_dir.parent().unwrap().to_path_buf();
        let plan = bed.look();
        let me = bed.repo().to_string_lossy().into_owned();
        let text = format!(
            "schema_version = {stamp}\n[[pairs]]\na = \"{me}\"\nb = \"/x\"\n\
             [[pairs]]\na = \"/x\"\nb = \"/y\"\n"
        );
        std::fs::write(root.join(LINKS_FILE), text).unwrap();
        let done = clean(&plan, false).unwrap();
        let left = read_links(&root);
        assert_eq!(left.partners(&me).is_empty(), goes);
        assert_eq!(left.partners("/y").len(), 1);
        assert_eq!(done.notes.is_empty(), goes, "{:?}", done.notes);
    }
}

/// The record or the links file itself being a link stops it before anything.
#[test]
fn a_record_that_is_a_link_stops_the_clean_before_it_begins() {
    for (name, kind) in
        [("worktrees.json", "soft"), ("worktrees.json", "hard"), ("links.toml", "hard")]
    {
        let bed = Bed::new();
        let paths = &bed.board.paths;
        std::fs::write(bed.ticket("T-1").join("draft.txt"), "words").unwrap();
        let root = paths.state_dir.parent().unwrap();
        let me = bed.repo().display();
        let links = format!("[[pairs]]\na = \"{me}\"\nb = \"/other\"\n");
        std::fs::write(root.join("links.toml"), links).unwrap();
        let plan = bed.look();
        let file = if name == "links.toml" { root } else { &paths.state_dir }.join(name);
        let theirs = bed._dir.path().join("theirs");
        if kind == "soft" {
            swap_for_a_link(&file, &theirs);
        } else {
            std::fs::hard_link(&file, &theirs).unwrap();
        }
        let before = listing(bed._dir.path());
        let why = format!("{:#}", clean(&plan, false).unwrap_err());
        assert!(why.contains("is a link, or a file used elsewhere"), "{why}");
        assert_eq!(listing(bed._dir.path()), before, "{name}, {kind}");
    }
}

/// Every folder mesimon knows by name, taken by a checkout a person moved
/// there: what is in it has names mesimon uses too, and none of it goes.
#[test]
fn a_checkout_under_the_name_of_a_folder_of_mesimons_stays_whole() {
    let session = uuid::Uuid::new_v4();
    let cases = [
        ("edit", "T-1.md".to_string()),
        ("hooks", format!("{session}.json")),
        ("merges", format!("{}.json", ulid::Ulid(1))),
        ("agy", format!("{session}.json")),
        ("mod", "probe.json".into()),
        ("team-chunks", format!("{:064x}", 1)),
    ];
    for (folder, file) in cases {
        for gitfile in [true, false] {
            let bed = Bed::new();
            let paths = &bed.board.paths;
            std::fs::write(bed.repo().join(&file), "one\n").unwrap();
            run(bed.repo(), &["add", "."]);
            run(bed.repo(), &["commit", "-qm", "f"]);
            let tree = bed.ticket("T-1");
            let to = paths.state_dir.join(folder);
            let _ = std::fs::remove_dir(&to);
            run(
                bed.repo(),
                &["worktree", "move", "-f", "-f", tree.to_str().unwrap(), to.to_str().unwrap()],
            );
            std::fs::write(to.join(&file), "changed\n").unwrap();
            if !gitfile {
                // Only git's own list still says it is one.
                std::fs::remove_file(to.join(".git")).unwrap();
            }
            let plan = bed.look();
            let told = plan.kept().any(|w| w.folders().any(|d| d == to));
            assert!(told || plan.strangers.contains(&to), "{folder}: {:?}", plan.work);
            let before = listing(&to);
            clean(&plan, true).unwrap();
            assert_eq!(listing(&to), before, "{folder}, gitfile: {gitfile}");
            assert_eq!(std::fs::read_to_string(to.join(&file)).unwrap(), "changed\n");
            assert!(!paths.sessions_file().exists(), "the rest of mesimon's still goes");
        }
    }
}

/// One mesimon has no record of: only the repository in it says whose it is.
#[test]
fn a_clone_of_somebodys_under_a_name_of_mesimons_stays_whole() {
    let bed = Bed::new();
    let to = bed.board.paths.state_dir.join("edit");
    run(bed.repo(), &["clone", "-q", ".", to.to_str().unwrap()]);
    std::fs::write(to.join("T-1.md"), "words").unwrap();
    let plan = bed.look();
    assert_eq!(plan.strangers, std::slice::from_ref(&to));
    let before = listing(&to);
    clean(&plan, true).unwrap();
    assert_eq!(listing(&to), before);
}

#[test]
fn tickets_somebody_keeps_in_git_are_not_deleted() {
    for place in ["", "board", "board/tickets", "board/tickets/T-1"] {
        let bed = Bed::new();
        let paths = &bed.board.paths;
        let ticket = file_ticket(paths, "T-1", ulid::Ulid(1));
        std::fs::create_dir(paths.board_dir.join(place).join(".git")).unwrap();
        let plan = bed.look();
        let ran = clean(&plan, true);
        if place.ends_with("T-1") {
            assert_eq!(plan.tickets.as_ref().unwrap().count(), 0, "a checkout, not a ticket");
            assert!(plan.strangers.contains(&ticket) && ran.is_ok());
        } else {
            let why = ran.unwrap_err().to_string();
            assert!(why.contains("a git checkout of its own; nothing was removed"), "{why}");
            assert!(paths.sessions_file().is_file());
        }
        assert!(ticket.join(TICKET_FILE).is_file());
    }
}

// ---- whose daemon it is -------------------------------------------------------

/// A daemon's socket in this board's runtime folder that answers the hello
/// with `hello`, and `shutdown` as one does. Answers every command it heard.
fn a_daemon(
    paths: &Paths,
    hello: String,
    on_shutdown: impl Fn() + Send + 'static,
) -> std::sync::mpsc::Receiver<String> {
    let sock = paths.orch_sock();
    let listener = UnixListener::bind(&sock).unwrap();
    let (tell, heard) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            for line in BufReader::new(stream.try_clone().unwrap()).lines() {
                let Ok(line) = line else { break };
                let v: serde_json::Value = serde_json::from_str(&line).unwrap();
                let command = v.to_string();
                let stops = command.contains("shutdown");
                let _ = tell.send(command);
                if stops {
                    on_shutdown();
                    std::fs::remove_file(&sock).unwrap();
                }
                let ok = serde_json::to_string(&Response::Ok).unwrap();
                let answer = if stops { &ok } else { &hello };
                let _ = writeln!(stream, "{answer}");
                if stops {
                    return;
                }
            }
        }
    });
    heard
}

fn hello_from(root: &Path) -> String {
    serde_json::json!({
        "resp": "hello", "version": PROTOCOL_VERSION, "daemon_pid": 1, "build": "x",
        "repo_root": root, "board_open": false,
    })
    .to_string()
}

fn heard_shutdown(heard: &std::sync::mpsc::Receiver<String>) -> bool {
    heard.try_iter().any(|c| c.contains("shutdown"))
}

#[test]
fn a_daemon_that_does_not_say_whose_it_is_is_never_shut_down() {
    let _ = crate::paths::own_private_dir(&crate::paths::runtime_root());
    let bed = Bed::new();
    let paths = &bed.board.paths;
    let agreed = bed.look();
    let other_protocol = Response::Err { message: "protocol 2 unsupported".into() };
    let elsewhere = hello_from(Path::new("/somewhere/else"));
    // v0.1.0-beta.9 had no `repo_root` to say.
    let nameless = hello_from(Path::new(""));
    let mut old = serde_json::from_str::<serde_json::Value>(&hello_from(bed.repo())).unwrap();
    old["version"] = (PROTOCOL_VERSION - 1).into();
    let answers = [
        (serde_json::to_string(&other_protocol).unwrap(), "does not say which project"),
        (nameless.clone(), "does not say which project"),
        (old.to_string(), "does not say which project"),
        (elsewhere.clone(), "another board's, /somewhere/else"),
    ];
    for (answer, words) in answers {
        let heard = a_daemon(paths, answer, || ());
        for ran in [look(&bed.board).err(), clean(&agreed, false).err()] {
            let why = format!("{:#}", ran.unwrap());
            assert!(why.contains(words), "{why}");
        }
        assert!(!heard_shutdown(&heard));
        assert!(paths.sessions_file().is_file());
        std::fs::remove_file(paths.orch_sock()).unwrap();
    }
    // `mesimon daemon stop` still stops each that does not say, which is the
    // way out this names, and never one that says it is another board's.
    for answer in [serde_json::to_string(&other_protocol).unwrap(), nameless, old.to_string()] {
        let heard = a_daemon(paths, answer, || ());
        assert!(crate::control::stop_at(paths, false).unwrap());
        assert!(heard_shutdown(&heard));
    }
    let heard = a_daemon(paths, elsewhere, || ());
    assert!(crate::control::stop_at(paths, false).is_err());
    assert!(!heard_shutdown(&heard));
}

/// What a daemon had pending it saves as it stops; anything else that changed
/// meanwhile is somebody's.
#[test]
fn a_save_by_the_stopping_daemon_is_not_an_edit() {
    let _ = crate::paths::own_private_dir(&crate::paths::runtime_root());
    for (file, goes) in [(TICKET_FILE, true), (&note(1), false)] {
        let bed = Bed::new();
        let paths = &bed.board.paths;
        let dir = file_ticket(paths, "T-1", ulid::Ulid(1));
        std::fs::write(dir.join(note(1)), "words").unwrap();
        let saved = dir.join(file);
        let text = std::fs::read_to_string(dir.join(TICKET_FILE)).unwrap();
        let heard = a_daemon(paths, hello_from(bed.repo()), move || {
            std::fs::write(&saved, format!("{text}title = \"moved\"\n")).unwrap();
        });
        let ran = clean(&bed.look(), true);
        assert!(heard_shutdown(&heard));
        assert_eq!(ran.is_ok(), goes, "{file}: {:?}", ran.err());
        assert_eq!(dir.exists(), !goes);
    }
}
