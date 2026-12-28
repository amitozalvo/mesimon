//! The clean against real repositories, with state and runtime directories of
//! its own: no test here reads or writes the developer's. The daemon and the
//! agents are `clean_e2e`'s.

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
        let mut all = worktree::load_bindings(&self.board.paths).unwrap();
        let path = b.path.clone();
        all.insert(id, b);
        worktree::save_bindings(&self.board.paths, &all).unwrap();
        path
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
    std::fs::write(bed.repo().join(".git/info/exclude"), "# mine\n/.mesimon/\n/scratch/\n")
        .unwrap();
    clean(&bed.look(), false).unwrap();
    assert!(!paths.state_dir.exists() && paths.board_dir.is_dir());
    let exclude = || std::fs::read_to_string(bed.repo().join(".git/info/exclude")).unwrap();
    assert!(exclude().contains("/.mesimon/"));

    let done = clean(&bed.look(), true).unwrap();
    assert!(done.tickets_deleted && !paths.board_dir.exists());
    assert_eq!(exclude(), "# mine\n/scratch/\n");
    assert_eq!(read(bed.repo(), &["status", "--porcelain"]), "");
}

#[test]
fn a_ticket_folder_that_is_a_link_is_not_followed() {
    let bed = Bed::new();
    let paths = &bed.board.paths;
    let real = bed._dir.path().join("elsewhere");
    std::fs::rename(&paths.board_dir, &real).unwrap();
    std::os::unix::fs::symlink(&real, &paths.board_dir).unwrap();
    assert!(clean(&bed.look(), true).is_err());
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
    assert_eq!(why(&plan, "T-5"), "without mesimon's mark");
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
    run(bed.repo(), &["branch", "msmn/T-1-work"]);
    let ahead = bed.ticket("T-2");
    commit(&ahead, "b.txt", "b\n", "b");
    worktree::remove(bed.repo(), &ahead).unwrap();
    // Git still has a record of this one; its folder is gone.
    std::fs::remove_dir_all(bed.ticket("T-3")).unwrap();
    // Squashed: main has the change, and nothing but the branch the commit.
    let squashed = bed.ticket("T-4");
    commit(&squashed, "s.txt", "s\n", "s");
    run(bed.repo(), &["merge", "-q", "--squash", "msmn/T-4-work"]);
    run(bed.repo(), &["commit", "-qm", "squash"]);
    // A person has this one checked out in the project itself.
    run(bed.repo(), &["checkout", "-q", "-b", "msmn/T-5-work"]);

    let plan = bed.look();
    assert_eq!(why(&plan, "T-1"), "");
    assert_eq!(why(&plan, "T-2"), "1 commit not in main");
    assert_eq!(why(&plan, "T-3"), "");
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
        worktree::provision_workspace(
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
        )
        .unwrap()
        .path
    };
    let done = cut("T-1");
    let half = cut("T-2");
    std::fs::write(half.join("api/server.ts"), "changed\n").unwrap();
    let plan = bed.look();
    assert_eq!(why(&plan, "T-1"), "");
    assert_eq!(why(&plan, "T-2"), "1 uncommitted file");
    clean(&plan, false).unwrap();
    assert!(!done.exists());
    assert_eq!(std::fs::read_to_string(half.join("api/server.ts")).unwrap(), "changed\n");
    for repo in [root.clone(), root.join("web"), root.join("api")] {
        let left = read(&repo, &["for-each-ref", "--format=%(refname:short)", "refs/heads/msmn"]);
        assert_eq!(left, "msmn/T-2-work\n", "{}", repo.display());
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

#[test]
fn the_whole_computer_keeps_what_a_person_wrote() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("mesimon");
    let empty = root.join("0123456789abcdef");
    std::fs::create_dir_all(empty.join("hooks")).unwrap();
    for f in MACHINE_FILES {
        std::fs::write(root.join(f), "x").unwrap();
    }
    std::fs::write(root.join("tiers.toml.quarantine-1"), "x").unwrap();
    std::fs::write(root.join("CROWN.md"), "rules\n").unwrap();
    std::fs::write(root.join("mine.txt"), "x").unwrap();
    std::fs::create_dir_all(root.join("team/boards/b1/.mesimon")).unwrap();
    std::fs::write(root.join("team/device.toml"), "x").unwrap();

    let names = |left: Vec<PathBuf>| -> Vec<String> {
        left.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect()
    };
    let left = clean_machine_at(&root, std::slice::from_ref(&empty), false).unwrap();
    assert_eq!(names(left), ["CROWN.md", "mine.txt", "team"]);
    assert!(
        root.join("team/boards/b1/.mesimon").is_dir() && !root.join("team/device.toml").exists()
    );
    assert_eq!(names(clean_machine_at(&root, &[], true).unwrap()), ["mine.txt"]);
    std::fs::remove_file(root.join("mine.txt")).unwrap();
    assert!(clean_machine_at(&root, &[], true).unwrap().is_empty() && !root.exists());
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
        assert!(MACHINE_FILES.contains(&name) || ["CROWN.md", "team"].contains(&name), "{name}");
    }
}

#[test]
fn an_empty_state_folder_is_told_from_a_board() {
    let dir = tempfile::tempdir().unwrap();
    assert!(is_scrap(dir.path()));
    std::fs::create_dir(dir.path().join("hooks")).unwrap();
    assert!(is_scrap(dir.path()));
    std::fs::write(dir.path().join("hooks/x.json"), "").unwrap();
    assert!(is_scrap(dir.path()), "launch settings alone");
    std::fs::create_dir_all(dir.path().join("worktrees/T-1-x")).unwrap();
    assert!(!is_scrap(dir.path()));
    assert!(is_key("7b14e87991b6d299") && !is_key("7B14e87991b6d299") && !is_key("team"));
}
