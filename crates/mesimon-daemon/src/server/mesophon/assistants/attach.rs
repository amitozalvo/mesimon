//! An assistant on one more board of its Mac (T-2072).
//!
//! An assistant whose three words were typed on one board of this Mac can
//! be turned on for another board of it with one press there: no new code,
//! no words. The press is the person's, on that board, at this Mac.
//!
//! This board finds such an assistant in this Mac's own files and never by
//! asking the relay. `team/assistants.json` beside the boards' state dirs
//! lists the boards that hold a connected assistant; it is only a pointer,
//! and holds no key. What counts is the other board's own files, read as
//! they stand: Remote Control on under this Mac's key now, the board on one
//! Mac alone, and a grant its person turned on. Nothing is offered from
//! another Mac's key or another sign-in.
//!
//! The press makes this board a key of its own and a grant of its own,
//! seals the key to the device the same assistant holds on the other board
//! (`seal_attach`), and sends it over this board's relay connection. Nothing
//! is saved until the relay says it took it; this Mac never keeps the key's
//! secret half. Switches and Disconnect are each board's own from then on.
use super::*;
use crate::paths::FileStamp;
use mesimon_team::control::{attach, seal_attach, AttachKey};
use mesimon_team::crypto::DeviceKeys;
use std::path::{Path, PathBuf};

const POINTER_SCHEMA: u32 = 1;
/// The longest file of another board's, or pointer, this board reads.
pub(super) const READ_MAX: u64 = 256 * 1024;
/// The most boards the pointer lists, and the most read from it.
const BOARDS_MAX: usize = 32;
/// How long a press waits for the relay's answer.
const WAIT: Duration = Duration::from_secs(15);
/// The pause before a pointer write that could not be made is tried again.
const RETRY: Duration = Duration::from_secs(5);
const NAME_MAX_BYTES: usize = 80;
/// A board whose name neither file gives.
pub(super) const ELSEWHERE: &str = "another board";
pub(super) const NO_ANSWER: &str = "the relay did not answer; try again";
const CODE_ONLY: &str = "This relay turns an assistant on with a code only.";

/// One board in the pointer: where its state is, and the name it had.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Listed {
    state_dir: String,
    #[serde(default)]
    board_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    board: Option<BoardId>,
}

#[derive(Default, Deserialize)]
struct PointerRead {
    #[serde(default)]
    schema: u32,
    #[serde(default)]
    boards: Vec<serde_json::Value>,
}

#[derive(Serialize)]
struct PointerWrite<'a> {
    schema: u32,
    boards: &'a [Listed],
}

/// The entries of a pointer this build reads; `None` for a newer one,
/// which is left as it is. One that does not parse lists nothing.
fn pointer_entries(bytes: &[u8]) -> Option<Vec<Listed>> {
    let Ok(read) = serde_json::from_slice::<PointerRead>(bytes) else {
        return Some(Vec::new());
    };
    if read.schema > POINTER_SCHEMA {
        return None;
    }
    Some(read.boards.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
}

/// What `mesophon.json` says of whose board it is.
#[derive(Deserialize)]
struct Bound {
    schema: u32,
    board: BoardId,
    host: DeviceId,
}

/// A connected assistant on another board of this Mac: what a press here
/// would seal this board's key to.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Anchor {
    connection: String,
    name: String,
    board_name: String,
    board: BoardId,
    grant: BoardId,
    device: DeviceId,
    public: DevicePublic,
    paired_ms: u64,
    last_asked_ms: u64,
}

/// A press the relay has not answered: the device it named, the grant it
/// would be (its public half only), and the boards still to try.
struct Attaching {
    device: DeviceId,
    connection: String,
    grant: AssistantGrant,
    left: Vec<Anchor>,
    deadline: Instant,
}

