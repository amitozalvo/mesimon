//! User-authored global (`~/.local/state/mesimon/CROWN.md`) and per-board
//! (`<repo>/.mesimon/CROWN.md`) crown instructions (T-1515).
//!
//! Empty or absent by default: Mesimon never creates or alters either file on
//! its own. The sampler gates disk reads behind [`FileStamp`] (two `stat`s per
//! check) so quiet ticks and repeated tool calls read nothing when untouched.

use std::io::Read;
use std::path::{Path, PathBuf};

use mesimon_core::board::{note_size_error, sanitize_note};
use mesimon_core::command::{CrownDocMeta, CrownScope, Response};
use mesimon_core::mcp::{self, CrownDocInput};
use mesimon_core::text::{fnv1a, scrub_lines};

use crate::paths::{own_private_dir, FileStamp, Paths};
use crate::store;

/// Safety ceiling when reading an externally authored `CROWN.md` off disk so an
/// accidentally huge file cannot blow up daemon memory while still reporting
/// real byte sizes past `CROWN_DOC_MAX_BYTES` (`4 KiB`).
const DISK_READ_MAX_BYTES: u64 = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
struct LoadedDoc {
    meta: CrownDocMeta,
    path: String,
    text: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Refresh {
    pub snapshot_changed: bool,
    pub rules_changed: bool,
}

#[derive(Debug, Clone)]
pub struct Sampler {
    sampled: bool,
    stamps: [Option<FileStamp>; 2],
    docs: [Option<LoadedDoc>; 2],
    view_digest: String,
}

impl Default for Sampler {
    fn default() -> Self {
        let base = mcp::crown_view();
        Self {
            sampled: false,
            stamps: [None, None],
            docs: [None, None],
            view_digest: digest(&base),
        }
    }
}

fn idx(scope: CrownScope) -> usize {
    match scope {
        CrownScope::Global => 0,
        CrownScope::Board => 1,
    }
}

fn digest(text: &str) -> String {
    format!("{:016x}", fnv1a(text.bytes()))
}

fn load_one(scope: CrownScope, path: Option<PathBuf>) -> (Option<FileStamp>, Option<LoadedDoc>) {
    let Some(path) = path else {
        return (None, None);
    };
    let Ok(md) = std::fs::metadata(&path) else {
        return (None, None);
    };
    if !md.is_file() {
        return (None, None);
    };
    let stamp = FileStamp::of(&path);
    let Ok(file) = std::fs::File::open(&path) else {
        return (stamp, None);
    };
    let mut bytes = Vec::new();
    if file.take(DISK_READ_MAX_BYTES).read_to_end(&mut bytes).is_err() {
        return (stamp, None);
    }
    let raw = String::from_utf8_lossy(&bytes);
    if scrub_lines(&raw).trim().is_empty() {
        return (stamp, None);
    }
    let text = sanitize_note(&raw);
    let text = text.strip_suffix('\n').unwrap_or(&text).to_string();
    if text.trim().is_empty() {
        return (stamp, None);
    }
    let rev = fnv1a(raw.bytes()).max(1);
    let modified_ms = md.modified().ok().and_then(mesimon_core::clock::epoch_ms);
    let meta = CrownDocMeta { scope, rev, modified_ms };
    (stamp, Some(LoadedDoc { meta, path: path.display().to_string(), text }))
}

impl Sampler {
    /// Re-stat both `CROWN.md` paths and re-read only a file whose stamp moved.
    pub fn refresh(&mut self, paths: &Paths) -> Refresh {
        self.refresh_inner(paths, None)
    }

