//! User-authored global (`~/.local/state/mesimon/CROWN.md`) and per-board
//! (`<repo>/.mesimon/CROWN.md`) crown instructions (T-1515, T-1554).
//!
//! Empty or absent by default: Mesimon never creates or alters either file on
//! its own. The sampler gates disk reads behind [`FileStamp::of_regular`]
//! (`symlink_metadata`, two `lstat`s per check) so quiet ticks and repeated
//! tool calls read nothing when untouched while ignoring symlinks and FIFOs.

use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use mesimon_core::board::{note_size_error, sanitize_note, NOTE_MAX_BYTES};
use mesimon_core::command::{CrownDocMeta, CrownScope, Response};
use mesimon_core::mcp::{self, CrownDocInput};
use mesimon_core::text::{fnv1a, scrub_lines};

use crate::paths::{own_private_dir, FileStamp, Paths};
use crate::store;

/// Safety ceiling when reading an externally authored `CROWN.md` off disk so an
/// accidentally huge file cannot blow up daemon memory while still reporting
/// real byte sizes past `NOTE_MAX_BYTES` (`32 KiB`).
const DISK_READ_MAX_BYTES: u64 = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
struct LoadedDoc {
    meta: CrownDocMeta,
    path: String,
    text: String,
    disk_bytes: u64,
}

impl LoadedDoc {
    fn exceeds_editor_limit(&self) -> bool {
        self.disk_bytes > NOTE_MAX_BYTES as u64 || self.text.len() > NOTE_MAX_BYTES
    }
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
            view_digest: digest_view(&base, &[None, None]),
        }
    }
}

fn idx(scope: CrownScope) -> usize {
    match scope {
        CrownScope::Global => 0,
        CrownScope::Board => 1,
    }
}

/// Stable FNV-1a digest of the composed [`mcp::crown_view_with`] PLUS each
/// loaded doc's full-content `rev` and `disk_bytes` so edits past the 4 KiB
/// inline cap still invalidate `crown_rules` and survive `crown.json` restore.
/// Identical to `fnv1a(crown_view().bytes())` when no user docs are present.
fn digest_view(view: &str, docs: &[Option<LoadedDoc>; 2]) -> String {
    if docs.iter().all(Option::is_none) {
        return format!("{:016x}", fnv1a(view.bytes()));
    }
    let tail = docs.iter().enumerate().flat_map(|(slot, doc)| {
        doc.as_ref().into_iter().flat_map(move |d| {
            [0xffu8, slot as u8]
                .into_iter()
                .chain(d.meta.rev.to_le_bytes())
                .chain(d.disk_bytes.to_le_bytes())
        })
    });
    format!("{:016x}", fnv1a(view.bytes().chain(tail)))
}

fn is_effectively_empty(raw: &str) -> bool {
    scrub_lines(raw).trim().is_empty() || sanitize_note(raw).trim().is_empty()
}

fn load_one(scope: CrownScope, path: Option<PathBuf>) -> (Option<FileStamp>, Option<LoadedDoc>) {
    let Some(path) = path else {
        return (None, None);
    };
    let Ok(link_md) = std::fs::symlink_metadata(&path) else {
        return (None, None);
    };
    if !link_md.file_type().is_file() {
        return (None, None);
    }
    let Ok(file) = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)
    else {
        return (None, None);
    };
    let Ok(fd_md) = file.metadata() else {
        return (None, None);
    };
    if !fd_md.file_type().is_file() {
        return (None, None);
    }
    let stamp = Some(FileStamp::from_metadata(&fd_md));
    let disk_bytes = fd_md.len();
    let mut bytes = Vec::new();
    if file.take(DISK_READ_MAX_BYTES).read_to_end(&mut bytes).is_err() {
        return (stamp, None);
    }
    let raw = String::from_utf8_lossy(&bytes);
    if is_effectively_empty(&raw) {
        return (stamp, None);
    }
    let text = sanitize_note(&raw);
    let text = text.strip_suffix('\n').unwrap_or(&text).to_string();
    if text.trim().is_empty() {
        return (stamp, None);
    }
    let rev = fnv1a(raw.bytes().chain(disk_bytes.to_le_bytes())).max(1);
    let modified_ms = fd_md.modified().ok().and_then(mesimon_core::clock::epoch_ms);
    let meta = CrownDocMeta { scope, rev, modified_ms };
    (stamp, Some(LoadedDoc { meta, path: path.display().to_string(), text, disk_bytes }))
}