#[derive(Default)]
pub(super) struct Attach {
    /// The other boards' connected assistants as last read: what a
    /// broadcast offers, with no file opened for it.
    anchors: Vec<Anchor>,
    /// With Remote Control off here, the names alone of what the other
    /// boards hold as last read: nothing is offered before it is on.
    nearby: Vec<String>,
    /// The pointer as it was at that read. `None` after a read made while
    /// nothing could be offered: it stands for no later one.
    stamp: Option<FileStamp>,
    /// This board's entry as the pointer was last left: `None` inside for
    /// no entry.
    said: Option<Option<Listed>>,
    /// A pointer write that could not be made is tried again then.
    retry: Option<Instant>,
    trying: Option<Attaching>,
    /// The connection the last press was for, and why it turned nothing
    /// on, said after its answer.
    refusal: Option<(String, String)>,
    /// The relay answered a list of this board on this connection. Only
    /// then is the connection this board's there, and only such a one says
    /// `Attach` or `Forget`.
    pub(super) listed: bool,
}

impl Attach {
    /// The press in flight is over with nothing heard: its device, which
    /// the relay may hold.
    pub(super) fn dropped(&mut self) -> Option<DeviceId> {
        let t = self.trying.take()?;
        self.refusal = Some((t.connection, NO_ANSWER.into()));
        Some(t.device)
    }

    /// The wait for the relay's answer is over, and an owed pointer write
    /// is due.
    #[cfg(test)]
    pub(super) fn hurry(&mut self) {
        let now = Instant::now();
        if let Some(t) = &mut self.trying {
            t.deadline = now;
        }
        if self.retry.is_some() {
            self.retry = Some(now);
        }
    }

    #[cfg(test)]
    pub(super) fn owes_a_write(&self) -> bool {
        self.retry.is_some()
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum Guarded {
    Absent,
    Bytes(Vec<u8>),
    /// There, and not a file of this user's to read: a link, a pipe, a
    /// directory, another user's, or too long.
    Refused,
}

/// Read a file another daemon of this user wrote, without following a link
/// and without waiting on a pipe's writer: the tick never blocks on it.
pub(super) fn read_guarded(path: &Path, uid: u32) -> Guarded {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Guarded::Absent,
        Err(_) => return Guarded::Refused,
    };
    match file.metadata() {
        Ok(meta) if meta.is_file() && meta.uid() == uid && meta.len() <= READ_MAX => {}
        _ => return Guarded::Refused,
    }
    let mut bytes = Vec::new();
    // One byte past the bound: a file grown since its length was read is
    // not taken for one that ended there.
    match file.take(READ_MAX + 1).read_to_end(&mut bytes) {
        Ok(n) if n as u64 <= READ_MAX => Guarded::Bytes(bytes),
        _ => Guarded::Refused,
    }
}

pub(super) fn own_uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

/// The state dir a pointer entry names, when it is another board's of this
/// Mac: a real directory of this user, directly under the boards' root,
/// named as a board's is. Any other path in the pointer is ignored.
fn sibling(root: &Path, own: &Path, text: &str, uid: u32) -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let path = Path::new(text);
    let name = path.file_name()?.to_str()?;
    if path.parent() != Some(root)
        || path == own
        || name.len() != 16
        || !name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return None;
    }
    let meta = std::fs::symlink_metadata(path).ok()?;
    (meta.file_type().is_dir() && meta.uid() == uid).then(|| path.to_path_buf())
}

/// A board's name off a file, as it is drawn.
fn name_of(text: &str) -> Option<String> {
    let clean = mesimon_core::text::scrub_text(text);
    let name = mesimon_core::text::cap_bytes(clean.trim(), NAME_MAX_BYTES).trim();
    (!name.is_empty()).then(|| name.to_string())
}