    fn refresh_inner(&mut self, paths: &Paths, force: Option<CrownScope>) -> Refresh {
        let targets = [
            (CrownScope::Global, paths.global_crown_file()),
            (CrownScope::Board, Some(paths.board_crown_file())),
        ];
        let next_stamps = [
            targets[0].1.as_deref().and_then(|p| std::fs::metadata(p).ok()?.is_file().then(|| FileStamp::of(p))?),
            targets[1].1.as_deref().and_then(|p| std::fs::metadata(p).ok()?.is_file().then(|| FileStamp::of(p))?),
        ];
        if self.sampled && force.is_none() && next_stamps == self.stamps {
            return Refresh::default();
        }
        let was_sampled = self.sampled;
        let prev_metas = self.metas();
        for (scope, path) in targets {
            let slot = idx(scope);
            if !was_sampled || force == Some(scope) || next_stamps[slot] != self.stamps[slot] {
                let (stamp, doc) = load_one(scope, path);
                self.stamps[slot] = stamp;
                self.docs[slot] = doc;
            }
        }
        self.sampled = true;
        let next_view = self.crown_view();
        let next_digest = digest(&next_view);
        let rules_changed = next_digest != self.view_digest;
        self.view_digest = next_digest;
        let snapshot_changed = self.metas() != prev_metas;
        Refresh { snapshot_changed, rules_changed }
    }

    /// Present, non-empty `CROWN.md` files in `[Global, Board]` order.
    pub fn metas(&self) -> Vec<CrownDocMeta> {
        self.docs.iter().filter_map(|d| d.as_ref().map(|d| d.meta.clone())).collect()
    }

    pub fn meta(&self, scope: CrownScope) -> Option<&CrownDocMeta> {
        self.docs[idx(scope)].as_ref().map(|d| &d.meta)
    }

    pub fn body(&self, scope: CrownScope) -> Option<(&CrownDocMeta, &str)> {
        self.docs[idx(scope)].as_ref().map(|d| (&d.meta, d.text.as_str()))
    }

    /// Composed `crown_view()` including any non-empty global and board
    /// `CROWN.md` content.
    pub fn crown_view(&self) -> String {
        let input = |slot: usize| {
            self.docs[slot].as_ref().map(|d| CrownDocInput { path: &d.path, text: &d.text })
        };
        mcp::crown_view_with(input(0), input(1))
    }

    /// Stable FNV-1a digest of the current [`Self::crown_view`], for `crown.json`
    /// and `CrownRules`.
    pub fn view_digest(&self) -> &str {
        &self.view_digest
    }

    /// `Command::ReadCrownDoc` after refreshing against disk.
    pub fn read(&mut self, paths: &Paths, scope: CrownScope) -> (Response, Refresh) {
        let refresh = self.refresh(paths);
        let response = match &self.docs[idx(scope)] {
            Some(doc) => Response::CrownDoc { meta: doc.meta.clone(), text: doc.text.clone() },
            None => Response::Err { message: format!("{} is absent", scope.rail_label()) },
        };
        (response, refresh)
    }

