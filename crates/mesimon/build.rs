//! Build identity: the short git sha and build date that `mesimon --version`
//! and the doctor header print (16 §8.1 shows `v0.4.1 (a1b2c3d, 2026-08-20)`).
//! A bug report that names an exact commit is worth the 20 ms this costs.

use std::{collections::HashSet, path::Path, process::Command};

fn main() {
    watch_head();

    let sha = git(&["rev-parse", "--short", "HEAD"]).unwrap_or_else(|| "unknown".into());
    // +dirty samples the worktree when the stamp runs, so later edits can go
    // unmarked until HEAD or the branch ref moves.
    let dirty = git(&["status", "--porcelain"]).is_some_and(|s| !s.trim().is_empty());
    let sha = if dirty { format!("{sha}+dirty") } else { sha };
    let date = Command::new("date")
        .args(["-u", "+%Y-%m-%d"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "unknown".into());

    println!("cargo:rustc-env=MESIMON_GIT_SHA={sha}");
    println!("cargo:rustc-env=MESIMON_BUILD_DATE={date}");
}

fn watch_head() {
    // Keep the checkout watches even if Git cannot answer. A linked checkout
    // points to its private directory, whose commondir locates the shared refs.
    for local in [".git", "../../.git"].map(Path::new) {
        let mut dir = local.to_owned();
        let pointer = std::fs::read_to_string(local).unwrap_or_default();
        if let Some(path) = pointer.trim_end().strip_prefix("gitdir: ") {
            watch(local);
            dir = local.with_file_name(path);
        }
        let common = std::fs::read_to_string(dir.join("commondir")).unwrap_or_default();
        let shared = dir.join(common.trim_end());
        watch(&dir.join("HEAD"));
        watch(&shared.join("refs/heads"));
        watch(&dir.join("reftable/tables.list"));
        watch(&shared.join("reftable/tables.list"));
    }
    // A reftable update replaces the manifest in the private or shared store.
    if git(&["rev-parse", "--show-ref-format"]).as_deref() == Some("reftable") {
        if let Some(dirs) = git(&["rev-parse", "--git-dir", "--git-common-dir"]) {
            for dir in dirs.lines() {
                watch(&Path::new(dir).join("reftable/tables.list"));
            }
        }
        return;
    }
    // Any link in HEAD's chain can move independently of its destination.
    let mut name = String::from("HEAD");
    let mut seen = HashSet::new();
    while seen.insert(name.clone()) {
        let Some(path) = git(&["rev-parse", "--git-path", &name]) else { return };
        if !Path::new(&path).is_file() {
            break;
        }
        println!("cargo:rerun-if-changed={path}");
        let Some(next) = git(&["symbolic-ref", "--no-recurse", "-q", &name]) else { return };
        name = next;
    }
    // A packed branch gets a loose ref on the next commit. Watching a
    // missing file would make Cargo run the script on every build.
    if let Some(paths) = git(&["rev-parse", "--git-path", "packed-refs", "--git-path", "refs"]) {
        for path in paths.lines() {
            watch(Path::new(path));
        }
    }
}

fn watch(path: &Path) {
    if path.exists() {
        println!("cargo:rerun-if-changed={}", path.display());
    }
}

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}