impl Sampler {
    /// Re-stat both `CROWN.md` paths without following symlinks and re-read
    /// only a regular file whose stamp moved.
    pub fn refresh(&mut self, paths: &Paths) -> Refresh {
        self.refresh_inner(paths, None)
    }

    fn refresh_inner(&mut self, paths: &Paths, force: Option<CrownScope>) -> Refresh {
        let targets = [
            (CrownScope::Global, paths.global_crown_file()),
            (CrownScope::Board, Some(paths.board_crown_file())),
        ];
        let next_stamps = [
            targets[0].1.as_deref().and_then(FileStamp::of_regular),
            targets[1].1.as_deref().and_then(FileStamp::of_regular),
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
        let next_digest = digest_view(&next_view, &self.docs);
        let rules_changed = next_digest != self.view_digest;
        self.view_digest = next_digest;
        let snapshot_changed = self.metas() != prev_metas;
        Refresh { snapshot_changed, rules_changed }
    }

    pub fn has_docs(&self) -> bool {
        self.docs.iter().any(Option::is_some)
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

    /// Stable FNV-1a digest of the current [`Self::crown_view`] and full doc
    /// revisions, for `crown.json` and `CrownRules`.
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

    /// `Command::CreateCrownDoc` (T-1554): atomically publish non-empty starter
    /// or initial playbook text without replacing an existing non-empty file,
    /// refusing blank input before any unlink path while cleanly populating a
    /// pre-existing empty/whitespace regular placeholder on disk.
    pub fn create(
        &mut self,
        paths: &Paths,
        scope: CrownScope,
        text: String,
    ) -> (Response, Refresh) {
        let pre = self.refresh(paths);
        let Some(path) = paths.crown_file_for(scope) else {
            return (
                Response::Err { message: "global state directory unavailable".into() },
                pre,
            );
        };
        if let Some(message) = note_size_error(&text) {
            return (Response::Err { message }, pre);
        }
        let sanitized = sanitize_note(&text);
        if sanitized.trim().is_empty() {
            return (Response::Err { message: "nothing to save".into() }, pre);
        }
        if self.meta(scope).is_some() {
            return (
                Response::Err {
                    message: format!(
                        "{} already exists on disk; reopen before saving",
                        scope.rail_label()
                    ),
                },
                pre,
            );
        }
        match create_file_no_replace(scope, &path, &sanitized) {
            Ok(()) => {
                let post = self.refresh_inner(paths, Some(scope));
                let meta = self.meta(scope).cloned();
                (
                    Response::CrownDocWritten { scope, deleted: false, meta },
                    merge_refresh(pre, post),
                )
            }
            Err(CreateErr::AlreadyExists) => {
                let post = self.refresh_inner(paths, Some(scope));
                (
                    Response::Err {
                        message: format!(
                            "{} already exists on disk; reopen before saving",
                            scope.rail_label()
                        ),
                    },
                    merge_refresh(pre, post),
                )
            }
            Err(CreateErr::NotRegular) => (
                Response::Err {
                    message: format!(
                        "{} is not a regular file; edit or remove {} directly on disk",
                        scope.rail_label(),
                        path.display()
                    ),
                },
                pre,
            ),
            Err(CreateErr::Io(e)) => (
                Response::Err {
                    message: format!("could not write {}: {e}", scope.rail_label()),
                },
                pre,
            ),
        }
    }

    /// `Command::WriteCrownDoc`: check `expected_rev` and oversize guards, then
    /// write non-empty content via a unique exclusive temp file or unlink when
    /// blank.
    pub fn write(
        &mut self,
        paths: &Paths,
        scope: CrownScope,
        text: String,
        expected_rev: Option<u64>,
    ) -> (Response, Refresh) {
        let pre = self.refresh(paths);
        let Some(path) = paths.crown_file_for(scope) else {
            return (
                Response::Err { message: "global state directory unavailable".into() },
                pre,
            );
        };
        if let Ok(md) = std::fs::symlink_metadata(&path) {
            if !md.file_type().is_file() {
                return (
                    Response::Err {
                        message: format!(
                            "{} is not a regular file; edit or remove {} directly on disk",
                            scope.rail_label(),
                            path.display()
                        ),
                    },
                    pre,
                );
            }
            if md.len() > NOTE_MAX_BYTES as u64
                || self.docs[idx(scope)].as_ref().is_some_and(LoadedDoc::exceeds_editor_limit)
            {
                return (
                    Response::Err {
                        message: format!(
                            "{} exceeds 32 KiB; edit {} directly on disk",
                            scope.rail_label(),
                            path.display()
                        ),
                    },
                    pre,
                );
            }
        }
        if let Some(want) = expected_rev {
            let current = self.meta(scope).map(|m| m.rev);
            if current != Some(want) {
                return (
                    Response::Err {
                        message: format!(
                            "{} changed on disk; reopen before saving",
                            scope.rail_label()
                        ),
                    },
                    pre,
                );
            }
        }
        if let Some(message) = note_size_error(&text) {
            return (Response::Err { message }, pre);
        }
        let sanitized = sanitize_note(&text);
        if sanitized.trim().is_empty() {
            if let Err(e) = remove_if_present(&path) {
                return (
                    Response::Err {
                        message: format!("could not delete {}: {e}", scope.rail_label()),
                    },
                    pre,
                );
            }
            let post = self.refresh_inner(paths, Some(scope));
            return (
                Response::CrownDocWritten { scope, deleted: true, meta: None },
                merge_refresh(pre, post),
            );
        }
        if let Err(e) = write_file(scope, &path, &sanitized) {
            return (
                Response::Err { message: format!("could not write {}: {e}", scope.rail_label()) },
                pre,
            );
        }
        let post = self.refresh_inner(paths, Some(scope));
        let meta = self.meta(scope).cloned();
        (Response::CrownDocWritten { scope, deleted: false, meta }, merge_refresh(pre, post))
    }
}

fn merge_refresh(a: Refresh, b: Refresh) -> Refresh {
    Refresh {
        snapshot_changed: a.snapshot_changed || b.snapshot_changed,
        rules_changed: a.rules_changed || b.rules_changed,
    }
}

fn remove_if_present(path: &Path) -> anyhow::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(md) if !md.file_type().is_file() => {
            anyhow::bail!("{} is not a regular file", path.display());
        }
        Ok(_) => match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        },
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

enum CreateErr {
    AlreadyExists,
    NotRegular,
    Io(anyhow::Error),
}

impl From<std::io::Error> for CreateErr {
    fn from(e: std::io::Error) -> Self {
        CreateErr::Io(e.into())
    }
}

impl From<anyhow::Error> for CreateErr {
    fn from(e: anyhow::Error) -> Self {
        CreateErr::Io(e)
    }
}

struct FlockGuard(std::fs::File);

impl FlockGuard {
    fn acquire(lock_path: &Path) -> std::io::Result<Self> {
        let f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(store::PRIVATE)
            .custom_flags(libc::O_NOFOLLOW)
            .open(lock_path)?;
        let rc = unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) };
        if rc != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Self(f))
    }
}

