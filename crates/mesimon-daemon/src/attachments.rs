//! Bounded, connection-owned uploads and ticket-local immutable files.
use std::collections::HashMap;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use crate::{store, Paths};
use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use mesimon_core::attachment::{
    Attachment, FileType, FileUpload, Kind, CHUNK_BYTES, DRAFT_MAX_BYTES, MAX_BYTES, MAX_PIXELS,
};
use ulid::Ulid;

/// Who may add to an upload and commit it: the desk's connection, gone with
/// its socket, or a paired browser's grant (T-629), which outlives the
/// browser's reconnects and is let go by the ten-minute idle rule or a revoke.
#[derive(Clone)]
pub(crate) enum Owner {
    Stream(Weak<Mutex<UnixStream>>),
    Grant(String),
}

impl Owner {
    pub fn stream(stream: &Arc<Mutex<UnixStream>>) -> Self {
        Self::Stream(Arc::downgrade(stream))
    }

    fn alive(&self) -> bool {
        match self {
            Self::Stream(s) => s.strong_count() > 0,
            Self::Grant(_) => true,
        }
    }

    fn is(&self, other: &Owner) -> bool {
        match (self, other) {
            (Self::Stream(a), Self::Stream(b)) => a.ptr_eq(b),
            (Self::Grant(a), Self::Grant(b)) => a == b,
            _ => false,
        }
    }
}

/// One grant's share of the staging (T-629): half of it, eight uploads. A
/// phone sends a note's pictures and then commits them with the note, and a
/// page that reads `picture_jpeg_v1` keeps each under an eighth of this, so
/// eight always fit (T-2145); the share keeps one paired browser from
/// filling the staging the desk saves through, since a grant's uploads
/// outlive its connection.
const GRANT_MAX_BYTES: usize = DRAFT_MAX_BYTES / 2;
const GRANT_MAX_UPLOADS: usize = 8;
/// The most uploads staged at once, everyone's together.
const MAX_UPLOADS: usize = 128;

/// How long another open page's uploads stand untouched before room is made
/// over them (T-2145): a page the phone closed can look connected for a
/// while, and one still sending a picture touches its batch every piece.
const QUIET: Duration = Duration::from_secs(30);

struct Upload {
    file: Option<FileUpload>,
    held: bool,
    owner: Owner,
    /// The phone connection its last piece came over; none at the desk.
    peer: Option<String>,
    bytes: Vec<u8>,
    meta: Option<Attachment>,
    touched: Instant,
}

#[derive(Default)]
pub(crate) struct Uploads(HashMap<Ulid, Upload>);

impl Uploads {
    pub fn prune(&mut self) {
        self.0.retain(|_, u| {
            u.held || (u.owner.alive() && u.touched.elapsed() < Duration::from_secs(600))
        });
    }

    /// An interrupted phone draft starts again from byte zero. Reclaim its previous
    /// allowance before taking the first new piece, even if its last ack was lost.
    pub fn restart_file(&mut self, owner: &Owner, previous: Ulid, file: &FileUpload) -> Result<()> {
        if let Some(old) = self.0.get(&previous) {
            anyhow::ensure!(
                old.owner.is(owner) && old.file.as_ref() == Some(file) && !old.held,
                "previous upload does not belong to this draft"
            );
            self.0.remove(&previous);
        }
        Ok(())
    }

    /// Whether `more` bytes, a new upload's when `new`, pass the whole
    /// staging's bounds, and whether they pass `owner`'s own share.
    fn over(&self, owner: &Owner, more: usize, new: bool) -> (bool, bool) {
        let past = |mine: &dyn Fn(&Upload) -> bool, bytes: usize, count: usize| {
            let held = || self.0.values().filter(|u| mine(u));
            held().map(|u| u.bytes.len()).sum::<usize>() + more > bytes
                || (new && held().count() >= count)
        };
        let share = matches!(owner, Owner::Grant(_))
            && past(&|u| u.owner.is(owner), GRANT_MAX_BYTES, GRANT_MAX_UPLOADS);
        (past(&|_| true, DRAFT_MAX_BYTES, MAX_UPLOADS), share)
    }