/// The connected assistants of the board whose state is in `dir`, by its
/// own files: on one Mac alone, Remote Control on under `here`, the grants
/// made under that board and key, and turned on by its person.
fn anchors_of(dir: &Path, listed: &Listed, here: DeviceId, uid: u32) -> Vec<Anchor> {
    // Anything at `team.json` is a board shared or linked, or one whose
    // sharing does not read: it anchors nothing.
    if !matches!(
        std::fs::symlink_metadata(dir.join("team.json")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound
    ) {
        return Vec::new();
    }
    let Guarded::Bytes(bytes) = read_guarded(&dir.join("mesophon.json"), uid) else {
        return Vec::new();
    };
    let Ok(bound) = serde_json::from_slice::<Bound>(&bytes) else { return Vec::new() };
    if !(1..=2).contains(&bound.schema) || bound.host != here {
        return Vec::new();
    }
    let Guarded::Bytes(bytes) = read_guarded(&dir.join(FILE), uid) else { return Vec::new() };
    let saved = match serde_json::from_slice::<Read>(&bytes) {
        Ok(read) if read.schema <= SCHEMA => read.saved(),
        _ => return Vec::new(),
    };
    if saved.board != Some(bound.board) || saved.host != Some(here) {
        return Vec::new();
    }
    let board_name = name_of(&saved.board_name)
        .or_else(|| name_of(&listed.board_name))
        .unwrap_or_else(|| ELSEWHERE.into());
    saved
        .grants
        .into_iter()
        .filter(|g| g.stage == Stage::Active)
        .map(|g| Anchor {
            connection: effective_connection(&g),
            name: g.name,
            board_name: board_name.clone(),
            board: bound.board,
            grant: g.id,
            device: g.device,
            public: g.public,
            paired_ms: g.paired_ms,
            last_asked_ms: g.last_asked_ms,
        })
        .collect()
}

/// How often the list's lock is looked at before the write is left for a
/// later tick, a millisecond apart. A child being spawned holds a copy of
/// every descriptor of its parent until it execs, a lock released a moment
/// ago among them, and a daemon spawns children all the time: the second
/// look sees past that. It is never a wait for another daemon's write.
const LOCK_LOOKS: u32 = 3;

#[cfg(test)]
thread_local! {
    /// A test's process spawns from many threads at once: it looks until
    /// the lock is free, unless the test is about a lock that is not.
    pub(super) static LOCK_LOOKS_IN_TEST: std::cell::Cell<u32> = const { std::cell::Cell::new(2000) };
}

fn lock(path: &Path) -> Option<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    #[cfg(not(test))]
    let looks = LOCK_LOOKS;
    #[cfg(test)]
    let looks = LOCK_LOOKS_IN_TEST.with(std::cell::Cell::get).max(LOCK_LOOKS);
    for look in 0..looks {
        if look > 0 {
            std::thread::sleep(Duration::from_millis(1));
        }
        if rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive).is_ok() {
            return Some(file);
        }
    }
    None
}

/// Why the relay's last word turned nothing on.
fn refusal_words(code: &str, name: &str) -> String {
    match code {
        attach::FULL => format!(
            "{name}'s connection holds {} boards, the most one can. Disconnect it from a board \
             first.",
            wire::CONNECTION_BOARDS
        ),
        attach::UNSETTLED => format!(
            "{name} was only just turned on for its other board. Try again later, or connect it \
             with a code."
        ),
        attach::BUSY => "too many tries in a minute; wait and try again".into(),
        attach::GONE | attach::UNLISTED => gone_words(name),
        _ => "the relay did not take it; try again, or connect with a code".into(),
    }
}

fn gone_words(name: &str) -> String {
    format!("{name}'s connection is no longer live. Connect it again with a code.")
}

impl Daemon {
    /// This Mac's key, when this board's Remote Control and its assistants
    /// are both under it now.
    /// The relay on this connection takes an `Attach` and a `Forget` for
    /// this board.
    pub(in crate::server::mesophon) fn attach_live(&self) -> bool {
        self.control.online && self.control.attach_relay && self.control.assistants.attach.listed
    }

    fn attach_here(&self) -> Option<DeviceId> {
        let here = self.team.device().and_then(|d| d.keys()).map(|k| k.id())?;
        let a = &self.control.assistants;
        (!self.control.barred
            && !a.barred
            && self.control.stored.as_ref().map(|s| s.host) == Some(here)
            && a.stored.host == Some(here))
        .then_some(here)
    }