    /// `Command::WriteCrownDoc`: write non-empty content atomically, or unlink
    /// when blank.
    pub fn write(
        &mut self,
        paths: &Paths,
        scope: CrownScope,
        text: String,
    ) -> (Response, Refresh) {
        if let Some(message) = note_size_error(&text) {
            return (Response::Err { message }, Refresh::default());
        }
        let Some(path) = paths.crown_file_for(scope) else {
            return (
                Response::Err { message: "global state directory unavailable".into() },
                Refresh::default(),
            );
        };
        let sanitized = sanitize_note(&text);
        if sanitized.trim().is_empty() {
            if let Err(e) = remove_if_present(&path) {
                return (
                    Response::Err {
                        message: format!("could not delete {}: {e}", scope.rail_label()),
                    },
                    Refresh::default(),
                );
            }
            let refresh = self.refresh_inner(paths, Some(scope));
            return (
                Response::CrownDocWritten { scope, deleted: true, meta: None },
                refresh,
            );
        }
        if let Err(e) = write_file(scope, &path, &sanitized) {
            return (
                Response::Err { message: format!("could not write {}: {e}", scope.rail_label()) },
                Refresh::default(),
            );
        }
        let refresh = self.refresh_inner(paths, Some(scope));
        let meta = self.meta(scope).cloned();
        (Response::CrownDocWritten { scope, deleted: false, meta }, refresh)
    }
}

fn remove_if_present(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn write_file(scope: CrownScope, path: &Path, text: &str) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        match scope {
            CrownScope::Global => own_private_dir(parent)?,
            CrownScope::Board => std::fs::create_dir_all(parent)?,
        }
    }
    let mut disk = text.to_string();
    if !disk.ends_with('\n') {
        disk.push('\n');
    }
    let mode = match scope {
        CrownScope::Global => store::PRIVATE,
        CrownScope::Board => store::SHARED,
    };
    store::write_atomic(path, &disk, mode)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_paths(name: &str) -> (PathBuf, Paths) {
        let base =
            std::env::temp_dir().join(format!("msmn-crowndocs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let repo = base.join("repo");
        let state_root = base.join("state");
        std::fs::create_dir_all(repo.join(".mesimon")).unwrap();
        std::fs::create_dir_all(&state_root).unwrap();
        let mut paths = Paths::for_repo(&repo).unwrap();
        paths.state_dir = state_root.join(&paths.proj16);
        std::fs::create_dir_all(&paths.state_dir).unwrap();
        (base, paths)
    }

    #[test]
    fn absent_and_whitespace_files_add_zero_bytes() {
        let (base, paths) = temp_paths("absent");
        let mut s = Sampler::default();
        let r = s.refresh(&paths);
        assert!(!r.snapshot_changed);
        assert!(!r.rules_changed);
        assert!(s.metas().is_empty());
        assert_eq!(s.crown_view(), mcp::crown_view());

        std::fs::write(paths.global_crown_file().unwrap(), "   \n\t  \n").unwrap();
        std::fs::write(paths.board_crown_file(), "\n").unwrap();
        let r = s.refresh(&paths);
        assert!(!r.snapshot_changed);
        assert!(!r.rules_changed);
        assert!(s.metas().is_empty());
        assert_eq!(s.crown_view(), mcp::crown_view());
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn global_then_board_order_cap_and_live_refresh() {
        let (base, paths) = temp_paths("both");
        let mut s = Sampler::default();
        s.refresh(&paths);

        let global_path = paths.global_crown_file().unwrap();
        let board_path = paths.board_crown_file();
        std::fs::write(&global_path, "Global rule one\n").unwrap();
        let r1 = s.refresh(&paths);
        assert!(r1.snapshot_changed);
        assert!(r1.rules_changed);
        assert_eq!(s.metas().len(), 1);
        assert_eq!(s.metas()[0].scope, CrownScope::Global);

        // Over-cap UTF-8 board file (`é` = 2 bytes) truncates cleanly at 4 KiB.
        let long = "é".repeat(mcp::CROWN_DOC_MAX_BYTES);
        std::fs::write(&board_path, &long).unwrap();
        let r2 = s.refresh(&paths);
        assert!(r2.snapshot_changed);
        assert!(r2.rules_changed);
        assert_eq!(
            s.metas().iter().map(|m| m.scope).collect::<Vec<_>>(),
            vec![CrownScope::Global, CrownScope::Board]
        );
        let view = s.crown_view();
        let g_at = view.find("Global crown instructions").expect("global");
        let b_at = view.find("Board crown instructions").expect("board");
        assert!(g_at < b_at, "global precedes board: {view}");
        assert!(view.contains(&board_path.display().to_string()));
        assert!(view.contains("read ") && view.contains("for the rest"));

        // Unchanged files do not trigger a delta.
        assert_eq!(s.refresh(&paths), Refresh::default());

        // Write and delete through the sampler.
        let (resp, r3) = s.write(&paths, CrownScope::Global, "Updated global".into());
        assert!(matches!(resp, Response::CrownDocWritten { deleted: false, meta: Some(_), .. }));
        assert!(r3.rules_changed);
        let (read, _) = s.read(&paths, CrownScope::Global);
        assert!(matches!(read, Response::CrownDoc { text, .. } if text == "Updated global"));

        let (del, r4) = s.write(&paths, CrownScope::Global, "  \n".into());
        assert!(matches!(del, Response::CrownDocWritten { deleted: true, meta: None, .. }));
        assert!(r4.snapshot_changed && r4.rules_changed);
        assert!(!global_path.exists());
        let _ = std::fs::remove_dir_all(base);
    }
}
