//! User-authored global (`~/.local/state/mesimon/CROWN.md`) and per-board
//! (`<repo>/.mesimon/CROWN.md`) crown instructions (T-1515, T-1554).
//!
//! Empty or absent by default: Mesimon never creates or alters either file on
//! its own. The sampler gates disk reads behind [`FileStamp::of_regular`]
//! (`symlink_metadata`, two `lstat`s per check) so quiet ticks and repeated
//! tool calls read nothing when untouched while ignoring symlinks and FIFOs.

use std::io::{ErrorKind, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use rustix::fs::{
    linkat, mkdirat, openat, renameat, statat, unlinkat, AtFlags, FileType, Mode, OFlags, CWD,
};

use mesimon_core::board::{note_size_error, sanitize_note, NOTE_MAX_BYTES};
use mesimon_core::command::{CrownDocMeta, CrownScope, Response};
use mesimon_core::crowndoc::disk_rev;
use mesimon_core::mcp::{self, CrownDocInput};
use mesimon_core::text::fnv1a;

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
    complete_pre_image: bool,
    empty: bool,
}

/// The editor treats a blank save as removal. Undo can also restore a
/// present empty file and must preserve its exact final newline.
enum DocumentText {
    Edit(String),
    Restore(String),
}

impl DocumentText {
    fn disk(self) -> Result<Option<String>, String> {
        let text = match &self {
            Self::Edit(s) | Self::Restore(s) => s,
        };
        if let Some(message) = note_size_error(text) {
            return Err(message);
        }
        match self {
            Self::Edit(text) => {
                let clean = sanitize_note(&text);
                Ok((!clean.trim().is_empty())
                    .then(|| mesimon_core::crowndoc::with_final_newline(&clean)))
            }
            Self::Restore(text) if sanitize_note(&text) == text => Ok(Some(text)),
            Self::Restore(_) => Err("original playbook cannot be restored verbatim".into()),
        }
    }
}

impl LoadedDoc {
    fn body(&self) -> &str {
        if self.empty {
            ""
        } else {
            self.text.strip_suffix('\n').unwrap_or(&self.text)
        }
    }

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
    proposes: bool,
    sampled: bool,
    stamps: [Option<FileStamp>; 2],
    docs: [Option<LoadedDoc>; 2],
    view_digest: String,
}