    /// Every connected assistant on this Mac's other boards enabled under
    /// the identity `here`, read from their own files now, oldest
    /// connection first.
    fn assistant_anchors_under(&self, here: DeviceId) -> Vec<Anchor> {
        let Some(root) = self.paths.boards_root() else { return Vec::new() };
        let uid = own_uid();
        let Guarded::Bytes(bytes) = read_guarded(&self.paths.assistants_pointer(), uid) else {
            return Vec::new();
        };
        let mine = self.control.stored.as_ref().map(|s| s.board);
        let mut out: Vec<Anchor> = Vec::new();
        for listed in pointer_entries(&bytes).unwrap_or_default().iter().take(BOARDS_MAX) {
            let Some(dir) = sibling(&root, &self.paths.state_dir, &listed.state_dir, uid) else {
                continue;
            };
            for anchor in anchors_of(&dir, listed, here, uid) {
                if Some(anchor.board) != mine && !out.iter().any(|o| o.device == anchor.device) {
                    out.push(anchor);
                }
            }
        }
        out.sort_by(|a, b| (a.paired_ms, a.grant.to_hex()).cmp(&(b.paired_ms, b.grant.to_hex())));
        out
    }

    /// Read the other boards again; `true` when what they hold changed.
    /// The dialog's opening, the relay's first answer on a connection, a
    /// change to the pointer and a press call it: no broadcast does.
    pub(in crate::server::mesophon) fn assistant_anchors_refresh(&mut self) -> bool {
        let here = self.attach_here();
        let anchors = here.map_or_else(Vec::new, |here| self.assistant_anchors_under(here));
        let mut nearby: Vec<String> = Vec::new();
        if self.control.stored.is_none() && self.assistants_hold().is_none() {
            let here = self.team.device().filter(|d| d.credential.is_some()).and_then(|d| d.keys());
            for x in here.map_or_else(Vec::new, |k| self.assistant_anchors_under(k.id())) {
                if !nearby.contains(&x.name) {
                    nearby.push(x.name);
                }
            }
        }
        // Read before Remote Control was on here, the list is empty for a
        // reason that passes without the pointer changing (T-2071).
        let stamp = here.and_then(|_| FileStamp::of_regular(&self.paths.assistants_pointer()));
        let t = &mut self.control.assistants.attach;
        t.stamp = stamp;
        t.nearby = nearby;
        let changed = t.anchors != anchors;
        t.anchors = anchors;
        changed
    }

    /// What this board can turn on with one press, from memory: one row a
    /// connection this board does not hold, while the relay takes a press.
    pub(in crate::server::mesophon) fn assistant_offers(&self) -> Vec<wire::Offer> {
        let a = &self.control.assistants;
        if a.attach.anchors.is_empty() || !(self.attach_live() && self.assistants_served()) {
            return Vec::new();
        }
        let mut out: Vec<wire::Offer> = Vec::new();
        for x in &a.attach.anchors {
            if a.stored.grants.iter().any(|g| effective_connection(g) == x.connection) {
                continue;
            }
            let asked = (x.last_asked_ms > 0).then_some(x.last_asked_ms);
            match out.iter_mut().find(|o| o.connection == x.connection) {
                Some(o) => {
                    if !o.boards.contains(&x.board_name) {
                        o.boards.push(x.board_name.clone());
                    }
                    o.last_asked_ms = o.last_asked_ms.max(asked);
                }
                None => out.push(wire::Offer {
                    connection: x.connection.clone(),
                    name: x.name.clone(),
                    boards: vec![x.board_name.clone()],
                    last_asked_ms: asked,
                }),
            }
        }
        out
    }

    /// Whether `assistant_offers` is this board's answer rather than one it
    /// cannot give yet: online, and the relay answered this board's list,
    /// or takes no press at all.
    pub(in crate::server::mesophon) fn assistant_offers_known(&self) -> bool {
        self.control.online && (!self.control.attach_relay || self.control.assistants.attach.listed)
    }

