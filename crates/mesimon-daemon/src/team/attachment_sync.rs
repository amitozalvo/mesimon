//! A note's attachments on a shared board (T-1619, B6 with A4): each file
//! goes as content-addressed chunk objects (plane `0x01`), and the note's
//! record names them by a manifest. Only to a relay whose capabilities say
//! its sync pages are frame-safe; an older relay's members get the note's
//! words alone, as before.
//!
//! The sender puts every chunk before the note revision that names them, so
//! no other member can create those ids first (the relay keeps plane `0x01`
//! create-only for a contributor). A chunk's id binds the note author's
//! device, the file's SHA-256 and the index, so the receiver derives where
//! each chunk must be from the note alone, takes a chunk only from that
//! author (or the receiving computer's own seat), and keeps the file only
//! when the whole verifies against the manifest.
//!
//! Received chunks wait in `<state>/team-chunks/`, 0600, until their note's
//! manifest can be assembled; the file then lands where the ticket keeps
//! its attachments, in the board's own format.
use anyhow::{Context, Result};
use mesimon_core::attachment::{Attachment, FileType, Kind, MAX_BYTES};
use mesimon_core::team::{
    RecordBody, SharedAttachmentChunk, SharedAttachmentManifest, SharedObject,
    ATTACHMENT_CHUNK_BYTES,
};
use mesimon_team::crypto::{DeviceId, ObjectId};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// The most chunks one attachment's manifest may name: a whole 10 MiB file
/// fits (core's [`mesimon_core::team::ATTACHMENT_MAX_CHUNKS`], T-1627).
pub const MAX_CHUNKS: u16 = mesimon_core::team::ATTACHMENT_MAX_CHUNKS;
const _: () = assert!(MAX_BYTES.div_ceil(ATTACHMENT_CHUNK_BYTES) <= MAX_CHUNKS as usize);

/// The most bytes of chunks one author outside the seat may have waiting
/// here (FABLE-M5, T-1627), and how long a waiting chunk is kept. Room for
/// a note naming three whole 10 MiB files at once (T-1631, A-M6); a chunk
/// refused past it is read again once room is made.
pub const MAX_STAGED_PER_AUTHOR: u64 = 32 * 1024 * 1024;
const _: () = assert!(MAX_STAGED_PER_AUTHOR >= 3 * MAX_BYTES as u64);
pub const STAGED_TTL: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 3600);

/// The bytes `author`'s chunks take in `dir`, every chunk past
/// [`STAGED_TTL`] removed on the way, whoever's it is.
pub fn staged_by(dir: &Path, author: DeviceId) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    let now = std::time::SystemTime::now();
    let mut total = 0;
    for entry in entries.flatten() {
        let Ok(md) = entry.metadata() else { continue };
        if !md.is_file() {
            continue;
        }
        let old = md
            .modified()
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .is_some_and(|age| age > STAGED_TTL);
        if old {
            let _ = std::fs::remove_file(entry.path());
            continue;
        }
        let mut head = [0u8; 16];
        let ok = std::fs::File::open(entry.path())
            .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head))
            .is_ok();
        if ok && head == author.0 {
            total += md.len();
        }
    }
    total
}

/// How many chunks of a file this many bytes long.
pub fn chunk_count(size: usize) -> u16 {
    size.div_ceil(ATTACHMENT_CHUNK_BYTES).max(1) as u16
}

/// The manifest a note carries for one of its ticket's attachments. Its
/// `name` is the attachment's id, and a file's own name after a `/` (which
/// a basename never holds); `content_type` is the type the board stored.
pub fn manifest(meta: &Attachment, bytes: &[u8]) -> SharedAttachmentManifest {
    let (name, content_type) = match &meta.kind {
        Kind::Png => (meta.id.to_string(), "image/png".to_string()),
        Kind::File { name, mime_type } => (
            format!("{}/{name}", meta.id),
            serde_json::to_value(mime_type)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default(),
        ),
    };
    SharedAttachmentManifest {
        name,
        content_type,
        size: bytes.len() as u64,
        sha256: encode_hex(&Sha256::digest(bytes)),
        chunks: chunk_count(bytes.len()),
    }
}

