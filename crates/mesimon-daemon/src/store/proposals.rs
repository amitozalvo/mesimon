//! A crown's proposed setup change (T-1573), its body on this computer:
//! `.mesimon/board/proposals/<hand id>.json`. The hand it rides on is an
//! ordinary typed ask of kind `change` and carries nothing of it, since
//! `AskSpec` refuses unknown fields and syncs to the person's other
//! computers; the body stays here, where the person can apply it. Called
//! only by the daemon's sole writer.

use std::fs;
use std::io::{Error, ErrorKind, Read};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use mesimon_core::proposal::Proposal;
use serde::{Deserialize, Serialize};

use crate::paths::{own_private_dir, Paths};

/// The most the file may weigh on disk. The proposal alone is capped at
/// `proposal::MAX_BODY_BYTES` when the crown proposes; the file adds the
/// pre-images an Apply saves for undo (two `CROWN.md` texts of up to 32 KiB
/// each, escaped, and tier and column records) and the outcome.
pub(crate) const MAX_FILE_BYTES: u64 = 512 * 1024;

/// What a change replaced, saved at Apply for undo (D9). `before` is
/// `proposal::pre_image`: a `CROWN.md`'s rev and text, a tier's record, a
/// default tier's id, a column's whole record, its place and neighbours.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct PreImage {
    #[serde(default)]
    pub change: usize,
    #[serde(default)]
    pub before: serde_json::Value,
}

/// How a proposal ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Outcome {
    /// `applied`, `rejected` or `withdrawn`.
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub at_ms: u64,
    /// The hand's revision it ended at.
    #[serde(default)]
    pub revision: u64,
    /// The changes written (0-based), those already in place included.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub applied: Vec<usize>,
    /// The changes this Apply itself wrote (0-based), those already in
    /// place left out: what an undo puts back. `None` in a file saved before
    /// undo (T-1573 S5), read as `applied`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub written: Option<Vec<usize>>,
    /// What the crown was told.
    #[serde(default)]
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub(crate) struct ProposalFile {
    #[serde(default)]
    pub ticket: Option<ulid::Ulid>,
    #[serde(default)]
    pub hand: String,
    /// The hand's revision this body belongs to.
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub proposal: Proposal,
    /// Changes new in this revision (0-based), for the screen to mark.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub new: Vec<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pre: Vec<PreImage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Outcome>,
    /// The person's undo of the Apply (D9), once: one level, no pre-images
    /// of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undone: Option<Outcome>,
}

/// A hand id is a ULID the daemon minted; nothing else names a file here.
fn checked(hand: &str) -> Result<&str> {
    if hand.parse::<ulid::Ulid>().is_err() || !mesimon_core::attachment::valid_basename(hand) {
        bail!("not a proposal id");
    }
    Ok(hand)
}

fn root(paths: &Paths) -> PathBuf {
    paths.board_dir.join("board/proposals")
}

pub(crate) fn path(paths: &Paths, hand: &str) -> Result<PathBuf> {
    Ok(root(paths).join(format!("{}.json", checked(hand)?)))
}

fn sync_dir(path: &Path) -> Result<()> {
    fs::File::open(path)?.sync_all().map_err(Into::into)
}

/// Refuse a `proposals` directory that is not a real one: a symlink would
/// carry the body somewhere the board does not own.
fn real_dir(dir: &Path) -> Result<bool> {
    match fs::symlink_metadata(dir) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => Ok(true),
        Ok(_) => bail!("the proposals directory is not a real directory; left untouched"),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// Write the body whole, durably: the hand that names it is saved after.
pub(crate) fn write(paths: &Paths, file: &ProposalFile) -> Result<()> {
    write_encoded(paths, &file.hand, &encode(file)?)
}

pub(crate) fn encode(file: &ProposalFile) -> Result<String> {
    let text = serde_json::to_string(file)?;
    if text.len() as u64 > MAX_FILE_BYTES {
        bail!("the proposal's file would be {} bytes; the limit is {MAX_FILE_BYTES}", text.len());
    }
    Ok(text)
}

pub(crate) fn write_encoded(paths: &Paths, hand: &str, text: &str) -> Result<()> {
    let path = path(paths, hand)?;
    let dir = root(paths);
    let board = paths.board_dir.join("board");
    match fs::symlink_metadata(&board) {
        Ok(m) if !m.is_dir() || m.file_type().is_symlink() => {
            bail!("the board directory is not a real directory; left untouched")
        }
        _ => {}
    }
    if !real_dir(&dir)? {
        own_private_dir(&dir)?;
        sync_dir(dir.parent().context("proposals directory has no parent")?)?;
    }
    real_dir(&dir)?;
    super::write_atomic(&path, text, super::PRIVATE)?;
    sync_dir(&dir)
}

/// Read the body without following a symlink anywhere on the way, bounded.
/// `NotFound` where this computer holds none: the hand came from another of
/// the person's computers.
pub(crate) fn read(paths: &Paths, hand: &str) -> std::io::Result<ProposalFile> {
    use rustix::fs::{open, openat, Mode, OFlags};
    let hand = checked(hand).map_err(|e| Error::new(ErrorKind::InvalidInput, e.to_string()))?;
    let flags =
        OFlags::RDONLY.union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC).union(OFlags::NONBLOCK);
    let dir_flags = flags | OFlags::DIRECTORY;
    let root = paths.board_dir.canonicalize()?;
    let mut dir = open(root, dir_flags, Mode::empty()).map_err(Error::from)?;
    for segment in ["board", "proposals"] {
        dir = openat(&dir, segment, dir_flags, Mode::empty()).map_err(Error::from)?;
    }
    let fd = openat(&dir, format!("{hand}.json"), flags, Mode::empty()).map_err(Error::from)?;
    let file = fs::File::from(fd);
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(Error::new(ErrorKind::InvalidInput, "proposal is not a regular file"));
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(Error::new(ErrorKind::InvalidData, "proposal exceeds size limit"));
    }
    let mut text = String::new();
    file.take(MAX_FILE_BYTES + 1).read_to_string(&mut text)?;
    // The file may have grown between the stat and the read.
    if text.len() as u64 > MAX_FILE_BYTES {
        return Err(Error::new(ErrorKind::InvalidData, "proposal exceeds size limit"));
    }
    let body: ProposalFile = serde_json::from_str(&text)
        .map_err(|e| Error::new(ErrorKind::InvalidData, format!("proposal is malformed: {e}")))?;
    if body.hand != hand {
        return Err(Error::new(ErrorKind::InvalidData, "proposal names another hand"));
    }
    Ok(body)
}