    pub(in crate::server::mesophon) fn assistants_nearby(&self) -> Vec<String> {
        if self.control.stored.is_some() || self.assistants_hold().is_some() {
            return Vec::new();
        }
        self.control.assistants.attach.nearby.clone()
    }

    /// The other boards of this Mac `g`'s connection is on, as last read.
    /// `None` where this board cannot say: no relay to turn one on through,
    /// or another connection by the same name, which may be the same
    /// sign-in made with a code of its own.
    pub(super) fn assistant_also(&self, g: &AssistantGrant) -> Option<Vec<String>> {
        if !self.attach_live() {
            return None;
        }
        let connection = effective_connection(g);
        let mut also = Vec::new();
        let mut namesake = false;
        for x in &self.control.assistants.attach.anchors {
            if x.connection != connection {
                namesake |= x.name == g.name;
            } else if !also.contains(&x.board_name) {
                also.push(x.board_name.clone());
            }
        }
        (!also.is_empty() || !namesake).then_some(also)
    }

    pub(in crate::server::mesophon) fn assistant_attaching(&self) -> Option<String> {
        self.control.assistants.attach.trying.as_ref().map(|t| t.connection.clone())
    }

    /// The connection the last press was for, and why it turned nothing on.
    pub(in crate::server::mesophon) fn assistant_attach_refusal(&self) -> Option<(String, String)> {
        self.control.assistants.attach.refusal.clone()
    }

    // ---- the pointer -----------------------------------------------------

    /// Keep this board's own entry in the pointer true: there while this
    /// board holds a connected assistant, gone otherwise. A board that
    /// never held one creates nothing.
    pub(super) fn assistants_pointer_sync(&mut self) {
        let a = &self.control.assistants;
        if a.barred {
            return;
        }
        let want = a.stored.grants.iter().any(|g| g.stage == Stage::Active).then(|| Listed {
            state_dir: self.paths.state_dir.to_string_lossy().into_owned(),
            board_name: a.stored.board_name.clone(),
            board: a.stored.board,
        });
        if a.attach.said.as_ref() == Some(&want) && a.attach.retry.is_none() {
            return;
        }
        let done = self.assistants_pointer_write(want.as_ref());
        let t = &mut self.control.assistants.attach;
        if done {
            t.said = Some(want);
            t.retry = None;
        } else {
            t.retry = Some(Instant::now() + RETRY);
        }
    }

