//! Worker-side capture of committed work. Capture writes nothing. The caller
//! can persist the resulting branch-only binding before asking Git to create refs.
use super::*;
use anyhow::ensure;
use mesimon_core::workspace::{branch_name, dir_name};

pub struct Source {
    pub id: ulid::Ulid,
    pub binding: Binding,
    pub target: Option<String>,
    pub seen: HashMap<String, ContentSeen>,
}

fn vacant(path: &Path) -> Result<()> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
        Ok(_) => bail!("{} already exists", path.display()),
    }
}

impl Source {
    pub fn capture(&self, repo: &Path, root: &Path, key: &str, title: &str) -> Result<Binding> {
        let source = &self.binding;
        ensure!(
            matches!(source.status, BindingStatus::Attached | BindingStatus::Evicted)
                && source.branch.starts_with("msmn/")
                && !source.pending_recut(),
            "no stable managed branch"
        );
        let path = root.join(dir_name(key, title));
        vacant(&path)?;
        let branch = branch_name(key, title);
        let base = match &self.target {
            Some(target) => target.clone(),
            None if source.is_workspace() => String::new(),
            None => default_branch(repo)?,
        };
        let mut copy =
            Binding::new(path, branch, String::new(), String::new(), BindingStatus::Evicted);
        let legs = source.legs_with_target(repo, &base, self.target.as_deref());
        for (i, leg) in legs.iter().enumerate() {
            let (cut, tip) = self
                .capture_leg(leg, &copy)
                .with_context(|| format!("cannot copy {}", leg_word(&leg.name)))?;
            if leg.name.is_empty() {
                copy.base_oid.clone_from(&cut);
                copy.branch_oid.clone_from(&tip);
            }
            if let Some(prior) = source.repos.get(i) {
                copy.repos.push(RepoBinding {
                    base_oid: cut,
                    branch_oid: tip,
                    recut: None,
                    ..prior.clone()
                });
            }
        }
        // Do not combine old and new work if a leg moved during the scan.
        for leg in copy.legs(repo, &base) {
            ensure!(
                branch_tip(&leg.repo, &source.branch) == leg.branch_oid,
                "{} branch changed during capture",
                leg_word(&leg.name)
            );
        }
        Ok(copy)
    }

    fn capture_leg(&self, leg: &Leg, copy: &Binding) -> Result<(String, String)> {
        let source = &self.binding;
        // Without its own gitdir a missing child could resolve to the meta repo.
        ensure!(leg.repo.join(".git").exists(), "repository is missing");
        let rows = list_worktrees(&leg.repo)?;
        let mut owners = rows.iter().filter(|row| row.branch.as_ref() == Some(&source.branch));
        if source.status == BindingStatus::Attached {
            let owner = owners.next().context("source branch is not checked out")?;
            ensure!(
                !owner.prunable
                    && leg.path.join(".git").is_file()
                    && owner.path.canonicalize()? == leg.path.canonicalize()?
                    && marker_ticket(&leg.path) == Some(self.id),
                "source worktree ownership changed"
            );
            let head = git_read(
                &leg.path,
                &["--git-dir=.git", "symbolic-ref", "--quiet", "--no-recurse", "HEAD"],
            )?;
            ensure!(
                head.trim() == format!("refs/heads/{}", source.branch),
                "source branch changed"
            );
            ensure!(!leg.git_in_progress()?, "git operation in progress");
        }
        ensure!(owners.next().is_none(), "source branch checked out elsewhere");
        let destination = &copy.branch;
        let path = copy.path.join(&leg.name);
        ensure!(
            !rows.iter().any(|row| row.branch.as_ref() == Some(destination) || row.path == path)
                && branch_tip(&leg.repo, destination).is_empty(),
            "branch or worktree for {destination} already exists"
        );

        // Reuse the card's ancestry and patch comparison on freshly read
        // local/remote tips. Only the content memo may survive a previous read.
        let input = FlagInput {
            ticket: self.id,
            branch: source.branch.clone(),
            base_oid: leg.base_oid.clone(),
            seen: self.seen.get(&leg.name).cloned(),
            recut: None,
            landing_tip: None,
            since: String::new(),
        };
        let upstream = upstream_base(&leg.repo, &leg.base);
        let sample = compute_flags(&leg.repo, &leg.base, upstream.as_deref(), false, &[input]);
        let flags = sample.flags.into_iter().next().context("missing branch")?;
        ensure!(!flags.tip.is_empty(), "branch {} is missing", source.branch);
        if let Some(message) = flags.trouble {
            bail!("{message}");
        }
        ensure!(
            !flags.unchecked && !sample.conflicts.contains(&source.branch),
            "branch unavailable"
        );
        // Already landed work is the copy's starting point. Only outstanding
        // work should still appear in its diff and count toward its merge.
        let cut = if flags.merged { flags.tip.clone() } else { leg.base_oid.clone() };
        Ok((cut, flags.tip))
    }
}