/// What a manifest names, checked: the attachment's id, a file's basename
/// (`None` for a picture), the digest, and that the size and the chunk
/// count agree and stay within an attachment's cap.
pub struct Named {
    pub id: ulid::Ulid,
    pub file: Option<String>,
    pub sha256: [u8; 32],
}

pub fn read_manifest(m: &SharedAttachmentManifest) -> Option<Named> {
    let size = usize::try_from(m.size).ok()?;
    if size > MAX_BYTES || m.chunks == 0 || m.chunks > MAX_CHUNKS || m.chunks != chunk_count(size) {
        return None;
    }
    let sha256 = decode_hex(&m.sha256).and_then(|b| <[u8; 32]>::try_from(b).ok())?;
    let (id, file) = match m.name.split_once('/') {
        Some((id, name)) => {
            let name = name.to_owned();
            (id, Some(name).filter(|n| mesimon_core::attachment::valid_basename(n)))
        }
        None => (m.name.as_str(), None),
    };
    if m.name.contains('/') && file.is_none() {
        return None;
    }
    Some(Named { id: id.parse().ok()?, file, sha256 })
}

/// Chunk `index`'s object id, under the note author's device.
pub fn chunk_object(author: DeviceId, sha256: &[u8; 32], index: u16) -> ObjectId {
    ObjectId::attachment_chunk(author, sha256, index)
}

/// Chunk `index` of `bytes` as a record body.
pub fn chunk_body(m: &SharedAttachmentManifest, bytes: &[u8], index: u16) -> RecordBody {
    let start = usize::from(index) * ATTACHMENT_CHUNK_BYTES;
    let end = (start + ATTACHMENT_CHUNK_BYTES).min(bytes.len());
    RecordBody::new(SharedObject::AttachmentChunk(SharedAttachmentChunk {
        manifest: m.sha256.clone(),
        index,
        data: encode_hex(&bytes[start.min(end)..end]),
    }))
}

/// Where received chunks wait.
pub fn stage_dir(state_dir: &Path) -> PathBuf {
    state_dir.join("team-chunks")
}

fn staged_path(dir: &Path, object: ObjectId) -> PathBuf {
    dir.join(object.to_hex())
}

/// Keep a received chunk: its author, the digest and index its body names,
/// and its bytes. A body that is not a chunk of the right size is refused.
pub fn stage(
    dir: &Path,
    object: ObjectId,
    author: DeviceId,
    chunk: &SharedAttachmentChunk,
) -> Result<()> {
    let data = decode_hex(&chunk.data).context("a chunk's bytes are not hex")?;
    anyhow::ensure!(data.len() <= ATTACHMENT_CHUNK_BYTES, "a chunk is too large");
    let sha = decode_hex(&chunk.manifest)
        .and_then(|b| <[u8; 32]>::try_from(b).ok())
        .context("a chunk names no digest")?;
    let mut bytes = Vec::with_capacity(16 + 32 + 2 + data.len());
    bytes.extend_from_slice(&author.0);
    bytes.extend_from_slice(&sha);
    bytes.extend_from_slice(&chunk.index.to_be_bytes());
    bytes.extend_from_slice(&data);
    std::fs::create_dir_all(dir)?;
    crate::store::write_atomic_bytes(&staged_path(dir, object), &bytes, crate::store::PRIVATE)
}

/// Whether `object`'s chunk is waiting here.
pub fn is_staged(dir: &Path, object: ObjectId) -> bool {
    staged_path(dir, object).is_file()
}