/// Whether this computer holds the body for `hand`.
#[cfg(test)]
pub(crate) fn exists(paths: &Paths, hand: &str) -> bool {
    path(paths, hand).is_ok_and(|p| fs::symlink_metadata(p).is_ok_and(|m| m.is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesimon_core::command::CrownScope;
    use mesimon_core::proposal::{Base, Change, Op};

    fn scratch(name: &str) -> (PathBuf, Paths) {
        let dir =
            std::env::temp_dir().join(format!("msmn-proposals-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".mesimon/board")).unwrap();
        let mut paths = Paths::for_repo(&dir).unwrap();
        paths.state_dir = dir.join("state");
        (dir, paths)
    }

    /// Review fix 1: a full proposal (twelve changes, both documents at the
    /// replacement limit) keeps both originals at the editor ceiling.
    #[test]
    fn a_full_proposal_with_its_pre_images_fits_the_file() {
        let (dir, paths) = scratch("full");
        let text = "\"".repeat(mesimon_core::mcp::CROWN_DOC_MAX_BYTES);
        let doc = |scope| Change {
            op: Op::CrownDoc { scope, text: text.clone() },
            base: Base::Doc { rev: Some(7), bytes: mesimon_core::board::NOTE_MAX_BYTES as u64 },
            why: "w".repeat(200),
        };
        let mut changes = vec![doc(CrownScope::Global), doc(CrownScope::Board)];
        while changes.len() < 12 {
            changes.push(Change {
                op: Op::NewColumn { name: format!("C{}", changes.len()), after: None },
                base: Base::None,
                why: "w".repeat(200),
            });
        }
        let hand = ulid::Ulid::new().to_string();
        let body = ProposalFile {
            ticket: Some(ulid::Ulid::new()),
            hand: hand.clone(),
            revision: 1,
            proposal: Proposal { reason: "r".into(), changes, ..Default::default() },
            pre: (0..2)
                .map(|change| PreImage {
                    change,
                    before: serde_json::json!({ "rev": "absent", "text": text.repeat(2) }),
                })
                .collect(),
            ..Default::default()
        };
        assert!(
            serde_json::to_vec(&body).unwrap().len() > mesimon_core::proposal::MAX_BODY_BYTES,
            "pre-images count toward the stored record"
        );
        write(&paths, &body).unwrap();
        assert_eq!(read(&paths, &hand).unwrap(), body);
        assert!(exists(&paths, &hand));
        let _ = fs::remove_dir_all(&dir);
    }

    /// A hand id is a ULID; a path-like one never reaches the disk, and a
    /// symlinked proposals directory is refused both ways.
    #[test]
    fn a_path_like_id_and_a_symlinked_directory_are_refused() {
        let (dir, paths) = scratch("refused");
        for bad in ["../x", "a/b", "", "01ARZ3NDEKTSV4RRFFQ69G5FAV/../x"] {
            let body = ProposalFile { hand: bad.into(), ..Default::default() };
            assert!(write(&paths, &body).is_err(), "{bad:?}");
            assert!(read(&paths, bad).is_err(), "{bad:?}");
            assert!(!exists(&paths, bad));
        }
        let elsewhere = dir.join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, dir.join(".mesimon/board/proposals")).unwrap();
        let hand = ulid::Ulid::new().to_string();
        let body = ProposalFile { hand: hand.clone(), ..Default::default() };
        assert!(write(&paths, &body).is_err());
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0, "nothing written through it");
        fs::write(elsewhere.join(format!("{hand}.json")), serde_json::to_string(&body).unwrap())
            .unwrap();
        assert!(read(&paths, &hand).is_err(), "read never follows the link");
        let _ = fs::remove_dir_all(&dir);
    }
}