// Pin the gitdir even on rollback. A child that disappeared after capture
// must never redirect an update to its parent repository.
fn update(leg: &Leg, reference: &str, id: ulid::Ulid, create: bool) -> Result<()> {
    let zero = "0".repeat(leg.branch_oid.len());
    let (value, expected) = if create {
        (leg.branch_oid.as_str(), zero.as_str())
    } else {
        (zero.as_str(), leg.branch_oid.as_str())
    };
    git(
        &leg.repo,
        &[
            "--git-dir=.git",
            "-c",
            "core.hooksPath=/dev/null",
            "update-ref",
            "--no-deref",
            "--create-reflog",
            "-m",
            &format!("mesimon duplicate {id}"),
            reference,
            value,
            expected,
        ],
    )?;
    Ok(())
}

/// The zero old value makes creation exclusive even if a branch appeared
/// after capture. Only unwind successful writes, with their expected tips.
pub fn create_refs(repo: &Path, copy: &Binding, id: ulid::Ulid) -> Result<()> {
    ensure!(copy.branch.starts_with("msmn/"), "expected a managed branch");
    vacant(&copy.path)?;
    let reference = format!("refs/heads/{}", copy.branch);
    for leg in copy.legs(repo, "") {
        if let Err(error) = update(&leg, &reference, id, true) {
            let kept = rollback(repo, copy, id);
            let mut message =
                format!("could not create {} in {}", copy.branch, leg_word(&leg.name));
            if !kept.is_empty() {
                message.push_str(&format!(" ∙ check retained branches {}", kept.join(", ")));
            }
            return Err(error).context(message);
        }
    }
    Ok(())
}