    /// Room for a phone's next piece, over uploads nobody will finish or
    /// send (T-2145), the longest untouched first. A page never carries an
    /// upload on past its connection, so what came over one that is gone
    /// (`open` says which are not), or over another gone `QUIET`, is a try
    /// that failed and must not count against the next. This connection's
    /// own are the page's to discard.
    pub fn make_room(
        &mut self,
        owner: &Owner,
        peer: &str,
        open: impl Fn(&str) -> bool,
        more: usize,
        new: bool,
    ) {
        self.prune();
        let mut touched: HashMap<String, Instant> = HashMap::new();
        for u in self.0.values() {
            if let Some(p) = &u.peer {
                let last = touched.entry(p.clone()).or_insert(u.touched);
                *last = (*last).max(u.touched);
            }
        }
        let left = |p: &String| p != peer && (!open(p) || touched[p].elapsed() >= QUIET);
        loop {
            let (all, share) = self.over(owner, more, new);
            if !all && !share {
                return;
            }
            let oldest = self
                .0
                .iter()
                .filter(|(_, u)| !u.held && u.peer.as_ref().is_some_and(left))
                .filter(|(_, u)| !share || u.owner.is(owner))
                .min_by_key(|(_, u)| u.touched)
                .map(|(id, _)| *id);
            let Some(id) = oldest else { return };
            self.0.remove(&id);
        }
    }

    /// The phone connection an upload's piece came over.
    pub fn came_over(&mut self, id: Ulid, peer: &str) {
        if let Some(u) = self.0.get_mut(&id) {
            u.peer = Some(peer.to_owned());
        }
    }

    pub fn chunk(
        &mut self,
        owner: &Owner,
        file: Option<FileUpload>,
        id: Option<Ulid>,
        offset: usize,
        data: &str,
        complete: bool,
    ) -> Result<Ulid> {
        self.prune();
        if let Some(f) = &file {
            anyhow::ensure!(
                mesimon_core::attachment::valid_basename(&f.name),
                "invalid attachment filename"
            );
        }
        anyhow::ensure!(data.len() <= CHUNK_BYTES.div_ceil(3) * 4, "attachment chunk too large");
        let bytes = STANDARD.decode(data).context("invalid attachment base64")?;
        anyhow::ensure!(
            (!bytes.is_empty() || (file.is_some() && id.is_none() && complete && offset == 0))
                && bytes.len() <= CHUNK_BYTES,
            "invalid attachment chunk size"
        );
        anyhow::ensure!(
            self.0.values().map(|u| u.bytes.len()).sum::<usize>() + bytes.len() <= DRAFT_MAX_BYTES,
            "attachment staging is full; retry after other uploads finish"
        );
        // Said after a phone's "Picture not sent: ", for a prompt, a note
        // and a new ticket alike.
        if let Owner::Grant(_) = owner {
            let mine = || self.0.values().filter(|u| u.owner.is(owner));
            anyhow::ensure!(
                mine().map(|u| u.bytes.len()).sum::<usize>() + bytes.len() <= GRANT_MAX_BYTES,
                "pictures and files can total {} MiB at once. Take some out and try again",
                GRANT_MAX_BYTES / (1024 * 1024)
            );
            anyhow::ensure!(
                id.is_some() || mine().count() < GRANT_MAX_UPLOADS,
                "at most {GRANT_MAX_UPLOADS} pictures and files can go at once. Take some out and \
                 try again"
            );
        }
        let id = match id {
            Some(id) => id,
            None => {
                anyhow::ensure!(offset == 0, "first attachment chunk must start at zero");
                anyhow::ensure!(self.0.len() < MAX_UPLOADS, "too many pending attachments");
                let id = Ulid::new();
                self.0.insert(
                    id,
                    Upload {
                        file: file.clone(),
                        held: false,
                        owner: owner.clone(),
                        peer: None,
                        bytes: Vec::new(),
                        meta: None,
                        touched: Instant::now(),
                    },
                );
                id
            }
        };
        let u = self.0.get_mut(&id).context("attachment upload expired; retry the save")?;
        anyhow::ensure!(u.owner.is(owner), "attachment upload belongs to another connection");
        anyhow::ensure!(
            u.meta.is_none() && offset == u.bytes.len(),
            "attachment upload offset mismatch"
        );
        anyhow::ensure!(offset + bytes.len() <= MAX_BYTES, "attachment exceeds 10 MiB");
        anyhow::ensure!(u.file == file, "attachment target or name changed");
        u.bytes.extend(bytes);
        u.touched = Instant::now();
        if complete {
            let metadata = match &u.file {
                Some(f) => Ok(Attachment {
                    id,
                    kind: Kind::File {
                        name: f.name.clone(),
                        mime_type: FileType::detect(&u.bytes),
                    },
                    bytes: u.bytes.len(),
                    width: 0,
                    height: 0,
                }),
                None => validate(id, &u.bytes),
            };
            match metadata {
                Ok(meta) => u.meta = Some(meta),
                Err(e) => {
                    self.0.remove(&id);
                    return Err(e);
                }
            }
        }
        Ok(id)
    }

