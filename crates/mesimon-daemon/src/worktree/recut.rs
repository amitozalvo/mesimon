//! Advance a standing ticket to the commit at which it would be cut today.
use super::*;
use std::io::Write;
use std::process::Stdio;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Recut {
    pub from: String,
    pub to: String,
}

impl Recut {
    pub fn touched(base: &str, pending: &Option<Self>, tip: &str) -> bool {
        tip != base && !pending.as_ref().is_some_and(|p| p.to == tip)
    }
}

impl Binding {
    pub fn pending_recut(&self) -> bool {
        self.recut.is_some() || self.repos.iter().any(|r| r.recut.is_some())
    }

    pub fn record_cut(&mut self, name: &str, intent: Option<Recut>, adopted: Option<&str>) {
        if let Some(r) = self.repos.iter_mut().find(|r| r.name == name) {
            r.recut = intent.clone();
            if let Some(oid) = adopted {
                oid.clone_into(&mut r.base_oid);
                oid.clone_into(&mut r.branch_oid);
            }
        }
        if self.repos.is_empty() || name.is_empty() {
            // Workspace intents live on the leg; the summary mirrors its root cut.
            if self.repos.is_empty() {
                self.recut = intent;
            }
            if let Some(oid) = adopted {
                oid.clone_into(&mut self.base_oid);
                oid.clone_into(&mut self.branch_oid);
            }
        }
    }
}

impl Leg {
    pub fn touched(&self, tip: &str) -> bool {
        Recut::touched(&self.base_oid, &self.recut, tip)
    }

    pub fn fresh_cut(&self, workspace: bool, selected: Option<&str>, prs: bool) -> Option<Recut> {
        let (base, oid) = if let Some(base) = selected {
            (base.to_owned(), branch_tip(&self.repo, base))
        } else if workspace {
            checked_out(&self.repo).ok()?
        } else {
            let base = default_branch(&self.repo).ok()?;
            let oid = branch_tip(&self.repo, &base);
            (base, oid)
        };
        let to = if prs { cut_point(&self.repo, &base, &oid).oid } else { oid };
        (!to.is_empty() && (to == self.base_oid || ff_possible(&self.repo, &to, &self.base_oid)))
            .then(|| Recut { from: self.base_oid.clone(), to })
    }

    pub fn recut_ready(&self, branch: &str) -> Result<bool> {
        if !self.path.join(".git").is_file()
            || !checked_out(&self.path)
                .is_ok_and(|(head, tip)| head == branch && tip == self.base_oid)
        {
            return Ok(false);
        }
        let dir = git_read(&self.path, &["rev-parse", "--absolute-git-dir"])?;
        let dir = Path::new(dir.trim());
        if [
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "rebase-merge",
            "rebase-apply",
            "sequencer",
            "BISECT_START",
            "AUTO_MERGE",
        ]
        .iter()
        .any(|p| dir.join(p).exists())
        {
            return Ok(false);
        }
        git_read(
            &self.path,
            &[
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.hooksPath=/dev/null",
                "status",
                "--porcelain=v1",
                "--untracked-files=no",
                "--ignore-submodules=untracked",
            ],
        )
        .map(|s| s.is_empty())
    }