impl Drop for FlockGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = libc::flock(self.0.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

fn existing_is_empty_regular(path: &Path) -> Result<bool, CreateErr> {
    let md = match std::fs::symlink_metadata(path) {
        Ok(md) => md,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    if !md.file_type().is_file() {
        return Err(CreateErr::NotRegular);
    }
    if md.len() > NOTE_MAX_BYTES as u64 {
        return Ok(false);
    }
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(CreateErr::NotRegular),
    };
    let fd_md = file.metadata()?;
    if !fd_md.file_type().is_file() {
        return Err(CreateErr::NotRegular);
    }
    if fd_md.len() > NOTE_MAX_BYTES as u64 {
        return Ok(false);
    }
    let mut bytes = Vec::new();
    file.take(NOTE_MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    let raw = String::from_utf8_lossy(&bytes);
    Ok(is_effectively_empty(&raw))
}

fn create_file_no_replace(scope: CrownScope, path: &Path, text: &str) -> Result<(), CreateErr> {
    let parent = path.parent().ok_or_else(|| anyhow::anyhow!("missing parent directory"))?;
    match scope {
        CrownScope::Global => own_private_dir(parent)?,
        CrownScope::Board => std::fs::create_dir_all(parent)?,
    }
    if let Ok(md) = std::fs::symlink_metadata(path) {
        if !md.file_type().is_file() {
            return Err(CreateErr::NotRegular);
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
    let temporary = parent.join(format!(".CROWN.{}.{}.tmp", std::process::id(), ulid::Ulid::new()));
    let result = (|| -> Result<(), CreateErr> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&temporary)?;
        file.set_permissions(std::fs::Permissions::from_mode(mode))?;
        file.write_all(disk.as_bytes())?;
        file.sync_all()?;
        drop(file);

        // Fast atomic no-replace path: `link(2)` never follows a symlink at
        // `path` and never overwrites an existing entry (`EEXIST`).
        match std::fs::hard_link(&temporary, path) {
            Ok(()) => {
                let _ = std::fs::remove_file(&temporary);
                return Ok(());
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }

        // Target exists on disk: serialize under an advisory lock so only a
        // pre-existing empty/whitespace regular placeholder is replaced, and
        // concurrent creators still elect exactly one winner.
        let lock_path = parent.join(".CROWN.create.lock");
        let _guard = FlockGuard::acquire(&lock_path)?;
        match std::fs::hard_link(&temporary, path) {
            Ok(()) => {
                let _ = std::fs::remove_file(&temporary);
                return Ok(());
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
        if existing_is_empty_regular(path)? {
            std::fs::rename(&temporary, path)?;
            return Ok(());
        }
        Err(CreateErr::AlreadyExists)
    })();
    let _ = std::fs::remove_file(&temporary);
    result
}

fn write_file(scope: CrownScope, path: &Path, text: &str) -> anyhow::Result<()> {
    let parent = path.parent().ok_or_else(|| anyhow::anyhow!("missing parent directory"))?;
    match scope {
        CrownScope::Global => own_private_dir(parent)?,
        CrownScope::Board => std::fs::create_dir_all(parent)?,
    }
    if let Ok(md) = std::fs::symlink_metadata(path) {
        if !md.file_type().is_file() {
            anyhow::bail!("{} is not a regular file", path.display());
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
    let temporary = parent.join(format!(".CROWN.{}.{}.tmp", std::process::id(), ulid::Ulid::new()));
    let result = (|| -> anyhow::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&temporary)?;
        file.set_permissions(std::fs::Permissions::from_mode(mode))?;
        file.write_all(disk.as_bytes())?;
        file.sync_all()?;
        if let Ok(md) = std::fs::symlink_metadata(path) {
            if !md.file_type().is_file() {
                anyhow::bail!("{} is not a regular file", path.display());
            }
        }
        std::fs::rename(&temporary, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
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

        // Post-4KiB edit of the exact same byte length still moves `view_digest`
        // and sets `rules_changed` even though the 4 KiB inline prefix is identical.
        let digest_before = s.view_digest().to_string();
        let mut same_len_tail_edit = "a".repeat(mcp::CROWN_DOC_MAX_BYTES + 128);
        std::fs::write(&board_path, &same_len_tail_edit).unwrap();
        let _ = s.refresh(&paths);
        let d1 = s.view_digest().to_string();
        assert_ne!(d1, digest_before);
        same_len_tail_edit.replace_range(
            mcp::CROWN_DOC_MAX_BYTES + 64..mcp::CROWN_DOC_MAX_BYTES + 65,
            "b",
        );
        std::fs::write(&board_path, &same_len_tail_edit).unwrap();
        let tail_refresh = s.refresh(&paths);
        assert!(tail_refresh.rules_changed, "edit past 4 KiB cap must invalidate crown_rules");
        assert_ne!(s.view_digest(), d1);

        // Write and delete through the sampler with `expected_rev` enforcement.
        let cur_rev = s.meta(CrownScope::Global).unwrap().rev;
        let (exists_resp, _) = s.create(&paths, CrownScope::Global, "Starter".into());
        assert!(
            matches!(exists_resp, Response::Err { ref message } if message.contains("already exists")),
            "{exists_resp:?}"
        );
        let (stale_resp, _) =
            s.write(&paths, CrownScope::Global, "Stale edit".into(), Some(cur_rev.wrapping_add(1)));
        assert!(
            matches!(stale_resp, Response::Err { ref message } if message.contains("changed on disk")),
            "{stale_resp:?}"
        );

        let (resp, r3) =
            s.write(&paths, CrownScope::Global, "Updated global".into(), Some(cur_rev));
        let new_rev = match resp {
            Response::CrownDocWritten { deleted: false, meta: Some(m), .. } => m.rev,
            other => panic!("expected CrownDocWritten, got {other:?}"),
        };
        assert!(r3.rules_changed);
        let (read, _) = s.read(&paths, CrownScope::Global);
        assert!(matches!(read, Response::CrownDoc { text, .. } if text == "Updated global"));

        // Stale delete is also refused.
        let (stale_del, _) = s.write(&paths, CrownScope::Global, "  \n".into(), Some(cur_rev));
        assert!(matches!(stale_del, Response::Err { .. }), "{stale_del:?}");
        assert!(global_path.exists());

        let (del, r4) = s.write(&paths, CrownScope::Global, "  \n".into(), Some(new_rev));
        assert!(matches!(del, Response::CrownDocWritten { deleted: true, meta: None, .. }));
        assert!(r4.snapshot_changed && r4.rules_changed);
        assert!(!global_path.exists());
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn symlinks_fifos_and_oversize_files_are_refused_safely() {
        let (base, paths) = temp_paths("safety");
        let mut s = Sampler::default();
        let global_path = paths.global_crown_file().unwrap();
        let board_path = paths.board_crown_file();

        // 1. Symlink at CROWN.md is ignored by refresh/read and refused on create/write/delete.
        let secret = base.join("secret.txt");
        std::fs::write(&secret, "do not read or clobber me\n").unwrap();
        std::os::unix::fs::symlink(&secret, &board_path).unwrap();
        let r = s.refresh(&paths);
        assert!(!r.snapshot_changed && !r.rules_changed);
        assert!(s.metas().is_empty(), "symlink must not be loaded");
        assert!(matches!(s.read(&paths, CrownScope::Board).0, Response::Err { .. }));
        let (c_sym, _) = s.create(&paths, CrownScope::Board, "attempt".into());
        assert!(
            matches!(c_sym, Response::Err { ref message } if message.contains("not a regular file")),
            "{c_sym:?}"
        );
        let (w_sym, _) = s.write(&paths, CrownScope::Board, "attempt".into(), None);
        assert!(
            matches!(w_sym, Response::Err { ref message } if message.contains("not a regular file")),
            "{w_sym:?}"
        );
        let (d_sym, _) = s.write(&paths, CrownScope::Board, String::new(), None);
        assert!(matches!(d_sym, Response::Err { .. }), "{d_sym:?}");
        assert_eq!(std::fs::read_to_string(&secret).unwrap(), "do not read or clobber me\n");
        std::fs::remove_file(&board_path).unwrap();

        // 2. Named FIFO at CROWN.md never blocks refresh/read and is refused on create/write.
        let c_fifo = std::ffi::CString::new(board_path.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);
        let r_fifo = s.refresh(&paths);
        assert!(
            !r_fifo.snapshot_changed && s.metas().is_empty(),
            "FIFO must be ignored without blocking"
        );
        let (c_fifo_resp, _) = s.create(&paths, CrownScope::Board, "attempt".into());
        assert!(matches!(c_fifo_resp, Response::Err { .. }), "{c_fifo_resp:?}");
        let (w_fifo, _) = s.write(&paths, CrownScope::Board, "attempt".into(), None);
        assert!(matches!(w_fifo, Response::Err { .. }), "{w_fifo:?}");
        std::fs::remove_file(&board_path).unwrap();

        // 3. Existing >32 KiB file on disk loads for crown_view (capped at 4 KiB)
        // but refuses WriteCrownDoc so an editor can never truncate it on save.
        let big = format!("Header\n{}", "x".repeat(NOTE_MAX_BYTES + 1024));
        std::fs::write(&global_path, &big).unwrap();
        s.refresh(&paths);
        let rev = s.meta(CrownScope::Global).expect("loaded").rev;
        let (over_write, _) = s.write(&paths, CrownScope::Global, "truncated".into(), Some(rev));
        assert!(
            matches!(over_write, Response::Err { ref message } if message.contains("exceeds 32 KiB")),
            "{over_write:?}"
        );
        assert_eq!(std::fs::read_to_string(&global_path).unwrap(), big);
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn create_is_atomic_no_replace_refuses_blank_and_adopts_empty_placeholder() {
        let (base, paths) = temp_paths("atomic-create");
        let global_path = paths.global_crown_file().unwrap();

        // 1. Blank create is refused upfront and never unlinks an existing file.
        std::fs::write(&global_path, "keep me\n").unwrap();
        let mut s = Sampler::default();
        let (blank_resp, _) = s.create(&paths, CrownScope::Global, "   \n\t ".into());
        assert!(
            matches!(blank_resp, Response::Err { ref message } if message == "nothing to save"),
            "{blank_resp:?}"
        );
        assert_eq!(std::fs::read_to_string(&global_path).unwrap(), "keep me\n");
        std::fs::remove_file(&global_path).unwrap();

        // 2. Concurrent `Sampler::create` race on an absent file: exactly one
        // thread wins via `link(2)` and every loser gets `already exists`.
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
        let mut handles = Vec::new();
        for i in 0..8 {
            let p = paths.clone();
            let b = std::sync::Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                let mut local = Sampler::default();
                local.refresh(&p); // all 8 observe absence before racing
                b.wait();
                local.create(&p, CrownScope::Global, format!("winner-{i}")).0
            }));
        }
        let mut winners = Vec::new();
        let mut refused = 0usize;
        for (i, h) in handles.into_iter().enumerate() {
            match h.join().unwrap() {
                Response::CrownDocWritten { deleted: false, meta: Some(_), .. } => winners.push(i),
                Response::Err { message } if message.contains("already exists") => refused += 1,
                other => panic!("unexpected create race result: {other:?}"),
            }
        }
        assert_eq!(winners.len(), 1, "expected exactly 1 atomic winner, got {winners:?}");
        assert_eq!(refused, 7);
        assert_eq!(
            std::fs::read_to_string(&global_path).unwrap(),
            format!("winner-{}\n", winners[0])
        );
        let mode = std::fs::metadata(&global_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        // 3. Pre-existing empty/whitespace regular file on disk never deadlocks
        // `Sampler::create` — and concurrent creators over an empty placeholder
        // still elect a single winner.
        std::fs::write(&global_path, "   \n\t\n").unwrap();
        let barrier2 = std::sync::Arc::new(std::sync::Barrier::new(4));
        let mut handles2 = Vec::new();
        for i in 0..4 {
            let p = paths.clone();
            let b = std::sync::Arc::clone(&barrier2);
            handles2.push(std::thread::spawn(move || {
                let mut local = Sampler::default();
                local.refresh(&p);
                b.wait();
                local.create(&p, CrownScope::Global, format!("adopted-{i}")).0
            }));
        }
        let mut winners2 = Vec::new();
        let mut refused2 = 0usize;
        for (i, h) in handles2.into_iter().enumerate() {
            match h.join().unwrap() {
                Response::CrownDocWritten { deleted: false, meta: Some(_), .. } => winners2.push(i),
                Response::Err { message } if message.contains("already exists") => refused2 += 1,
                other => panic!("unexpected placeholder race result: {other:?}"),
            }
        }
        assert_eq!(winners2.len(), 1, "expected 1 winner over empty placeholder: {winners2:?}");
        assert_eq!(refused2, 3);
        assert_eq!(
            std::fs::read_to_string(&global_path).unwrap(),
            format!("adopted-{}\n", winners2[0])
        );

        let _ = std::fs::remove_dir_all(base);
    }
}