    pub fn prepare(
        &self,
        owner: &Owner,
        prompt_ticket: Option<Ulid>,
        ids: &[Ulid],
        text: &str,
    ) -> Result<Vec<(Attachment, Vec<u8>)>> {
        let refs = mesimon_core::attachment::references(text);
        let mut result = Vec::new();
        for id in ids {
            anyhow::ensure!(refs.contains(id), "the words do not name that picture");
            anyhow::ensure!(
                !result.iter().any(|(m, _): &(Attachment, Vec<u8>)| m.id == *id),
                "duplicate attachment handle"
            );
            let u = self.0.get(id).context("attachment upload expired; retry the save")?;
            anyhow::ensure!(u.owner.is(owner), "attachment upload belongs to another connection");
            anyhow::ensure!(
                u.file.as_ref().is_none_or(|f| Some(f.ticket) == prompt_ticket),
                "file belongs to a different ticket or prompt"
            );
            anyhow::ensure!(
                u.file.is_none() || !mesimon_core::road::is_shell(text),
                "file attachments require an agent prompt"
            );
            anyhow::ensure!(!u.held, "attachment upload is pending delivery");
            result.push((
                u.meta.clone().context("attachment upload is incomplete")?,
                u.bytes.clone(),
            ));
        }
        Ok(result)
    }

    pub fn discard(&mut self, owner: &Owner, ids: &[Ulid]) {
        for id in ids {
            if self.0.get(id).is_some_and(|u| u.owner.is(owner)) {
                self.0.remove(id);
            }
        }
    }

    /// Those of `ids` a phone may let go (T-2145): not one a delivery holds.
    pub fn give_up(&mut self, owner: &Owner, ids: &[Ulid]) {
        let free: Vec<Ulid> =
            ids.iter().copied().filter(|id| self.0.get(id).is_some_and(|u| !u.held)).collect();
        self.discard(owner, &free);
    }

    /// Every upload `owner` holds: a revoked grant's.
    pub fn discard_all(&mut self, owner: &Owner) {
        self.0.retain(|_, u| !u.owner.is(owner));
    }

    /// A delivery still under way has these: nothing lets them go but its
    /// end, `committed` or `release`.
    pub fn hold(&mut self, ids: &[Ulid]) {
        for id in ids {
            if let Some(upload) = self.0.get_mut(id) {
                upload.held = true;
            }
        }
    }

    /// The delivery that held these failed for good. The desk sends the same
    /// uploads again, with its ten minutes from now; a phone's Try again
    /// uploads afresh, so its own leave its share (T-2145).
    pub fn release(&mut self, ids: &[Ulid]) {
        for id in ids {
            match self.0.get_mut(id) {
                Some(u) if matches!(u.owner, Owner::Stream(_)) => {
                    u.held = false;
                    u.touched = Instant::now();
                }
                _ => {
                    self.0.remove(id);
                }
            }
        }
    }

    pub fn committed(&mut self, ids: &[Ulid]) {
        for id in ids {
            self.0.remove(id);
        }
    }
}

pub fn validate(id: Ulid, bytes: &[u8]) -> Result<Attachment> {
    anyhow::ensure!(bytes.len() <= MAX_BYTES, "picture exceeds 10 MiB");
    let (kind, format) = match FileType::detect(bytes) {
        FileType::Png => (Kind::Png, image::ImageFormat::Png),
        FileType::Jpeg => (Kind::Jpeg, image::ImageFormat::Jpeg),
        _ => bail!("picture is neither a PNG nor a JPEG"),
    };
    let dimensions =
        image::ImageReader::with_format(Cursor::new(bytes), format).into_dimensions()?;
    let (width, height) = dimensions;
    anyhow::ensure!(
        width > 0 && height > 0 && u64::from(width) * u64::from(height) <= MAX_PIXELS,
        "picture exceeds 25 megapixels"
    );
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_PIXELS * 8);
    reader.limits(limits);
    reader.decode().context("invalid picture")?;
    Ok(Attachment { id, kind, width, height, bytes: bytes.len() })
}

pub fn directory(paths: &Paths, key: &str) -> PathBuf {
    paths.board_dir.join("board/tickets").join(key).join("attachments")
}

fn regular(path: &Path) -> Result<()> {
    anyhow::ensure!(
        std::fs::symlink_metadata(path)?.file_type().is_file(),
        "attachment is not a regular file"
    );
    Ok(())
}

fn bounded(path: &Path, limit: usize) -> Result<Vec<u8>> {
    regular(path)?;
    let mut bytes = Vec::new();
    std::fs::File::open(path)?.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    anyhow::ensure!(bytes.len() <= limit, "attachment file too large");
    Ok(bytes)
}

fn check_dir(dir: &Path) -> Result<()> {
    anyhow::ensure!(
        std::fs::symlink_metadata(dir)?.file_type().is_dir(),
        "attachment directory is not a directory"
    );
    anyhow::ensure!(
        std::fs::symlink_metadata(dir.parent().context("missing ticket directory")?)?
            .file_type()
            .is_dir(),
        "ticket directory is not a directory"
    );
    Ok(())
}

