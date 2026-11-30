//! Which repository a board belongs to (T-1612): a linked computer opens
//! the board only over a checkout of the same history.
//!
//! Every function here forks git: they run on a worker thread, never on the
//! writer (`Daemon::off_writer`), and their answer comes back as a message.
use crate::git::git;
use mesimon_core::team::RepoFingerprint;
use sha2::{Digest, Sha256};
use std::path::Path;

/// What the checks found of a checkout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoInfo {
    pub fingerprint: RepoFingerprint,
    /// SHA-256 over the `origin` remote's address, normalized so the same
    /// repository reached over https or ssh reads alike; hex. The roots
    /// decide a match; this only names the remote in what a refusal says.
    pub origin_hash: Option<String>,
}

/// A checkout a link may open the board over: a primary git checkout, not
/// a symlink, not bare, not a linked worktree and not a ticket's branch.
pub fn inspect_checkout(root: &Path) -> Result<RepoInfo, String> {
    let meta = std::fs::symlink_metadata(root).map_err(|e| format!("{}: {e}", root.display()))?;
    if meta.file_type().is_symlink() {
        return Err("link from the checkout itself, not a symlink to it".into());
    }
    if rev_parse(root, "--is-inside-work-tree").as_deref() != Some("true") {
        return Err("link from inside a git checkout of the board's repository".into());
    }
    if rev_parse(root, "--is-bare-repository").as_deref() != Some("false") {
        return Err("a bare repository has no checkout to open the board over".into());
    }
    let git_dir = rev_parse(root, "--absolute-git-dir");
    let common = rev_parse(root, "--git-common-dir").map(|c| {
        let p = Path::new(&c);
        let p = if p.is_absolute() { p.to_path_buf() } else { root.join(p) };
        p.canonicalize().unwrap_or(p).display().to_string()
    });
    let git_dir = git_dir.map(|d| {
        let p = Path::new(&d).to_path_buf();
        p.canonicalize().unwrap_or(p).display().to_string()
    });
    if git_dir.is_none() || git_dir != common {
        return Err("link from the repository's main checkout, not a worktree".into());
    }
    let branch = output(root, &["symbolic-ref", "--quiet", "--short", "HEAD"]);
    if branch.as_deref().is_some_and(|b| b.starts_with("msmn/")) {
        return Err("this checkout is on a ticket's branch; link from the main checkout".into());
    }
    Ok(RepoInfo { fingerprint: fingerprint(root), origin_hash: origin_hash(root) })
}

/// The fingerprint of whatever checkout `root` is, or an empty one where
/// there is no history (no git, no commit yet). For the computer that
/// shares: it never refuses its own board.
pub fn fingerprint(root: &Path) -> RepoFingerprint {
    let mut roots: Vec<String> = output(root, &["rev-list", "--max-parents=0", "HEAD"])
        .map(|text| {
            text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_owned).collect()
        })
        .unwrap_or_default();
    roots.sort();
    roots.dedup();
    RepoFingerprint { roots }
}

fn origin_hash(root: &Path) -> Option<String> {
    let url = output(root, &["remote", "get-url", "origin"])?;
    let normalized = normalize_origin(&url);
    (!normalized.is_empty())
        .then(|| mesimon_team::hex::encode(&Sha256::digest(normalized.as_bytes())))
}

/// `https://user@GitHub.com/o/r.git/` and `git@github.com:o/r` both read
/// `github.com/o/r`.
pub fn normalize_origin(url: &str) -> String {
    let mut s = url.trim();
    let schemed = match s.split_once("://") {
        Some((_, rest)) => {
            s = rest;
            true
        }
        None => false,
    };
    if let Some((user, rest)) = s.split_once('@') {
        if !user.contains('/') {
            s = rest;
        }
    }
    let s = s.trim_end_matches('/');
    let s = s.strip_suffix(".git").unwrap_or(s);
    // `host:port/path` behind a scheme, `host:path` in scp's form.
    let split = if schemed { s.split_once('/') } else { s.split_once([':', '/']) };
    let (host, path) = split.unwrap_or((s, ""));
    let host = host.split(':').next().unwrap_or(host).to_ascii_lowercase();
    if path.is_empty() {
        host
    } else {
        format!("{host}/{}", path.trim_start_matches('/'))
    }
}

fn rev_parse(root: &Path, flag: &str) -> Option<String> {
    output(root, &["rev-parse", flag])
}

fn output(root: &Path, args: &[&str]) -> Option<String> {
    let out = git(root).args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn run(dir: &Path, args: &[&str]) {
        let ok = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?}");
    }

    #[test]
    fn origins_normalize_across_transports() {
        for url in [
            "https://github.com/o/r.git",
            "https://user@GitHub.com/o/r/",
            "git@github.com:o/r",
            "ssh://git@github.com:22/o/r.git",
        ] {
            assert_eq!(normalize_origin(url), "github.com/o/r", "{url}");
        }
    }

    #[test]
    fn only_a_primary_checkout_passes_and_shares_its_roots_with_a_clone() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        run(&repo, &["init", "-q", "-b", "main"]);
        let empty = inspect_checkout(&repo).unwrap();
        assert!(empty.fingerprint.roots.is_empty(), "no commit yet");
        run(&repo, &["commit", "-q", "--allow-empty", "-m", "root"]);
        let info = inspect_checkout(&repo).unwrap();
        assert_eq!(info.fingerprint.roots.len(), 1);
        let clone = dir.path().join("clone");
        run(dir.path(), &["clone", "-q", repo.to_str().unwrap(), clone.to_str().unwrap()]);
        let cloned = inspect_checkout(&clone).unwrap();
        assert!(cloned.fingerprint.matches(&info.fingerprint));
        assert!(cloned.origin_hash.is_some());
        let other = dir.path().join("other");
        std::fs::create_dir(&other).unwrap();
        run(&other, &["init", "-q"]);
        run(&other, &["commit", "-q", "--allow-empty", "-m", "another root"]);
        assert!(!inspect_checkout(&other).unwrap().fingerprint.matches(&info.fingerprint));
        // A ticket's worktree, a ticket's branch, a symlink, no git at all.
        let wt = dir.path().join("wt");
        run(&repo, &["worktree", "add", "-q", "-b", "msmn/T-1", wt.to_str().unwrap()]);
        assert!(inspect_checkout(&wt).unwrap_err().contains("worktree"));
        run(&clone, &["checkout", "-q", "-b", "msmn/T-2"]);
        assert!(inspect_checkout(&clone).unwrap_err().contains("ticket's branch"));
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&repo, &link).unwrap();
        assert!(inspect_checkout(&link).unwrap_err().contains("symlink"));
        let plain = dir.path().join("plain");
        std::fs::create_dir(&plain).unwrap();
        assert!(inspect_checkout(&plain).is_err());
        assert!(fingerprint(&plain).roots.is_empty());
    }
}
