//! What a clean may touch, held still. A path is only a name: between the
//! preview and the answer, or before either, a folder of that name can be a
//! link to somewhere that is not mesimon's. Each folder is read without
//! following a link, checked to be the person's own, and remembered by its
//! identity and by where its path really leads, which is what a swapped
//! folder above it changes. It is asked again right before anything in it
//! goes.

use std::io::{ErrorKind, Read};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};

use anyhow::{ensure, Context, Result};
use rustix::fs::{open, Mode, OFlags};

/// A folder as it was seen: there, by device and inode, or not there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pin {
    pub path: PathBuf,
    seen: Option<Seen>,
    /// A project folder may be another user's; mesimon's own may not.
    any_owner: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    id: (u64, u64),
    /// The path with every link above it followed.
    real: PathBuf,
}

fn mine(meta: &std::fs::Metadata) -> bool {
    // SAFETY: getuid has no preconditions and cannot fail.
    meta.uid() == unsafe { libc::getuid() }
}

fn absent(e: &std::io::Error) -> bool {
    matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
}

impl Pin {
    /// `path`, a real folder of this person's or nothing at all.
    pub fn new(path: &Path) -> Result<Self> {
        Self::read(path, false)
    }

    /// `path`, a real folder of anybody's or nothing at all.
    pub fn of_anyone(path: &Path) -> Result<Self> {
        Self::read(path, true)
    }

    fn read(path: &Path, any_owner: bool) -> Result<Self> {
        let seen = match path.symlink_metadata() {
            Err(e) if absent(&e) => None,
            Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
            Ok(meta) => {
                ensure!(
                    !meta.file_type().is_symlink(),
                    "{} is a link, so what it points at may not be mesimon's; remove the link, \
                     then run this again",
                    path.display()
                );
                ensure!(meta.is_dir(), "{} is not a folder", path.display());
                ensure!(any_owner || mine(&meta), "{} belongs to another user", path.display());
                let real =
                    path.canonicalize().with_context(|| format!("read {}", path.display()))?;
                Some(Seen { id: (meta.dev(), meta.ino()), real })
            }
        };
        Ok(Self { path: path.to_path_buf(), seen, any_owner })
    }

    pub fn there(&self) -> bool {
        self.seen.is_some()
    }

    /// The same folder in the same place as before, or gone; never another,
    /// nor a new one.
    pub fn hold(&self) -> Result<()> {
        let now = Self::read(&self.path, self.any_owner)?;
        ensure!(
            now.seen.is_none() || now.seen == self.seen,
            "{} changed since you were asked; run this again",
            self.path.display()
        );
        Ok(())
    }

    /// [`hold`](Self::hold), and still there.
    pub fn hold_there(&self) -> Result<()> {
        self.hold()?;
        ensure!(self.path.symlink_metadata().is_ok(), "{} is gone", self.path.display());
        Ok(())
    }
}

/// A file as it was seen: which one, how long and when it was written. `None`
/// where there is none. A link is itself here, not what it points at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Print {
    id: (u64, u64),
    len: u64,
    written: (i64, i64),
}

pub fn print_of(path: &Path) -> Option<Print> {
    let meta = path.symlink_metadata().ok()?;
    let written = (meta.mtime(), meta.mtime_nsec());
    Some(Print { id: (meta.dev(), meta.ino()), len: meta.len(), written })
}

/// A file of this person's, opened as itself and never through a link.
pub fn open_own(path: &Path, flags: OFlags) -> Result<std::fs::File> {
    let flags = flags | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let file = std::fs::File::from(
        open(path, flags, Mode::empty()).with_context(|| format!("open {}", path.display()))?,
    );
    let meta = file.metadata()?;
    ensure!(meta.is_file() && mine(&meta), "{} is not a file of yours", path.display());
    Ok(file)
}

pub fn read_own(path: &Path) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    open_own(path, OFlags::RDONLY).ok()?.read_to_end(&mut out).ok()?;
    Some(out)
}

/// The socket `name` in a runtime folder: itself a socket of this person's,
/// under this one name, in a folder nobody else can write to. A link here, of
/// either kind, would hand another board's server to whoever asks this one.
pub fn own_socket(rt_dir: &Path, name: &str) -> Result<Option<PathBuf>> {
    if !Pin::new(rt_dir)?.there() {
        return Ok(None);
    }
    let private = rt_dir.symlink_metadata()?.mode() & 0o077 == 0;
    ensure!(private, "{} is not private", rt_dir.display());
    let sock = rt_dir.join(name);
    match sock.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("read {}", sock.display())),
        Ok(meta) => {
            let ok = meta.file_type().is_socket() && meta.nlink() == 1 && mine(&meta);
            ensure!(ok, "{} is not a socket of this board's", sock.display());
            Ok(Some(sock))
        }
    }
}