pub fn payload_path(dir: &Path, meta: &Attachment) -> PathBuf {
    dir.join(meta.file_name())
}

pub fn save(paths: &Paths, key: &str, meta: &Attachment, bytes: &[u8]) -> Result<()> {
    let dir = directory(paths, key);
    std::fs::create_dir_all(&dir)?;
    check_dir(&dir)?;
    let mode = match meta.kind {
        Kind::Png | Kind::Jpeg => 0o644,
        Kind::File { .. } => 0o600,
    };
    store::write_atomic_bytes(&payload_path(&dir, meta), bytes, mode)?;
    store::write_atomic(&dir.join(format!("{}.json", meta.id)), &serde_json::to_string(meta)?, mode)
}

/// Commit a prepared upload batch, keeping the exact records for rollback if delivery fails.
pub(crate) fn save_uploads(
    paths: &Paths,
    key: &str,
    uploads: Vec<(Attachment, Vec<u8>)>,
) -> Result<Vec<Attachment>> {
    let mut records = Vec::new();
    for (meta, bytes) in uploads {
        let result = save(paths, key, &meta, &bytes);
        records.push(meta);
        if let Err(e) = result {
            discard_files(paths, key, &records)
                .context(format!("save failed ({e:#}); rollback failed"))?;
            return Err(e);
        }
    }
    Ok(records)
}