/// The whole file a manifest names, once every chunk is staged from an
/// author `admits` (the note's author, or this computer's seat) and the
/// bytes verify; `Ok(None)` while any is missing. A chunk at the right id
/// whose body names another digest or index, or the wrong size, counts as
/// missing; a file whose digest differs is an error.
pub fn assemble(
    dir: &Path,
    note_author: DeviceId,
    m: &SharedAttachmentManifest,
    admits: impl Fn(&DeviceId) -> bool,
) -> Result<Option<Vec<u8>>> {
    let named = read_manifest(m).context("an attachment's manifest does not read")?;
    let size = m.size as usize;
    let mut out = Vec::with_capacity(size);
    for index in 0..m.chunks {
        let object = chunk_object(note_author, &named.sha256, index);
        let Ok(staged) = std::fs::read(staged_path(dir, object)) else { return Ok(None) };
        if staged.len() < 50 {
            return Ok(None);
        }
        let author = DeviceId(staged[..16].try_into().expect("16 bytes"));
        let want = if index + 1 == m.chunks {
            size - usize::from(index) * ATTACHMENT_CHUNK_BYTES
        } else {
            ATTACHMENT_CHUNK_BYTES
        };
        if (author != note_author && !admits(&author))
            || staged[16..48] != named.sha256
            || staged[48..50] != index.to_be_bytes()
            || staged.len() - 50 != want
        {
            return Ok(None);
        }
        out.extend_from_slice(&staged[50..]);
    }
    anyhow::ensure!(
        out.len() == size && Sha256::digest(&out)[..] == named.sha256,
        "an attachment's bytes do not match its manifest"
    );
    Ok(Some(out))
}

/// The local record an assembled file is kept under: a picture checked as
/// the board checks an upload, a file typed by its own bytes.
pub fn attachment_of(m: &SharedAttachmentManifest, bytes: &[u8]) -> Result<Attachment> {
    let named = read_manifest(m).context("an attachment's manifest does not read")?;
    match named.file {
        None => crate::attachments::validate(named.id, bytes),
        Some(name) => Ok(Attachment {
            id: named.id,
            kind: Kind::File { name, mime_type: FileType::detect(bytes) },
            bytes: bytes.len(),
            width: 0,
            height: 0,
        }),
    }
}

/// Forget a manifest's staged chunks.
pub fn discard(dir: &Path, note_author: DeviceId, m: &SharedAttachmentManifest) {
    let Some(named) = read_manifest(m) else { return };
    for index in 0..m.chunks {
        let _ =
            std::fs::remove_file(staged_path(dir, chunk_object(note_author, &named.sha256, index)));
    }
}

pub fn encode_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = Vec::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(DIGITS[usize::from(b >> 4)]);
        out.push(DIGITS[usize::from(b & 15)]);
    }
    String::from_utf8(out).expect("hex is ascii")
}