    /// `false` when the write is still owed: another daemon held the lock,
    /// or the disk refused.
    fn assistants_pointer_write(&self, want: Option<&Listed>) -> bool {
        use std::os::unix::fs::DirBuilderExt;
        let path = self.paths.assistants_pointer();
        let there = !matches!(
            std::fs::symlink_metadata(&path),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound
        );
        if want.is_none() && !there {
            return true;
        }
        let Some(dir) = path.parent() else { return true };
        if want.is_some()
            && std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).is_err()
        {
            return false;
        }
        let Some(_lock) = lock(&path.with_extension("lock")) else { return false };
        let uid = own_uid();
        let mut boards = match read_guarded(&path, uid) {
            Guarded::Absent => Vec::new(),
            Guarded::Bytes(bytes) => match pointer_entries(&bytes) {
                Some(boards) => boards,
                // A newer build's: left as it is.
                None => return true,
            },
            // Not a file of this user's: never written through.
            Guarded::Refused => return true,
        };
        let before = boards.clone();
        let own = self.paths.state_dir.to_string_lossy();
        let root = self.paths.boards_root();
        // A board whose state dir is gone leaves the list with this write.
        boards.retain(|l| {
            l.state_dir != own
                && root
                    .as_deref()
                    .is_some_and(|r| sibling(r, &self.paths.state_dir, &l.state_dir, uid).is_some())
        });
        if let Some(want) = want {
            boards.push(want.clone());
        }
        if boards.len() > BOARDS_MAX {
            let over = boards.len() - BOARDS_MAX;
            boards.drain(..over);
        }
        if there && boards == before {
            return true;
        }
        serde_json::to_string(&PointerWrite { schema: POINTER_SCHEMA, boards: &boards })
            .ok()
            .is_some_and(|text| store::write_atomic(&path, &text, 0o600).is_ok())
    }

    // ---- the press -------------------------------------------------------

    /// Turn on here the assistant behind an offer's `connection`, with
    /// exactly `switches`. Answered once the press is sent: the grant
    /// appears when the relay says it took it, and a refusal after that is
    /// `Info::assistant_attach_refusal`.
    pub(super) fn assistant_attach(
        &mut self,
        connection: &str,
        switches: Switches,
    ) -> Result<(), String> {
        if let Some(reason) = self.assistants_hold() {
            return Err(reason.into());
        }
        if self.control.stored.is_none() {
            return Err("turn Remote Control on first".into());
        }
        if let Some(reason) = self.control_pairing_hold() {
            return Err(reason.into());
        }
        if !self.control.online {
            return Err("connect Remote Control to its relay first".into());
        }
        self.assistants_bind();
        if !self.control.attach_relay || !self.assistants_served() {
            return Err(CODE_ONLY.into());
        }
        if !self.attach_live() {
            return Err("the relay has not taken this board yet; try again in a moment".into());
        }
        let a = &mut self.control.assistants;
        // One press twice is one press.
        if let Some(t) = &a.attach.trying {
            return if t.connection == connection {
                Ok(())
            } else {
                Err("another assistant is being turned on here; try again in a moment".into())
            };
        }
        a.attach.refusal = None;
        if let Some(g) = a.stored.grants.iter().find(|g| effective_connection(g) == connection) {
            return Err(format!("{} is already on this board", g.name));
        }
        if a.stored.grants.len() >= wire::GRANTS_MAX {
            return Err("this board holds as many assistants as it can".into());
        }
        let known =
            a.attach.anchors.iter().find(|x| x.connection == connection).map(|x| x.name.clone());
        // The other boards' files as they stand now, not as they stood
        // when the offer was drawn.
        self.assistant_anchors_refresh();
        let left: Vec<Anchor> = self
            .control
            .assistants
            .attach
            .anchors
            .iter()
            .filter(|x| x.connection == connection)
            .cloned()
            .collect();
        if left.is_empty() {
            return Err(gone_words(known.as_deref().unwrap_or(wire::UNNAMED)));
        }
        self.assistant_attach_try(connection.to_string(), switches, left)
    }

    /// Send one try, to the first board left. Each try is a key and a
    /// grant id of its own, so an answer names the try it answers.
    fn assistant_attach_try(
        &mut self,
        connection: String,
        switches: Switches,
        mut left: Vec<Anchor>,
    ) -> Result<(), String> {
        let anchor = left.remove(0);
        let (Some(s), Some(host)) = (&self.control.stored, &self.control.keys) else {
            return Err("identity unavailable".into());
        };
        let grant = BoardId::random();
        // This Mac keeps the public half alone: the secret half leaves this
        // block sealed, and nowhere else.
        let (sealed, public) = {
            let keys = DeviceKeys::generate();
            let key = AttachKey { seed: *keys.seed(), board: s.board, grant };
            (seal_attach(anchor.board, anchor.grant, host, &anchor.public, &key), keys.public())
        };
        let Ok(envelope) = sealed else {
            return Err("could not seal this board's key".into());
        };
        let draft = AssistantGrant {
            id: grant,
            device: public.id(),
            public,
            assistant: ulid::Ulid::new().to_string(),
            name: wire::display_name(&anchor.name),
            switches,
            stage: Stage::Active,
            words: Vec::new(),
            paired_ms: mesimon_core::clock::now_ms(),
            last_asked_ms: 0,
            tries: 0,
            connection: connection.clone(),
        };
        self.control.send(Wire::Attach {
            anchor_board: anchor.board,
            anchor_device: anchor.device,
            public,
            switches: serde_json::to_value(switches).unwrap_or_default(),
            envelope: Box::new(envelope),
        });
        if !self.control.online {
            return Err("connect Remote Control to its relay first".into());
        }
        self.control.assistants.attach.trying = Some(Attaching {
            device: draft.device,
            connection,
            grant: draft,
            left,
            deadline: Instant::now() + WAIT,
        });
        Ok(())
    }

    /// The relay took a try. The one in flight is saved, if this board may
    /// still hold it; any other is nobody's here, and the relay is told to
    /// forget it.
    pub(in crate::server::mesophon) fn assistant_attached(&mut self, device: DeviceId) {
        let Some(t) = self.control.assistants.attach.trying.take_if(|t| t.device == device) else {
            // Late, for a try already given up; never one this board holds.
            if !self.assistant_holds(device) {
                self.control.assistants.owe(device);
                self.assistants_save();
                self.assistants_forget_send();
            }
            return;
        };
        self.assistants_bind();
        let a = &self.control.assistants;
        let may = self.assistants_hold().is_none()
            && self.assistants_served()
            && a.stored.grants.len() < wire::GRANTS_MAX
            && !a.stored.grants.iter().any(|g| effective_connection(g) == t.connection);
        let id = t.grant.id;
        let mut kept = false;
        if may {
            let a = &mut self.control.assistants;
            a.remember(&t.grant);
            a.stored.grants.push(t.grant);
            self.assistants_save();
            kept = !self.control.assistants.unsaved;
            if !kept {
                // A grant the file does not hold is not one.
                self.control.assistants.stored.grants.retain(|g| g.id != id);
            }
        }
        if kept {
            self.control.assistants.attach.refusal = None;
            // The relay hears the list with it, and welcomes its device.
            self.control_publish();
        } else {
            let said = self.assistants_hold().unwrap_or("could not save the assistant");
            let a = &mut self.control.assistants;
            a.attach.refusal = Some((t.connection, said.into()));
            a.owe(device);
            self.assistants_save();
            self.assistants_forget_send();
        }
        self.broadcast();
    }

    /// The relay refused a try. A board it no longer serves the assistant
    /// on is passed over for the next; any other word ends the press.
    pub(in crate::server::mesophon) fn assistant_attach_refused(
        &mut self,
        device: DeviceId,
        code: &str,
    ) {
        let Some(t) = self.control.assistants.attach.trying.take_if(|t| t.device == device) else {
            return;
        };
        let (connection, name) = (t.connection.clone(), t.grant.name.clone());
        let passed = matches!(code, attach::GONE | attach::UNSETTLED | attach::UNLISTED);
        let said = if passed && !t.left.is_empty() {
            self.assistant_attach_try(t.connection, t.grant.switches, t.left).err()
        } else {
            Some(refusal_words(code, &name))
        };
        if let Some(said) = said {
            self.control.assistants.attach.refusal = Some((connection, said));
        }
        self.broadcast();
    }

    /// Every tick: a press nobody answered, a pointer write still owed,
    /// and one look at whether the pointer changed.
    pub(super) fn assistants_attach_tick(&mut self) {
        let now = Instant::now();
        if self.control.assistants.attach.trying.as_ref().is_some_and(|t| now >= t.deadline) {
            let a = &mut self.control.assistants;
            if let Some(device) = a.attach.dropped() {
                a.owe(device);
            }
            self.assistants_save();
            self.assistants_forget_send();
            self.broadcast();
        }
        if self.control.assistants.attach.retry.is_some_and(|at| now >= at) {
            self.assistants_pointer_sync();
        }
        if self.control.stored.is_some() {
            let stamp = FileStamp::of_regular(&self.paths.assistants_pointer());
            if stamp != self.control.assistants.attach.stamp && self.assistant_anchors_refresh() {
                self.broadcast();
            }
        }
    }
}