/// Only newly minted records from this owned batch may be rolled back.
pub(crate) fn discard_files(paths: &Paths, key: &str, records: &[Attachment]) -> Result<()> {
    let dir = directory(paths, key);
    if !dir.exists() {
        return Ok(());
    }
    check_dir(&dir)?;
    for meta in records {
        let payload = payload_path(&dir, meta);
        for path in [payload.clone(), payload.with_extension("tmp"), payload.with_extension("json")]
        {
            match std::fs::remove_file(path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
    Ok(())
}

fn metadata(paths: &Paths, key: &str, id: Ulid) -> Result<(Attachment, PathBuf)> {
    let dir = directory(paths, key);
    check_dir(&dir).context("image unavailable on this machine")?;
    let meta: Attachment = serde_json::from_slice(
        &bounded(&dir.join(format!("{id}.json")), 4096)
            .context("image unavailable on this machine")?,
    )?;
    anyhow::ensure!(meta.id == id, "attachment metadata mismatch");
    let path = payload_path(&dir, &meta);
    Ok((meta, path))
}

pub fn read(paths: &Paths, key: &str, id: Ulid) -> Result<(Attachment, Vec<u8>)> {
    let (meta, path) = metadata(paths, key, id)?;
    let bytes = bounded(&path, MAX_BYTES)?;
    anyhow::ensure!(meta.bytes == bytes.len(), "attachment size mismatch");
    Ok((meta, bytes))
}

pub(crate) fn read_for_agent(
    paths: &Paths,
    key: &str,
    id: Ulid,
    offset: Option<usize>,
    limit: Option<usize>,
) -> Result<mesimon_core::command::Response> {
    use mesimon_core::{
        attachment::{FilePart, READ_BYTES},
        command::Response,
    };
    use std::os::unix::fs::OpenOptionsExt;
    let (meta, path) = metadata(paths, key, id)?;
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)?;
    let stat = file.metadata()?;
    anyhow::ensure!(
        stat.is_file() && meta.bytes <= MAX_BYTES && stat.len() == meta.bytes as u64,
        "invalid attachment payload"
    );
    let Kind::File { name, mime_type } = meta.kind.clone() else {
        anyhow::ensure!(offset.is_none() && limit.is_none(), "ranges apply to file attachments");
        let mut bytes = Vec::new();
        file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
        anyhow::ensure!(bytes.len() == meta.bytes, "attachment size mismatch");
        return Ok(Response::Attachment { meta, data: STANDARD.encode(bytes) });
    };
    anyhow::ensure!(mesimon_core::attachment::valid_basename(&name), "invalid attachment name");
    let part = if offset.is_some() || limit.is_some() {
        let start = offset.unwrap_or(0);
        let limit = limit.unwrap_or(READ_BYTES);
        anyhow::ensure!((1..=READ_BYTES).contains(&limit), "limit must be 1 to {READ_BYTES} bytes");
        anyhow::ensure!(start <= meta.bytes, "offset exceeds file size");
        file.seek(SeekFrom::Start(start as u64))?;
        let mut bytes = vec![0; limit.min(meta.bytes - start)];
        file.read_exact(&mut bytes)?;
        let (encoding, data) = match std::str::from_utf8(&bytes) {
            Ok(s) if mesimon_core::text::scrub_lines(s) == s => ("utf8", s.to_owned()),
            _ => ("base64", STANDARD.encode(&bytes)),
        };
        Some(FilePart {
            offset: start,
            next_offset: start + bytes.len(),
            encoding: encoding.into(),
            data,
        })
    } else {
        None
    };
    Ok(Response::FileAttachment { name, mime_type, bytes: meta.bytes, path, part })
}

pub fn collect(paths: &Paths, key: &str) -> Result<Vec<(Attachment, Vec<u8>)>> {
    let dir = directory(paths, key);
    if !dir.exists() {
        return Ok(Vec::new());
    }
    check_dir(&dir)?;
    let mut images = Vec::new();
    for entry in std::fs::read_dir(&dir)? {
        let path = entry?.path();
        if path.extension().is_some_and(|s| s == "json") {
            let Some(id) = path.file_stem().and_then(|s| s.to_str()).and_then(|s| s.parse().ok())
            else {
                bail!("invalid attachment filename")
            };
            images.push(read(paths, key, id)?);
        }
    }
    Ok(images)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png() -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(2, 3, image::Rgba([1, 2, 3, 255]))
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }

    fn jpeg() -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        image::RgbImage::from_pixel(4, 5, image::Rgb([90, 120, 60]))
            .write_to(&mut bytes, image::ImageFormat::Jpeg)
            .unwrap();
        bytes.into_inner()
    }

    fn stream() -> Arc<Mutex<UnixStream>> {
        let (a, _b) = UnixStream::pair().unwrap();
        Arc::new(Mutex::new(a))
    }

    #[test]
    fn upload_is_ordered_owned_and_validated_before_it_can_be_saved() {
        let mut uploads = Uploads::default();
        let stream = stream();
        let owner = Owner::stream(&stream);
        let bytes = png();
        let id =
            uploads.chunk(&owner, None, None, 0, &STANDARD.encode(&bytes[..12]), false).unwrap();
        let text = format!("[Image #1]({})", mesimon_core::attachment::target(id));
        assert!(uploads.prepare(&owner, None, &[id], &text).is_err());
        assert!(uploads.chunk(&owner, None, Some(id), 0, "AA==", false).is_err());
        let other_stream = self::stream();
        let other = Owner::stream(&other_stream);
        assert!(uploads.chunk(&other, None, Some(id), 12, "AA==", false).is_err());
        uploads.discard(&other, &[id]);
        assert!(uploads.0.contains_key(&id));
        uploads.chunk(&owner, None, Some(id), 12, &STANDARD.encode(&bytes[12..]), true).unwrap();
        let images = uploads.prepare(&owner, None, &[id], &text).unwrap();
        assert_eq!((images[0].0.width, images[0].0.height), (2, 3));
        assert!(uploads.prepare(&other, None, &[id], &text).is_err());
        assert!(uploads.prepare(&owner, None, &[id], "no reference").is_err());
        assert!(uploads.prepare(&owner, None, &[id, id], &text).is_err());
        uploads.committed(&[id]);
        assert!(uploads.0.is_empty());
    }

    #[test]
    fn regular_files_are_bound_to_the_prompt_ticket_and_grant() {
        let mut uploads = Uploads::default();
        let phone = Owner::Grant("phone".into());
        let other = Owner::Grant("other".into());
        let ticket = Ulid::new();
        let file = Some(FileUpload { ticket, name: "sales.csv".into() });
        let id = uploads.chunk(&phone, file.clone(), None, 0, "/w==", false).unwrap();
        assert!(uploads.chunk(&other, file.clone(), Some(id), 1, "AA==", true).is_err());
        assert!(uploads.chunk(&phone, file.clone(), Some(id), 0, "AA==", true).is_err());
        let switched = Some(FileUpload { ticket: Ulid::new(), name: "sales.csv".into() });
        assert!(uploads.chunk(&phone, switched, Some(id), 1, "AA==", true).is_err());
        uploads.chunk(&phone, file.clone(), Some(id), 1, "AA==", true).unwrap();
        let empty = uploads.chunk(&phone, file, None, 0, "", true).unwrap();
        let words = format!(
            "[sales.csv](mesimon-attachment:{id}) [sales.csv #2](mesimon-attachment:{empty})"
        );
        assert!(uploads.prepare(&phone, None, &[id], &words).is_err());
        assert!(uploads.prepare(&phone, Some(Ulid::new()), &[id], &words).is_err());
        let result = uploads.prepare(&phone, Some(ticket), &[id, empty], &words).unwrap();
        assert_eq!(result[0].1, [255, 0]);
        assert!(result[1].1.is_empty());
        let same = FileUpload { ticket, name: "sales.csv".into() };
        assert!(uploads.restart_file(&other, id, &same).is_err());
        uploads.restart_file(&phone, id, &same).unwrap();
        assert!(uploads.prepare(&phone, Some(ticket), &[id], &words).is_err());
        uploads.discard_all(&phone);
        assert!(uploads.prepare(&phone, Some(ticket), &[id], &words).is_err());
        for name in ["..", "../foo", "two/parts", "two\\parts", "line\nfeed"] {
            assert!(uploads
                .chunk(&phone, Some(FileUpload { ticket, name: name.into() }), None, 0, "", true)
                .is_err());
        }
    }

    #[test]
    fn files_accept_exactly_ten_mib_and_expired_handles_cannot_resume() {
        let ticket = Ulid::new();
        let file = FileUpload { ticket, name: "data".into() };
        let phone = Owner::Grant("a".into());
        let mut staged = Uploads::default();
        let chunk = STANDARD.encode(vec![255; CHUNK_BYTES]);
        let mut id = None;
        for offset in (0..MAX_BYTES).step_by(CHUNK_BYTES) {
            id = Some(staged.chunk(&phone, Some(file.clone()), id, offset, &chunk, false).unwrap());
        }
        assert!(staged.chunk(&phone, Some(file.clone()), id, MAX_BYTES, "AA==", true).is_err());
        let id = id.unwrap();
        staged.0.get_mut(&id).unwrap().touched -= Duration::from_secs(601);
        assert!(staged
            .chunk(&phone, Some(file.clone()), Some(id), MAX_BYTES, "AA==", true)
            .is_err());
        assert!(staged.0.is_empty());
        let mut id = None;
        for offset in (0..MAX_BYTES).step_by(CHUNK_BYTES) {
            id = Some(
                staged
                    .chunk(
                        &phone,
                        Some(file.clone()),
                        id,
                        offset,
                        &chunk,
                        offset + CHUNK_BYTES == MAX_BYTES,
                    )
                    .unwrap(),
            );
        }
        assert_eq!(staged.0[&id.unwrap()].meta.as_ref().unwrap().bytes, MAX_BYTES);
    }

    #[test]
    fn malformed_oversized_abandoned_and_expired_uploads_are_bounded() {
        let mut uploads = Uploads::default();
        let stream = stream();
        let owner = Owner::stream(&stream);
        assert!(uploads.chunk(&owner, None, None, 0, "not base64", true).is_err());
        assert!(uploads.chunk(&owner, None, None, 0, "AA==", true).is_err());
        assert!(uploads.0.is_empty());
        assert!(uploads
            .chunk(&owner, None, None, 0, &STANDARD.encode(vec![0; CHUNK_BYTES + 1]), false)
            .is_err());
        let id = uploads.chunk(&owner, None, None, 0, "AA==", false).unwrap();
        uploads.0.get_mut(&id).unwrap().touched -= Duration::from_secs(601);
        uploads.prune();
        assert!(uploads.0.is_empty());
        uploads.chunk(&owner, None, None, 0, "AA==", false).unwrap();
        drop(stream);
        uploads.prune();
        assert!(uploads.0.is_empty());
        assert!(validate(Ulid::new(), &vec![0; MAX_BYTES + 1]).is_err());
    }

    #[test]
    fn a_grant_owns_its_uploads_across_reconnects_until_revoked() {
        let mut uploads = Uploads::default();
        let phone = Owner::Grant("aa".into());
        let other = Owner::Grant("bb".into());
        let desk_stream = stream();
        let desk = Owner::stream(&desk_stream);
        let bytes = png();
        let id =
            uploads.chunk(&phone, None, None, 0, &STANDARD.encode(&bytes[..12]), false).unwrap();
        uploads.prune();
        assert!(uploads.chunk(&other, None, Some(id), 12, "AA==", false).is_err());
        assert!(uploads.chunk(&desk, None, Some(id), 12, "AA==", false).is_err());
        uploads.chunk(&phone, None, Some(id), 12, &STANDARD.encode(&bytes[12..]), true).unwrap();
        let text = format!("[Image #1]({})", mesimon_core::attachment::target(id));
        assert!(uploads.prepare(&other, None, &[id], &text).is_err());
        assert_eq!(uploads.prepare(&phone, None, &[id], &text).unwrap().len(), 1);
        uploads.discard_all(&other);
        assert!(uploads.0.contains_key(&id));
        uploads.discard_all(&phone);
        assert!(uploads.0.is_empty());
    }

    /// A grant's uploads outlive its connection, so one paired browser
    /// gets a share of the staging, never all of it: the desk still saves.
    #[test]
    fn one_grant_cannot_fill_the_staging_the_desk_saves_through() {
        let mut uploads = Uploads::default();
        let phone = Owner::Grant("aa".into());
        let piece = STANDARD.encode(vec![0; CHUNK_BYTES]);
        let mut staged = 0;
        let refused = loop {
            let id = match uploads.chunk(&phone, None, None, 0, &piece, false) {
                Ok(id) => id,
                Err(e) => break e,
            };
            staged += CHUNK_BYTES;
            let mut offset = CHUNK_BYTES;
            while offset + CHUNK_BYTES <= MAX_BYTES && staged + CHUNK_BYTES <= GRANT_MAX_BYTES {
                uploads.chunk(&phone, None, Some(id), offset, &piece, false).unwrap();
                (offset, staged) = (offset + CHUNK_BYTES, staged + CHUNK_BYTES);
            }
        };
        assert!(refused.to_string().contains("can total 40 MiB at once"), "{refused:#}");
        assert_eq!(staged, GRANT_MAX_BYTES);
        let desk_stream = stream();
        let desk = Owner::stream(&desk_stream);
        let id = uploads.chunk(&desk, None, None, 0, &piece, false).unwrap();
        let mut offset = CHUNK_BYTES;
        while offset + CHUNK_BYTES <= MAX_BYTES {
            uploads.chunk(&desk, None, Some(id), offset, &piece, false).unwrap();
            offset += CHUNK_BYTES;
        }
        uploads.discard_all(&phone);
        for _ in 0..GRANT_MAX_UPLOADS {
            uploads.chunk(&phone, None, None, 0, "AA==", false).unwrap();
        }
        let ninth = uploads.chunk(&phone, None, None, 0, "AA==", false).unwrap_err().to_string();
        assert_eq!(
            ninth,
            "at most 8 pictures and files can go at once. Take some out and try again"
        );
        uploads.chunk(&Owner::Grant("bb".into()), None, None, 0, "AA==", false).unwrap();
    }

    /// A picture is what its bytes say, decoded whole before it is kept.
    #[test]
    fn a_photo_is_kept_as_the_jpeg_it_is() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::for_repo(root.path()).unwrap();
        let bytes = jpeg();
        let meta = validate(Ulid::new(), &bytes).unwrap();
        assert_eq!((&meta.kind, meta.width, meta.height), (&Kind::Jpeg, 4, 5));
        save(&paths, "T-1", &meta, &bytes).unwrap();
        assert!(directory(&paths, "T-1").join(format!("{}.jpg", meta.id)).is_file());
        assert_eq!(read(&paths, "T-1", meta.id).unwrap(), (meta.clone(), bytes.clone()));
        discard_files(&paths, "T-1", &[meta]).unwrap();
        assert_eq!(std::fs::read_dir(directory(&paths, "T-1")).unwrap().count(), 0);
        for bad in [&bytes[..20], b"\xff\xd8\xff\xe0 not a photo", b"GIF89a", b"plain words"] {
            assert!(validate(Ulid::new(), bad).is_err());
        }
    }

    /// Eight at the most a page makes one (`PICTURE_SHARE_BYTES`) fit.
    #[test]
    fn eight_pictures_always_fit_a_phones_share() {
        let mut uploads = Uploads::default();
        let phone = Owner::Grant("aa".into());
        let piece = STANDARD.encode(vec![0; CHUNK_BYTES]);
        for _ in 0..GRANT_MAX_UPLOADS {
            let mut id = None;
            for offset in (0..GRANT_MAX_BYTES / GRANT_MAX_UPLOADS).step_by(CHUNK_BYTES) {
                id = Some(uploads.chunk(&phone, None, id, offset, &piece, false).unwrap());
            }
        }
        assert_eq!(GRANT_MAX_BYTES / GRANT_MAX_UPLOADS, 5 * 1024 * 1024);
    }

    /// Tries a phone abandoned never count against the next (T-2145): what
    /// came over a connection that is gone makes room when room is needed,
    /// and what a live page is sending, or a delivery holds, does not.
    #[test]
    fn room_is_made_over_uploads_nobody_will_finish() {
        let phone = Owner::Grant("aa".into());
        let staged = |peer: &str| {
            let mut uploads = Uploads::default();
            let ids: Vec<Ulid> = (0..GRANT_MAX_UPLOADS)
                .map(|_| {
                    let id = uploads.chunk(&phone, None, None, 0, "AA==", false).unwrap();
                    uploads.came_over(id, peer);
                    id
                })
                .collect();
            (uploads, ids)
        };
        let next = |uploads: &mut Uploads, open: &[&str]| {
            uploads.make_room(&phone, "new", |p| open.contains(&p), 1, true);
            uploads.chunk(&phone, None, None, 0, "AA==", false)
        };
        // Closed: the oldest alone goes, and only once there is no room.
        let (mut uploads, ids) = staged("old");
        next(&mut uploads, &["new"]).unwrap();
        assert!(!uploads.0.contains_key(&ids[0]) && uploads.0.contains_key(&ids[1]));
        // Still open and sending: refused, and nothing of its is touched.
        let (mut uploads, ids) = staged("old");
        assert!(next(&mut uploads, &["old", "new"]).is_err());
        assert!(ids.iter().all(|id| uploads.0.contains_key(id)));
        // Open by the relay's word, and silent: a page the phone closed. One
        // piece still arriving speaks for its whole batch.
        for u in uploads.0.values_mut() {
            u.touched -= QUIET;
        }
        uploads.0.get_mut(&ids[7]).unwrap().touched += QUIET;
        assert!(next(&mut uploads, &["old", "new"]).is_err());
        uploads.0.get_mut(&ids[7]).unwrap().touched -= QUIET;
        next(&mut uploads, &["old", "new"]).unwrap();
        // This connection's own, and a delivery's, stay.
        let (mut uploads, _) = staged("new");
        assert!(next(&mut uploads, &["new"]).is_err());
        let (mut uploads, ids) = staged("old");
        uploads.hold(&ids);
        assert!(next(&mut uploads, &["new"]).is_err());
        uploads.give_up(&phone, &ids);
        assert_eq!(uploads.0.len(), ids.len(), "nor does the phone's own word reach a held one");
        // Another phone's are not this one's to make room over in its share.
        let other = Owner::Grant("bb".into());
        let id = uploads.chunk(&other, None, None, 0, "AA==", false).unwrap();
        uploads.came_over(id, "gone");
        assert!(next(&mut uploads, &["new"]).is_err());
        assert!(uploads.0.contains_key(&id));
    }

    /// What a delivery holds outlives the idle rule (T-2145). Failed for
    /// good, a phone's leave its share, and the desk's are its to send again.
    #[test]
    fn a_failed_delivery_frees_a_phones_uploads_and_not_the_desks() {
        let mut uploads = Uploads::default();
        let phone = Owner::Grant("aa".into());
        let live = Arc::new(Mutex::new(UnixStream::pair().unwrap().0));
        let desk = Owner::stream(&live);
        let ids = [&phone, &desk].map(|o| uploads.chunk(o, None, None, 0, "AA==", false).unwrap());
        uploads.hold(&ids);
        for u in uploads.0.values_mut() {
            u.touched -= Duration::from_secs(601);
        }
        uploads.prune();
        assert_eq!(uploads.0.len(), 2, "held, neither is idle");
        uploads.release(&ids);
        uploads.prune();
        assert_eq!(uploads.0.keys().collect::<Vec<_>>(), [&ids[1]]);
        assert!(!uploads.0[&ids[1]].held);
    }

    /// The whole staging, a closed phone's tries included, never keeps a
    /// second phone out: those of any phone go once it is full.
    #[test]
    fn a_full_staging_makes_room_over_any_closed_phone() {
        let mut uploads = Uploads::default();
        let piece = STANDARD.encode(vec![0; CHUNK_BYTES]);
        for grant in ["aa", "bb"] {
            let phone = Owner::Grant(grant.into());
            for _ in 0..4 {
                let mut id = None;
                for offset in (0..MAX_BYTES).step_by(CHUNK_BYTES) {
                    id = Some(uploads.chunk(&phone, None, id, offset, &piece, false).unwrap());
                }
                uploads.came_over(id.unwrap(), grant);
            }
        }
        let third = Owner::Grant("cc".into());
        assert!(uploads.chunk(&third, None, None, 0, "AA==", false).is_err());
        uploads.make_room(&third, "cc", |p| p == "cc", 1, true);
        uploads.chunk(&third, None, None, 0, "AA==", false).unwrap();
        assert_eq!(uploads.0.len(), 8, "one went, one came");
    }

    #[test]
    fn files_survive_reload_and_never_resolve_another_tickets_picture() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::for_repo(root.path()).unwrap();
        let bytes = png();
        let meta = validate(Ulid::new(), &bytes).unwrap();
        save(&paths, "T-1", &meta, &bytes).unwrap();
        let fresh = Paths::for_repo(root.path()).unwrap();
        assert_eq!(read(&fresh, "T-1", meta.id).unwrap(), (meta.clone(), bytes.clone()));
        assert!(read(&fresh, "T-2", meta.id).is_err());
        assert_eq!(collect(&fresh, "T-1").unwrap().len(), 1);
        let file = directory(&paths, "T-1").join(format!("{}.png", meta.id));
        std::fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(root.path().join("secret"), &file).unwrap();
        assert!(read(&paths, "T-1", meta.id).is_err());
    }
}