/// A crash can fall between the sidecar and the first update-ref. Even
/// a matching tip could belong to a competing creator. Require our reflog
/// entry, no checkout, and the expected old value at deletion.
pub fn rollback(repo: &Path, copy: &Binding, id: ulid::Ulid) -> Vec<String> {
    let reference = format!("refs/heads/{}", copy.branch);
    let mut kept = Vec::new();
    for leg in copy.legs(repo, "") {
        let read = |args: &[&str]| git_read(&leg.repo, args);
        let refs = read(&[
            "--git-dir=.git",
            "for-each-ref",
            "--format=%(refname) %(objectname)%(symref)",
            &reference,
        ]);
        if refs.as_ref().is_ok_and(|s| s.is_empty()) {
            continue;
        }
        if !refs.is_ok_and(|s| s.trim() == format!("{reference} {}", leg.branch_oid))
            || !read(&["--git-dir=.git", "reflog", "show", "-1", "--format=%gs", &reference])
                .is_ok_and(|s| s.trim() == format!("mesimon duplicate {id}"))
            || !list_worktrees(&leg.repo)
                .is_ok_and(|rows| rows.iter().all(|r| r.branch.as_ref() != Some(&copy.branch)))
            || update(&leg, &reference, id, false).is_err()
        {
            kept.push(format!("{} in {}", copy.branch, leg_word(&leg.name)));
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testrepo::{commit, init, read, run};
    use std::fs;

    const ID: ulid::Ulid = ulid::Ulid(41);

    struct Fixture {
        _temp: tempfile::TempDir,
        repo: PathBuf,
        root: PathBuf,
        source: Source,
    }

    impl Fixture {
        fn new(workspace: Option<bool>) -> Self {
            let temp = tempfile::tempdir().unwrap();
            let repo = temp.path().join("repo");
            let root = temp.path().join("trees");
            fs::create_dir(&root).unwrap();
            if workspace != Some(false) {
                init(&repo, ".gitignore", "ignored\napi/\nweb/\n");
            }
            let binding = if let Some(meta) = workspace {
                for child in ["api", "web"] {
                    init(&repo.join(child), "a", "a");
                }
                provision_workspace(
                    &repo,
                    &root,
                    &["api".into(), "web".into()],
                    meta,
                    ID,
                    "T-41",
                    "Fix",
                    false,
                    None,
                    &mut |_, _| {},
                )
                .unwrap()
            } else {
                provision(&repo, &root, ID, "T-41", "Fix", false, None).unwrap()
            };
            let source = Source { id: ID, binding, target: None, seen: HashMap::new() };
            Self { _temp: temp, repo, root, source }
        }

        fn capture(&self) -> Result<Binding> {
            self.source.capture(&self.repo, &self.root, "T-42", "Retry export")
        }

        fn evict(&mut self) {
            let binding = &mut self.source.binding;
            remove(&self.repo, &binding.path).unwrap();
            binding.status = BindingStatus::Evicted;
        }
    }

    fn assert_clean(repo: &Path, copy: &Binding) {
        assert_eq!(copy.base_oid, copy.branch_oid);
        assert!(!copy.legs(repo, "main")[0].touched(&copy.branch_oid));
        let input = FlagInput {
            ticket: ulid::Ulid(42),
            branch: copy.branch.clone(),
            base_oid: copy.base_oid.clone(),
            recut: None,
            seen: None,
            landing_tip: None,
            since: String::new(),
        };
        let sample = compute_flags(repo, "main", None, false, &[input]);
        let f = &sample.flags[0];
        assert_eq!(f.tip, copy.branch_oid);
        assert!(!f.merged && f.trouble.is_none());
    }

    #[test]
    fn duplicate_captures_live_commit_without_touching_dirty_files_or_following_later_changes() {
        let f = Fixture::new(None);
        let src = &f.source.binding;
        let wt = &src.path;
        commit(wt, "file", "B", "work");
        let b = branch_tip(&f.repo, &src.branch);
        assert_ne!(b, src.branch_oid);
        fs::write(wt.join("file"), "staged").unwrap();
        run(wt, &["add", "file"]);
        for name in ["file", "untracked", "ignored"] {
            fs::write(wt.join(name), name).unwrap();
        }
        let status = || read(wt, &["status", "--porcelain", "--ignored"]);
        let before = status();
        let copy = f.capture().unwrap();
        assert_eq!(copy.status, BindingStatus::Evicted);
        assert_eq!(copy.branch, "msmn/T-42-retry-export");
        assert_eq!(copy.base_oid, src.base_oid);
        assert_eq!(copy.branch_oid, b);
        assert!(branch_tip(&f.repo, &copy.branch).is_empty());
        create_refs(&f.repo, &copy, ulid::Ulid(42)).unwrap();
        assert!(!copy.path.exists());
        assert_eq!(status(), before);
        assert_eq!(read(wt, &["show", ":file"]), "staged");
        for name in ["file", "untracked", "ignored"] {
            assert_eq!(fs::read_to_string(wt.join(name)).unwrap(), name);
        }
        assert_eq!(branch_tip(&f.repo, &src.branch), b);
        commit(wt, "file", "C", "later");
        assert_ne!(branch_tip(&f.repo, &src.branch), b);
        assert_eq!(branch_tip(&f.repo, &copy.branch), b);
        assert_eq!(read(&f.repo, &["diff", "--name-only", &copy.base_oid, &copy.branch]), "file\n");
        let restored = provision_existing(&f.repo, ulid::Ulid(42), &copy).unwrap();
        assert_eq!(read(&restored.path, &["rev-parse", "HEAD"]).trim(), b);
        assert!(read(&restored.path, &["status", "--porcelain"]).is_empty());
    }

    #[test]
    fn duplicate_reclaimed_merged_and_squashed_branches_start_clean() {
        for squash in [false, true] {
            let mut f = Fixture::new(None);
            let src = &f.source.binding;
            commit(&src.path, "file", "B", "work");
            if squash {
                commit(&src.path, "other", "more", "second");
                run(&f.repo, &["merge", "--squash", &src.branch]);
                run(&f.repo, &["commit", "-qm", "squashed"]);
                assert!(!branch_merged(&f.repo, &src.branch, "main"));
            } else {
                run(&f.repo, &["merge", "--ff-only", &src.branch]);
            }
            let b = branch_tip(&f.repo, &src.branch);
            f.evict();
            let copy = f.capture().unwrap();
            assert_eq!(copy.branch_oid, b);
            create_refs(&f.repo, &copy, ulid::Ulid(42)).unwrap();
            assert_clean(&f.repo, &copy);
        }
    }

    #[test]
    fn duplicate_respects_target_and_discards_a_content_verdict_for_an_older_tip() {
        let mut f = Fixture::new(None);
        let src = &f.source.binding;
        commit(&src.path, "file", "B", "work");
        let b = branch_tip(&f.repo, &src.branch);
        run(&f.repo, &["branch", "stage", &b]);
        f.source.target = Some("stage".into());
        assert_eq!(f.capture().unwrap().base_oid, b);
        f.source.target = None;
        f.source.seen.insert(
            String::new(),
            ContentSeen {
                branch_tip: b.clone(),
                target: "main".into(),
                target_tip: src.base_oid.clone(),
                merged: true,
                oid: src.base_oid.clone(),
            },
        );
        assert_eq!(f.capture().unwrap().base_oid, b);
        commit(&src.path, "file", "C", "new work");
        assert_eq!(f.capture().unwrap().base_oid, src.base_oid);
    }

    #[test]
    fn duplicate_rejects_wrong_owner_head_and_operations_in_progress() {
        let mut f = Fixture::new(None);
        f.source.id = ulid::Ulid(77);
        assert!(f.capture().is_err());
        f.source.id = ID;
        let wt = &f.source.binding.path;
        let admin = PathBuf::from(read(wt, &["rev-parse", "--absolute-git-dir"]).trim());
        for file in [
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "rebase-merge",
            "rebase-apply",
            "sequencer",
        ] {
            let path = admin.join(file);
            fs::write(&path, "").unwrap();
            assert!(f.capture().is_err(), "{file}");
            fs::remove_file(path).unwrap();
        }
        run(wt, &["checkout", "-qb", "other"]);
        assert!(f.capture().is_err());
        run(wt, &["checkout", "--detach"]);
        assert!(f.capture().is_err());
    }

    #[test]
    fn duplicate_attached_child_cannot_borrow_the_meta_worktrees_identity() {
        let f = Fixture::new(Some(true));
        let child = f.source.binding.path.join("api");
        let admin = PathBuf::from(read(&child, &["rev-parse", "--absolute-git-dir"]).trim());
        f.capture().unwrap();

        // The meta worktree has the same ticket marker and branch name.
        // Losing just the child's gitfile must not hide its unfinished merge.
        fs::write(admin.join("MERGE_HEAD"), "").unwrap();
        fs::remove_file(child.join(".git")).unwrap();
        assert_eq!(marker_ticket(&child), None);
        assert!(f.capture().is_err());
    }

    #[test]
    fn duplicate_evicted_requires_an_exclusive_managed_branch() {
        let mut f = Fixture::new(None);
        f.evict();
        let branch = f.source.binding.branch.clone();
        f.source.binding.branch = "main".into();
        assert!(f.capture().is_err());
        f.source.binding.branch = branch.clone();
        run(&f.repo, &["checkout", &branch]);
        assert!(f.capture().is_err());
        run(&f.repo, &["checkout", "main"]);
        run(&f.repo, &["branch", "-D", &branch]);
        assert!(f.capture().is_err());
    }

    #[test]
    fn duplicate_rollback_keeps_a_moved_branch() {
        let f = Fixture::new(None);
        let copy = f.capture().unwrap();
        create_refs(&f.repo, &copy, ulid::Ulid(42)).unwrap();
        commit(&f.repo, "another", "later", "later");
        let tip = branch_tip(&f.repo, "main");
        let reference = format!("refs/heads/{}", copy.branch);
        run(&f.repo, &["update-ref", &reference, &tip]);
        let leg = &copy.legs(&f.repo, "main")[0];
        assert!(update(leg, &reference, ulid::Ulid(42), false).is_err());
        assert_eq!(branch_tip(&f.repo, &copy.branch), tip);
    }

    #[test]
    fn duplicate_workspace_captures_every_leg_and_rolls_back_only_its_own_refs() {
        for meta in [true, false] {
            let f = Fixture::new(Some(meta));
            let src = &f.source.binding;
            commit(&src.path.join("api"), "feature", "pending", "pending");
            commit(&src.path.join("web"), "fix", "done", "landed");
            run(&f.repo.join("web"), &["merge", "--ff-only", &src.branch]);
            let copy = f.capture().unwrap();
            assert_eq!(copy.has_root_leg(), meta);
            assert_eq!(copy.branch_oid.is_empty(), !meta);
            let legs = copy.legs(&f.repo, "");
            assert_eq!(legs.len(), if meta { 3 } else { 2 });
            for leg in &legs {
                assert_eq!(leg.branch_oid, branch_tip(&leg.repo, &src.branch));
                assert_eq!(leg.touched(&leg.branch_oid), leg.name == "api");
            }
            fs::create_dir(&copy.path).unwrap();
            assert!(f.capture().is_err());
            assert!(create_refs(&f.repo, &copy, ulid::Ulid(42)).is_err());
            fs::remove_dir(&copy.path).unwrap();
            let second = &legs[1];
            let gitdir = second.repo.join(".git");
            let aside = second.repo.join("git-aside");
            fs::rename(&gitdir, &aside).unwrap();
            assert!(f.capture().is_err());
            assert!(create_refs(&f.repo, &copy, ulid::Ulid(42)).is_err());
            fs::rename(&aside, &gitdir).unwrap();
            assert!(legs.iter().all(|l| branch_tip(&l.repo, &copy.branch).is_empty()));

            // A concurrent creator wins after the preflight, even at the same OID.
            run(&second.repo, &["branch", &copy.branch, &second.branch_oid]);
            assert!(f.capture().is_err());
            assert!(create_refs(&f.repo, &copy, ulid::Ulid(42)).is_err());
            for (i, leg) in legs.iter().enumerate() {
                assert_eq!(
                    branch_tip(&leg.repo, &copy.branch),
                    if i == 1 { leg.branch_oid.as_str() } else { "" }
                );
            }
            run(&second.repo, &["branch", "-D", &copy.branch]);
            create_refs(&f.repo, &copy, ulid::Ulid(42)).unwrap();
            for leg in legs {
                assert_eq!(branch_tip(&leg.repo, &copy.branch), leg.branch_oid);
            }
        }
    }
}