    pub fn recut_safe(&self, cut: &Recut) -> Result<()> {
        let raw = crate::git::git(&self.path)
            .args([
                "diff-tree",
                "--no-ext-diff",
                "--no-renames",
                "--no-commit-id",
                "-r",
                "--raw",
                "-z",
                &cut.from,
                &cut.to,
            ])
            .output()?;
        anyhow::ensure!(raw.status.success(), "could not read changed paths");
        let mut entries = raw.stdout.split(|b| *b == 0);
        let mut paths = Vec::new();
        while let Some(header) = entries.next().filter(|h| !h.is_empty()) {
            let mut modes = header
                .strip_prefix(b":")
                .context("invalid diff entry")?
                .split(|b| *b == b' ')
                .take(2);
            anyhow::ensure!(!modes.any(|mode| mode == b"160000"), "changed path is a submodule");
            paths.extend_from_slice(entries.next().context("missing diff path")?);
            paths.push(0);
        }
        if paths.is_empty() {
            return Ok(());
        }
        let mut cmd = crate::git::git(&self.path);
        let mut child = cmd
            .env("LC_ALL", "C")
            .args(["check-attr", "--stdin", "-z", &format!("--source={}", cut.to), "filter"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut stdin = child.stdin.take().context("missing git stdin")?;
        let (attrs, written) = std::thread::scope(|s| -> Result<_> {
            let send = s.spawn(move || stdin.write_all(&paths));
            Ok((child.wait_with_output()?, send.join().expect("attribute input writer")))
        })?;
        if !attrs.status.success() {
            let stderr = String::from_utf8_lossy(&attrs.stderr);
            anyhow::ensure!(
                stderr.contains("unknown option") && stderr.contains("source"),
                "{}",
                stderr.lines().next().unwrap_or("could not read target attributes")
            );
            let filters = crate::git::git(&self.path)
                .args(["config", "--get-regexp", "^filter\\."])
                .output()?;
            anyhow::ensure!(
                filters.status.code() == Some(1),
                "Git cannot check target filter attributes"
            );
            return Ok(());
        }
        written?;
        for driver in attrs.stdout.split(|b| *b == 0).skip(2).step_by(3) {
            if driver == b"unspecified" || driver == b"unset" {
                continue;
            }
            let driver = std::str::from_utf8(driver)?;
            for kind in ["smudge", "process"] {
                let cfg = crate::git::git(&self.path)
                    .args(["config", "--get", &format!("filter.{driver}.{kind}")])
                    .output()?;
                anyhow::ensure!(
                    cfg.status.code() == Some(1) || (cfg.status.success() && cfg.stdout == b"\n"),
                    "changed path uses filter {driver}"
                );
            }
        }
        Ok(())
    }

    pub fn advance_cut(&self, branch: &str, cut: &Recut) -> Result<()> {
        git(
            &self.path,
            &[
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "submodule.recurse=false",
                "-c",
                &format!("branch.{branch}.mergeOptions="),
                "merge",
                "--ff-only",
                "--no-autostash",
                "--no-overwrite-ignore",
                &cut.to,
            ],
        )?;
        Ok(())
    }

    /// None means Git could still move this branch or its tip could not be read.
    pub fn settle_cut(&self, branch: &str, cut: &Recut, exited: bool) -> Option<bool> {
        let tip = branch_tip(&self.repo, branch);
        if tip == cut.to {
            return Some(true);
        }
        if tip == cut.from {
            return exited.then_some(false);
        }
        if tip.is_empty() {
            return None;
        }
        match crate::git::git(&self.repo)
            .args(["merge-base", "--is-ancestor", &cut.to, &tip])
            .output()
            .ok()?
            .status
            .code()
        {
            Some(0) => Some(true),
            Some(1) => Some(false),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testrepo;

    struct CutFixture {
        _dir: tempfile::TempDir,
        leg: Leg,
        cut: Recut,
    }

    impl CutFixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let repo = dir.path().join("repo");
            std::fs::create_dir(&repo).unwrap();
            testrepo::init(&repo, "file", "original");
            let path = dir.path().join("reviewer");
            testrepo::run(&repo, &["worktree", "add", "-qb", "reviewer", path.to_str().unwrap()]);
            let from = branch_tip(&repo, "main");
            testrepo::commit(&repo, "new", "delivered", "delivery");
            let to = branch_tip(&repo, "main");
            let leg = Leg {
                repo,
                path,
                name: String::new(),
                base: "main".into(),
                base_oid: from.clone(),
                branch_oid: from.clone(),
                recut: None,
            };
            Self { _dir: dir, leg, cut: Recut { from, to } }
        }
    }

    #[test]
    fn cut_recovery_preserves_provenance_across_all_tip_outcomes() {
        let CutFixture { leg, cut, _dir } = CutFixture::new();
        assert_eq!(leg.settle_cut("reviewer", &cut, false), None);
        assert_eq!(leg.settle_cut("reviewer", &cut, true), Some(false));
        testrepo::commit(&leg.path, "mine", "independent", "work");
        assert_eq!(leg.settle_cut("reviewer", &cut, false), Some(false));
        testrepo::run(&leg.path, &["reset", "--hard", &cut.to]);
        assert_eq!(leg.settle_cut("reviewer", &cut, false), Some(true));
        testrepo::commit(&leg.path, "mine", "after recut", "work");
        assert_eq!(leg.settle_cut("reviewer", &cut, false), Some(true));
        let pending = Some(cut.clone());
        for tip in [&cut.from, &cut.to] {
            assert!(!Recut::touched(&cut.from, &pending, tip));
        }
        assert!(Recut::touched(&cut.from, &pending, &branch_tip(&leg.repo, "reviewer")));
    }

    #[test]
    fn changed_paths_gate_filters_and_gitlinks_and_git_preserves_collisions() {
        let CutFixture { leg, mut cut, _dir } = CutFixture::new();
        testrepo::run(&leg.repo, &["config", "filter.large.smudge", "false"]);
        leg.recut_safe(&cut).unwrap();
        std::fs::write(leg.path.join("new"), "private").unwrap();
        assert!(leg.recut_ready("reviewer").unwrap());
        assert!(leg.advance_cut("reviewer", &cut).is_err());
        assert_eq!(std::fs::read_to_string(leg.path.join("new")).unwrap(), "private");
        testrepo::commit(&leg.repo, ".gitattributes", "new filter=large\n", "filter new");
        cut.to = branch_tip(&leg.repo, "main");
        assert!(leg.recut_safe(&cut).unwrap_err().to_string().contains("filter large"));
        testrepo::run(
            &leg.repo,
            &["update-index", "--add", "--cacheinfo", &format!("160000,{},sub", cut.from)],
        );
        testrepo::run(&leg.repo, &["commit", "-qm", "submodule"]);
        cut.to = branch_tip(&leg.repo, "main");
        assert!(leg.recut_safe(&cut).unwrap_err().to_string().contains("submodule"));
    }

    #[test]
    fn fast_forward_leaves_hooks_dormant_and_protects_ignored_collisions() {
        let CutFixture { leg, cut, _dir } = CutFixture::new();
        let hooks = _dir.path().join("hooks");
        std::fs::create_dir(&hooks).unwrap();
        for name in ["post-merge", "reference-transaction"] {
            let file = hooks.join(name);
            std::fs::write(&file, "#!/bin/sh\ntouch hook-ran\n").unwrap();
            std::fs::set_permissions(file, std::os::unix::fs::PermissionsExt::from_mode(0o755))
                .unwrap();
        }
        testrepo::run(&leg.repo, &["config", "core.hooksPath", hooks.to_str().unwrap()]);
        std::fs::write(leg.repo.join(".git/info/exclude"), "new\n").unwrap();
        std::fs::write(leg.path.join("new"), "private").unwrap();
        assert!(leg.advance_cut("reviewer", &cut).is_err());
        assert_eq!(std::fs::read_to_string(leg.path.join("new")).unwrap(), "private");
        std::fs::remove_file(leg.path.join("new")).unwrap();
        leg.advance_cut("reviewer", &cut).unwrap();
        assert!(!leg.path.join("hook-ran").exists());
        assert_eq!(branch_tip(&leg.repo, "reviewer"), cut.to);
    }

    #[test]
    fn every_leg_must_have_its_original_head_and_clean_index_and_files() {
        let CutFixture { leg, cut, _dir } = CutFixture::new();
        assert!(leg.recut_ready("reviewer").unwrap());
        assert!(!leg.recut_ready("main").unwrap());
        std::fs::write(leg.path.join("file"), "edit").unwrap();
        assert!(!leg.recut_ready("reviewer").unwrap());
        testrepo::run(&leg.path, &["add", "file"]);
        assert!(!leg.recut_ready("reviewer").unwrap());
        testrepo::run(&leg.path, &["reset", "--hard", "HEAD"]);
        let gitdir = git(&leg.path, &["rev-parse", "--absolute-git-dir"]).unwrap();
        let op = Path::new(gitdir.trim()).join("CHERRY_PICK_HEAD");
        std::fs::write(&op, &cut.from).unwrap();
        assert!(!leg.recut_ready("reviewer").unwrap());
        std::fs::remove_file(op).unwrap();
        testrepo::run(&leg.path, &["merge", "--ff-only", &cut.to]);
        assert!(!leg.recut_ready("reviewer").unwrap(), "landed with zero ahead");
    }
}