impl Default for Sampler {
    fn default() -> Self {
        let base = mcp::crown_view();
        Self {
            proposes: true,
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
/// non-empty loaded doc's full-content `rev` and `disk_bytes` so edits past the
/// 16 KiB inline cap still invalidate `crown_rules` and survive `crown.json`
/// restore. Identical to `fnv1a(crown_view().bytes())` when no non-empty user
/// docs are present.
fn digest_view(view: &str, docs: &[Option<LoadedDoc>; 2]) -> String {
    if docs.iter().flatten().all(|d| d.empty) {
        return format!("{:016x}", fnv1a(view.bytes()));
    }
    let tail = docs.iter().enumerate().flat_map(|(slot, doc)| {
        doc.as_ref().filter(|d| !d.empty).into_iter().flat_map(move |d| {
            [0xffu8, slot as u8]
                .into_iter()
                .chain(d.meta.rev.to_le_bytes())
                .chain(d.disk_bytes.to_le_bytes())
        })
    });
    format!("{:016x}", fnv1a(view.bytes().chain(tail)))
}

/// The board doc's directory, `<repo>/.mesimon`, is a real directory or not
/// there yet (T-1627): never a symlink, which would carry a read, a write or
/// an unlink of `CROWN.md` out of the repository. The global doc's directory
/// is the daemon's own and is made private by `own_private_dir`. A cheap
/// `lstat` for the sampler's gate; every read and write goes through
/// [`DocDir`], which holds the directory itself.
fn real_parent(scope: CrownScope, path: &Path) -> std::io::Result<()> {
    if scope != CrownScope::Board {
        return Ok(());
    }
    let parent = path.parent().ok_or_else(|| std::io::Error::other("missing parent directory"))?;
    match std::fs::symlink_metadata(parent) {
        Ok(md) if md.file_type().is_dir() => Ok(()),
        Ok(_) => Err(std::io::Error::other(format!(
            "{} is not a directory (a symlink is refused)",
            parent.display()
        ))),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// The directory holding a `CROWN.md`, opened once without following a
/// symlink (T-1631, A-H3): every read, staged write, publish, replace and
/// unlink names the file relative to this descriptor, so a `.mesimon`
/// swapped for a symlink after it was checked carries nothing out of the
/// repository.
struct DocDir {
    fd: OwnedFd,
    name: std::ffi::OsString,
    shown: PathBuf,
}

fn dir_flags() -> OFlags {
    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
}

fn refused_dir(parent: &Path, e: rustix::io::Errno) -> std::io::Error {
    if e == rustix::io::Errno::LOOP || e == rustix::io::Errno::NOTDIR {
        std::io::Error::other(format!(
            "{} is not a directory (a symlink is refused)",
            parent.display()
        ))
    } else {
        e.into()
    }
}

impl DocDir {
    /// `path`'s directory, made first when `create`; `None` when it is not
    /// there and `create` is off. The board's `.mesimon` is opened by name
    /// from the repository root with `O_NOFOLLOW`; the global directory is
    /// the daemon's own, made private by `own_private_dir`, and opened the
    /// same way.
    fn open(scope: CrownScope, path: &Path, create: bool) -> anyhow::Result<Option<DocDir>> {
        let parent = path.parent().ok_or_else(|| anyhow::anyhow!("missing parent directory"))?;
        let name =
            path.file_name().ok_or_else(|| anyhow::anyhow!("missing file name"))?.to_os_string();
        let opened = match scope {
            CrownScope::Global => {
                if create {
                    own_private_dir(parent)?;
                }
                openat(CWD, parent, dir_flags(), Mode::empty())
            }
            CrownScope::Board => {
                let root = parent.parent().ok_or_else(|| anyhow::anyhow!("missing repository"))?;
                let leaf =
                    parent.file_name().ok_or_else(|| anyhow::anyhow!("missing board directory"))?;
                let root_fd = match openat(
                    CWD,
                    root,
                    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
                    Mode::empty(),
                ) {
                    Ok(fd) => fd,
                    Err(e) if e == rustix::io::Errno::NOENT && !create => return Ok(None),
                    Err(e) => return Err(std::io::Error::from(e).into()),
                };
                if create {
                    match mkdirat(&root_fd, leaf, Mode::from_raw_mode(0o777)) {
                        Ok(()) => {}
                        Err(e) if e == rustix::io::Errno::EXIST => {}
                        Err(e) => return Err(std::io::Error::from(e).into()),
                    }
                }
                openat(&root_fd, leaf, dir_flags(), Mode::empty())
            }
        };
        match opened {
            Ok(fd) => Ok(Some(DocDir { fd, name, shown: path.to_path_buf() })),
            Err(e) if e == rustix::io::Errno::NOENT && !create => Ok(None),
            Err(e) => Err(refused_dir(parent, e).into()),
        }
    }

    /// The file's type and size from one `statat`, never following a
    /// symlink; `None` when absent.
    fn stat(&self) -> std::io::Result<Option<(FileType, u64)>> {
        match statat(&self.fd, &self.name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(st) => Ok(Some((FileType::from_raw_mode(st.st_mode as _), st.st_size as u64))),
            Err(e) if e == rustix::io::Errno::NOENT => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// The file's type, never following a symlink; `None` when absent.
    fn kind(&self) -> std::io::Result<Option<FileType>> {
        Ok(self.stat()?.map(|(kind, _)| kind))
    }

    /// The file opened for reading when it is a regular file, by a
    /// descriptor opened without following a symlink.
    fn open_regular(&self) -> Option<(std::fs::File, std::fs::Metadata)> {
        let fd = openat(
            &self.fd,
            &self.name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .ok()?;
        let file = std::fs::File::from(fd);
        let md = file.metadata().ok().filter(|md| md.file_type().is_file())?;
        Some((file, md))
    }

    fn unlink(&self, name: &std::ffi::OsStr) -> std::io::Result<()> {
        match unlinkat(&self.fd, name, AtFlags::empty()) {
            Ok(()) => Ok(()),
            Err(e) if e == rustix::io::Errno::NOENT => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}

fn load_one(scope: CrownScope, path: Option<PathBuf>) -> (Option<FileStamp>, Option<LoadedDoc>) {
    let Some(path) = path else {
        return (None, None);
    };
    let Some((file, fd_md)) =
        DocDir::open(scope, &path, false).ok().flatten().and_then(|dir| dir.open_regular())
    else {
        return (None, None);
    };
    let stamp = Some(FileStamp::from_metadata(&fd_md));
    let disk_bytes = fd_md.len();
    let mut bytes = Vec::new();
    if file.take(DISK_READ_MAX_BYTES).read_to_end(&mut bytes).is_err() {
        return (stamp, None);
    }
    let empty = disk_bytes == 0
        || (disk_bytes <= DISK_READ_MAX_BYTES
            && std::str::from_utf8(&bytes).is_ok_and(|s| s.trim().is_empty()));
    let raw = String::from_utf8_lossy(&bytes);
    let sanitized = sanitize_note(&raw);
    // The descriptor's own bytes (T-1557): hashed before the lossy decode,
    // which reads `EF BF BD` and an invalid `F0 9F 92` as the same U+FFFD.
    let rev = disk_rev(&bytes, disk_bytes);
    let modified_ms = fd_md.modified().ok().and_then(mesimon_core::clock::epoch_ms);
    let meta = CrownDocMeta {
        scope,
        rev,
        modified_ms,
        inline_truncated: mcp::crown_doc_truncated(&sanitized),
        read_clipped: disk_bytes > NOTE_MAX_BYTES as u64 || raw.len() > NOTE_MAX_BYTES,
    };
    let complete_pre_image =
        !meta.read_clipped && disk_bytes == bytes.len() as u64 && bytes == sanitized.as_bytes();
    (
        stamp,
        Some(LoadedDoc {
            meta,
            path: path.display().to_string(),
            text: sanitized,
            disk_bytes,
            complete_pre_image,
            empty,
        }),
    )
}

impl Sampler {
    pub fn set_proposes(&mut self, on: bool) {
        if self.proposes != on {
            self.proposes = on;
            self.view_digest = digest_view(&self.crown_view(), &self.docs);
        }
    }

    /// Re-stat both `CROWN.md` paths without following symlinks and re-read
    /// only a regular file whose stamp moved.
    pub fn refresh(&mut self, paths: &Paths) -> Refresh {
        self.refresh_inner(paths, None)
    }

    fn refresh_inner(&mut self, paths: &Paths, force: Option<CrownScope>) -> Refresh {
        // A board doc behind a symlinked `.mesimon` reads as none (T-1627).
        let board = paths.board_crown_file();
        let board = real_parent(CrownScope::Board, &board).is_ok().then_some(board);
        let targets = [(CrownScope::Global, paths.global_crown_file()), (CrownScope::Board, board)];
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

    /// Both files read afresh, whatever their stamps (T-1573): an Apply
    /// checks every kept change against disk at this moment.
    pub fn refresh_all(&mut self, paths: &Paths) -> Refresh {
        let a = self.refresh_inner(paths, Some(CrownScope::Global));
        let b = self.refresh_inner(paths, Some(CrownScope::Board));
        merge_refresh(a, b)
    }

    /// The file as last read, an empty one included (T-1573): its rev, its
    /// size on disk and its body. `None` where it is absent. A proposal's
    /// base is this file, so a blank `CROWN.md` is a file with a rev to
    /// replace, never one to create.
    pub fn raw(&self, scope: CrownScope) -> Option<(u64, u64, &str)> {
        self.docs[idx(scope)].as_ref().map(|d| (d.meta.rev, d.disk_bytes, d.text.as_str()))
    }

    pub fn check_pre_image(&self, scope: CrownScope) -> Result<(), String> {
        if self.docs[idx(scope)].as_ref().is_some_and(|d| !d.complete_pre_image) {
            return Err(format!(
                "{} cannot be fully reviewed and restored; edit it directly on disk",
                scope.rail_label()
            ));
        }
        Ok(())
    }

    pub fn has_docs(&self) -> bool {
        self.docs.iter().flatten().any(|d| !d.empty)
    }

    /// Present, non-empty `CROWN.md` files in `[Global, Board]` order.
    pub fn metas(&self) -> Vec<CrownDocMeta> {
        self.docs.iter().flatten().filter(|d| !d.empty).map(|d| d.meta.clone()).collect()
    }

    pub fn meta(&self, scope: CrownScope) -> Option<&CrownDocMeta> {
        self.docs[idx(scope)].as_ref().filter(|d| !d.empty).map(|d| &d.meta)
    }

    pub fn body(&self, scope: CrownScope) -> Option<(&CrownDocMeta, &str)> {
        self.docs[idx(scope)].as_ref().filter(|d| !d.empty).map(|d| (&d.meta, d.body()))
    }

    /// Composed `crown_view()` including any non-empty global and board
    /// `CROWN.md` content.
    pub fn crown_view(&self) -> String {
        let input = |slot: usize| {
            self.docs[slot]
                .as_ref()
                .filter(|d| !d.empty)
                .map(|d| CrownDocInput { path: &d.path, text: d.body() })
        };
        mcp::crown_view_with_sizes(
            input(0),
            input(1),
            self.docs.each_ref().map(|d| d.as_ref().map(|d| d.disk_bytes)),
            self.proposes,
        )
    }

    /// Stable FNV-1a digest of the current [`Self::crown_view`] and full doc
    /// revisions, for `crown.json` and `CrownRules`.
    pub fn view_digest(&self) -> &str {
        &self.view_digest
    }

    /// `Command::ReadCrownDoc` after refreshing against disk. Pre-existing
    /// empty/whitespace regular files (`<= NOTE_MAX_BYTES`) return their real
    /// `rev` and an empty body so `Playbook` can read and edit them normally
    /// via `WriteCrownDoc` while oversize (`> 32 KiB`) and non-regular files
    /// are refused with a clear message.
    pub fn read(&mut self, paths: &Paths, scope: CrownScope) -> (Response, Refresh) {
        if let Some(Err(e)) = paths.crown_file_for(scope).map(|p| real_parent(scope, &p)) {
            let message = format!("could not read {}: {e}", scope.rail_label());
            return (Response::Err { message }, Refresh::default());
        }
        // An explicit read opens the file afresh (T-1557): a `chmod` moves
        // none of `FileStamp`'s fields, so the stamp alone would answer with
        // bytes the daemon can no longer read. The tick keeps its stamps.
        let refresh = self.refresh_inner(paths, Some(scope));
        let response = match &self.docs[idx(scope)] {
            Some(doc) if doc.empty && doc.exceeds_editor_limit() => Response::Err {
                message: format!(
                    "{} exceeds 32 KiB; edit {} directly on disk",
                    scope.rail_label(),
                    doc.path
                ),
            },
            Some(doc) => {
                let body = doc.body().to_owned();
                let disk = (mesimon_core::crowndoc::with_final_newline(&body) != doc.text)
                    .then(|| doc.text.clone());
                Response::CrownDoc { meta: doc.meta.clone(), text: body, disk }
            }
            // `is absent` is the one answer a client may create on, so it is
            // reserved for a path that is not there (T-1557): a regular file
            // the daemon cannot open (mode 000, a read error) is refused.
            None => match paths.crown_file_for(scope).map(|p| (kind_of(scope, &p), p)) {
                None => Response::Err { message: "global state directory unavailable".into() },
                Some((Ok(None), _)) => {
                    Response::Err { message: format!("{} is absent", scope.rail_label()) }
                }
                Some((Ok(Some(kind)), p)) if kind != FileType::RegularFile => {
                    not_regular(scope, &p)
                }
                Some((Ok(_), p)) => Response::Err {
                    message: format!(
                        "could not read {}; check {}'s permissions",
                        scope.rail_label(),
                        p.display()
                    ),
                },
                Some((Err(e), _)) => {
                    Response::Err { message: format!("could not read {}: {e}", scope.rail_label()) }
                }
            },
        };
        (response, refresh)
    }

    /// `Command::CreateCrownDoc` (T-1554): atomically publish non-empty starter
    /// or initial playbook text ONLY to an absent path via `link(2)` + unlink
    /// temp, never replacing any existing file (empty or non-empty) and
    /// refusing blank input before any unlink path.
    pub fn create(
        &mut self,
        paths: &Paths,
        scope: CrownScope,
        text: String,
    ) -> (Response, Refresh) {
        self.create_inner(paths, scope, DocumentText::Edit(text))
    }

    fn create_inner(
        &mut self,
        paths: &Paths,
        scope: CrownScope,
        text: DocumentText,
    ) -> (Response, Refresh) {
        let pre = self.refresh(paths);
        let Some(path) = paths.crown_file_for(scope) else {
            return (Response::Err { message: "global state directory unavailable".into() }, pre);
        };
        if let Err(e) = real_parent(scope, &path) {
            let message = format!("could not write {}: {e}", scope.rail_label());
            return (Response::Err { message }, pre);
        }
        let disk = match text.disk() {
            Ok(Some(disk)) => disk,
            Ok(None) => return (Response::Err { message: "nothing to save".into() }, pre),
            Err(message) => return (Response::Err { message }, pre),
        };
        if self.docs[idx(scope)].is_some() {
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
        match create_file_no_replace(scope, &path, &disk) {
            Ok(written_rev) => self.written(paths, scope, written_rev, pre),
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
            Err(CreateErr::NotRegular) => (not_regular(scope, &path), pre),
            Err(CreateErr::Io(e)) => (
                Response::Err { message: format!("could not write {}: {e}", scope.rail_label()) },
                pre,
            ),
        }
    }

    /// `Command::WriteCrownDoc`: check `expected_rev` (against any loaded
    /// regular file, including an empty placeholder) and oversize guards, then
    /// write non-empty content via a unique exclusive temp file or unlink when
    /// blank.
    pub fn write(
        &mut self,
        paths: &Paths,
        scope: CrownScope,
        text: String,
        expected_rev: Option<u64>,
    ) -> (Response, Refresh) {
        self.write_inner(paths, scope, DocumentText::Edit(text), expected_rev)
    }

    /// Restore a verified pre-image, including a present zero-byte file.
    pub fn restore(
        &mut self,
        paths: &Paths,
        scope: CrownScope,
        text: String,
        expected_rev: Option<u64>,
    ) -> (Response, Refresh) {
        if expected_rev.is_some() {
            self.write_inner(paths, scope, DocumentText::Restore(text), expected_rev)
        } else {
            self.create_inner(paths, scope, DocumentText::Restore(text))
        }
    }

    fn write_inner(
        &mut self,
        paths: &Paths,
        scope: CrownScope,
        text: DocumentText,
        expected_rev: Option<u64>,
    ) -> (Response, Refresh) {
        // A revision check reads the file afresh (T-1557): an in-place edit
        // of the same length that keeps its mtime keeps the stamp, and the
        // stamp alone would compare `expected_rev` with the bytes cached
        // before it.
        let pre = match expected_rev {
            Some(_) => self.refresh_inner(paths, Some(scope)),
            None => self.refresh(paths),
        };
        let Some(path) = paths.crown_file_for(scope) else {
            return (Response::Err { message: "global state directory unavailable".into() }, pre);
        };
        if let Err(e) = real_parent(scope, &path) {
            let message = format!("could not write {}: {e}", scope.rail_label());
            return (Response::Err { message }, pre);
        }
        // One open of the directory, one `statat`: the type and the size of
        // the same entry.
        let stat = DocDir::open(scope, &path, false).ok().flatten().and_then(|d| d.stat().ok());
        if let Some(Some((kind, len))) = stat {
            if kind != FileType::RegularFile {
                return (not_regular(scope, &path), pre);
            }
            if len > NOTE_MAX_BYTES as u64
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
            let current = self.docs[idx(scope)].as_ref().map(|d| d.meta.rev);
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
        let disk = match text.disk() {
            Ok(disk) => disk,
            Err(message) => return (Response::Err { message }, pre),
        };
        let Some(disk) = disk else {
            if let Err(e) = remove_if_present(scope, &path) {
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
        };
        let written_rev = match write_file(scope, &path, &disk) {
            Ok(rev) => rev,
            Err(e) => {
                return (
                    Response::Err {
                        message: format!("could not write {}: {e}", scope.rail_label()),
                    },
                    pre,
                );
            }
        };
        self.written(paths, scope, written_rev, pre)
    }

    /// The answer to a write that put `written_rev` on disk, after rereading it.
    fn written(
        &mut self,
        paths: &Paths,
        scope: CrownScope,
        written_rev: u64,
        pre: Refresh,
    ) -> (Response, Refresh) {
        let post = self.refresh_inner(paths, Some(scope));
        let modified_ms = self.docs[idx(scope)].as_ref().and_then(|d| d.meta.modified_ms);
        let meta = Some(CrownDocMeta {
            scope,
            rev: written_rev,
            modified_ms,
            read_clipped: self.meta(scope).is_some_and(|m| m.read_clipped),
            inline_truncated: self.meta(scope).is_some_and(|m| m.inline_truncated),
        });
        (Response::CrownDocWritten { scope, deleted: false, meta }, merge_refresh(pre, post))
    }
}

/// The refusal for a `CROWN.md` that is there and is not a regular file.
fn not_regular(scope: CrownScope, path: &Path) -> Response {
    let message = format!(
        "{} is not a regular file; edit or remove {} directly on disk",
        scope.rail_label(),
        path.display()
    );
    Response::Err { message }
}

fn merge_refresh(a: Refresh, b: Refresh) -> Refresh {
    Refresh {
        snapshot_changed: a.snapshot_changed || b.snapshot_changed,
        rules_changed: a.rules_changed || b.rules_changed,
    }
}

/// The type of `scope`'s file at `path`, never following a symlink:
/// `Ok(None)` when it or its directory is absent, an error when the
/// directory is refused.
fn kind_of(scope: CrownScope, path: &Path) -> anyhow::Result<Option<FileType>> {
    match DocDir::open(scope, path, false)? {
        Some(dir) => Ok(dir.kind()?),
        None => Ok(None),
    }
}

fn remove_if_present(scope: CrownScope, path: &Path) -> anyhow::Result<()> {
    let Some(dir) = DocDir::open(scope, path, false)? else {
        return Ok(());
    };
    match dir.kind()? {
        Some(kind) if kind != FileType::RegularFile => {
            anyhow::bail!("{} is not a regular file", path.display());
        }
        Some(_) => Ok(dir.unlink(&dir.name)?),
        None => Ok(()),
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

/// Writes the supplied disk bytes to a fresh temporary file in the
/// scope's directory, in the scope's mode, synced: the directory, the
/// temporary's name and the rev it will read as. `None` when `path` exists
/// and is not a regular file.
fn stage(
    scope: CrownScope,
    path: &Path,
    text: &str,
) -> anyhow::Result<Option<(DocDir, std::ffi::OsString, u64)>> {
    let dir = DocDir::open(scope, path, true)?
        .ok_or_else(|| anyhow::anyhow!("{} could not be made", path.display()))?;
    if dir.kind()?.is_some_and(|k| k != FileType::RegularFile) {
        return Ok(None);
    }
    let written_rev = disk_rev(text.as_bytes(), text.len() as u64);
    let mode = match scope {
        CrownScope::Global => store::PRIVATE,
        CrownScope::Board => store::SHARED,
    };
    let temporary: std::ffi::OsString =
        format!(".CROWN.{}.{}.tmp", std::process::id(), ulid::Ulid::new()).into();
    let staged = (|| -> std::io::Result<()> {
        let fd = openat(
            &dir.fd,
            &temporary,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(mode as _),
        )?;
        let mut file = std::fs::File::from(fd);
        file.set_permissions(std::fs::Permissions::from_mode(mode))?;
        file.write_all(text.as_bytes())?;
        file.sync_all()
    })();
    if let Err(e) = staged {
        let _ = dir.unlink(&temporary);
        return Err(e.into());
    }
    Ok(Some((dir, temporary, written_rev)))
}

fn create_file_no_replace(scope: CrownScope, path: &Path, text: &str) -> Result<u64, CreateErr> {
    let Some((dir, temporary, written_rev)) = stage(scope, path, text)? else {
        return Err(CreateErr::NotRegular);
    };
    // Publish ONLY to an absent name: `linkat(2)` without `AT_SYMLINK_FOLLOW`
    // never follows a symlink and never replaces an existing entry (empty or
    // non-empty), both names relative to the one directory descriptor.
    let result = match linkat(&dir.fd, &temporary, &dir.fd, &dir.name, AtFlags::empty()) {
        Ok(()) => Ok(written_rev),
        Err(e) if e == rustix::io::Errno::EXIST => Err(CreateErr::AlreadyExists),
        Err(e) => Err(std::io::Error::from(e).into()),
    };
    let _ = dir.unlink(&temporary);
    result
}

fn write_file(scope: CrownScope, path: &Path, text: &str) -> anyhow::Result<u64> {
    let Some((dir, temporary, written_rev)) = stage(scope, path, text)? else {
        anyhow::bail!("{} is not a regular file", path.display());
    };
    let result = (|| -> anyhow::Result<u64> {
        if dir.kind()?.is_some_and(|k| k != FileType::RegularFile) {
            anyhow::bail!("{} is not a regular file", dir.shown.display());
        }
        renameat(&dir.fd, &temporary, &dir.fd, &dir.name).map_err(std::io::Error::from)?;
        Ok(written_rev)
    })();
    if result.is_err() {
        let _ = dir.unlink(&temporary);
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

        // Over-cap UTF-8 board file (`é` = 2 bytes) truncates cleanly at 16 KiB.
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

        // Post-cap edit of the exact same byte length still moves `view_digest`
        // and sets `rules_changed` even though the 16 KiB inline prefix is identical.
        let digest_before = s.view_digest().to_string();
        let mut same_len_tail_edit = "a".repeat(mcp::CROWN_DOC_MAX_BYTES + 128);
        std::fs::write(&board_path, &same_len_tail_edit).unwrap();
        let _ = s.refresh(&paths);
        let d1 = s.view_digest().to_string();
        assert_ne!(d1, digest_before);
        same_len_tail_edit
            .replace_range(mcp::CROWN_DOC_MAX_BYTES + 64..mcp::CROWN_DOC_MAX_BYTES + 65, "b");
        std::fs::write(&board_path, &same_len_tail_edit).unwrap();
        let tail_refresh = s.refresh(&paths);
        assert!(tail_refresh.rules_changed, "edit past inline cap must invalidate crown_rules");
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

        // 3. Existing >32 KiB file on disk loads for crown_view (capped at 16 KiB)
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
    fn create_is_atomic_no_replace_and_empty_regular_file_edits_via_rev() {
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
        // thread wins via `link(2)`, every loser gets `already exists`, and no
        // `.CROWN.create.lock` sidecar file is created.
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
        assert!(
            !global_path.parent().unwrap().join(".CROWN.create.lock").exists(),
            "no sidecar lock file may be created"
        );
        let mode = std::fs::metadata(&global_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        // 3. Pre-existing empty/whitespace regular file (`<= NOTE_MAX_BYTES`):
        // - `Sampler::create` NEVER overwrites it (`already exists`),
        // - `crown_view()`, `has_docs()`, and `metas()` stay empty,
        // - `Sampler::read` returns its real `rev` + `""`, and `Sampler::write`
        //   edits it cleanly while rejecting concurrent edits on disk.
        std::fs::write(&global_path, "   \n\t\n").unwrap();
        let mut s_empty = Sampler::default();
        let r_empty = s_empty.refresh(&paths);
        assert!(!r_empty.snapshot_changed && !r_empty.rules_changed);
        assert!(!s_empty.has_docs());
        assert!(s_empty.metas().is_empty());
        assert_eq!(s_empty.crown_view(), mcp::crown_view());

        let (c_empty, _) = s_empty.create(&paths, CrownScope::Global, "clobber".into());
        assert!(
            matches!(c_empty, Response::Err { ref message } if message.contains("already exists")),
            "CreateCrownDoc must never overwrite an existing empty file: {c_empty:?}"
        );
        assert_eq!(std::fs::read_to_string(&global_path).unwrap(), "   \n\t\n");

        let empty_rev = match s_empty.read(&paths, CrownScope::Global).0 {
            Response::CrownDoc { meta, text, .. } => {
                assert!(text.is_empty(), "empty regular file reads as empty text, got {text:?}");
                meta.rev
            }
            other => panic!("expected CrownDoc for empty regular file, got {other:?}"),
        };

        // Competing external edit to the empty file bumps `rev`, so stale write fails closed.
        std::fs::write(&global_path, "\n").unwrap();
        let (stale_empty, _) =
            s_empty.write(&paths, CrownScope::Global, "raced edit".into(), Some(empty_rev));
        assert!(
            matches!(stale_empty, Response::Err { ref message } if message.contains("changed on disk")),
            "{stale_empty:?}"
        );
        assert_eq!(std::fs::read_to_string(&global_path).unwrap(), "\n");

        let fresh_empty_rev = match s_empty.read(&paths, CrownScope::Global).0 {
            Response::CrownDoc { meta, text, .. } if text.is_empty() => meta.rev,
            other => panic!("expected fresh empty CrownDoc, got {other:?}"),
        };
        let (ok_write, r_populated) = s_empty.write(
            &paths,
            CrownScope::Global,
            "Populated rule".into(),
            Some(fresh_empty_rev),
        );
        assert!(
            matches!(ok_write, Response::CrownDocWritten { deleted: false, meta: Some(_), .. }),
            "{ok_write:?}"
        );
        assert!(r_populated.snapshot_changed && r_populated.rules_changed);
        assert!(s_empty.has_docs());
        assert_eq!(std::fs::read_to_string(&global_path).unwrap(), "Populated rule\n");

        // 4. Oversize (`> 32 KiB`) whitespace-only file stays protected from
        // `ReadCrownDoc` editing, `CreateCrownDoc`, and `WriteCrownDoc`.
        let big_ws = format!("{}\n", " ".repeat(NOTE_MAX_BYTES + 128));
        std::fs::write(&global_path, &big_ws).unwrap();
        let (r_big_ws, _) = s_empty.read(&paths, CrownScope::Global);
        assert!(
            matches!(r_big_ws, Response::Err { ref message } if message.contains("exceeds 32 KiB")),
            "{r_big_ws:?}"
        );
        let (w_big_ws, _) = s_empty.write(&paths, CrownScope::Global, "truncate".into(), None);
        assert!(
            matches!(w_big_ws, Response::Err { ref message } if message.contains("exceeds 32 KiB")),
            "{w_big_ws:?}"
        );
        assert_eq!(std::fs::read_to_string(&global_path).unwrap(), big_ws);

        // 5. Files containing non-whitespace bytes (ANSI/control escapes or
        // invalid UTF-8) are NEVER classified as `empty: true`.
        let board_path = paths.board_crown_file();
        std::fs::write(&board_path, b"\x1b[31m\x1b[0m").unwrap();
        let mut s_ansi = Sampler::default();
        s_ansi.refresh(&paths);
        assert_eq!(
            s_ansi.metas().iter().map(|m| m.scope).collect::<Vec<_>>(),
            vec![CrownScope::Board],
            "ANSI escape bytes must not be classified as empty"
        );
        std::fs::write(&board_path, [0xff, 0xfe]).unwrap();
        s_ansi.refresh(&paths);
        assert_eq!(
            s_ansi.metas().iter().map(|m| m.scope).collect::<Vec<_>>(),
            vec![CrownScope::Board],
            "invalid UTF-8 bytes must not be classified as empty"
        );

        let _ = std::fs::remove_dir_all(base);
    }

    /// `is absent` is the one read answer a client creates on (T-1557): an
    /// unreadable regular file is refused instead, and `create` never
    /// replaces it.
    #[test]
    fn an_unreadable_regular_file_is_refused_never_absent() {
        if unsafe { libc::geteuid() } == 0 {
            return; // root reads a mode-000 file
        }
        let (base, paths) = temp_paths("unreadable");
        let path = paths.global_crown_file().unwrap();
        let mut s = Sampler::default();
        match s.read(&paths, CrownScope::Global).0 {
            Response::Err { message } => assert_eq!(message, "global CROWN.md is absent"),
            other => panic!("{other:?}"),
        }
        std::fs::write(&path, "# Mine\nKeep it.\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        let mut s = Sampler::default();
        let answer = s.read(&paths, CrownScope::Global).0;
        match &answer {
            Response::Err { message } => {
                assert!(!message.ends_with("is absent"), "{message}");
                assert!(message.starts_with("could not read global CROWN.md"), "{message}");
            }
            other => panic!("unreadable file read as {other:?}"),
        }
        let (created, _) = s.create(&paths, CrownScope::Global, "clobber".into());
        assert!(matches!(created, Response::Err { .. }), "{created:?}");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# Mine\nKeep it.\n");
        let _ = std::fs::remove_dir_all(base);
    }

    /// A read carries the file as it is wherever the body plus one final
    /// newline is not it, so a setup proposal on the board is read against
    /// the daemon's own bytes (T-1836 review).
    #[test]
    fn a_read_carries_the_file_where_its_body_would_not_rebuild_it() {
        let (base, paths) = temp_paths("disk-text");
        let path = paths.global_crown_file().unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut s = Sampler::default();
        for (file, disk) in [
            ("rule\n", None),
            ("rule\n\n", Some("rule\n\n")),
            ("rule", Some("rule")),
            ("   \n", Some("   \n")),
            ("", None),
        ] {
            std::fs::write(&path, file).unwrap();
            match s.read(&paths, CrownScope::Global).0 {
                Response::CrownDoc { disk: got, .. } => {
                    assert_eq!(got.as_deref(), disk, "{file:?}")
                }
                other => panic!("{file:?}: {other:?}"),
            }
        }
        let _ = std::fs::remove_dir_all(base);
    }

    /// A file of the staged body reports `crowndoc::written_rev`; a longer
    /// one whose 32 KiB readback is the same text does not (T-1557).
    #[test]
    fn a_capped_readback_never_passes_for_the_bytes_staged() {
        let (base, paths) = temp_paths("capped-rev");
        let path = paths.global_crown_file().unwrap();
        let body = "x".repeat(NOTE_MAX_BYTES - 1);
        let want = mesimon_core::crowndoc::written_rev(&body);
        let mut s = Sampler::default();
        match s.create(&paths, CrownScope::Global, body.clone()).0 {
            Response::CrownDocWritten { meta: Some(meta), .. } => assert_eq!(meta.rev, want),
            other => panic!("{other:?}"),
        }
        match s.read(&paths, CrownScope::Global).0 {
            Response::CrownDoc { meta, text, .. } => {
                assert_eq!(meta.rev, want);
                assert_eq!(text, body);
            }
            other => panic!("{other:?}"),
        }
        // Invalid UTF-8 the lossy decode reads as U+FFFD: its revision is its
        // own bytes', never the replacement character's.
        let mut revs = Vec::new();
        for bytes in [[0xEF, 0xBF, 0xBD, b'\n'], [0xF0, 0x9F, 0x92, b'\n']] {
            std::fs::write(&path, bytes).unwrap();
            match s.read(&paths, CrownScope::Global).0 {
                Response::CrownDoc { meta, text, .. } => {
                    assert_eq!(text, "\u{FFFD}", "{bytes:02x?} reads as U+FFFD");
                    assert_eq!(meta.rev, mesimon_core::crowndoc::disk_rev(&bytes, 4));
                    revs.push(meta.rev);
                }
                other => panic!("{bytes:02x?}: {other:?}"),
            }
        }
        assert_ne!(revs[0], revs[1], "the same decoded text, two files");
        // Another's file: the same 32,767 bytes, then two newlines, not one.
        std::fs::write(&path, format!("{body}\n\n")).unwrap();
        match s.read(&paths, CrownScope::Global).0 {
            Response::CrownDoc { meta, text, .. } => {
                assert_eq!(text, body, "the capped readback is the same text");
                assert_ne!(meta.rev, want, "the revision tells them apart");
            }
            other => panic!("{other:?}"),
        }
        let _ = std::fs::remove_dir_all(base);
    }

    /// A warm read, then `chmod 000`: the stamp did not move, and the next
    /// explicit read on the same sampler is still refused (T-1557).
    #[test]
    fn an_explicit_read_after_chmod_000_on_a_warm_sampler_is_refused() {
        if unsafe { libc::geteuid() } == 0 {
            return; // root reads a mode-000 file
        }
        let (base, paths) = temp_paths("warm-chmod");
        let path = paths.global_crown_file().unwrap();
        std::fs::write(&path, "    ").unwrap();
        let mut s = Sampler::default();
        match s.read(&paths, CrownScope::Global).0 {
            Response::CrownDoc { text, .. } => assert!(text.is_empty()),
            other => panic!("{other:?}"),
        }
        let before = FileStamp::of_regular(&path);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        assert_eq!(before, FileStamp::of_regular(&path), "chmod moves no stamp field");
        s.refresh(&paths); // the tick: stamps only
        let answer = s.read(&paths, CrownScope::Global).0;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        match answer {
            Response::Err { message } => {
                assert!(message.starts_with("could not read global CROWN.md"), "{message}")
            }
            other => panic!("a warm sampler answered a mode-000 file with {other:?}"),
        }
        let _ = std::fs::remove_dir_all(base);
    }

    /// An in-place edit that keeps the length and the mtime keeps the
    /// stamp; a save on the revision read before it still refuses, and the
    /// bytes written in between survive (T-1557).
    #[test]
    fn a_revision_check_rereads_a_file_whose_stamp_did_not_move() {
        let (base, paths) = temp_paths("same-stamp");
        let path = paths.global_crown_file().unwrap();
        std::fs::write(&path, "    ").unwrap();
        let mut s = Sampler::default();
        let rev = match s.read(&paths, CrownScope::Global).0 {
            Response::CrownDoc { meta, text, .. } => {
                assert!(text.is_empty());
                meta.rev
            }
            other => panic!("{other:?}"),
        };
        let before = std::fs::metadata(&path).unwrap();
        {
            let mut f = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
            f.write_all(b"real").unwrap();
            f.set_modified(before.modified().unwrap()).unwrap();
        }
        let after = std::fs::metadata(&path).unwrap();
        assert_eq!(FileStamp::from_metadata(&before), FileStamp::from_metadata(&after));
        let (answer, _) = s.write(&paths, CrownScope::Global, "# Starter".into(), Some(rev));
        assert!(
            matches!(&answer, Response::Err { message } if message.contains("changed on disk")),
            "{answer:?}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "real");
        let _ = std::fs::remove_dir_all(base);
    }

    /// ASTRA-H (T-1627): a `.mesimon` that is a symlink carries no read, no
    /// write and no unlink of the board's `CROWN.md` out of the repository.
    #[test]
    fn a_symlinked_board_directory_is_refused_for_every_operation() {
        let (base, paths) = temp_paths("symdir");
        let outside = base.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let victim = outside.join("CROWN.md");
        std::fs::write(&victim, "not the board's\n").unwrap();
        std::fs::remove_dir_all(&paths.board_dir).unwrap();
        std::os::unix::fs::symlink(&outside, &paths.board_dir).unwrap();
        let mut s = Sampler::default();
        s.refresh(&paths);
        assert!(s.meta(CrownScope::Board).is_none(), "nothing read through the link");
        assert!(matches!(s.read(&paths, CrownScope::Board).0, Response::Err { .. }));
        let (w, _) = s.write(&paths, CrownScope::Board, "clobber".into(), None);
        assert!(matches!(w, Response::Err { .. }), "{w:?}");
        let (d, _) = s.write(&paths, CrownScope::Board, String::new(), None);
        assert!(matches!(d, Response::Err { .. }), "{d:?}");
        std::fs::remove_file(&victim).unwrap();
        let (c, _) = s.create(&paths, CrownScope::Board, "planted".into());
        assert!(matches!(c, Response::Err { .. }), "{c:?}");
        assert!(!victim.exists(), "nothing created through the link");
        std::fs::write(&victim, "not the board's\n").unwrap();
        let (d, _) = s.write(&paths, CrownScope::Board, String::new(), None);
        assert!(matches!(d, Response::Err { .. }));
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "not the board's\n");
        let _ = std::fs::remove_dir_all(base);
    }

    /// A-H3 (T-1631): `.mesimon` swapped for a symlink after the directory
    /// was opened carries no read, publish, replace or unlink outside it:
    /// every name resolves against the descriptor held.
    #[test]
    fn a_board_directory_swapped_after_it_was_opened_carries_nothing_out() {
        let (base, paths) = temp_paths("swap");
        let file = paths.board_crown_file();
        std::fs::write(&file, "inside\n").unwrap();
        let outside = base.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("CROWN.md"), "outside\n").unwrap();
        let dir = DocDir::open(CrownScope::Board, &file, false).unwrap().unwrap();
        let moved = base.join("repo/.mesimon-moved");
        std::fs::rename(&paths.board_dir, &moved).unwrap();
        std::os::unix::fs::symlink(&outside, &paths.board_dir).unwrap();
        let (mut held, _) = dir.open_regular().expect("the held directory's file");
        let mut text = String::new();
        held.read_to_string(&mut text).unwrap();
        assert_eq!(text, "inside\n", "read through the held directory");
        let tmp = std::ffi::OsString::from(".t");
        let fd = openat(
            &dir.fd,
            &tmp,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL,
            Mode::from_raw_mode(0o644),
        )
        .unwrap();
        std::fs::File::from(fd).write_all(b"replaced\n").unwrap();
        renameat(&dir.fd, &tmp, &dir.fd, &dir.name).unwrap();
        assert_eq!(std::fs::read_to_string(moved.join("CROWN.md")).unwrap(), "replaced\n");
        dir.unlink(&dir.name).unwrap();
        assert!(!moved.join("CROWN.md").exists());
        assert_eq!(std::fs::read_to_string(outside.join("CROWN.md")).unwrap(), "outside\n");
        // A fresh open refuses the link outright.
        assert!(DocDir::open(CrownScope::Board, &file, false).is_err());
        assert!(DocDir::open(CrownScope::Board, &file, true).is_err());
        let _ = std::fs::remove_dir_all(base);
    }

    /// Review of T-1631: one `statat` on the held directory gives the
    /// entry's type and size together.
    #[test]
    fn one_stat_gives_the_type_and_the_size() {
        let (base, paths) = temp_paths("stat");
        let file = paths.board_crown_file();
        let dir = DocDir::open(CrownScope::Board, &file, false).unwrap().unwrap();
        assert_eq!(dir.stat().unwrap(), None, "absent");
        std::fs::write(&file, "twelve bytes").unwrap();
        assert_eq!(dir.stat().unwrap(), Some((FileType::RegularFile, 12)));
        std::fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(base.join("elsewhere"), &file).unwrap();
        assert_eq!(dir.stat().unwrap().map(|(k, _)| k), Some(FileType::Symlink), "not followed");
        let _ = std::fs::remove_dir_all(base);
    }
}