pub fn decode_hex(text: &str) -> Option<Vec<u8>> {
    fn nibble(c: u8) -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    }
    let (pairs, remainder) = text.as_bytes().as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    pairs.iter().map(|&[hi, lo]| Some(nibble(hi)? << 4 | nibble(lo)?)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesimon_team::crypto::DeviceKeys;

    fn file(len: usize) -> (Attachment, Vec<u8>) {
        let bytes: Vec<u8> = (0..len).map(|i| (i * 31 % 251) as u8).collect();
        let meta = Attachment {
            id: ulid::Ulid::new(),
            kind: Kind::File { name: "dump.bin".into(), mime_type: FileType::Unknown },
            bytes: len,
            width: 0,
            height: 0,
        };
        (meta, bytes)
    }

    fn stage_all(dir: &Path, by: DeviceId, m: &SharedAttachmentManifest, bytes: &[u8]) {
        let named = read_manifest(m).unwrap();
        for index in 0..m.chunks {
            let SharedObject::AttachmentChunk(c) = chunk_body(m, bytes, index).object else {
                panic!()
            };
            stage(dir, chunk_object(by, &named.sha256, index), by, &c).unwrap();
        }
    }

    #[test]
    fn a_ten_mib_file_goes_in_bounded_chunks_and_comes_back_whole() {
        let dir = tempfile::tempdir().unwrap();
        let author = DeviceKeys::generate().id();
        let (meta, bytes) = file(MAX_BYTES);
        let m = manifest(&meta, &bytes);
        assert_eq!(usize::from(m.chunks), MAX_BYTES.div_ceil(ATTACHMENT_CHUNK_BYTES));
        assert!(m.chunks <= MAX_CHUNKS, "a whole 10 MiB file fits the cap");
        assert!(read_manifest(&m).is_some());
        let chunk = serde_json::to_vec(&chunk_body(&m, &bytes, 0)).unwrap();
        assert!(chunk.len() + 16 <= mesimon_team::crypto::MAX_RECORD_BYTES, "{}", chunk.len());
        assert_eq!(assemble(dir.path(), author, &m, |_| false).unwrap(), None, "nothing staged");
        stage_all(dir.path(), author, &m, &bytes);
        let back = assemble(dir.path(), author, &m, |_| false).unwrap().unwrap();
        assert_eq!(back, bytes);
        let kept = attachment_of(&m, &back).unwrap();
        assert_eq!(kept.id, meta.id);
        assert!(matches!(kept.kind, Kind::File { ref name, .. } if name == "dump.bin"));
        discard(dir.path(), author, &m);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_chunk_from_another_author_or_with_other_bytes_is_not_taken() {
        let dir = tempfile::tempdir().unwrap();
        let author = DeviceKeys::generate().id();
        let squatter = DeviceKeys::generate().id();
        let (meta, bytes) = file(ATTACHMENT_CHUNK_BYTES + 10);
        let m = manifest(&meta, &bytes);
        let named = read_manifest(&m).unwrap();
        // The squatter wrote chunk 0 at the author's id first.
        stage_all(dir.path(), author, &m, &bytes);
        let SharedObject::AttachmentChunk(c) = chunk_body(&m, &bytes, 0).object else { panic!() };
        stage(dir.path(), chunk_object(author, &named.sha256, 0), squatter, &c).unwrap();
        assert_eq!(assemble(dir.path(), author, &m, |_| false).unwrap(), None);
        assert!(
            assemble(dir.path(), author, &m, |d| *d == squatter).unwrap().is_some(),
            "the seat's"
        );
        // Bytes that do not hash to the manifest are refused.
        let mut forged = c.clone();
        forged.data = encode_hex(&vec![7u8; ATTACHMENT_CHUNK_BYTES]);
        stage(dir.path(), chunk_object(author, &named.sha256, 0), author, &forged).unwrap();
        assert!(assemble(dir.path(), author, &m, |_| false).is_err());
    }

    #[test]
    fn a_manifest_that_lies_about_its_size_or_name_does_not_read() {
        let (meta, bytes) = file(10);
        let good = manifest(&meta, &bytes);
        assert!(read_manifest(&good).is_some());
        for bad in [
            SharedAttachmentManifest { chunks: 2, ..good.clone() },
            SharedAttachmentManifest { size: MAX_BYTES as u64 + 1, ..good.clone() },
            SharedAttachmentManifest { name: format!("{}/../x", meta.id), ..good.clone() },
            SharedAttachmentManifest { sha256: "zz".into(), ..good.clone() },
        ] {
            assert!(read_manifest(&bad).is_none(), "{bad:?}");
        }
        assert_eq!(decode_hex(&encode_hex(&[0, 1, 254, 255])), Some(vec![0, 1, 254, 255]));
    }

    /// FABLE-M5 (T-1627): what one author has waiting is measured by its
    /// own chunks, and a chunk past its week is let go on the way.
    #[test]
    fn staged_bytes_are_counted_per_author_and_old_ones_expire() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (DeviceKeys::generate().id(), DeviceKeys::generate().id());
        let write = |name: &str, author: DeviceId, len: usize| {
            let mut bytes = author.0.to_vec();
            bytes.resize(len, 0);
            std::fs::write(dir.path().join(name), bytes).unwrap();
        };
        write("one", a, 100);
        write("two", a, 50);
        write("three", b, 70);
        assert_eq!(staged_by(dir.path(), a), 150);
        assert_eq!(staged_by(dir.path(), b), 70);
        let old = std::fs::File::options().write(true).open(dir.path().join("one")).unwrap();
        old.set_modified(std::time::SystemTime::now() - STAGED_TTL * 2).unwrap();
        assert_eq!(staged_by(dir.path(), a), 50);
        assert!(!dir.path().join("one").exists());
    }
}
